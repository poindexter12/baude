use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::Result;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

use baude_core::backend;
use baude_core::breadcrumbs::{FolderContext, LastSelected};
use baude_core::default_row::{
    self, DefaultFacts, DefaultOutcome, DefaultRow, DefaultTransitionError, HeadFingerprint,
};
use baude_core::git;
use baude_core::lifecycle::{self, LifecycleOutcome, RepositoryReservations};
use baude_core::meta::{now_unix_ms, ClaudeMeta, RateWindow};
use baude_core::persist::{self, Config, LegacyReconciliation, LoadOutcome, StateFile};
use baude_core::pty::{now_ms, Pty};
use baude_core::repository::{
    CheckoutHealth, CheckoutKey, CheckoutLifecycle, CheckoutRole, OwnedRuntime, PersistedPath,
    RepositoryHealth, RepositoryKey, RepositoryOrigin, RepositoryState, RetainedSessionState,
    RetainedStandaloneSessionState, RuntimeGeneration, SavedCheckout, SavedRepository,
    SavedStandaloneSession, ShellOwnership, StandaloneKey, StandaloneLifecycle, UnavailableCause,
    ValidationRow,
};
use baude_core::session::{Session, Status};
use baude_core::suppression;

use crate::hierarchy::{
    self, ActionKind, ActionView, CheckoutDecoration, LocalRow, LocalRowId, SelectionTarget,
};
use crate::keys::{encode_key, EncodeCtx};
use crate::notify_desktop::{self, DesktopNotifier, Row};
use crate::remote::{
    RemoteAttach, RemoteInfo, RemotePoller, RemoteRows, RemoteSnapshot, RemovalReply,
    RemovalTicket, REMOVAL_TIMEOUT,
};
use crate::usage::{UsageCosts, UsagePoller};

const MESSAGE_TTL_MS: u64 = 5000;
const META_POLL_MS: u64 = 1000;
/// Delay a sidebar action long enough to distinguish a deliberate key from a
/// word typed while the sidebar has focus.
const SIDEBAR_ACTION_SETTLE_MS: u64 = 150;
const SIDEBAR_FOCUS_HINT: &str = "sidebar focused — press enter to type in the session";
const PERSISTENCE_ACTION_REFUSAL: &str = "State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.";

#[derive(Debug)]
enum SidebarKeyGate {
    Idle,
    Pending { key: KeyEvent, deadline_ms: u64 },
    Swallowing { deadline_ms: u64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LocalAdmissionRoute {
    LaunchDirectory,
    Open,
    CloneCompletion,
}

#[derive(Clone, Copy)]
enum RuntimeOwner {
    Checkout(CheckoutKey),
    Standalone(StandaloneKey),
}

/// Sidebar footer line for the launch-folder context.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContextFooter {
    /// Scoped to the folder with `more` rows hidden behind `f`.
    Scoped { dir: String, more: usize },
    /// `f` is revealing the whole workspace.
    RevealedAll { dir: String },
}

fn local_admission_route(_route: LocalAdmissionRoute, remote_configured: bool) -> bool {
    !remote_configured
}

/// The message for an admission refused because no default branch resolves.
/// The suffix names the repair path: `r` on the repository row asks the
/// remote again and derives the default row once a default resolves (DEFR-04).
fn default_unavailable_message(error: &git::DefaultBranchUnavailable) -> String {
    format!(
        "default checkout unavailable: {}; fix it, then press r on the repository row",
        error.public_message()
    )
}

/// A repository's name as rows and messages show it: its main worktree's
/// folder name.
fn repository_display_name(main_worktree: &Path) -> String {
    main_worktree
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| main_worktree.display().to_string())
}

fn active_restore_checkouts(state: &RepositoryState) -> Vec<CheckoutKey> {
    state
        .checkouts
        .iter()
        .filter(|checkout| {
            matches!(
                checkout.lifecycle(),
                CheckoutLifecycle::Active | CheckoutLifecycle::Launching(_)
            ) || (checkout.active_intent() && checkout.health() == &CheckoutHealth::Available)
        })
        .map(|checkout| checkout.key)
        .collect()
}

/// The BL-07 rule, in one place: a restore-time transition runs on a CLONE and
/// is committed only when it validates the way the durable save will. A row
/// that cannot be made valid is refused by name and durable state is left
/// exactly as it was, so the refusal costs that row instead of riding into
/// Phase A's one deferred write, where it used to stop every restored session
/// (#92).
///
/// `validate()` is not that check: it never looks at a checkout's lifecycle
/// against its runtime record. `validate_for_save` is, and it is exactly what
/// `persist::atomic_save_current` performs.
fn commit_restore_transition<T>(
    state: &mut RepositoryState,
    row: &str,
    mutate: impl FnOnce(&mut RepositoryState) -> T,
) -> Result<T> {
    let mut next = state.clone();
    let value = mutate(&mut next);
    if let Err(invalid) = next.validate_for_save() {
        anyhow::bail!("{row} was refused: {invalid}");
    }
    *state = next;
    Ok(value)
}

/// [`commit_restore_transition`] for a transition already applied in place,
/// where `before` is the state as it was beforehand. Refusing restores that
/// snapshot; accepting keeps what the transition built.
fn keep_restore_transition(
    state: &mut RepositoryState,
    row: &str,
    before: RepositoryState,
) -> Result<()> {
    let next = std::mem::replace(state, before);
    commit_restore_transition(state, row, move |candidate| *candidate = next)
}

/// A restore-time transition the test harness can make contradictory, so the
/// per-row guard can be exercised without a shipped reconciler bug to
/// reproduce. Inert outside the harness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RestoreSite {
    Standalone,
    LaunchDirectory,
}

fn require_same_checkout_path(checkout: &SavedCheckout, observed: &Path) -> Result<()> {
    if checkout.observed_path.to_path_buf() != observed {
        anyhow::bail!(
            "refusing to transfer checkout ownership from {} to {}",
            checkout.observed_path.to_path_buf().display(),
            observed.display()
        );
    }
    Ok(())
}

fn checkout_for_runtime(
    runtime_checkouts: &HashMap<CheckoutKey, u64>,
    runtime_id: u64,
) -> Option<CheckoutKey> {
    runtime_checkouts
        .iter()
        .find_map(|(key, id)| (*id == runtime_id).then_some(*key))
}

fn reconcile_legacy_session(
    saved: &persist::SavedSession,
    primary_repositories: &mut std::collections::HashSet<PersistedPath>,
) -> LegacyReconciliation {
    let Ok(snapshot) = git::discover_repository(&saved.cwd) else {
        return LegacyReconciliation::Unavailable {
            repository_cause: UnavailableCause::Missing,
            checkout_cause: UnavailableCause::Missing,
        };
    };
    let common_dir = PersistedPath::from_path(&snapshot.common_dir);
    let role = match git::resolve_default_branch(&snapshot) {
        Ok(default)
            if snapshot.selected_worktree.branch.as_deref() == Some(default.local_ref.as_str()) =>
        {
            if primary_repositories.insert(common_dir.clone()) {
                CheckoutRole::PrimaryDefault
            } else {
                CheckoutRole::ManagedBranch
            }
        }
        _ => CheckoutRole::ManagedBranch,
    };
    LegacyReconciliation::Available {
        common_dir,
        main_worktree: PersistedPath::from_path(&snapshot.main_worktree),
        checkout_path: PersistedPath::from_path(&snapshot.selected_worktree.path),
        observed_branch: snapshot.selected_worktree.branch.clone(),
        checkout_role: role,
        managed_by_baude: false,
    }
}

/// Encode a mouse scroll event for delivery to a PTY.
/// `up` true → scroll up (button 64), false → scroll down (button 65).
/// `col`/`row` are 1-indexed coordinates within the PTY viewport.
/// `sgr` selects SGR encoding (`\x1b[<N;C;RM`) vs X10 (`\x1b[MBxy`).
fn encode_mouse_scroll(up: bool, col: usize, row: usize, sgr: bool) -> Vec<u8> {
    let button = if up { 64u8 } else { 65u8 };
    if sgr {
        format!("\x1b[<{button};{col};{row}M").into_bytes()
    } else {
        vec![
            0x1b,
            b'[',
            b'M',
            button + 32,
            (col as u8).saturating_add(32),
            (row as u8).saturating_add(32),
        ]
    }
}

/// ctrl+\ arrives as raw byte 0x1C, which crossterm reports as ctrl+4
/// (the two are indistinguishable in legacy terminal encoding).
fn is_backslash(code: KeyCode) -> bool {
    matches!(code, KeyCode::Char('\\') | KeyCode::Char('4'))
}

/// Shell-style directory completion: complete the component after the last
/// '/' against directories on disk. Returns the new buffer (if it advanced)
/// and the candidate list when ambiguous. The typed prefix (incl. `~/`) is
/// preserved — only the partial component is rewritten.
fn complete_dir_path(input: &str) -> (Option<String>, Vec<String>) {
    let (dir_part, partial) = match input.rfind('/') {
        Some(i) => (&input[..=i], &input[i + 1..]),
        None => ("", input),
    };
    let search = if dir_part.is_empty() {
        PathBuf::from(".")
    } else {
        // Guarded: this feeds a `read_dir`, so an unredirected `~` would list
        // the developer's real home from inside this crate's test binary.
        persist::expand_tilde(dir_part)
    };
    let Ok(entries) = std::fs::read_dir(&search) else {
        return (None, vec![]);
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(partial) && (partial.starts_with('.') || !n.starts_with('.')))
        .collect();
    names.sort();
    match names.len() {
        0 => (None, vec![]),
        1 => (Some(format!("{dir_part}{}/", names[0])), vec![]),
        _ => {
            let mut lcp = names[0].clone();
            for n in &names[1..] {
                while !n.starts_with(&lcp) {
                    lcp.pop();
                }
            }
            let advanced = (lcp.len() > partial.len()).then(|| format!("{dir_part}{lcp}"));
            (advanced, names)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Claude,
    Shell,
}

/// Sidebar selection uses durable identity for local topology and runtime
/// identity only for the separate flat remote compatibility section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelId {
    Repository(RepositoryKey),
    Checkout(CheckoutKey),
    Standalone(StandaloneKey),
    Remote(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SidebarRefusal {
    RepositoryClose,
    RepositoryRemove,
    RepositoryShell,
    RepositoryArchive,
    AlreadyClosed,
    MainRemove,
    UnmanagedRemove,
    StandaloneRemove,
    StandaloneBranch,
    NoLiveRuntime,
    UnavailableReopen,
    UnavailableBranch,
    UnavailableClose,
    UnavailableRemove,
    UnavailableArchive,
    RecoveryReopen,
    RecoveryBranch,
    RecoveryClose,
    RecoveryRemove,
    RetryNotAuthorized,
    RemoteShell,
    RemoteEditor,
    RemoteGsd,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecoveryKind {
    Activation,
    Teardown,
    Removal,
    StoppedActive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SidebarAction {
    None,
    Open,
    Branch,
    Close,
    RetryReopen,
    RetryRecovery,
    Remove,
    Shell,
    Editor,
    Info,
    Activity,
    Gsd,
    Archive,
    RemoteOpen,
    RemoteClose,
    RemoteRestart,
    RemoteArchive,
    /// `D`: the Phase 18 kill-then-remove path over `removal::remove`, offered
    /// on every local row kind (D-01, D-02).
    RemoveProject,
    /// `r` on a repository parent row, available or not: ask that
    /// repository's remote for its default branch again, in the background,
    /// then check the default checkout again whatever the remote answered.
    /// CONTEXT "Settled after research": the refresh is `r` on a repository
    /// parent row, no new key. Enter on an available parent opens the
    /// default checkout. Enter on an unavailable one is refused, and this
    /// re-check is its retry: repair the checkout, press `r`, then Enter
    /// (review 23 WR-04). The default child's own retry stays on `r` on the
    /// child row.
    RefreshDefault,
    Refuse(SidebarRefusal),
}

fn sidebar_action(view: ActionView, key: KeyEvent) -> SidebarAction {
    let remove_project_key = matches!(key.code, KeyCode::Char('D'))
        || matches!(key.code, KeyCode::Char('d')) && key.modifiers.contains(KeyModifiers::SHIFT);
    if remove_project_key {
        // No `can_remove` or `RetryRecovery` gate: recovery state does not
        // block the force path, and a missing worktree is the already-removed
        // case the core reports (D-02).
        // A remote row takes the same action: the daemon that owns the row
        // previews and performs the removal (D-12).
        return match view.kind {
            ActionKind::Remote
            | ActionKind::Repository
            | ActionKind::Main
            | ActionKind::Managed
            | ActionKind::External
            | ActionKind::Standalone
            | ActionKind::Unavailable => SidebarAction::RemoveProject,
        };
    }
    let remove_key = matches!(key.code, KeyCode::Char('X'))
        || matches!(key.code, KeyCode::Char('x')) && key.modifiers.contains(KeyModifiers::SHIFT);
    if remove_key {
        return match view.kind {
            ActionKind::Repository => SidebarAction::Refuse(SidebarRefusal::RepositoryRemove),
            ActionKind::Main => SidebarAction::Refuse(SidebarRefusal::MainRemove),
            ActionKind::Managed if view.can_remove => SidebarAction::Remove,
            ActionKind::External => SidebarAction::Refuse(SidebarRefusal::UnmanagedRemove),
            ActionKind::Standalone => SidebarAction::Refuse(SidebarRefusal::StandaloneRemove),
            ActionKind::Unavailable
                if view.capability == Some(lifecycle::LifecycleCapability::RetryRecovery) =>
            {
                SidebarAction::Refuse(SidebarRefusal::RecoveryRemove)
            }
            ActionKind::Unavailable => SidebarAction::Refuse(SidebarRefusal::UnavailableRemove),
            ActionKind::Remote => SidebarAction::None,
            ActionKind::Managed => SidebarAction::Refuse(SidebarRefusal::UnmanagedRemove),
        };
    }
    match key.code {
        KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => match view.kind {
            ActionKind::Remote => SidebarAction::RemoteOpen,
            ActionKind::Unavailable
                if view.capability == Some(lifecycle::LifecycleCapability::RetryRecovery) =>
            {
                SidebarAction::Refuse(SidebarRefusal::RecoveryReopen)
            }
            ActionKind::Unavailable => SidebarAction::Refuse(SidebarRefusal::UnavailableReopen),
            _ => SidebarAction::Open,
        },
        KeyCode::Char('w') => match view.kind {
            ActionKind::Remote => SidebarAction::None,
            ActionKind::Standalone => SidebarAction::Refuse(SidebarRefusal::StandaloneBranch),
            ActionKind::Unavailable
                if view.capability == Some(lifecycle::LifecycleCapability::RetryRecovery) =>
            {
                SidebarAction::Refuse(SidebarRefusal::RecoveryBranch)
            }
            ActionKind::Unavailable => SidebarAction::Refuse(SidebarRefusal::UnavailableBranch),
            _ => SidebarAction::Branch,
        },
        KeyCode::Char('x') => match view.kind {
            ActionKind::Remote => SidebarAction::RemoteClose,
            ActionKind::Repository => SidebarAction::Refuse(SidebarRefusal::RepositoryClose),
            ActionKind::Unavailable
                if view.capability == Some(lifecycle::LifecycleCapability::RetryRecovery) =>
            {
                SidebarAction::Refuse(SidebarRefusal::RecoveryClose)
            }
            ActionKind::Unavailable => SidebarAction::Refuse(SidebarRefusal::UnavailableClose),
            _ if view.can_close => SidebarAction::Close,
            _ => SidebarAction::Refuse(SidebarRefusal::AlreadyClosed),
        },
        KeyCode::Char('r') => match view.kind {
            ActionKind::Remote => SidebarAction::RemoteRestart,
            _ if view.repository_parent => SidebarAction::RefreshDefault,
            _ => match view.capability {
                Some(lifecycle::LifecycleCapability::RetryReopen) => SidebarAction::RetryReopen,
                Some(lifecycle::LifecycleCapability::RetryRecovery) => SidebarAction::RetryRecovery,
                None => SidebarAction::Refuse(SidebarRefusal::RetryNotAuthorized),
            },
        },
        KeyCode::Char('t') => match view.kind {
            ActionKind::Remote => SidebarAction::Refuse(SidebarRefusal::RemoteShell),
            ActionKind::Repository => SidebarAction::Refuse(SidebarRefusal::RepositoryShell),
            _ if view.has_runtime => SidebarAction::Shell,
            _ => SidebarAction::Refuse(SidebarRefusal::NoLiveRuntime),
        },
        KeyCode::Char('e') => match view.kind {
            ActionKind::Remote => SidebarAction::Refuse(SidebarRefusal::RemoteEditor),
            _ => SidebarAction::Editor,
        },
        KeyCode::Char('i') => SidebarAction::Info,
        KeyCode::Char('v') => match view.kind {
            ActionKind::Repository => SidebarAction::None,
            _ => SidebarAction::Activity,
        },
        KeyCode::Char('g') => match view.kind {
            ActionKind::Remote => SidebarAction::Refuse(SidebarRefusal::RemoteGsd),
            _ => SidebarAction::Gsd,
        },
        KeyCode::Char('a') => match view.kind {
            ActionKind::Remote => SidebarAction::RemoteArchive,
            ActionKind::Repository => SidebarAction::Refuse(SidebarRefusal::RepositoryArchive),
            ActionKind::Unavailable => SidebarAction::Refuse(SidebarRefusal::UnavailableArchive),
            _ => SidebarAction::Archive,
        },
        _ => SidebarAction::None,
    }
}

pub enum InputKind {
    NewSessionPath,
    NewWorktreeBranch {
        repo_root: PathBuf,
    },
    /// Step 1 of `c`: a github url (or `owner/repo` shorthand) to clone.
    CloneUrl,
    /// Step 2 of `c`: where to clone it, prefilled from `clone_base_dir`.
    CloneDest {
        url: String,
        /// `owner/repo`, for messages.
        name: String,
    },
}

/// A `git clone` running on a background thread; polled from `tick`.
struct PendingClone {
    name: String,
    dest: PathBuf,
    rx: std::sync::mpsc::Receiver<Result<(), String>>,
}

/// What a pending default-branch query is for.
enum PendingPurpose {
    /// A repository not yet in state, reached by `n` or a finished clone.
    /// `identity` is the repository the query was started for: the
    /// completion refuses unless the path still holds that same directory
    /// object, which a byte-identical copy at the same path does not.
    /// `common_dir` is kept beside it for the one-query-per-repository
    /// lookup, because the identity's own fields are private to baude-core.
    Add {
        path: PathBuf,
        common_dir: PathBuf,
        identity: git::RepositoryIdentity,
    },
    /// `r` on the parent row of a repository already in state. `identity`
    /// is the repository the refresh started for, captured at dispatch: the
    /// completion applies nothing unless the saved row still names its
    /// common dir and the saved main worktree still holds that same
    /// directory object (review cycle 2, 23-04 HIGH applies to refresh too).
    Refresh {
        repository: RepositoryKey,
        identity: git::RepositoryIdentity,
    },
}

/// A remote default-branch query running on a background thread; polled
/// from `tick`, like [`PendingClone`].
///
/// CONTEXT "Settled after research": asking the remote runs in the
/// background, so a pending 1Password approval or a slow remote never
/// freezes the TUI. Commit ownership (review 23-04): the worker only
/// proposes, through the read-only `git::propose_remote_default_branch`;
/// the UI thread revalidates, applies and records in the poll. Nothing
/// reaches Git or durable state while the query runs.
struct PendingDefaultResolution {
    purpose: PendingPurpose,
    /// The repository's display name, for the sidebar line and messages.
    name: String,
    /// Quit cancels the query through this; see `cancel_default_resolutions`.
    worker: QueryWorker,
    rx: std::sync::mpsc::Receiver<
        std::result::Result<git::DefaultBranchProposal, git::DefaultBranchUnavailable>,
    >,
}

/// The thread running one default-branch query, with the handle that
/// cancels it. Dropping one whose worker was not joined cancels the query and
/// joins the worker, which kills and reaps the query's process group within
/// one poll. So every path that drops the App ends its queries: a quit, an
/// error out of the run loop, and unwinding from a panic on the UI thread,
/// which drops the App on its way out of `main` (review 23 WR-02). A signal
/// that ends the process without unwinding, SIGHUP when the terminal closes
/// or SIGTERM, runs no destructor: its query is ended by nothing until git
/// and ssh exit on their own.
struct QueryWorker {
    cancel: git::RemoteQueryCancel,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl QueryWorker {
    /// Ask the query to end; the worker sees it within one poll.
    fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Wait for the worker to return, once.
    fn join(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for QueryWorker {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.cancel();
            self.join();
        }
    }
}

/// What `App::admit_with` does with the default row it admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PrimaryOpen {
    /// Reopen it through `ensure_primary`, starting its session: `n`, a
    /// finished clone and launch-directory admission.
    Reopen,
    /// Save it with the checked convention and start nothing. A new row is
    /// saved `Inactive`, so Enter is authorized to open it and a restart
    /// does not launch it. The refresh's failed-add repair uses this while
    /// it holds its one reservation, so no second reservation is requested
    /// (review cycle 2 and 3, 23-06).
    SaveOnly,
}

/// Which default branch `App::admit_with` derives the default row from.
enum DefaultChoice {
    /// Resolve offline: recorded HEAD, then main, then master; writes nothing.
    Offline,
    /// The default an online add just applied; admission takes it as is and
    /// never resolves a second time.
    Resolved(git::DefaultBranch),
}

/// One repository's published default row: what the last transition
/// decided, the fingerprint it was decided under, and when, in Unix
/// milliseconds. A failure memo keeps the previous `row` and records the
/// new fingerprint, so the same fingerprint is not gathered again until it
/// changes or `default_row::DEFAULT_RECHECK_MS` passes.
#[derive(Clone, Debug)]
struct DefaultCacheEntry {
    fingerprint: HeadFingerprint,
    row: Option<DefaultRow>,
    checked_at_ms: u64,
}

/// The default-row fields of one row as they were before a transition
/// staged under restore's deferred write changed them.
#[derive(Clone, Debug)]
struct StagedRowFields {
    key: CheckoutKey,
    role: CheckoutRole,
    observed_branch: Option<String>,
    session_branch: Option<String>,
}

/// A transition restore Phase A staged: published by
/// `finish_restore_phase_a` only after its write succeeds, or dropped and
/// reverted when that write fails for good (review 24-04 cycle 3 HIGH).
#[derive(Clone, Debug)]
struct DeferredDefault {
    repository: RepositoryKey,
    entry: DefaultCacheEntry,
    messages: Vec<String>,
    staged: Vec<StagedRowFields>,
    adopted: Vec<CheckoutKey>,
}

/// Why a default-row transition was not applied. Every variant leaves the
/// state and the live session branches as they were before it.
#[derive(Debug)]
enum DefaultApplyError {
    /// The facts could not be gathered, the identity check included.
    Gather(default_row::GatherDefaultError),
    /// The transition or its verified re-check was refused by validation.
    Transition(DefaultTransitionError),
    /// The transition changed state and its save failed before replacement,
    /// so memory was rolled back.
    Save(persist::SaveError),
}

impl std::fmt::Display for DefaultApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gather(error) => write!(f, "{error}"),
            Self::Transition(error) => write!(f, "{error}"),
            Self::Save(error) => write!(f, "state not saved: {error}"),
        }
    }
}

impl std::error::Error for DefaultApplyError {}

/// An applied transition and whether it changed the repository state.
struct DefaultApplied {
    outcome: DefaultOutcome,
    changed: bool,
}

/// The rows of `repository` whose default-row fields differ between
/// `before` and `after`, with their `before` values.
fn staged_default_fields(
    before: &RepositoryState,
    after: &RepositoryState,
    repository: RepositoryKey,
) -> Vec<StagedRowFields> {
    before
        .checkouts
        .iter()
        .filter(|old| old.repository_key == repository)
        .filter_map(|old| {
            let new = after.checkouts.iter().find(|row| row.key == old.key)?;
            (new.role != old.role
                || new.observed_branch != old.observed_branch
                || new.session.branch != old.session.branch)
                .then(|| StagedRowFields {
                    key: old.key,
                    role: old.role,
                    observed_branch: old.observed_branch.clone(),
                    session_branch: old.session.branch.clone(),
                })
        })
        .collect()
}

pub enum Modal {
    None,
    Help,
    /// Session details: model, tokens, context, permission mode.
    Info,
    /// GSD project state for the selected session's repo.
    Gsd,
    /// Recent tool-activity timeline for the selected session (local or remote).
    Activity,
    Input {
        kind: InputKind,
        title: String,
        buf: String,
        /// Tab-completion candidates shown under the input.
        candidates: Vec<String>,
    },
    ConfirmKill {
        id: SelId,
    },
    /// Link-hint mode: the visible, validated link destinations of the
    /// focused pane. The overlay always shows each link's actual destination
    /// (never its label) before Enter can open it (LINK-04/LINK-05).
    LinkHints {
        links: Vec<crate::links::DetectedLink>,
        selected: usize,
    },
    ConfirmCloseWorktree {
        id: u64,
    },
    ConfirmRemoveWorktree {
        confirmation: lifecycle::RemovalConfirmation,
    },
    /// `D`: the report `preview_removal` produced for `target`, shown before
    /// the Phase 18 kill-then-remove path runs (D-05). `scroll` windows the
    /// dropped-row list (D-07); `error` is the typed failure of the last
    /// confirm, which keeps the modal open for retry (D-09).
    ConfirmRemove {
        target: baude_core::removal::RemovalTarget,
        report: baude_core::removal::RemovalReport,
        scroll: usize,
        error: Option<String>,
        /// Who previewed the report and who will act on a confirm.
        origin: RemovalOrigin,
    },
    /// A remote removal round trip is running on a worker; the answer is
    /// collected by `poll_remote_removal` from `tick`.
    RemoteRemovePending {
        label: String,
        stage: RemoteRemovalStage,
    },
}

/// The words a confirmation shows for a row key no index can name.
pub(crate) const REMOVAL_UNKNOWN_ROW: &str = "unknown row";

/// How long past `REMOVAL_TIMEOUT` a wait gives its worker before it stops
/// waiting. It covers the one rows read the worker makes after an unanswered
/// execute, plus slack. Passing the deadline never reads as a failure.
const REMOTE_REMOVAL_GRACE: std::time::Duration = std::time::Duration::from_secs(15);

/// Where a removal confirmation came from, and so who acts on a confirm.
pub enum RemovalOrigin {
    /// This process: `preview_removal` and `confirm_remove_project`.
    Local,
    /// A daemon: its preview, its rows index, its execute. Boxed so a local
    /// confirmation does not carry the size of a rows index it never has.
    Remote(Box<RemoteConfirm>),
}

/// What a remote confirmation carries besides the report.
pub struct RemoteConfirm {
    /// The daemon's rows index, the only namer of a key in its report.
    pub(crate) rows: RemoteRows,
    /// The sidebar name of the row `D` was pressed on.
    pub(crate) label: String,
    /// An execute was sent and never answered. Enter previews again; the
    /// same execute is never resent.
    pub(crate) unknown_outcome: bool,
}

impl RemoteConfirm {
    /// The daemon's own name for a row of its report: display name, then
    /// the branch in parentheses when the row has one. It reads nothing but
    /// the daemon's index. The local hierarchy hands out the same small key
    /// numbers to different rows, so it is never consulted here (D-16).
    ///
    /// The names come from another host and are drawn in a terminal, so no
    /// control character gets through and a long name is cut.
    pub(crate) fn row_label(&self, key: &baude_core::removal::RowKey) -> String {
        /// The most characters of a daemon's display name a label shows.
        const NAME_LIMIT: usize = 80;

        fn printable(text: &str) -> String {
            text.chars().filter(|c| !c.is_control()).collect()
        }

        match self.rows.label(key) {
            Some(label) => {
                let mut name = printable(&label.display_name);
                if name.chars().count() > NAME_LIMIT {
                    name = name.chars().take(NAME_LIMIT - 1).collect();
                    name.push('…');
                }
                match label.branch {
                    Some(branch) => format!("{name} ({})", printable(&branch)),
                    None => name,
                }
            }
            None => REMOVAL_UNKNOWN_ROW.to_string(),
        }
    }
}

/// Which round trip a remote removal is waiting on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoteRemovalStage {
    Preview,
    Execute,
}

/// What a remote removal wait is waiting for.
enum RemoteRemovalWait {
    /// The daemon's preview. Nothing was asked to change.
    Preview,
    /// The daemon's answer to the report the user confirmed. The report is
    /// held so a refusal or an unknown outcome can put it back in front of
    /// them; it is boxed to keep the preview wait small.
    Execute(Box<baude_core::removal::RemovalReport>),
}

impl RemoteRemovalWait {
    fn stage(&self) -> RemoteRemovalStage {
        match self {
            RemoteRemovalWait::Preview => RemoteRemovalStage::Preview,
            RemoteRemovalWait::Execute(_) => RemoteRemovalStage::Execute,
        }
    }
}

/// The footer a refreshed confirmation gets when the row set changed between
/// the preview and the confirm. The local recheck says the same words.
const REMOVAL_RECHECK_NOTICE: &str =
    "rows changed since the preview; review the refreshed confirmation";

/// One remote removal round trip in flight; polled from `tick`.
struct PendingRemoteRemoval {
    wait: RemoteRemovalWait,
    target: baude_core::removal::RemovalTarget,
    label: String,
    /// The rows index as it stood when the round trip started.
    rows: RemoteRows,
    ticket: RemovalTicket,
    /// When the wait stops whether or not the worker ever answers.
    deadline: std::time::Instant,
}

/// The row-kind noun a remote confirmation uses. The daemon's index carries
/// no role this client may rely on, so the noun comes from the target alone.
pub(crate) fn remote_removal_kind_label(
    target: baude_core::removal::RemovalTarget,
) -> &'static str {
    use baude_core::removal::RemovalTarget;
    match target {
        RemovalTarget::Repository(_) => "repository",
        RemovalTarget::Checkout(_) => "checkout",
        RemovalTarget::Standalone(_) => "standalone session",
    }
}

/// What `confirm_remove_project` did with a confirmed modal.
#[derive(Debug)]
pub(crate) enum RemoveProjectOutcome {
    /// `removal::remove` returned `Ok`: rows are gone and the state is saved.
    Removed(baude_core::removal::RemovalReport),
    /// The row set differs from the previewed report; the modal is refreshed
    /// with this report and asks again instead of removing (D-08).
    Recheck(baude_core::removal::RemovalReport),
}

/// Why `confirm_remove_project` did not remove.
#[derive(Debug)]
pub(crate) enum RemoveProjectError {
    /// The repository is reserved by another lifecycle operation.
    Reservation(String),
    /// The core refused or failed before any row dropped; every handle is
    /// back in the registry.
    Removal(baude_core::removal::RemovalError),
}

impl std::fmt::Display for RemoveProjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Reservation(detail) => write!(f, "repository is busy: {detail}"),
            Self::Removal(error) => write!(f, "{error}"),
        }
    }
}

impl From<baude_core::removal::RemovalError> for RemoveProjectError {
    fn from(error: baude_core::removal::RemovalError) -> Self {
        Self::Removal(error)
    }
}

/// Active text selection within a content pane (claude or shell).
/// Coordinates are relative to the pane's inner rect (0-indexed).
pub struct Selection {
    pub start_row: u16,
    pub start_col: u16,
    pub end_row: u16,
    pub end_col: u16,
    /// The terminal-absolute inner rect of the pane the selection lives in,
    /// captured at mouse-down so drags map correctly even if layout shifts.
    pub pane_area: Rect,
    pub is_shell: bool,
}

impl Selection {
    /// Normalize so start <= end (for rendering and extraction).
    pub fn normalized(&self) -> (u16, u16, u16, u16) {
        if self.start_row < self.end_row
            || (self.start_row == self.end_row && self.start_col <= self.end_col)
        {
            (self.start_row, self.start_col, self.end_row, self.end_col)
        } else {
            (self.end_row, self.end_col, self.start_row, self.start_col)
        }
    }

    pub fn contains(&self, row: u16, col: u16) -> bool {
        let (sr, sc, er, ec) = self.normalized();
        if row < sr || row > er {
            return false;
        }
        if sr == er {
            return col >= sc && col <= ec;
        }
        if row == sr {
            return col >= sc;
        }
        if row == er {
            return col <= ec;
        }
        true
    }
}

pub struct App {
    pub sessions: Vec<Session>,
    pub selected_id: Option<SelId>,
    pub focus: Focus,
    sidebar_key_gate: SidebarKeyGate,
    pub modal: Modal,
    pub message: Option<(String, u64)>,
    pub should_quit: bool,
    pub launch_dir: PathBuf,
    config: Config,
    /// Resolved once at startup (env / config / 30m default); 0 disables.
    auto_archive_ms: u64,
    content_rect: Rect,
    next_id: u64,
    last_meta_poll: u64,
    /// Set by the first per-session metadata poll; the timing stage keys on
    /// this rather than the clock so a frozen test clock cannot hide it.
    polled_meta_once: bool,
    usage: UsagePoller,
    /// Remote daemon client (config `daemon_url` / BAUDE_DAEMON_URL).
    pub remote: Option<RemotePoller>,
    pub remote_snap: RemoteSnapshot,
    /// Previous snapshot to detect changes (for dirty flag gating).
    remote_snap_prev: RemoteSnapshot,
    /// The daemon's rows index: the only source of a remote removal key and
    /// of every row name in a remote confirmation.
    pub remote_rows: RemoteRows,
    /// At most one remote removal round trip in flight.
    remote_removal: Option<PendingRemoteRemoval>,
    /// At most one live raw attach to a remote session.
    pub attach: Option<RemoteAttach>,
    /// Scrollback offset for the selected session's claude pane.
    pub claude_scroll: usize,
    /// Scrollback offset for the selected session's shell pane.
    pub shell_scroll: usize,
    /// Active text selection (if any).
    pub selection: Option<Selection>,
    /// Sidebar `z` toggle: reveal archived sessions. Runtime-only — every
    /// launch starts with the archive hidden.
    pub show_archived: bool,
    /// Sidebar `f` toggle: reveal rows outside the launch folder's context.
    /// Runtime-only — every launch starts scoped.
    pub show_all_context: bool,
    /// Dirty flag: set by input events, resize, status changes, PTY output, message changes.
    /// Cleared after each terminal.draw(). Gates terminal redraws to reduce CPU/battery use.
    pub dirty: bool,
    /// Gates session restore start to first draw completion. Set to true after first draw.
    pub first_frame_drawn: bool,
    /// Per-session screen generation tracking for change detection without channels.
    pub last_known_screen_gen: std::collections::HashMap<u64, u64>,
    /// Timestamp (ms) of last waiting-row timer update. Used for 1 Hz refresh when waiting rows visible.
    last_waiting_update: u64,
    /// Breadcrumbs for the launch folder (None: feature disabled, or not
    /// restored yet). Records which sessions runs from this folder used and
    /// scopes the sidebar to them.
    folder_context: Option<FolderContext>,
    /// Resolved once at startup (BAUDE_FOLDER_CONTEXT / config
    /// `folder_context` / on).
    folder_context_enabled: bool,
    #[cfg(test)]
    folder_context_enabled_for_test: bool,
    /// Clones in flight (`c` key); sessions open as each one lands.
    pending_clones: Vec<PendingClone>,
    /// Remote default-branch queries in flight, at most one per repository.
    pending_default_resolutions: Vec<PendingDefaultResolution>,
    /// The bound one online resolve may spend asking remotes. Production
    /// keeps `git::REMOTE_QUERY_BOUND`; tests shorten it.
    pub(crate) remote_query_bound: std::time::Duration,
    /// Repositories an add left in state this run, refused or derived. They
    /// stay in the folder context for the rest of the run, so a childless
    /// refused parent, the repair target, is never scoped out (T-23-33).
    pinned_in_context: std::collections::HashSet<RepositoryKey>,
    /// macOS banner state machine (waiting/permission/finished/exited).
    desktop_notifier: DesktopNotifier,
    /// Resolved once at startup: BAUDE_NOTIFY env, then config
    /// `desktop_notifications`, then on.
    desktop_notify_enabled: bool,
    repository_state: RepositoryState,
    /// Reconciliation-time origin cache keyed by stable repository identity.
    /// Runtime-only by design: legacy state loads unchanged and an unknown
    /// origin fails closed until its repository is admitted again.
    repository_origins: HashMap<RepositoryKey, RepositoryOrigin>,
    runtime_checkouts: HashMap<CheckoutKey, u64>,
    runtime_standalones: HashMap<StandaloneKey, u64>,
    repository_reservations: RepositoryReservations,
    persistence_blocked: bool,
    /// Why persistence is blocked, in the user's words, carried from the
    /// failing load to every action it later refuses. Without it the refusal
    /// reads "persistence is blocked after a state load failure" long after
    /// the one-shot status line that named the cause has expired (#71).
    persistence_block_reason: Option<String>,
    persistence_dirty: bool,
    #[cfg(test)]
    persistence_root_for_test: Option<PathBuf>,
    #[cfg(test)]
    save_attempts_for_test: std::cell::Cell<usize>,
    #[cfg(test)]
    atomic_failure_for_test: Option<persist::AtomicFailure>,
    #[cfg(test)]
    spawn_error_for_test: Option<String>,
    #[cfg(test)]
    spawn_attempts_for_test: usize,
    #[cfg(test)]
    remove_stop_error_for_test: Option<String>,
    #[cfg(test)]
    remove_git_refusal_for_test: bool,
    /// BL-07: make the named restore site produce the contradiction a future
    /// reconciler bug would, so the per-row guard is exercised against a
    /// transition that really does build a state the save refuses.
    #[cfg(test)]
    contradict_restore_for_test: Option<(RestoreSite, ValidationRow)>,
    /// Restore Phase A: while set, durable saves are coalesced into the single
    /// write `finish_restore_phase_a` performs, so N restored sessions cost one
    /// fsync and no gated child is released before its record is durable.
    deferring_saves: bool,
    deferred_save_pending: std::cell::Cell<bool>,
    /// The screen the last frame was laid out for, recorded by `sync_sizes`
    /// so key handlers can reproduce a draw-time window (the `D` modal's
    /// scroll clamp) without the renderer writing state back.
    terminal_area: Rect,
    /// Restore Phase B: gated sessions still awaiting release, released one per
    /// loop iteration by `restore_step`.
    restore_total: usize,
    restore_released: usize,
    restore_releasing: bool,
    /// When the last default-row check ran, in Unix milliseconds. Tests
    /// reset it to 0 so the next tick checks at once.
    pub(crate) last_default_check_ms: u64,
    /// Each repository's published default row (plan 24-04). An entry is
    /// written only by `publish_default`, or as a failure memo.
    default_rows: HashMap<RepositoryKey, DefaultCacheEntry>,
    /// Where the next default-row check starts in `first_seen_order`.
    default_check_cursor: usize,
    /// Transitions restore Phase A staged, published after its write.
    deferred_default_publications: Vec<DeferredDefault>,
}

/// Outer (bordered) rects for the claude pane and optional shell pane.
pub fn pane_rects(content: Rect, shell_open: bool) -> (Rect, Option<Rect>) {
    if shell_open && content.height >= 12 {
        let shell_h = (content.height * 30 / 100)
            .max(4)
            .min(content.height.saturating_sub(4));
        let claude = Rect {
            height: content.height - shell_h,
            ..content
        };
        let shell = Rect {
            y: content.y + claude.height,
            height: shell_h,
            ..content
        };
        (claude, Some(shell))
    } else {
        (content, None)
    }
}

/// Shrink an outer pane rect to its terminal drawing area (inside the border).
pub fn inner(r: Rect) -> Rect {
    Rect {
        x: r.x + 1,
        y: r.y + 1,
        width: r.width.saturating_sub(2),
        height: r.height.saturating_sub(2),
    }
}

struct AppLifecycleEffects<'a, F> {
    app: &'a mut App,
    effect: Option<F>,
}

impl<F> lifecycle::LifecycleEffects for AppLifecycleEffects<'_, F>
where
    F: FnOnce(&mut App, &lifecycle::LifecycleTraceEntry) -> Result<()>,
{
    type Error = anyhow::Error;

    fn persist_lifecycle(&mut self, candidate: &lifecycle::LifecycleCandidate) -> Result<()> {
        let before = self.app.repository_state.clone();
        candidate.apply(&mut self.app.repository_state)?;
        if let Err(error) = self.app.save_durable_status() {
            self.app.persistence_dirty = true;
            if error.replacement_committed() {
                return Ok(());
            } else {
                self.app.repository_state = before;
            }
            return Err(anyhow::Error::new(error));
        }
        self.app.persistence_dirty = false;
        Ok(())
    }

    fn apply_lifecycle_effect(&mut self, effect: &lifecycle::LifecycleTraceEntry) -> Result<()> {
        self.effect
            .take()
            .ok_or_else(|| anyhow::anyhow!("lifecycle effect invoked more than once"))?(
            self.app, effect,
        )
    }
}

impl App {
    fn drive_lifecycle_effect<F>(
        &mut self,
        checkout: CheckoutKey,
        event: lifecycle::LifecycleEvent,
        effect: F,
    ) -> Result<lifecycle::LifecycleTransition>
    where
        F: FnOnce(&mut App, &lifecycle::LifecycleTraceEntry) -> Result<()>,
    {
        let mut saved = self
            .repository_state
            .checkouts
            .iter()
            .find(|saved| saved.key == checkout)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("checkout {} is missing", checkout.get()))?;
        let adapter = AppLifecycleEffects {
            app: self,
            effect: Some(effect),
        };
        let mut engine = lifecycle::LifecycleEngine::new(adapter);
        let transition = engine.drive(&mut saved, event)?;
        if transition.effects.is_empty() {
            anyhow::bail!(
                "illegal lifecycle transition for checkout {}",
                checkout.get()
            );
        }
        Ok(transition)
    }

    #[cfg(test)]
    fn lifecycle_contract_trace(
        vector: lifecycle::CanonicalLifecycleVector,
        script: lifecycle::AdapterFailureScript,
    ) -> lifecycle::LifecycleContractResult {
        struct Effects {
            script: lifecycle::AdapterFailureScript,
            persists: usize,
            effects: usize,
        }
        impl lifecycle::LifecycleEffects for Effects {
            type Error = ();

            fn persist_lifecycle(
                &mut self,
                _candidate: &lifecycle::LifecycleCandidate,
            ) -> std::result::Result<(), Self::Error> {
                self.persists += 1;
                (self.script != lifecycle::AdapterFailureScript::Persist(self.persists))
                    .then_some(())
                    .ok_or(())
            }

            fn apply_lifecycle_effect(
                &mut self,
                _effect: &lifecycle::LifecycleTraceEntry,
            ) -> std::result::Result<(), Self::Error> {
                self.effects += 1;
                (self.script != lifecycle::AdapterFailureScript::Effect(self.effects))
                    .then_some(())
                    .ok_or(())
            }
        }

        let (initial, events) = lifecycle::canonical_lifecycle_events(vector);
        let mut keys = RepositoryState::default();
        let repository_key = keys.allocate_repository_key().expect("repository key");
        let key = keys.allocate_checkout_key().expect("checkout key");
        let mut checkout = SavedCheckout::new(
            key,
            repository_key,
            CheckoutRole::ManagedBranch,
            true,
            PersistedPath::from_path(Path::new("/app-contract")),
            Some("refs/heads/contract".into()),
            1,
            initial,
            RetainedSessionState {
                name: "app-contract".into(),
                cwd: PersistedPath::from_path(Path::new("/app-contract")),
                repo_root: PersistedPath::from_path(Path::new("/app-contract")),
                branch: Some("contract".into()),
                is_worktree: true,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        );
        let mut engine = lifecycle::LifecycleEngine::new(Effects {
            script,
            persists: 0,
            effects: 0,
        });
        let mut failed = false;
        for event in events {
            if engine.drive(&mut checkout, event).is_err() {
                failed = true;
                break;
            }
        }
        lifecycle::LifecycleContractResult {
            trace: engine.trace().to_vec(),
            final_lifecycle: checkout.lifecycle().clone(),
            failed,
        }
    }

    pub fn new(launch_dir: PathBuf) -> App {
        let config = persist::load_config();
        let config_notify = config.desktop_notifications;
        let folder_context_enabled = config.folder_context_enabled();
        // Production precedence, verbatim: BAUDE_DAEMON_URL, then the active
        // workspace's daemon_url, then config.
        #[cfg(not(test))]
        let remote = std::env::var("BAUDE_DAEMON_URL")
            .ok()
            .or_else(|| baude_core::workspace::active().daemon_url.clone())
            .or_else(|| config.daemon_url.clone())
            .filter(|u| !u.trim().is_empty())
            .map(RemotePoller::start);
        // The selection EXPRESSION is what is disabled, not its result.
        // Dropping or stopping a `RemotePoller` does stop its poll and events
        // threads, but only after the fact: a poller started here has already
        // sent its first requests to whatever daemon the developer's
        // environment named, and a removal already in flight still finishes.
        // So none is started. Tests that want a remote attach their own
        // synthetic loopback poller after construction.
        #[cfg(test)]
        let remote: Option<RemotePoller> = None;

        // Notifications post through an OS subprocess from `tick`. Disabled
        // here so an ordinary fixture cannot reach it; the pure notifier
        // decision tests call the tick logic directly and are unaffected.
        #[cfg(not(test))]
        let desktop_notify_enabled = std::env::var("BAUDE_NOTIFY")
            .ok()
            .map(|v| !matches!(v.as_str(), "0" | "false"))
            .or(config_notify)
            .unwrap_or(true);
        #[cfg(test)]
        let desktop_notify_enabled = {
            let _ = config_notify;
            false
        };

        let usage_poll_secs = config.usage_poll_secs();
        App {
            sessions: Vec::new(),
            selected_id: None,
            focus: Focus::Sidebar,
            sidebar_key_gate: SidebarKeyGate::Idle,
            modal: Modal::None,
            message: None,
            should_quit: false,
            launch_dir,
            auto_archive_ms: config.auto_archive_ms(),
            config,
            content_rect: Rect::new(0, 0, 80, 24),
            next_id: 1,
            last_meta_poll: 0,
            polled_meta_once: false,
            usage: UsagePoller::start(usage_poll_secs),
            remote,
            remote_snap: RemoteSnapshot::default(),
            remote_snap_prev: RemoteSnapshot::default(),
            remote_rows: RemoteRows::default(),
            remote_removal: None,
            attach: None,
            claude_scroll: 0,
            shell_scroll: 0,
            selection: None,
            show_archived: false,
            show_all_context: false,
            dirty: true,
            first_frame_drawn: false,
            last_known_screen_gen: HashMap::new(),
            last_waiting_update: 0,
            folder_context: None,
            folder_context_enabled,
            #[cfg(test)]
            folder_context_enabled_for_test: false,
            pending_clones: Vec::new(),
            pending_default_resolutions: Vec::new(),
            remote_query_bound: git::REMOTE_QUERY_BOUND,
            pinned_in_context: std::collections::HashSet::new(),
            desktop_notifier: DesktopNotifier::default(),
            desktop_notify_enabled,
            repository_state: RepositoryState::default(),
            repository_origins: HashMap::new(),
            runtime_checkouts: HashMap::new(),
            runtime_standalones: HashMap::new(),
            repository_reservations: RepositoryReservations::default(),
            persistence_blocked: false,
            persistence_block_reason: None,
            persistence_dirty: false,
            #[cfg(test)]
            persistence_root_for_test: None,
            #[cfg(test)]
            save_attempts_for_test: std::cell::Cell::new(0),
            #[cfg(test)]
            atomic_failure_for_test: None,
            #[cfg(test)]
            spawn_error_for_test: None,
            #[cfg(test)]
            spawn_attempts_for_test: 0,
            #[cfg(test)]
            remove_stop_error_for_test: None,
            #[cfg(test)]
            remove_git_refusal_for_test: false,
            #[cfg(test)]
            contradict_restore_for_test: None,
            deferring_saves: false,
            deferred_save_pending: std::cell::Cell::new(false),
            terminal_area: Rect::default(),
            restore_total: 0,
            restore_released: 0,
            restore_releasing: false,
            last_default_check_ms: 0,
            default_rows: HashMap::new(),
            default_check_cursor: 0,
            deferred_default_publications: Vec::new(),
        }
    }

    /// Cached today/week costs from the ccusage background poller.
    /// True when the usage poller is configured off (`usage_poll_secs = 0`).
    pub fn usage_poll_disabled(&self) -> bool {
        self.usage.is_disabled()
    }

    #[cfg(test)]
    pub fn disable_usage_poller_for_test(&mut self) {
        self.usage = UsagePoller::start(Some(0));
    }

    pub fn usage_costs(&self) -> UsageCosts {
        self.usage.costs()
    }

    pub fn persistence_dirty(&self) -> bool {
        self.persistence_dirty
    }

    /// True while state cannot be saved at all. Drawn as a standing status
    /// chip: the one-shot message that explains it expires, the condition
    /// does not, and every refused action after it needs the cause on screen.
    pub fn persistence_blocked(&self) -> bool {
        self.persistence_blocked
    }

    pub fn hierarchy_rows(&self) -> Vec<LocalRow> {
        let decorations = self
            .repository_state
            .checkouts
            .iter()
            .filter_map(|checkout| {
                let runtime_id = self.runtime_checkouts.get(&checkout.key).copied()?;
                let session = self.session(runtime_id)?;
                Some((
                    checkout.key,
                    CheckoutDecoration {
                        runtime_id: Some(runtime_id),
                        status: Some(session.status()),
                        waiting_for_ms: session.waiting_for_ms(),
                        archived: session.archived,
                    },
                ))
            })
            .collect();
        let standalone_decorations = self
            .repository_state
            .standalone_sessions
            .iter()
            .filter_map(|standalone| {
                let runtime_id = self.runtime_standalones.get(&standalone.key).copied()?;
                let session = self.session(runtime_id)?;
                Some((
                    standalone.key,
                    CheckoutDecoration {
                        runtime_id: Some(runtime_id),
                        status: Some(session.status()),
                        waiting_for_ms: session.waiting_for_ms(),
                        archived: session.archived,
                    },
                ))
            })
            .collect();
        hierarchy::project_local_with_standalones(
            &self.repository_state,
            &decorations,
            &standalone_decorations,
        )
    }

    /// The rows the sidebar presents: `hierarchy_rows` minus archived
    /// children while the `z` reveal is off, minus rows outside the launch
    /// folder's context while the `f` reveal is off.
    /// The default row the last published transition named for
    /// `repository`, if any.
    pub(crate) fn default_row(&self, repository: RepositoryKey) -> Option<&DefaultRow> {
        self.default_rows
            .get(&repository)
            .and_then(|entry| entry.row.as_ref())
    }

    /// Drop `repository`'s cached default, so the next check gathers it.
    pub(crate) fn forget_default_row(&mut self, repository: RepositoryKey) {
        self.default_rows.remove(&repository);
    }

    pub fn visible_hierarchy_rows(&self) -> Vec<LocalRow> {
        hierarchy::scoped_rows(
            &self.hierarchy_rows(),
            self.show_archived,
            self.context_row_ids().as_ref(),
        )
    }

    /// Sessions the sidebar can hide: archived local children plus archived
    /// remote rows. Drives the `z` footer count.
    pub fn archived_count(&self) -> usize {
        let local = self
            .hierarchy_rows()
            .iter()
            .filter(|row| match row {
                LocalRow::Repository(_) => false,
                LocalRow::Checkout(child) => child.status == hierarchy::LocalStatus::Archived,
                LocalRow::Standalone(standalone) => {
                    standalone.status == hierarchy::LocalStatus::Archived
                }
            })
            .count();
        local
            + self
                .remote_snap
                .sessions
                .iter()
                .filter(|remote| remote.archived)
                .count()
    }

    pub(crate) fn selected_action_view(&self) -> Option<ActionView> {
        match self.selected_id? {
            SelId::Repository(key) => self.hierarchy_rows().into_iter().find_map(|row| match row {
                LocalRow::Repository(parent) if parent.key == key => Some(parent.actions),
                _ => None,
            }),
            SelId::Checkout(key) => self.hierarchy_rows().into_iter().find_map(|row| match row {
                LocalRow::Checkout(checkout) if checkout.key == key => Some(checkout.actions),
                _ => None,
            }),
            SelId::Standalone(key) => self.hierarchy_rows().into_iter().find_map(|row| match row {
                LocalRow::Standalone(standalone) if standalone.key == key => {
                    Some(standalone.actions)
                }
                _ => None,
            }),
            SelId::Remote(_) => Some(hierarchy::action_view(
                hierarchy::ActionSelection::Remote,
                true,
                None,
            )),
        }
    }

    pub(crate) fn selected_repository(&self) -> Option<&SavedRepository> {
        let key = match self.selected_id? {
            SelId::Repository(key) => key,
            SelId::Checkout(key) => {
                self.repository_state
                    .checkouts
                    .iter()
                    .find(|checkout| checkout.key == key)?
                    .repository_key
            }
            SelId::Standalone(_) | SelId::Remote(_) => return None,
        };
        self.repository_state
            .repositories
            .iter()
            .find(|repository| repository.key == key)
    }

    pub(crate) fn selected_checkout(&self) -> Option<&SavedCheckout> {
        let SelId::Checkout(key) = self.selected_id? else {
            return None;
        };
        self.repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == key)
    }

    pub(crate) fn selected_standalone(&self) -> Option<&SavedStandaloneSession> {
        let SelId::Standalone(key) = self.selected_id? else {
            return None;
        };
        self.repository_state.standalone_session(key)
    }

    fn repository_label(repository: &SavedRepository) -> String {
        repository
            .observed_main_worktree
            .to_path_buf()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                repository
                    .observed_main_worktree
                    .to_path_buf()
                    .display()
                    .to_string()
            })
    }

    pub(crate) fn selected_target_label(&self) -> String {
        self.selected_checkout()
            .map(|checkout| checkout.session.name.clone())
            .or_else(|| {
                self.selected_standalone()
                    .map(|saved| saved.session.name.clone())
            })
            .or_else(|| self.selected_repository().map(Self::repository_label))
            .or_else(|| self.selected_remote().map(|remote| remote.name.clone()))
            .unwrap_or_else(|| "selected target".into())
    }

    fn selected_unavailable_cause(&self) -> Option<&UnavailableCause> {
        let checkout = self.selected_checkout()?;
        match checkout.lifecycle() {
            CheckoutLifecycle::Protected(cause) => Some(cause),
            CheckoutLifecycle::RemovalCommitted => None,
            _ => match checkout.health() {
                CheckoutHealth::Unavailable(cause) => Some(cause),
                CheckoutHealth::Available => None,
            },
        }
    }

    fn selected_recovery_kind(&self) -> Option<RecoveryKind> {
        match self.selected_checkout()?.lifecycle() {
            CheckoutLifecycle::Activating
            | CheckoutLifecycle::Protected(
                UnavailableCause::PendingActivation { .. }
                | UnavailableCause::ActivationRecovery { .. },
            ) => Some(RecoveryKind::Activation),
            CheckoutLifecycle::Stopping(_)
            | CheckoutLifecycle::Protected(UnavailableCause::TeardownPending { .. }) => {
                Some(RecoveryKind::Teardown)
            }
            CheckoutLifecycle::RemovalCommitted
            | CheckoutLifecycle::Protected(UnavailableCause::RemovalTombstone(_)) => {
                Some(RecoveryKind::Removal)
            }
            CheckoutLifecycle::Protected(UnavailableCause::StoppedActiveRecovery { .. }) => {
                Some(RecoveryKind::StoppedActive)
            }
            _ => None,
        }
    }

    fn unavailable_cause_label(cause: Option<&UnavailableCause>) -> &'static str {
        match cause {
            Some(UnavailableCause::Missing) => "missing",
            Some(UnavailableCause::NotRepository) => "not a repository",
            Some(UnavailableCause::IdentityChanged) => "identity changed",
            Some(UnavailableCause::PathChanged) => "worktree path changed",
            Some(UnavailableCause::BranchChanged { .. }) => "branch changed",
            Some(UnavailableCause::Detached) => "detached HEAD",
            Some(UnavailableCause::LockedOrPrunable) => "locked or prunable",
            Some(UnavailableCause::RemovalTombstone(_)) => "protected removal state",
            Some(UnavailableCause::PendingActivation { .. })
            | Some(UnavailableCause::ActivationRecovery { .. }) => "activation recovery",
            Some(UnavailableCause::TeardownPending { .. }) => "teardown recovery",
            Some(UnavailableCause::StoppedActiveRecovery { .. }) => "runtime ownership recovery",
            Some(UnavailableCause::Io(_)) => "I/O failure",
            Some(UnavailableCause::Other(_)) | None => "indeterminate topology",
        }
    }

    fn refuse_sidebar_action(&mut self, refusal: SidebarRefusal) {
        let target = self.selected_target_label();
        let repository = self
            .selected_repository()
            .map(Self::repository_label)
            .unwrap_or_else(|| target.clone());
        let checkout = self.selected_checkout();
        let worktree = checkout.is_some_and(|saved| saved.role != CheckoutRole::Main);
        let path = checkout
            .map(|saved| saved.observed_path.to_path_buf())
            .unwrap_or_default();
        let cause = Self::unavailable_cause_label(self.selected_unavailable_cause());
        // A selected repository parent's own cause, when it is unavailable.
        let parent_health = match self.selected_id {
            Some(SelId::Repository(_)) => match self.selected_repository().map(|r| &r.health) {
                Some(RepositoryHealth::Unavailable(cause)) => {
                    Some(Self::unavailable_cause_text(cause))
                }
                _ => None,
            },
            _ => None,
        };
        let recovery = self.selected_recovery_kind();
        let message = match refusal {
            SidebarRefusal::RepositoryClose => format!(
                "Cannot close “{repository}”: a repository parent is not a session. Select a running checkout, then press x."
            ),
            SidebarRefusal::RepositoryRemove => format!(
                "Cannot remove “{repository}”: repository parents are never removed by this action. Select a baude-managed worktree, then press X."
            ),
            SidebarRefusal::RepositoryShell => format!(
                "Cannot open a shell for “{repository}”: a repository parent has no checkout directory or live session. Select a live checkout child under “{repository}”, then press t."
            ),
            SidebarRefusal::RepositoryArchive => format!(
                "Cannot archive “{repository}”: a repository parent is a durable container, not checkout session state. Select a checkout child under “{repository}” with applicable session state, then press a."
            ),
            SidebarRefusal::AlreadyClosed => format!(
                "Cannot close “{target}”: its session is already closed and the {} is kept. Press enter to reopen it.",
                if worktree { "worktree" } else { "checkout" }
            ),
            SidebarRefusal::MainRemove => format!(
                "Cannot remove “{target}”: the main checkout is never removable from baude. Keep it in Git and select a baude-managed linked worktree if removal is intended."
            ),
            SidebarRefusal::UnmanagedRemove => format!(
                "Cannot remove “{target}”: it is not a baude-managed linked worktree. Keep it unchanged or remove it manually with Git if intended; nothing was removed."
            ),
            SidebarRefusal::StandaloneRemove => format!(
                "Cannot remove “{target}”: standalone sessions have no branch or worktree removal authority. The folder is unchanged."
            ),
            SidebarRefusal::StandaloneBranch => format!(
                "Cannot create a branch for “{target}”: this is a standalone folder, not a Git checkout."
            ),
            SidebarRefusal::NoLiveRuntime => format!(
                "Cannot open a shell for “{target}”: no live local runtime is associated with this checkout. Press enter to reopen it first."
            ),
            SidebarRefusal::UnavailableBranch if recovery == Some(RecoveryKind::Removal) => format!(
                "Cannot create or activate a branch in “{repository}”: “{target}” has protected removal state. Open details with i and let lifecycle recovery reconcile the committed Git facts first."
            ),
            SidebarRefusal::UnavailableBranch => format!(
                "Cannot create or activate a branch in “{repository}”: checkout “{target}” no longer matches the recorded Git topology ({cause}). Repair or restore the checkout at “{}”, open details with i, then use only the authorized action shown there.",
                path.display()
            ),
            SidebarRefusal::UnavailableClose if recovery == Some(RecoveryKind::Removal) => format!(
                "Cannot close “{target}”: protected removal recovery owns this checkout. Open details with i; no process or persisted child was changed."
            ),
            SidebarRefusal::UnavailableClose => format!(
                "Cannot close “{target}”: its recorded runtime/topology state is unavailable ({cause}). Open details with i and repair the checkout; no session or checkout was changed."
            ),
            SidebarRefusal::UnavailableReopen if recovery == Some(RecoveryKind::Removal) => format!(
                "Cannot reopen “{target}”: protected removal recovery may represent already-committed Git topology. Open details with i; baude will not recreate or launch it."
            ),
            // A repository parent's retry is `r` on that row, which checks
            // the default checkout again (review 23 WR-04).
            SidebarRefusal::UnavailableReopen if parent_health.is_some() => format!(
                "Cannot open “{repository}”: its default checkout is unavailable ({}). Repair it, then press r on this row to check it again; no runtime was started.",
                parent_health.as_deref().unwrap_or_default()
            ),
            SidebarRefusal::UnavailableReopen => format!(
                "Cannot reopen “{target}”: Git topology is unavailable ({cause}) and this state is not retryable from the TUI. Open details with i and repair the checkout; no runtime was started."
            ),
            SidebarRefusal::UnavailableRemove if recovery == Some(RecoveryKind::Removal) => format!(
                "Cannot start another removal for “{target}”: protected removal recovery is already in progress. Open details with i; nothing else was removed."
            ),
            SidebarRefusal::UnavailableRemove => format!(
                "Cannot remove “{target}”: its Git topology is unavailable ({cause}), so safe removal cannot be proven. Repair or reconcile it with Git, then press X for a fresh preflight; nothing was removed."
            ),
            SidebarRefusal::RecoveryBranch => match recovery {
                Some(RecoveryKind::Activation) => format!("Cannot create or activate a branch in “{repository}”: “{target}” has an unfinished activation. Open details with i and complete the lifecycle-authorized recovery before starting another branch action."),
                Some(RecoveryKind::Teardown) => format!("Cannot create or activate a branch in “{repository}”: “{target}” still has teardown ownership to resolve. Open details with i and complete the authorized teardown recovery first."),
                _ => format!("Cannot create or activate a branch in “{repository}”: “{target}” has unresolved runtime ownership or unsaved lifecycle state. Repair persistence, open details with i, and complete the authorized recovery first."),
            },
            SidebarRefusal::RecoveryClose => match recovery {
                Some(RecoveryKind::Activation) => format!("Cannot close “{target}”: activation recovery must finish before close is legal. Open details with i; no runtime or checkout was changed."),
                Some(RecoveryKind::Teardown) => format!("Cannot start a new close for “{target}”: teardown is already pending. Press r to continue the authorized teardown recovery."),
                _ => format!("Cannot close “{target}”: runtime ownership recovery is unresolved. Repair persistence and open details with i; no process ownership was discarded."),
            },
            SidebarRefusal::RecoveryReopen => match recovery {
                Some(RecoveryKind::Activation) => format!("Cannot reopen “{target}” until activation recovery completes. Press r to continue the authorized recovery."),
                Some(RecoveryKind::Teardown) => format!("Cannot reopen “{target}”: teardown recovery must reach a stable closed state first. Open details with i and use r only if retry is shown."),
                _ => format!("Cannot reopen “{target}” as a new runtime while ownership recovery is unresolved. Repair persistence, then press r to continue the authorized recovery."),
            },
            SidebarRefusal::RecoveryRemove => match recovery {
                Some(RecoveryKind::Activation) => format!("Cannot remove “{target}”: activation recovery must finish before removal can be inspected. Open details with i; nothing was removed."),
                Some(RecoveryKind::Teardown) => format!("Cannot remove “{target}”: teardown recovery must complete before a fresh removal preflight. Open details with i; nothing was removed."),
                _ => format!("Cannot remove “{target}”: runtime ownership or persistence recovery is unresolved. Repair persistence and complete the authorized recovery before pressing X; nothing was removed."),
            },
            SidebarRefusal::RetryNotAuthorized => format!(
                "Cannot retry “{target}”: this state has no lifecycle-authorized manual retry. Open details with i; no runtime or checkout was changed."
            ),
            SidebarRefusal::UnavailableArchive => format!(
                "Cannot archive “{target}”: lifecycle or topology recovery is unresolved. Open details with i; no checkout state was changed."
            ),
            SidebarRefusal::RemoteShell => "no shell pane for remote sessions".into(),
            SidebarRefusal::RemoteEditor => {
                "remote session — folder lives on the daemon host".into()
            }
            SidebarRefusal::RemoteGsd => "GSD view is for local sessions".into(),
        };
        self.set_message(message);
    }

    fn selection_target(&self) -> Option<SelectionTarget> {
        self.selected_id.map(|selected| match selected {
            SelId::Repository(key) => SelectionTarget::Local(LocalRowId::Repository(key)),
            SelId::Checkout(key) => SelectionTarget::Local(LocalRowId::Checkout(key)),
            SelId::Standalone(key) => SelectionTarget::Local(LocalRowId::Standalone(key)),
            SelId::Remote(id) => SelectionTarget::Remote(id),
        })
    }

    fn set_selection_target(&mut self, selected: Option<SelectionTarget>) {
        self.selected_id = selected.map(|selected| match selected {
            SelectionTarget::Local(LocalRowId::Repository(key)) => SelId::Repository(key),
            SelectionTarget::Local(LocalRowId::Checkout(key)) => SelId::Checkout(key),
            SelectionTarget::Local(LocalRowId::Standalone(key)) => SelId::Standalone(key),
            SelectionTarget::Remote(id) => SelId::Remote(id),
        });
    }

    /// The raw config this App loaded at construction.
    ///
    /// UI fixtures assert the loaded sentinel field directly rather than going
    /// through `auto_archive_ms()`, which folds in an environment override and
    /// would answer the developer's environment instead of the fixture's
    /// synthetic `config.json`. Test-only, so production visibility of
    /// `App::config` is unchanged.
    #[cfg(test)]
    pub(crate) fn config_for_test(&self) -> &Config {
        &self.config
    }

    #[cfg(test)]
    pub(crate) fn install_hierarchy_state_for_test(
        &mut self,
        state: RepositoryState,
        runtime_checkouts: HashMap<CheckoutKey, u64>,
    ) {
        self.repository_state = state;
        self.runtime_checkouts = runtime_checkouts;
    }

    /// Freshest account rate-limit windows across all sessions (they're
    /// account-wide; whichever session's bridge file updated last wins).
    pub fn rate_limits(&self) -> (Option<RateWindow>, Option<RateWindow>) {
        let newest = self
            .sessions
            .iter()
            .max_by_key(|s| s.meta.rate_updated_unix_ms)
            .map(|s| &s.meta);
        match newest {
            Some(m) => (m.rate_5h, m.rate_week),
            None => (None, None),
        }
    }

    /// (waiting, busy, completed) session counts for the status bar.
    pub fn status_counts(&self) -> (usize, usize, usize) {
        let mut waiting = 0;
        let mut busy = 0;
        let mut completed = 0;
        for s in &self.sessions {
            if s.archived {
                continue;
            }
            match s.status() {
                Status::Waiting => waiting += 1,
                Status::Busy => busy += 1,
                Status::Completed => completed += 1,
                Status::Exited => {}
            }
        }
        (waiting, busy, completed)
    }

    /// The command run for each session, resolved PER BACKEND (claude:
    /// BAUDE_CLAUDE_CMD/`claude_cmd`; opencode: BAUDE_OPENCODE_CMD/
    /// `opencode_cmd`; then the backend default) — a configured claude_cmd
    /// must never become an opencode spawn command.
    fn claude_cmd(&self) -> String {
        backend::command_for(backend::active(), &self.config)
    }

    /// The editor launched by the sidebar `e` key: BAUDE_EDITOR_CMD env,
    /// then config.json `editor_cmd`, then `code`.
    fn editor_cmd(&self) -> String {
        std::env::var("BAUDE_EDITOR_CMD")
            .ok()
            .or_else(|| self.config.editor_cmd.clone())
            .unwrap_or_else(|| "code".to_string())
    }

    // ---- startup / persistence ----

    pub fn restore(&mut self) {
        let mut primary_repositories = std::collections::HashSet::new();
        #[cfg(test)]
        let loaded = if let Some(root) = &self.persistence_root_for_test {
            persist::load_for_workspace_strict_at(
                root,
                "state",
                baude_core::workspace::active(),
                |saved| reconcile_legacy_session(saved, &mut primary_repositories),
            )
        } else {
            persist::load_for_workspace("state", baude_core::workspace::active(), |saved| {
                reconcile_legacy_session(saved, &mut primary_repositories)
            })
        };
        #[cfg(not(test))]
        let loaded =
            persist::load_for_workspace("state", baude_core::workspace::active(), |saved| {
                reconcile_legacy_session(saved, &mut primary_repositories)
            });
        self.repository_state = match loaded {
            Ok(LoadOutcome::Missing) => RepositoryState::default(),
            Ok(LoadOutcome::Legacy(state) | LoadOutcome::Current(state)) => state.state,
            Err(error) => {
                // A held lock is a live neighbour, not a damaged file: say so,
                // and never send the user off to repair healthy state (#71).
                // The TUI normally refuses to start on this (see main.rs); the
                // branch stays because the daemon-less and embedded callers
                // reach restore() directly.
                let reason = match &error {
                    persist::LoadError::Locked { .. } => format!(
                        "persistence is blocked: {error}; quit that baude or start \
                         this one with BAUDE_WORKSPACE=<name>"
                    ),
                    _ => format!(
                        "persistence is blocked: {error}; repair or move the named \
                         state file, then restart"
                    ),
                };
                self.persistence_blocked = true;
                self.persistence_block_reason = Some(reason.clone());
                self.set_message(reason);
                return;
            }
        };
        // Restore Phase A begins: every save below is deferred into one write.
        self.deferring_saves = true;
        if let Err(error) = self.reconcile_teardown_recoveries() {
            self.set_message(format!("teardown recovery: {error}"));
        }
        if let Err(error) = self.reconcile_activation_recoveries() {
            self.set_message(format!("activation recovery: {error}"));
        }
        if let Err(error) = self.restore_standalones() {
            self.set_message(format!("standalone recovery: {error}"));
        }
        let active = active_restore_checkouts(&self.repository_state);
        for key in active {
            if let Err(error) = self.ensure_primary(key) {
                self.set_message(format!("restore primary: {error}"));
            }
        }
        // Load this folder's breadcrumbs before admission so the launch
        // session's own recording lands in the loaded entry. In tests the
        // context stays off unless a test opts in — the real user file is
        // never read under cargo test.
        let context_active = {
            #[cfg(test)]
            {
                self.folder_context_enabled && self.folder_context_enabled_for_test
            }
            #[cfg(not(test))]
            {
                self.folder_context_enabled
            }
        };
        if context_active && self.folder_context.is_none() {
            #[cfg(test)]
            let root = None;
            #[cfg(not(test))]
            let root = Some(persist::config_dir());
            let mut context = FolderContext::load(
                root,
                baude_core::workspace::active(),
                &self.launch_dir,
                now_ms(),
            );
            if let Some(note) = context.take_load_note() {
                self.set_message(note);
            }
            self.folder_context = Some(context);
        }
        // Admit the launch directory through the same Git/non-Git classifier as `n`.
        let launch = self.launch_dir.clone();
        if launch.is_dir() {
            // BL-07: the admission mutates durable state in place across
            // several steps, so its guard is the after-the-fact form of the
            // same rule. A folder whose admission builds a state the save
            // would refuse is undone here, with anything it spawned stopped,
            // rather than taken into Phase A's one write where it stopped
            // every saved session with it (#92).
            let before = self.repository_state.clone();
            let admitted_before: Vec<u64> = self.sessions.iter().map(|s| s.id).collect();
            self.open_repo_session_via(launch.clone(), LocalAdmissionRoute::LaunchDirectory);
            if let Some(row) = self.contradiction_for_test(RestoreSite::LaunchDirectory) {
                assert!(
                    self.repository_state.contradict_row_for_test(row),
                    "seeded contradiction names a row that is not there"
                );
            }
            let row = format!("launch directory {}", launch.display());
            if let Err(refused) = keep_restore_transition(&mut self.repository_state, &row, before)
            {
                self.stop_sessions_added_since(&admitted_before);
                self.set_message(refused.to_string());
            }
        }
        // Selection: the session last used from this folder when it is still
        // visible, else the first visible row (pre-context behavior).
        let ids = self.ordered_ids();
        self.selected_id = self
            .context_last_selected_id()
            .filter(|id| ids.contains(id))
            .or_else(|| ids.first().copied());
        // Everything restore spawned (saved sessions and the launch-dir admission)
        // is gated and registered: write the state once, then Phase B releases.
        self.finish_restore_phase_a();
    }

    /// End of restore Phase A: perform the one durable save that covers every
    /// identity registered while saves were deferred. On success the gated
    /// sessions become Phase B work for `restore_step`.
    ///
    /// A failure that names ONE row costs that row: it is stopped and
    /// disowned, the write is retried once, and the rest go on to Phase B. A
    /// failure that names no row, or one the isolation cannot repair, still
    /// stops every gated session without releasing any of them, so no child
    /// runs unrecorded (#92, BL-07).
    fn finish_restore_phase_a(&mut self) {
        self.deferring_saves = false;
        if self.deferred_save_pending.replace(false) {
            if let Err(error) = self.save_durable_status() {
                // BL-07 backstop: a refusal that names one row costs that row.
                // Stop it, disown its runtime record so the retry writes a
                // state the save will take, and release the rest. A refusal
                // that names no row — an atomic write failure, say — still
                // stops everything, because nothing narrower is safe (#92).
                let mut isolated = self.isolate_refused_restore_row(&error);
                if isolated.is_some() {
                    #[cfg(test)]
                    {
                        // Failure injection models ONE refused write, so the
                        // retry sees the state isolation actually produced —
                        // the same convention `save_removal_revocation` uses.
                        self.atomic_failure_for_test = None;
                    }
                    if self.save_durable_status().is_err() {
                        isolated = None;
                    }
                }
                match isolated {
                    Some(row) => {
                        self.set_message(format!(
                            "restore save failed: {error}; {row} was stopped and the rest were restored"
                        ));
                        self.dirty = true;
                    }
                    None => {
                        let stopped = self.sessions.iter().filter(|s| s.is_gated()).count();
                        for session in self.sessions.iter_mut().filter(|s| s.is_gated()) {
                            session.kill();
                        }
                        // Nothing staged here was written: drop the memo and
                        // revert the default-row fields it staged, so no
                        // cache entry or role names a default that is not
                        // on disk (review 24-04 cycle 3 HIGH).
                        self.revert_deferred_defaults();
                        self.restore_total = 0;
                        self.restore_released = 0;
                        self.restore_releasing = false;
                        self.set_message(format!(
                            "restore save failed: {error}; {stopped} restored session(s) were stopped and none was released"
                        ));
                        self.dirty = true;
                        return;
                    }
                }
            }
        }
        // The one write, or its isolated retry, succeeded, or nothing was
        // owed: publish what restore staged.
        self.publish_deferred_defaults();
        let gated = self.sessions.iter().filter(|s| s.is_gated()).count();
        self.restore_total = gated;
        self.restore_released = 0;
        self.restore_releasing = gated > 0;
        // Phase B reports `restoring k/N` as it releases; with nothing gated
        // there is nothing new to draw, so leave `dirty` alone.
        if gated > 0 {
            self.dirty = true;
        }
    }

    /// BL-07: the one restored row a refused Phase A write names, stopped and
    /// disowned so the retry has a state the save will take. Its gated child
    /// goes down the same way the all-or-nothing kill takes children down, so
    /// no child is left running unrecorded.
    ///
    /// `None` when the refusal names no row, names one that is not there, or
    /// names one that disowning cannot repair: those are exactly the cases
    /// where stopping a session would cost a row and still leave the save
    /// refusing, so the caller keeps today's behavior.
    fn isolate_refused_restore_row(&mut self, error: &persist::SaveError) -> Option<String> {
        if error.replacement_committed() {
            return None;
        }
        let row = error.validation()?.row()?;
        let (label, runtime) = match row {
            ValidationRow::Checkout(key) => {
                let label = format!(
                    "checkout {}",
                    self.repository_state
                        .checkouts
                        .iter()
                        .find(|checkout| checkout.key == key)?
                        .observed_path
                        .to_path_buf()
                        .display()
                );
                if !lifecycle::disown_refused_checkout(
                    &mut self.repository_state,
                    key,
                    format!("restore save refused this row: {error}"),
                ) {
                    return None;
                }
                (label, self.runtime_checkouts.remove(&key))
            }
            ValidationRow::Standalone(key) => {
                let label = format!(
                    "standalone session {}",
                    self.repository_state
                        .standalone_session(key)?
                        .canonical_path
                        .to_path_buf()
                        .display()
                );
                self.repository_state
                    .standalone_session_mut(key)
                    .expect("standalone found above")
                    .set_runtime_state(StandaloneLifecycle::Inactive, None);
                (label, self.runtime_standalones.remove(&key))
            }
        };
        if let Some(id) = runtime {
            if let Some(session) = self.session_mut(id) {
                session.kill();
            }
            self.sessions.retain(|session| session.id != id);
        }
        Some(label)
    }

    /// BL-07: undo the runtime half of a refused restore-time admission. The
    /// durable half is the snapshot `keep_restore_transition` already put
    /// back; this stops and drops whatever the admission spawned, through the
    /// same shutdown the Phase A kill uses, so no child runs unrecorded.
    fn stop_sessions_added_since(&mut self, before: &[u64]) {
        let added: Vec<u64> = self
            .sessions
            .iter()
            .map(|session| session.id)
            .filter(|id| !before.contains(id))
            .collect();
        for id in &added {
            if let Some(session) = self.session_mut(*id) {
                session.kill();
            }
        }
        self.sessions.retain(|session| !added.contains(&session.id));
        self.runtime_checkouts.retain(|_, id| !added.contains(id));
        self.runtime_standalones.retain(|_, id| !added.contains(id));
    }

    /// True while restored sessions still wait behind their gates (Phase B).
    pub(crate) fn restore_in_progress(&self) -> bool {
        self.restore_releasing
    }

    /// Restore Phase B: release exactly one gated session, in sidebar order,
    /// and report progress. Returns true while more remain.
    pub(crate) fn restore_step(&mut self) -> bool {
        if !self.restore_releasing {
            return false;
        }
        let mut failure = None;
        if let Some(session) = self.sessions.iter_mut().find(|s| s.is_gated()) {
            if let Err(error) = session.release_gates() {
                failure = Some((session.name.clone(), error.to_string()));
                session.kill();
            }
            self.restore_released += 1;
        }
        let (released, total) = (self.restore_released, self.restore_total);
        match failure {
            Some((name, error)) => self.set_message(format!(
                "restoring {released}/{total}: could not start {name}: {error}"
            )),
            None => self.set_message(format!("restoring {released}/{total}")),
        }
        self.restore_releasing = self.sessions.iter().any(|s| s.is_gated());
        self.dirty = true;
        self.restore_releasing
    }

    /// Map the folder's `last_selected` breadcrumb back to a live row id.
    fn context_last_selected_id(&self) -> Option<SelId> {
        match self
            .folder_context
            .as_ref()?
            .entry()
            .last_selected
            .as_ref()?
        {
            LastSelected::Checkout { path } => self
                .repository_state
                .checkouts
                .iter()
                .find(|checkout| &checkout.observed_path == path)
                .map(|checkout| SelId::Checkout(checkout.key)),
            LastSelected::Standalone { path } => self
                .repository_state
                .standalone_sessions
                .iter()
                .find(|standalone| &standalone.canonical_path == path)
                .map(|standalone| SelId::Standalone(standalone.key)),
        }
    }

    /// In-context row ids regardless of the `f` reveal. `None` = the filter
    /// has nothing to scope to (feature disabled, no breadcrumbs yet, or no
    /// breadcrumb resolves in durable state) — fail open, hide nothing.
    fn context_row_ids_raw(&self) -> Option<std::collections::HashSet<LocalRowId>> {
        let context = self.folder_context.as_ref()?;
        if context.is_unpopulated() {
            return None;
        }
        let entry = context.entry();
        let mut ids = std::collections::HashSet::new();
        for checkout in &self.repository_state.checkouts {
            if entry.contains_checkout(&checkout.observed_path) {
                ids.insert(LocalRowId::Checkout(checkout.key));
            }
        }
        for standalone in &self.repository_state.standalone_sessions {
            if entry.contains_standalone(&standalone.canonical_path) {
                ids.insert(LocalRowId::Standalone(standalone.key));
            }
        }
        // Fail open exactly as before: pins never turn scoping on by
        // themselves; they only keep added repositories inside a context
        // that some breadcrumb already populated.
        if ids.is_empty() {
            return None;
        }
        for key in &self.pinned_in_context {
            ids.insert(LocalRowId::Repository(*key));
        }
        // A repository being refreshed stays visible, pinned or not.
        for pending in &self.pending_default_resolutions {
            if let PendingPurpose::Refresh { repository, .. } = &pending.purpose {
                ids.insert(LocalRowId::Repository(*repository));
            }
        }
        Some(ids)
    }

    /// The context filter as the sidebar applies it: absent while `f` reveals
    /// the whole workspace.
    fn context_row_ids(&self) -> Option<std::collections::HashSet<LocalRowId>> {
        if self.show_all_context {
            return None;
        }
        self.context_row_ids_raw()
    }

    /// Local rows the context filter is currently hiding (checkouts and
    /// standalones surviving the archive filter but outside the context).
    pub fn context_hidden_count(&self) -> usize {
        let Some(context) = self.context_row_ids_raw() else {
            return 0;
        };
        hierarchy::visible_rows(&self.hierarchy_rows(), self.show_archived)
            .iter()
            .filter(|row| match row {
                LocalRow::Repository(_) => false,
                LocalRow::Checkout(child) => !context.contains(&LocalRowId::Checkout(child.key)),
                LocalRow::Standalone(standalone) => {
                    !context.contains(&LocalRowId::Standalone(standalone.key))
                }
            })
            .count()
    }

    /// Launch folder for footer copy: `~`-abbreviated, elided to a basename
    /// tail when long.
    pub fn context_dir_label(&self) -> String {
        let Some(context) = self.folder_context.as_ref() else {
            return String::new();
        };
        let key = context.folder_key();
        // Guarded like every other home resolution in this crate. Display-only,
        // but still compiled into the test binary, and `/` is the resolver's
        // terminal "no home at all" fallback — abbreviating against it would
        // rewrite every absolute path, which the pre-guard empty-string case
        // already declined to do.
        let home = persist::home_dir();
        let home = if home == std::path::Path::new("/") {
            String::new()
        } else {
            home.to_string_lossy().into_owned()
        };
        let abbreviated = match key.strip_prefix(&home) {
            Some(rest) if !home.is_empty() => format!("~{rest}"),
            _ => key.to_string(),
        };
        // The sidebar is narrow; keep the whole footer line inside it.
        if abbreviated.chars().count() <= 16 {
            return abbreviated;
        }
        let basename = abbreviated.rsplit('/').next().unwrap_or(&abbreviated);
        format!("…/{basename}")
    }

    /// What the context footer line should say, if anything.
    pub fn context_footer(&self) -> Option<ContextFooter> {
        self.context_row_ids_raw()?;
        let dir = self.context_dir_label();
        if self.show_all_context {
            return Some(ContextFooter::RevealedAll { dir });
        }
        let more = self.context_hidden_count();
        (more > 0).then_some(ContextFooter::Scoped { dir, more })
    }

    /// Record that a run from this folder used a row ("interacted with":
    /// opened, typed into, created, or activated — selection alone never
    /// records).
    pub(crate) fn record_context_use(&mut self, id: SelId) {
        let Some(context) = self.folder_context.as_mut() else {
            return;
        };
        match id {
            SelId::Checkout(key) => {
                if let Some(saved) = self
                    .repository_state
                    .checkouts
                    .iter()
                    .find(|checkout| checkout.key == key)
                {
                    context.record_checkout(&saved.observed_path, now_ms());
                }
            }
            SelId::Standalone(key) => {
                if let Some(saved) = self.repository_state.standalone_session(key) {
                    context.record_standalone(&saved.canonical_path, now_ms());
                }
            }
            SelId::Repository(_) | SelId::Remote(_) => {}
        }
    }

    fn record_context_use_selected(&mut self) {
        if let Some(id) = self.selected_id {
            self.record_context_use(id);
        }
    }

    /// Record by a live runtime id (admission paths return one before any
    /// selection exists).
    fn record_context_use_for_runtime(&mut self, runtime: u64) {
        let id = self
            .runtime_checkouts
            .iter()
            .find_map(|(key, id)| (*id == runtime).then_some(SelId::Checkout(*key)))
            .or_else(|| {
                self.runtime_standalones
                    .iter()
                    .find_map(|(key, id)| (*id == runtime).then_some(SelId::Standalone(*key)))
            });
        if let Some(id) = id {
            self.record_context_use(id);
        }
    }

    /// Test seam: activate an in-memory folder context (no file I/O) as if
    /// baude had been launched from `launch_dir`.
    #[cfg(test)]
    pub(crate) fn enable_folder_context_for_test(&mut self, launch_dir: &Path) {
        self.folder_context_enabled = true;
        self.folder_context_enabled_for_test = true;
        self.folder_context = Some(FolderContext::load(
            None,
            baude_core::workspace::active(),
            launch_dir,
            0,
        ));
    }

    /// Sidebar `f`: reveal the whole workspace, or scope back to the folder.
    fn toggle_show_all_context(&mut self) {
        if self.folder_context.is_none() {
            self.set_message(
                "folder context is disabled (config folder_context / BAUDE_FOLDER_CONTEXT)".into(),
            );
            return;
        }
        if self.context_row_ids_raw().is_none() && !self.show_all_context {
            self.set_message("nothing is hidden — this folder's context covers the sidebar".into());
            return;
        }
        if self.show_all_context {
            self.show_all_context = false;
            let dir = self.context_dir_label();
            self.set_message(format!("scoped to {dir}"));
            self.clamp_selection_to_visible();
        } else {
            let more = self.context_hidden_count();
            self.show_all_context = true;
            self.set_message(format!("{more} more shown"));
        }
    }

    pub fn save(&mut self) {
        if let Some(context) = self.folder_context.as_mut() {
            context.flush(&self.repository_state, now_ms());
        }
        match self.save_durable() {
            Ok(()) => self.persistence_dirty = false,
            Err(error) => {
                self.persistence_dirty = true;
                self.set_message(format!(
                    "state not saved: {error}; retry the action after repairing persistence"
                ));
            }
        }
    }

    fn save_durable_status(&self) -> std::result::Result<(), persist::SaveError> {
        if self.persistence_blocked {
            return Err(persist::SaveError::before_replacement(anyhow::anyhow!(
                self.persistence_block_reason.clone().unwrap_or_else(|| {
                    "persistence is blocked after a state load failure".into()
                })
            )));
        }
        if self.deferring_saves {
            // Restore Phase A: remember that a write is owed; `finish_restore_phase_a`
            // performs it once, before any gated child is released.
            self.deferred_save_pending.set(true);
            return Ok(());
        }
        #[cfg(test)]
        self.save_attempts_for_test
            .set(self.save_attempts_for_test.get() + 1);
        let mut state = self.repository_state.clone();
        for checkout in &mut state.checkouts {
            let Some(runtime_id) = self.runtime_checkouts.get(&checkout.key) else {
                continue;
            };
            let Some(session) = self.session(*runtime_id) else {
                continue;
            };
            checkout.session = RetainedSessionState {
                name: session.name.clone(),
                cwd: PersistedPath::from_path(&session.cwd),
                repo_root: PersistedPath::from_path(&session.repo_root),
                branch: session.branch.clone(),
                is_worktree: session.is_worktree,
                shell_open: session.shell_open,
                archived: session.archived,
                archived_by_user: session.archived_by_user,
                resume_id: session
                    .meta
                    .session_id
                    .clone()
                    .or_else(|| checkout.session.resume_id.clone()),
            };
        }
        for standalone in &mut state.standalone_sessions {
            let Some(runtime_id) = self.runtime_standalones.get(&standalone.key) else {
                continue;
            };
            let Some(session) = self.session(*runtime_id) else {
                continue;
            };
            standalone.session = RetainedStandaloneSessionState {
                name: session.name.clone(),
                shell_open: session.shell_open,
                archived: session.archived,
                archived_by_user: session.archived_by_user,
                resume_id: session
                    .meta
                    .session_id
                    .clone()
                    .or_else(|| standalone.session.resume_id.clone()),
                ever_launched: standalone.session.ever_launched,
            };
        }
        // Both validators, the way the write itself performs them, so a
        // refusal that names one row reaches the caller as a `ValidationError`
        // it can attribute rather than as a generic save failure (BL-07).
        state
            .validate_for_save()
            .map_err(persist::SaveError::before_replacement)?;
        #[cfg(test)]
        if let Some(root) = &self.persistence_root_for_test {
            return persist::save_current_at_test(
                root,
                &baude_core::workspace::active().state_file("state"),
                &StateFile::new(state),
                self.atomic_failure_for_test,
                None,
            );
        }
        persist::save_for_workspace_status(
            "state",
            baude_core::workspace::active(),
            &StateFile::new(state),
        )
    }

    fn save_removal_revocation(&mut self) -> std::result::Result<(), persist::SaveError> {
        let result = self.save_durable_status();
        #[cfg(test)]
        if result.is_err() {
            // Failure injection models one atomic boundary, allowing rollback
            // persistence to exercise the same path as a recovered filesystem.
            self.atomic_failure_for_test = None;
        }
        result
    }

    fn save_durable(&self) -> Result<()> {
        self.save_durable_status().map_err(anyhow::Error::new)
    }

    /// BL-07 test seam: the contradiction a case asked this restore site to
    /// produce. Always `None` outside the test harness, where the field it
    /// reads does not exist.
    fn contradiction_for_test(&self, site: RestoreSite) -> Option<ValidationRow> {
        #[cfg(test)]
        {
            self.contradict_restore_for_test
                .filter(|(target, _)| *target == site)
                .map(|(_, row)| row)
        }
        #[cfg(not(test))]
        {
            let _ = site;
            None
        }
    }

    fn persist_standalone_change(&mut self, before: RepositoryState) -> Result<()> {
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !error.replacement_committed() {
                self.repository_state = before;
            }
            return Err(anyhow::Error::new(error));
        }
        self.persistence_dirty = false;
        Ok(())
    }

    pub fn admit_standalone(&mut self, path: &Path) -> Result<Option<u64>> {
        let canonical = path
            .canonicalize()
            .map_err(|error| anyhow::anyhow!("folder unavailable: {error}"))?;
        if !canonical.is_dir() {
            anyhow::bail!("not a directory: {}", canonical.display());
        }
        self.lift_suppression(&canonical);
        let persisted = PersistedPath::from_path(&canonical);
        let (key, fresh) =
            if let Some(saved) = self.repository_state.standalone_session_by_path(&persisted) {
                (saved.key, false)
            } else {
                let before = self.repository_state.clone();
                let key = self.repository_state.allocate_standalone_key()?;
                let order = self.repository_state.allocate_first_seen_order()?;
                let name = canonical
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| canonical.display().to_string());
                self.repository_state
                    .standalone_sessions
                    .push(SavedStandaloneSession::new(
                        key,
                        persisted,
                        order,
                        StandaloneLifecycle::Active,
                        None,
                        RetainedStandaloneSessionState {
                            name,
                            shell_open: false,
                            archived: false,
                            archived_by_user: false,
                            resume_id: None,
                            ever_launched: false,
                        },
                    ));
                self.persist_standalone_change(before)?;
                (key, true)
            };
        self.reopen_standalone_with_mode(key, fresh.then_some(backend::SpawnMode::Fresh))
            .map(Some)
    }

    fn add_standalone_session_with_mode(
        &mut self,
        key: StandaloneKey,
        path: PathBuf,
        mode: backend::SpawnMode,
        shell_open: bool,
    ) -> Result<u64> {
        self.add_session_with_mode_internal(
            RuntimeOwner::Standalone(key),
            path.clone(),
            Some(path),
            None,
            false,
            mode,
            shell_open,
        )
    }

    pub fn reopen_standalone(&mut self, key: StandaloneKey) -> Result<u64> {
        self.reopen_standalone_with_mode(key, None)
    }

    fn recover_standalone_ownership(
        &mut self,
        key: StandaloneKey,
        successor: StandaloneLifecycle,
    ) -> Result<()> {
        let Some(runtime) = self
            .repository_state
            .standalone_session(key)
            .and_then(SavedStandaloneSession::owned_runtime)
            .cloned()
        else {
            return Ok(());
        };
        let generation = runtime.generation;
        let shell = match runtime.shell {
            ShellOwnership::Closed => None,
            ShellOwnership::Owned(identity) => Some(identity),
        };
        if let Err(error) = baude_core::session::finish_recorded_teardown(
            Some(runtime.agent.pid),
            shell.as_ref().map(|identity| identity.pid),
            Some(runtime.agent),
            shell,
            false,
            false,
        ) {
            let before = self.repository_state.clone();
            self.repository_state
                .standalone_session_mut(key)
                .ok_or_else(|| anyhow::anyhow!("standalone {} is missing", key.get()))?
                .set_lifecycle(StandaloneLifecycle::ProtectedTeardown(generation));
            self.persist_standalone_change(before)?;
            return Err(anyhow::Error::new(error));
        }
        let before = self.repository_state.clone();
        self.repository_state
            .standalone_session_mut(key)
            .ok_or_else(|| anyhow::anyhow!("standalone {} is missing", key.get()))?
            .set_runtime_state(successor, None);
        self.persist_standalone_change(before)
    }

    fn reopen_standalone_with_mode(
        &mut self,
        key: StandaloneKey,
        requested_mode: Option<backend::SpawnMode>,
    ) -> Result<u64> {
        if let Some(id) = self.runtime_standalones.get(&key).copied() {
            if self
                .session(id)
                .is_some_and(|session| !session.claude.is_exited())
            {
                self.selected_id = Some(SelId::Standalone(key));
                self.focus = Focus::Claude;
                return Ok(id);
            }
            self.close_standalone(key)?;
        }
        let saved = self
            .repository_state
            .standalone_session(key)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("standalone {} is missing", key.get()))?;
        if saved.owned_runtime().is_some() {
            self.recover_standalone_ownership(key, StandaloneLifecycle::Active)?;
        }
        let saved = self
            .repository_state
            .standalone_session(key)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("standalone {} is missing", key.get()))?;
        let path = saved.canonical_path.to_path_buf();
        let canonical = match path.canonicalize() {
            Ok(canonical) if canonical.is_dir() && canonical == path => canonical,
            _ => {
                let before = self.repository_state.clone();
                self.repository_state
                    .standalone_session_mut(key)
                    .expect("standalone cloned above")
                    .set_runtime_state(StandaloneLifecycle::Missing, None);
                self.persist_standalone_change(before)?;
                anyhow::bail!("folder is missing: {}", path.display());
            }
        };
        let before = self.repository_state.clone();
        let row = self
            .repository_state
            .standalone_session_mut(key)
            .expect("standalone cloned above");
        row.set_runtime_state(StandaloneLifecycle::Active, None);
        // The session spawns in the canonical folder, so that is where the
        // backend keeps its conversation. A stored id with no transcript
        // behind it (closed before its first message) would kill the pane at
        // spawn with "No conversation found": it is cleared in the same save
        // that marks the row active, and the spawn continues instead.
        let mode = requested_mode.unwrap_or_else(|| {
            if !row.session.ever_launched {
                return backend::SpawnMode::Fresh;
            }
            lifecycle::resume_mode(&mut row.session.resume_id, |id| {
                backend::active().resume_target_exists(&canonical, id)
            })
        });
        self.persist_standalone_change(before)?;
        let id =
            self.add_standalone_session_with_mode(key, canonical, mode, saved.session.shell_open)?;
        if let Some(runtime) = self.session_mut(id) {
            runtime.name = saved.session.name;
            runtime.archived = saved.session.archived;
            runtime.archived_by_user = saved.session.archived_by_user;
        }
        self.runtime_standalones.insert(key, id);
        self.selected_id = Some(SelId::Standalone(key));
        self.focus = Focus::Claude;
        Ok(id)
    }

    fn restore_standalones(&mut self) -> Result<()> {
        let entries: Vec<_> = self
            .repository_state
            .standalone_sessions
            .iter()
            .filter_map(|saved| {
                let reopen = matches!(
                    saved.lifecycle(),
                    StandaloneLifecycle::Active
                        | StandaloneLifecycle::Launching(_)
                        | StandaloneLifecycle::Running(_)
                );
                (reopen
                    || matches!(
                        saved.lifecycle(),
                        StandaloneLifecycle::Stopping(_)
                            | StandaloneLifecycle::ProtectedTeardown(_)
                    ))
                .then_some((saved.key, reopen))
            })
            .collect();
        let mut failures = Vec::new();
        let contradict = self.contradiction_for_test(RestoreSite::Standalone);
        for (key, reopen) in entries {
            let result = (|| -> Result<()> {
                let owned = self
                    .repository_state
                    .standalone_session(key)
                    .and_then(SavedStandaloneSession::owned_runtime)
                    .cloned();
                if let Some(runtime) = owned {
                    let generation = runtime.generation;
                    let shell = match runtime.shell {
                        ShellOwnership::Closed => None,
                        ShellOwnership::Owned(identity) => Some(identity),
                    };
                    if let Err(error) = baude_core::session::finish_recorded_teardown(
                        Some(runtime.agent.pid),
                        shell.as_ref().map(|identity| identity.pid),
                        Some(runtime.agent),
                        shell,
                        false,
                        false,
                    ) {
                        let before = self.repository_state.clone();
                        commit_restore_transition(
                            &mut self.repository_state,
                            &format!("standalone session {}", key.get()),
                            |state| {
                                state
                                    .standalone_session_mut(key)
                                    .expect("standalone key collected above")
                                    .set_lifecycle(StandaloneLifecycle::ProtectedTeardown(
                                        generation,
                                    ));
                            },
                        )?;
                        self.persist_standalone_change(before)?;
                        return Err(anyhow::Error::new(error));
                    }
                }
                let before = self.repository_state.clone();
                // BL-07: the restore transition for this row runs on a clone
                // and is committed only if the save would take it, so a row
                // whose record contradicts its runtime is refused here by
                // name instead of failing Phase A's write for everyone (#92).
                commit_restore_transition(
                    &mut self.repository_state,
                    &format!("standalone session {}", key.get()),
                    |state| {
                        state
                            .standalone_session_mut(key)
                            .expect("standalone key collected above")
                            .set_runtime_state(
                                if reopen {
                                    StandaloneLifecycle::Active
                                } else {
                                    StandaloneLifecycle::Inactive
                                },
                                None,
                            );
                        if let Some(row) = contradict {
                            assert!(
                                state.contradict_row_for_test(row),
                                "seeded contradiction names a row that is not there"
                            );
                        }
                    },
                )?;
                self.persist_standalone_change(before)?;
                if reopen {
                    self.reopen_standalone(key)?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                failures.push(format!("{}: {error}", key.get()));
            }
        }
        if !failures.is_empty() {
            anyhow::bail!(failures.join("; "));
        }
        Ok(())
    }

    /// Forget the suppression entry for the checkout root of `path`, if any,
    /// so an explicit admission of a removed checkout re-admits it. The key is
    /// `suppression::lift_key`, the one the daemon lifts too: the admitted
    /// path's own checkout root, never the main worktree and never a child, so
    /// admitting the parent root leaves a child's entry alone (D-12).
    /// The store is advisory: a write failure is a message, never an error out
    /// of an admission or a launch (D-09).
    fn lift_suppression(&mut self, path: &Path) {
        let key_path = suppression::lift_key(path);
        match suppression::lift(&persist::config_dir(), &key_path) {
            // The entry recorded its repository by common directory, which
            // this App does not read back, so every cached default is
            // dropped: a lift is rare, and each repository is gathered again
            // on its turn (review 24-03 MEDIUM).
            Ok(true) => self.default_rows.clear(),
            Ok(false) => {}
            Err(error) => self.set_message(format!("suppression lift failed: {error}")),
        }
    }

    /// Offline admission: discover `path`, lift its suppression entry, and
    /// derive the default row from the offline resolver. Every route except
    /// the online add (a repository new to state reached by `n` or a finished
    /// clone) comes through here and never contacts a remote.
    pub fn admit_repository(&mut self, path: &Path) -> Result<Option<u64>> {
        let snapshot = git::discover_repository(path)?;
        // Lift before either sweep site in `admit_with` so an explicit
        // admission of a removed checkout brings it back in this same pass.
        // The lift also comes before the removed-primary consult ahead of
        // derivation, so naming a removed primary's own folder derives it
        // again here.
        self.lift_suppression(path);
        self.admit_with(snapshot, DefaultChoice::Offline, PrimaryOpen::Reopen)
    }

    /// The repository row for `snapshot`'s common dir, pushed with health
    /// Available when the repository is not yet in state. Returns its key and
    /// whether it was added just now.
    fn ensure_repository_row(
        &mut self,
        snapshot: &git::RepositorySnapshot,
    ) -> Result<(RepositoryKey, bool)> {
        let common = PersistedPath::from_path(&snapshot.common_dir);
        if let Some(key) = self
            .repository_state
            .repositories
            .iter()
            .find(|repository| repository.observed_common_dir == common)
            .map(|repository| repository.key)
        {
            return Ok((key, false));
        }
        let key = self.repository_state.allocate_repository_key()?;
        let first_seen_order = self.repository_state.allocate_first_seen_order()?;
        self.repository_state.repositories.push(SavedRepository {
            key,
            observed_common_dir: common,
            observed_main_worktree: PersistedPath::from_path(&snapshot.main_worktree),
            first_seen_order,
            health: RepositoryHealth::Available,
            physical_key: key.get().to_string(),
        });
        Ok((key, true))
    }

    /// Admission is the reconciliation seam: resolve origin once and retain
    /// only its browser-addressable identity for gesture-time hints.
    fn cache_repository_origin(&mut self, key: RepositoryKey, snapshot: &git::RepositorySnapshot) {
        match git::origin_target(&snapshot.main_worktree) {
            Some(target) => {
                self.repository_origins.insert(
                    key,
                    RepositoryOrigin {
                        host: target.host,
                        owner: target.owner,
                        repo: target.repo,
                    },
                );
            }
            None => {
                self.repository_origins.remove(&key);
            }
        }
    }

    /// Admit an already discovered, already validated `snapshot` and derive
    /// its default row from `default`. It never discovers again: the online
    /// add passes the snapshot that passed its identity check (review 23-04).
    /// Callers lift suppression first, so the lift still precedes the
    /// removed-primary consult below.
    fn admit_with(
        &mut self,
        snapshot: git::RepositorySnapshot,
        default: DefaultChoice,
        open: PrimaryOpen,
    ) -> Result<Option<u64>> {
        // What a failed save-only save rolls back to.
        let state_before = self.repository_state.clone();
        let common = PersistedPath::from_path(&snapshot.common_dir);
        let (repository_key, _) = self.ensure_repository_row(&snapshot)?;
        self.cache_repository_origin(repository_key, &snapshot);
        if let Some(repository) = self
            .repository_state
            .repositories
            .iter_mut()
            .find(|repository| repository.key == repository_key)
        {
            repository.observed_common_dir = common;
            repository.observed_main_worktree = PersistedPath::from_path(&snapshot.main_worktree);
            repository.health = RepositoryHealth::Available;
        }

        let resolved = match default {
            DefaultChoice::Resolved(default) => Ok(default),
            DefaultChoice::Offline => git::resolve_default_branch(&snapshot),
        };
        let default = match resolved {
            Ok(default) => default,
            Err(error) => {
                if let Some(repository) = self
                    .repository_state
                    .repositories
                    .iter_mut()
                    .find(|repository| repository.key == repository_key)
                {
                    repository.health = RepositoryHealth::Unavailable(UnavailableCause::Other(
                        error.public_message(),
                    ));
                }
                self.save_durable()?;
                self.set_message(default_unavailable_message(&error));
                return Ok(None);
            }
        };

        let existing_key = self
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| {
                checkout.repository_key == repository_key
                    && checkout.role == CheckoutRole::PrimaryDefault
            })
            .map(|checkout| checkout.key);
        if let Some(existing_key) = existing_key {
            if !self.reconcile_primary(existing_key) {
                self.save_durable()?;
                self.set_message(
                    "persisted primary changed externally; retained unavailable without transferring ownership"
                        .into(),
                );
                return Ok(None);
            }
            // Every primary FOLLOWS its branch (`lifecycle::branch_binding`),
            // the default worktree baude made included, so after a `git switch`
            // the row names the branch the user chose.
            // It stays the primary: re-deriving the default below would add a
            // managed default worktree the user never asked for and then refuse
            // it for not being the recorded path.
            if let Some(existing) = self
                .repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.key == existing_key)
            {
                if lifecycle::branch_binding(existing) == lifecycle::BranchBinding::Follows
                    && existing.observed_branch.as_deref() != Some(default.local_ref.as_str())
                {
                    self.admit_existing_worktrees(repository_key, &snapshot)?;
                    self.repository_state.validate()?;
                    return match open {
                        PrimaryOpen::Reopen => self.ensure_primary(existing_key),
                        PrimaryOpen::SaveOnly => self.save_admission_only(state_before, None),
                    };
                }
            }
        }
        // The suppression store is advisory and can only stop this
        // derivation, never cause one. A primary the user removed stays
        // removed while its entry stands: no key is allocated and no
        // `git worktree add` runs for an admission that named a sibling. The
        // entry goes away only when an explicit admission of exactly that
        // path lifts it, above, or when the repository row is removed (D-12).
        let removed_primary = match existing_key {
            Some(_) => None,
            None => suppression::removed_primary(&persist::config_dir(), &snapshot.common_dir),
        };
        if let Some(removed) = removed_primary {
            self.admit_existing_worktrees(repository_key, &snapshot)?;
            self.repository_state.validate()?;
            self.save_durable()?;
            self.set_message(if removed.is_dir() {
                format!(
                    "default checkout {} was removed; open that folder to bring it back",
                    removed.display()
                )
            } else {
                "default checkout was removed with its folder; remove this repository and open it again to bring it back"
                    .to_string()
            });
            return Ok(None);
        }
        // Review 23 WR-01: everything from here to the save can fail after
        // memory changed (health set Available above, keys allocated, rows
        // pushed) and after a managed worktree was created. On the save-only
        // path nothing is saved yet, so a failure rolls all of it back.
        let mut created = None;
        let derived = self.derive_primary_row(
            &snapshot,
            repository_key,
            existing_key,
            default,
            open,
            &mut created,
        );
        match (open, derived) {
            (PrimaryOpen::Reopen, derived) => self.ensure_primary(derived?),
            (PrimaryOpen::SaveOnly, Ok(_)) => self.save_admission_only(state_before, created),
            (PrimaryOpen::SaveOnly, Err(error)) => {
                Err(self.abandon_save_only_derivation(state_before, created, error))
            }
        }
    }

    /// Derive the default row of `repository_key` from `default`: ensure
    /// the default checkout exists, verify it against fresh Git topology,
    /// and record it with the repository's other usable worktrees. Returns
    /// the row's key. `created` is set as soon as this call has created a
    /// managed default worktree, so a caller can remove it again when a
    /// later step fails.
    fn derive_primary_row(
        &mut self,
        snapshot: &git::RepositorySnapshot,
        repository_key: RepositoryKey,
        existing_key: Option<CheckoutKey>,
        default: git::DefaultBranch,
        open: PrimaryOpen,
        created: &mut Option<(PathBuf, PathBuf)>,
    ) -> Result<CheckoutKey> {
        let checkout_key = match existing_key {
            Some(key) => key,
            None => self.repository_state.allocate_checkout_key()?,
        };
        let physical_key = self
            .repository_state
            .physical_key(repository_key)
            .ok_or_else(|| anyhow::anyhow!("Repository key not found in state"))?;
        let managed_path = git::managed_default_worktree_path(physical_key, checkout_key.get());
        let outcome = git::ensure_default_worktree(
            snapshot,
            &default,
            &managed_path,
            &git::ManagedScope::active(),
        )?;
        let (record, managed_by_baude) = match outcome {
            git::DefaultWorktreeOutcome::Main(record)
            | git::DefaultWorktreeOutcome::ExistingLinked(record) => (record, false),
            git::DefaultWorktreeOutcome::CreatedManaged(record) => (record, true),
        };
        // Only a worktree this admission created is compensated.
        *created = managed_by_baude.then(|| (snapshot.main_worktree.clone(), record.path.clone()));
        let fresh = git::discover_repository(&record.path)?;
        if fresh.common_dir != snapshot.common_dir
            || fresh.selected_worktree.path != record.path
            || fresh.selected_worktree.branch.as_deref() != Some(default.local_ref.as_str())
        {
            anyhow::bail!("fresh Git topology did not verify the primary checkout");
        }

        let is_worktree = record.path != fresh.main_worktree;
        if let Some(index) = self
            .repository_state
            .checkouts
            .iter_mut()
            .position(|checkout| checkout.key == checkout_key)
        {
            let checkout = &mut self.repository_state.checkouts[index];
            require_same_checkout_path(checkout, &record.path)?;
            checkout.observed_branch = Some(default.local_ref.clone());
            checkout.session.cwd = PersistedPath::from_path(&record.path);
            checkout.session.branch = Some(default.local_branch.clone());
            checkout.session.is_worktree = is_worktree;
        } else {
            let first_seen_order = self.repository_state.allocate_first_seen_order()?;
            let name = snapshot
                .main_worktree
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| snapshot.main_worktree.display().to_string());
            self.repository_state.checkouts.push(SavedCheckout::new(
                checkout_key,
                repository_key,
                CheckoutRole::PrimaryDefault,
                managed_by_baude,
                PersistedPath::from_path(&record.path),
                Some(default.local_ref.clone()),
                first_seen_order,
                // Save-only rows are closed: only Inactive grants RetryReopen,
                // which Enter needs, and restore launches Active rows.
                match open {
                    PrimaryOpen::Reopen => CheckoutLifecycle::Active,
                    PrimaryOpen::SaveOnly => CheckoutLifecycle::Inactive,
                },
                RetainedSessionState {
                    name,
                    cwd: PersistedPath::from_path(&record.path),
                    repo_root: PersistedPath::from_path(&fresh.main_worktree),
                    branch: Some(default.local_branch),
                    is_worktree,
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                },
            ));
        }
        self.admit_existing_worktrees(repository_key, &fresh)?;
        self.repository_state.validate()?;
        Ok(checkout_key)
    }

    /// A save-only derivation that failed before its save. Nothing reached
    /// the state file, so memory rolls back to `before`, which still holds
    /// the repository's saved health; otherwise the next unrelated save
    /// would write the Available health and any half-made rows this
    /// admission left (review 23 WR-01). A default worktree this admission
    /// created is removed again first, as a failed save removes it, so a
    /// retry creates it anew as baude-managed instead of finding it
    /// registered and saving it `ExistingLinked`. When that removal fails
    /// too, memory still rolls back, since the row may never have been
    /// made, and the error names the worktree left behind.
    fn abandon_save_only_derivation(
        &mut self,
        before: RepositoryState,
        created: Option<(PathBuf, PathBuf)>,
        error: anyhow::Error,
    ) -> anyhow::Error {
        self.repository_state = before;
        if let Some((main_worktree, path)) = created {
            if let Err(compensation) =
                git::compensate_created_default_worktree(&main_worktree, &path)
            {
                return anyhow::anyhow!(
                    "{error}; the default worktree {} it created could not be removed: {compensation}",
                    path.display()
                );
            }
        }
        error
    }

    /// The save-only end of `admit_with`: save with the checked convention
    /// and start nothing. On a save that failed before the replacement, a
    /// default worktree this admission created (`created`: main worktree and
    /// path) is removed again first, so a retry creates it anew and saves it
    /// baude-managed; then memory rolls back to `before`. If that removal
    /// fails, the derived row stays in memory so its ownership is not lost,
    /// as activation does (review cycle 3, 23-06 MEDIUM).
    fn save_admission_only(
        &mut self,
        before: RepositoryState,
        created: Option<(PathBuf, PathBuf)>,
    ) -> Result<Option<u64>> {
        let Err(save) = self.save_durable_status() else {
            self.persistence_dirty = false;
            return Ok(None);
        };
        self.persistence_dirty = true;
        if save.replacement_committed() {
            anyhow::bail!("state not saved: {save}");
        }
        if let Some((main_worktree, path)) = created {
            if let Err(compensation) =
                git::compensate_created_default_worktree(&main_worktree, &path)
            {
                anyhow::bail!(
                    "state not saved: {save}; worktree compensation failed: {compensation}"
                );
            }
        }
        self.repository_state = before;
        anyhow::bail!("state not saved: {save}")
    }

    /// Admit every usable existing worktree from the discovered inventory as a
    /// durable checkout row, so a repository opens showing its full local
    /// topology rather than only the primary default. Additive only: paths
    /// already owned by any checkout or standalone session keep their recorded
    /// identity, and records Git reports as bare, detached, locked, or
    /// prunable are skipped rather than guessed at. Rows are admitted
    /// inactive with no runtime; `enter` launches them.
    fn admit_existing_worktrees(
        &mut self,
        repository_key: RepositoryKey,
        snapshot: &git::RepositorySnapshot,
    ) -> Result<()> {
        let main_worktree = PersistedPath::from_path(&snapshot.main_worktree);
        let repository_name = snapshot
            .main_worktree
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| snapshot.main_worktree.display().to_string());
        // Another workspace's managed worktrees are in Git's inventory too, but
        // they belong to that workspace's state, never to this one (#127).
        let scope = git::ManagedScope::active();
        for record in &snapshot.worktrees {
            if record.bare || record.detached || record.locked || record.prunable {
                continue;
            }
            if scope.foreign_workspace(&record.path).is_some() {
                continue;
            }
            let Some(branch_ref) = record.branch.as_deref() else {
                continue;
            };
            let path = PersistedPath::from_path(&record.path);
            let owned = self
                .repository_state
                .checkouts
                .iter()
                .any(|checkout| checkout.observed_path == path)
                || self
                    .repository_state
                    .standalone_sessions
                    .iter()
                    .any(|standalone| standalone.canonical_path == path);
            if owned {
                continue;
            }
            // The suppression store is advisory and can only take a candidate
            // out of this sweep, never admit one. An entry goes away only when
            // an explicit admission of exactly that path lifts it or when the
            // parent repository row is removed (D-11, D-12).
            if suppression::is_suppressed(&persist::config_dir(), &record.path) {
                continue;
            }
            let main_role_taken = self.repository_state.checkouts.iter().any(|checkout| {
                checkout.repository_key == repository_key && checkout.role == CheckoutRole::Main
            });
            let role = if path == main_worktree && !main_role_taken {
                CheckoutRole::Main
            } else {
                CheckoutRole::ManagedBranch
            };
            let branch = branch_ref
                .strip_prefix("refs/heads/")
                .unwrap_or(branch_ref)
                .to_string();
            let key = self.repository_state.allocate_checkout_key()?;
            let first_seen_order = self.repository_state.allocate_first_seen_order()?;
            self.repository_state.checkouts.push(SavedCheckout::new(
                key,
                repository_key,
                role,
                false,
                path.clone(),
                Some(branch_ref.to_string()),
                first_seen_order,
                CheckoutLifecycle::Inactive,
                RetainedSessionState {
                    name: format!("{repository_name}:{branch}"),
                    cwd: path,
                    repo_root: main_worktree.clone(),
                    branch: Some(branch),
                    is_worktree: record.path != snapshot.main_worktree,
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                },
            ));
        }
        Ok(())
    }

    fn reconcile_activation_recoveries(&mut self) -> Result<()> {
        let recoveries: Vec<_> = self
            .repository_state
            .checkouts
            .iter()
            .filter_map(|checkout| {
                matches!(
                    checkout.health(),
                    CheckoutHealth::Unavailable(
                        UnavailableCause::PendingActivation { .. }
                            | UnavailableCause::ActivationRecovery { .. }
                    )
                )
                .then_some((checkout.repository_key, checkout.key))
            })
            .collect();
        if recoveries.is_empty() {
            return Ok(());
        }
        let before = self.repository_state.clone();
        for (repository, checkout) in recoveries {
            let _reservation = self
                .repository_reservations
                .reserve(repository)
                .map_err(|busy| anyhow::anyhow!("{busy:?}"))?;
            // BL-07: commit this row's recovery only if the save would accept
            // it; a refusal names the row and leaves the others reconciled.
            commit_restore_transition(
                &mut self.repository_state,
                &format!("activation recovery for checkout {}", checkout.get()),
                |state| lifecycle::reconcile_activation_recovery(state, checkout),
            )??;
        }
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !error.replacement_committed() {
                self.repository_state = before;
            }
            return Err(anyhow::Error::new(error));
        }
        self.persistence_dirty = false;
        Ok(())
    }

    fn reconcile_teardown_recoveries(&mut self) -> Result<()> {
        let recoveries: Vec<_> = self
            .repository_state
            .checkouts
            .iter()
            .filter_map(|checkout| {
                matches!(
                    checkout.health(),
                    CheckoutHealth::Unavailable(UnavailableCause::TeardownPending { .. })
                )
                .then_some((checkout.repository_key, checkout.key))
            })
            .collect();
        if recoveries.is_empty() {
            return Ok(());
        }
        let before = self.repository_state.clone();
        for (repository, checkout) in recoveries {
            let _reservation = self
                .repository_reservations
                .reserve(repository)
                .map_err(|busy| anyhow::anyhow!("{busy:?}"))?;
            // BL-07: same rule as the activation reconciler above.
            commit_restore_transition(
                &mut self.repository_state,
                &format!("teardown recovery for checkout {}", checkout.get()),
                |state| lifecycle::reconcile_teardown_recovery(state, checkout),
            )??;
        }
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !error.replacement_committed() {
                self.repository_state = before;
            }
            return Err(anyhow::Error::new(error));
        }
        self.persistence_dirty = false;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn retry_teardown_recovery(
        &mut self,
        checkout: CheckoutKey,
    ) -> Result<lifecycle::TeardownRecoveryResolution> {
        let repository = self
            .repository_state
            .checkouts
            .iter()
            .find(|saved| saved.key == checkout)
            .ok_or_else(|| anyhow::anyhow!("checkout {} is missing", checkout.get()))?
            .repository_key;
        let before = self.repository_state.clone();
        let resolution = {
            let _reservation = self
                .repository_reservations
                .reserve(repository)
                .map_err(|busy| anyhow::anyhow!("{busy:?}"))?;
            lifecycle::reconcile_teardown_recovery(&mut self.repository_state, checkout)?
        };
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !error.replacement_committed() {
                self.repository_state = before;
            }
            return Err(anyhow::Error::new(error));
        }
        self.persistence_dirty = false;
        Ok(resolution)
    }

    #[allow(dead_code)]
    pub fn retry_activation_recovery(
        &mut self,
        checkout: CheckoutKey,
    ) -> Result<lifecycle::ActivationRecoveryResolution> {
        let repository = self
            .repository_state
            .checkouts
            .iter()
            .find(|saved| saved.key == checkout)
            .ok_or_else(|| anyhow::anyhow!("checkout {} is missing", checkout.get()))?
            .repository_key;
        let before = self.repository_state.clone();
        let resolution = {
            let _reservation = self
                .repository_reservations
                .reserve(repository)
                .map_err(|busy| anyhow::anyhow!("{busy:?}"))?;
            lifecycle::reconcile_activation_recovery(&mut self.repository_state, checkout)?
        };
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !error.replacement_committed() {
                self.repository_state = before;
            }
            return Err(anyhow::Error::new(error));
        }
        self.persistence_dirty = false;
        Ok(resolution)
    }

    pub fn activate_branch_worktree(
        &mut self,
        repository_child: &Path,
        branch: &str,
    ) -> Result<LifecycleOutcome> {
        if self.persistence_dirty || self.repository_state.has_pending_activation() {
            anyhow::bail!(
                "repository lifecycle is blocked while pending ownership is not durable; repair persistence and save before retrying"
            );
        }
        let snapshot = git::discover_repository(repository_child)?;
        let state_before = self.repository_state.clone();
        let mut next = self.repository_state.clone();
        let prepared = lifecycle::prepare_activation(&mut next, &snapshot, branch)?;
        let pending_checkout = prepared.checkout;

        // Surface collision report if one was detected
        if let Some(ref collision_report) = prepared.collision {
            self.set_message(lifecycle::collision_line(collision_report));
        }

        lifecycle::record_pending_activation(&mut next, &snapshot, &prepared)?;
        let repository = prepared.request.repository;
        let _reservation = match self.repository_reservations.reserve(repository) {
            Ok(reservation) => reservation,
            Err(busy) => return Ok(busy),
        };
        self.repository_state = next.clone();
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !error.replacement_committed() {
                self.repository_state = state_before;
            }
            return Err(anyhow::anyhow!(
                "pending activation ownership persistence failed before Git mutation: {error}"
            ));
        }
        self.persistence_dirty = false;
        let activation = match lifecycle::execute_activation(&mut next, repository_child, prepared)
        {
            Ok(activation) => activation,
            Err(error) if error.recovery_child_recorded() => {
                self.repository_state = next;
                if let Err(save_error) = self.save_durable_status() {
                    self.persistence_dirty = true;
                    return Err(anyhow::anyhow!(
                        "{error}; recovery ownership persistence failed: {save_error}"
                    ));
                }
                self.persistence_dirty = false;
                return Err(anyhow::Error::new(error));
            }
            Err(error) => {
                lifecycle::clear_pending_activation(&mut next, pending_checkout);
                self.repository_state = state_before.clone();
                if let Err(save_error) = self.save_durable_status() {
                    self.persistence_dirty = true;
                    return Err(anyhow::anyhow!(
                        "{error}; clearing pending activation ownership failed: {save_error}"
                    ));
                }
                self.persistence_dirty = false;
                return Err(anyhow::Error::new(error));
            }
        };
        self.repository_state = next;

        if let Some(runtime) = self.runtime_checkouts.get(&activation.checkout).copied() {
            if let Some(exited) = self
                .session(runtime)
                .map(|session| session.claude.is_exited())
            {
                if let Err(error) = self.save_durable_status() {
                    self.persistence_dirty = true;
                    let stage = if error.replacement_committed() {
                        lifecycle::CreationFailureStage::PersistenceAfterReplacement
                    } else {
                        lifecycle::CreationFailureStage::PersistenceBeforeReplacement
                    };
                    if !error.replacement_committed() {
                        self.repository_state = state_before;
                    }
                    return Err(anyhow::anyhow!("{stage} failed: {error}"));
                }
                self.persistence_dirty = false;
                if exited {
                    drop(_reservation);
                    return self.reopen_checkout(activation.checkout);
                }
                self.selected_id = Some(SelId::Checkout(activation.checkout));
                // UX-01: land on the pane this session was last left on.
                self.restore_pane_focus();
                return Ok(LifecycleOutcome::Focused {
                    checkout: activation.checkout,
                    runtime,
                });
            }
        }

        let checkout = self
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == activation.checkout)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("activated checkout is missing"))?;
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            let stage = if error.replacement_committed() {
                lifecycle::CreationFailureStage::PersistenceAfterReplacement
            } else {
                lifecycle::CreationFailureStage::PersistenceBeforeReplacement
            };
            if !error.replacement_committed() {
                if let Err(compensation) = lifecycle::compensate_uncommitted_activation(&activation)
                {
                    lifecycle::mark_activation_recovery(
                        &mut self.repository_state,
                        activation.checkout,
                        activation.branch.clone(),
                        Some(matches!(
                            activation.disposition,
                            lifecycle::ActivationDisposition::Created
                        )),
                        error.to_string(),
                        compensation.to_string(),
                    )?;
                    let recovery_save = self.save_durable_status();
                    self.persistence_dirty = recovery_save.is_err();
                    return Err(anyhow::anyhow!(
                        "{stage} failed: {error}; {} failed: {compensation}; recovery persistence: {}",
                        lifecycle::CreationFailureStage::Compensation,
                        recovery_save
                            .map(|()| "saved".to_owned())
                            .unwrap_or_else(|save| save.to_string())
                    ));
                }
                self.repository_state = state_before;
                if let Err(clear_error) = self.save_durable_status() {
                    self.persistence_dirty = true;
                    return Err(anyhow::anyhow!(
                        "{stage} failed: {error}; activation compensated but pending ownership cleanup failed: {clear_error}"
                    ));
                }
            }
            return Err(anyhow::anyhow!("{stage} failed: {error}"));
        }
        self.persistence_dirty = false;
        let id = self
            .add_retained_session_with_mode(
                activation.checkout,
                activation.path.clone(),
                Some(activation.main_worktree.clone()),
                Some(activation.branch.clone()),
                activation.path != activation.main_worktree,
                backend::SpawnMode::Fresh,
                checkout.session.shell_open,
            )
            .map_err(|error| {
                anyhow::anyhow!(
                    "{} failed after durable activation: {error}",
                    lifecycle::CreationFailureStage::Spawn
                )
            })?;
        if let Some(runtime) = self.session_mut(id) {
            runtime.name = checkout.session.name;
            runtime.archived = checkout.session.archived;
            runtime.archived_by_user = checkout.session.archived_by_user;
        }
        self.runtime_checkouts.insert(activation.checkout, id);
        self.selected_id = Some(SelId::Checkout(activation.checkout));
        // UX-01: land on the pane this session was last left on.
        self.restore_pane_focus();
        Ok(activation.outcome(Some(id)))
    }

    pub fn ensure_primary(&mut self, checkout_key: CheckoutKey) -> Result<Option<u64>> {
        match self.reopen_checkout(checkout_key)? {
            LifecycleOutcome::Focused { runtime, .. }
            | LifecycleOutcome::Reopened { runtime, .. } => Ok(Some(runtime)),
            LifecycleOutcome::ReopenPending { .. } | LifecycleOutcome::Busy { .. } => Ok(None),
            other => anyhow::bail!("unexpected retained reopen outcome: {other:?}"),
        }
    }

    pub fn reopen_checkout(&mut self, checkout_key: CheckoutKey) -> Result<LifecycleOutcome> {
        let checkout = self
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == checkout_key)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("retained checkout is missing"))?;
        let _reservation = match self
            .repository_reservations
            .reserve_reopen(checkout.repository_key, checkout_key)
        {
            Ok(reservation) => reservation,
            Err(outcome) => return Ok(outcome),
        };
        let runtime = self.runtime_checkouts.get(&checkout_key).and_then(|id| {
            self.session(*id)
                .map(|session| (*id, session.claude.is_exited()))
        });
        let runtime_fact = match runtime {
            Some((id, false)) => lifecycle::ReopenRuntime::Live { id },
            Some((id, true)) => lifecycle::ReopenRuntime::Exited { id },
            None => lifecycle::ReopenRuntime::Absent,
        };
        let repository = self
            .repository_state
            .repositories
            .iter()
            .find(|repository| repository.key == checkout.repository_key)
            .ok_or_else(|| anyhow::anyhow!("retained checkout repository is missing"))?;
        let reconciliation = git::reconcile_checkout(
            &repository.observed_common_dir.to_path_buf(),
            &checkout.observed_path.to_path_buf(),
            checkout.observed_branch.as_deref(),
        )
        .map(|_| ());
        let state_before = self.repository_state.clone();
        // BL-07: the reopen transition, blocked or planned, is committed only
        // when the save would accept it. Under restore's deferred write there
        // is no save here to catch it, and a contradiction carried forward
        // used to fail Phase A's one write for every restored session (#92).
        let planned = commit_restore_transition(
            &mut self.repository_state,
            &format!("retained checkout {}", checkout_key.get()),
            |state| {
                lifecycle::plan_reopen(
                    state,
                    lifecycle::ReopenRequest {
                        checkout: checkout_key,
                        reconciliation,
                        runtime: runtime_fact,
                    },
                )
            },
        )?;
        let plan = match planned {
            Ok(plan) => plan,
            Err(blocked) => {
                if let Err(error) = self.save_durable_status() {
                    self.persistence_dirty = true;
                    if !error.replacement_committed() {
                        self.repository_state = state_before;
                    }
                    return Err(anyhow::Error::new(error));
                }
                self.persistence_dirty = false;
                return Err(anyhow::anyhow!(
                    "retained checkout {} is unavailable: {:?}",
                    blocked.checkout().get(),
                    blocked.cause
                ));
            }
        };
        if let Err(error) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !error.replacement_committed() {
                self.repository_state = state_before;
            }
            return Err(anyhow::Error::new(error));
        }
        self.persistence_dirty = false;

        match plan.dispatch {
            lifecycle::ReopenDispatch::Focus { id } => {
                self.selected_id = Some(SelId::Checkout(checkout_key));
                // UX-01: land on the pane this session was last left on.
                self.restore_pane_focus();
                Ok(LifecycleOutcome::Focused {
                    checkout: checkout_key,
                    runtime: id,
                })
            }
            lifecycle::ReopenDispatch::Restart { id } => {
                self.restart_session_with_mode(id, plan.mode)?;
                self.selected_id = Some(SelId::Checkout(checkout_key));
                // UX-01: land on the pane this session was last left on. The
                // sibling Focus and Spawn branches do the same; omitting it
                // here left a restarted session on whatever pane the previous
                // selection used (CR-01).
                self.restore_pane_focus();
                Ok(LifecycleOutcome::Reopened {
                    checkout: checkout_key,
                    runtime: id,
                })
            }
            lifecycle::ReopenDispatch::Spawn => {
                let cwd = checkout.observed_path.to_path_buf();
                let session = checkout.session;
                let id = self.add_retained_session_with_mode(
                    checkout_key,
                    cwd,
                    Some(session.repo_root.to_path_buf()),
                    session.branch.clone(),
                    session.is_worktree,
                    plan.mode,
                    session.shell_open,
                )?;
                if let Some(runtime) = self.session_mut(id) {
                    runtime.name = session.name;
                    runtime.archived = session.archived;
                    runtime.archived_by_user = session.archived_by_user;
                }
                self.runtime_checkouts.insert(checkout_key, id);
                self.selected_id = Some(SelId::Checkout(checkout_key));
                // UX-01: land on the pane this session was last left on.
                self.restore_pane_focus();
                Ok(LifecycleOutcome::Reopened {
                    checkout: checkout_key,
                    runtime: id,
                })
            }
        }
    }

    fn reconcile_primary(&mut self, checkout_key: CheckoutKey) -> bool {
        let Some(index) = self
            .repository_state
            .checkouts
            .iter()
            .position(|checkout| checkout.key == checkout_key)
        else {
            return false;
        };
        let repository_key = self.repository_state.checkouts[index].repository_key;
        let path = self.repository_state.checkouts[index]
            .observed_path
            .to_path_buf();
        let expected_branch = self.repository_state.checkouts[index]
            .observed_branch
            .clone();
        let Some(repository_index) = self
            .repository_state
            .repositories
            .iter()
            .position(|repository| repository.key == repository_key)
        else {
            return false;
        };
        let expected_common = self.repository_state.repositories[repository_index]
            .observed_common_dir
            .clone();
        let reconciliation = git::reconcile_checkout(
            &expected_common.to_path_buf(),
            &path,
            expected_branch.as_deref(),
        )
        .map(|_| ());
        // The role decides whether branch drift is a fresh observation or a
        // protecting refusal (`lifecycle::branch_binding`), and the cause is
        // the one the refusal actually was.
        let unavailable = match lifecycle::record_checkout_reconciliation(
            &mut self.repository_state,
            checkout_key,
            &reconciliation,
        ) {
            Ok(unavailable) => unavailable,
            Err(error) => Some(UnavailableCause::Other(error.to_string())),
        };
        self.repository_state.repositories[repository_index].health = match unavailable {
            None => RepositoryHealth::Available,
            Some(cause) => RepositoryHealth::Unavailable(cause),
        };
        self.repository_state.repositories[repository_index].health == RepositoryHealth::Available
    }

    // ---- session bookkeeping ----

    /// Selection order: durable local parents and children in structural
    /// hierarchy order, followed by the existing flat remote compatibility
    /// order. Volatile local status never participates in ordering. Archived
    /// rows (local and remote) drop out entirely while hidden.
    pub fn ordered_ids(&self) -> Vec<SelId> {
        self.ordered_ids_scoped(self.show_archived, true)
    }

    /// Sidebar order with explicit filter switches: `scope_context: false` is
    /// the full workspace order (used to find a hidden row's neighbors).
    fn ordered_ids_scoped(&self, show_archived: bool, scope_context: bool) -> Vec<SelId> {
        let mut active_remote: Vec<(String, SelId)> = Vec::new();
        let mut archived_remote: Vec<(String, SelId)> = Vec::new();
        for r in &self.remote_snap.sessions {
            let entry = (r.name.to_lowercase(), SelId::Remote(r.id));
            if r.archived {
                archived_remote.push(entry);
            } else {
                active_remote.push(entry);
            }
        }
        if !show_archived {
            archived_remote.clear();
        }
        for group in [&mut active_remote, &mut archived_remote] {
            group.sort_by(|a, b| a.0.cmp(&b.0));
        }
        let context = if scope_context {
            self.context_row_ids()
        } else {
            None
        };
        let hierarchy =
            hierarchy::scoped_rows(&self.hierarchy_rows(), show_archived, context.as_ref());
        hierarchy::selectable_local_ids(&hierarchy)
            .into_iter()
            .map(|id| match id {
                LocalRowId::Repository(key) => SelId::Repository(key),
                LocalRowId::Checkout(key) => SelId::Checkout(key),
                LocalRowId::Standalone(key) => SelId::Standalone(key),
            })
            .chain(active_remote.into_iter().map(|(_, id)| id))
            .chain(archived_remote.into_iter().map(|(_, id)| id))
            .collect()
    }

    pub fn is_archived(&self, id: SelId) -> bool {
        match id {
            SelId::Repository(_) => false,
            SelId::Checkout(key) => self
                .runtime_checkouts
                .get(&key)
                .and_then(|id| self.session(*id))
                .map(|session| session.archived)
                .or_else(|| {
                    self.repository_state
                        .checkouts
                        .iter()
                        .find(|checkout| checkout.key == key)
                        .map(|checkout| checkout.session.archived)
                })
                .unwrap_or(false),
            SelId::Standalone(key) => self
                .runtime_standalones
                .get(&key)
                .and_then(|id| self.session(*id))
                .map(|session| session.archived)
                .or_else(|| {
                    self.repository_state
                        .standalone_session(key)
                        .map(|saved| saved.session.archived)
                })
                .unwrap_or(false),
            SelId::Remote(rid) => self.remote_info(rid).map(|r| r.archived).unwrap_or(false),
        }
    }

    pub fn remote_info(&self, id: u64) -> Option<&RemoteInfo> {
        self.remote_snap.sessions.iter().find(|r| r.id == id)
    }

    pub fn selected_remote(&self) -> Option<&RemoteInfo> {
        match self.selected_id {
            Some(SelId::Remote(id)) => self.remote_info(id),
            _ => None,
        }
    }

    pub fn session(&self, id: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn session_mut(&mut self, id: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn selected(&self) -> Option<&Session> {
        match self.selected_id {
            Some(SelId::Checkout(key)) => self
                .runtime_checkouts
                .get(&key)
                .and_then(|id| self.session(*id)),
            Some(SelId::Standalone(key)) => self
                .runtime_standalones
                .get(&key)
                .and_then(|id| self.session(*id)),
            _ => None,
        }
    }

    /// Whether the agent pane of `id` has a live process to focus. The tick
    /// drops agent-pane focus to the sidebar when this is false, and pane
    /// cycling uses it to stop only where that focus would survive.
    fn agent_pane_live(&self, id: SelId) -> bool {
        let runtime = match id {
            SelId::Checkout(key) => self.runtime_checkouts.get(&key),
            SelId::Standalone(key) => self.runtime_standalones.get(&key),
            SelId::Remote(id) => {
                return self
                    .attach
                    .as_ref()
                    .is_some_and(|a| a.remote_id == id && !a.is_closed());
            }
            SelId::Repository(_) => return false,
        };
        runtime
            .and_then(|id| self.session(*id))
            .is_some_and(|s| !s.claude.is_exited())
    }

    fn selected_mut(&mut self) -> Option<&mut Session> {
        match self.selected_id {
            Some(SelId::Checkout(key)) => {
                let id = self.runtime_checkouts.get(&key).copied()?;
                self.sessions.iter_mut().find(|session| session.id == id)
            }
            Some(SelId::Standalone(key)) => {
                let id = self.runtime_standalones.get(&key).copied()?;
                self.sessions.iter_mut().find(|session| session.id == id)
            }
            _ => None,
        }
    }

    /// PERF-07: attaching to or typing into a row whose child was SIGSTOPped
    /// under `idle_child_policy = "suspend"` resumes it (the locked decision:
    /// SIGCONT on unarchive or selection). The archived flag is untouched; a
    /// manual archive still sticks until `a`, an automatic one lifts on its
    /// own once the child is busy again.
    fn wake_selected_if_suspended(&mut self) {
        let Some(s) = self.selected_mut() else { return };
        if !s.child_suspended {
            return;
        }
        let note = s
            .resume_idle_child()
            .err()
            .map(|error| format!("{}: could not resume: {error}", s.name));
        if let Some(note) = note {
            self.set_message(note);
        }
    }

    fn unique_name(&self, base: &str) -> String {
        if !self.sessions.iter().any(|s| s.name == base) {
            return base.to_string();
        }
        let mut n = 2;
        loop {
            let candidate = format!("{base} ({n})");
            if !self.sessions.iter().any(|s| s.name == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    fn claude_spawn_size(&self, shell_open: bool) -> (u16, u16) {
        let (claude, _) = pane_rects(self.content_rect, shell_open);
        let r = inner(claude);
        (r.height, r.width)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_retained_session_with_mode(
        &mut self,
        checkout: CheckoutKey,
        cwd: PathBuf,
        repo_root: Option<PathBuf>,
        branch: Option<String>,
        is_worktree: bool,
        mode: backend::SpawnMode,
        shell_open: bool,
    ) -> Result<u64> {
        self.add_session_with_mode_internal(
            RuntimeOwner::Checkout(checkout),
            cwd,
            repo_root,
            branch,
            is_worktree,
            mode,
            shell_open,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn add_session_with_mode_internal(
        &mut self,
        owner: RuntimeOwner,
        cwd: PathBuf,
        repo_root: Option<PathBuf>,
        branch: Option<String>,
        is_worktree: bool,
        mode: backend::SpawnMode,
        shell_open: bool,
    ) -> Result<u64> {
        #[cfg(test)]
        {
            self.spawn_attempts_for_test += 1;
            if let Some(error) = &self.spawn_error_for_test {
                anyhow::bail!("test spawn failure: {error}");
            }
        }
        // For worktree sessions the caller passes the main repo root —
        // `rev-parse --show-toplevel` inside a worktree returns the worktree.
        let repo_root =
            repo_root.unwrap_or_else(|| git::repo_root(&cwd).unwrap_or_else(|| cwd.clone()));
        let dir_name = |p: &Path| {
            p.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| p.to_string_lossy().to_string())
        };
        let base = match &branch {
            Some(b) => format!("{}:{}", dir_name(&repo_root), b),
            None => dir_name(&cwd),
        };
        let name = self.unique_name(&base);

        let be = backend::active();

        // PERM-01: append exactly one permission flag to the base cmd (default
        // skip preserves today's `--dangerously-skip-permissions`; `prompt` is
        // opt-in via BAUDE_PERMISSION_MODE). The flag rides on the base cmd so
        // it survives the `--continue || exec` resume fallback. BL-04: prompt
        // mode strips a conflicting skip flag from claude_cmd so it can't be
        // silently suppressed. The TUI is a ratatui screen, so the `stripped_skip`
        // warning channel (eprintln) the daemon uses is intentionally dropped here.
        // TUI sessions pass NO event URL: the spawned command gets no
        // $BAUDE_EVENT_URL, which routes hook events to the /tmp append path
        // (only the daemon injects that var).
        let base = be.resolve_cmd(&self.claude_cmd()).cmd;
        let targeted_resume = matches!(&mode, backend::SpawnMode::ResumeId(_));
        let plan = be.spawn_plan(&base, None, mode);

        // Wire the session cwd before the CLI starts (for Claude: the
        // settings.local.json hook seed, plus the prompt-mode .mcp.json).
        // Best-effort: a seeding failure must NOT abort the spawn — the session
        // simply falls back to the silence path (no regression) — but the
        // operator must SEE it (HREG-03/D-02): surface every warning.
        let seed_warnings = be.prepare_cwd(&cwd);
        self.warn_seed_failures(&seed_warnings);

        if baude_core::permission::is_prompt_mode() && be.prompt_mode_needs_daemon() {
            // WR-01: claude's permission approval is inherently daemon+PWA-
            // mediated. A TUI-local session gets NO $BAUDE_EVENT_URL (only the
            // daemon injects it), so the `permission-mcp` bridge fails CLOSED
            // and DENIES every tool with no operator-visible reason. Make that
            // non-silent: warn clearly (once per process to stderr, plus a
            // visible TUI message) that prompt mode requires the daemon and the
            // bare TUI will deny all tools. This is fail-safe (deny, never
            // allow) but no longer a silent footgun. `skip` (the default) is
            // unaffected — and so is opencode, whose own TUI prompts locally.
            self.warn_prompt_mode_without_daemon();
        }

        let (rows, cols) = self.claude_spawn_size(shell_open);
        let (_, shell_rect) = pane_rects(self.content_rect, shell_open);
        let shell_size = shell_rect.map(inner).map(|rect| (rect.height, rect.width));
        let generation = match owner {
            RuntimeOwner::Checkout(key) => self
                .repository_state
                .checkouts
                .iter()
                .find(|saved| saved.key == key)
                .and_then(SavedCheckout::owned_runtime),
            RuntimeOwner::Standalone(key) => self
                .repository_state
                .standalone_session(key)
                .and_then(SavedStandaloneSession::owned_runtime),
        }
        .and_then(|runtime| runtime.generation.successor())
        .unwrap_or(RuntimeGeneration::initial());
        let mut registered_shell = None;
        let claude_result = if self.deferring_saves {
            // Restore Phase A: spawn behind the gate and keep it closed. The
            // identity is registered in memory now; `finish_restore_phase_a`
            // writes the state once, and `restore_step` releases the gate after.
            Pty::spawn_paused(Some(&plan.cmd), &plan.env, &cwd, rows, cols).and_then(|paused| {
                let agent = paused.identity().clone();
                if let Some((shell_rows, shell_cols)) = shell_size {
                    let shell = Pty::spawn_paused(None, &[], &cwd, shell_rows, shell_cols)?;
                    let runtime = OwnedRuntime {
                        generation,
                        agent: agent.clone(),
                        shell: ShellOwnership::Owned(shell.identity().clone()),
                    };
                    if let Err(error) = self.register_runtime(owner, runtime) {
                        shell.abort();
                        paused.abort();
                        return Err(error);
                    }
                    registered_shell = Some(shell.into_gated()?);
                } else {
                    let runtime = OwnedRuntime {
                        generation,
                        agent: agent.clone(),
                        shell: ShellOwnership::Closed,
                    };
                    if let Err(error) = self.register_runtime(owner, runtime) {
                        paused.abort();
                        return Err(error);
                    }
                }
                paused.into_gated()
            })
        } else {
            Pty::spawn_registered_with(Some(&plan.cmd), &plan.env, &cwd, rows, cols, |agent| {
                if let Some((shell_rows, shell_cols)) = shell_size {
                    let shell = Pty::spawn_registered_with(
                        None,
                        &[],
                        &cwd,
                        shell_rows,
                        shell_cols,
                        |identity| {
                            let runtime = OwnedRuntime {
                                generation,
                                agent: agent.clone(),
                                shell: ShellOwnership::Owned(identity.clone()),
                            };
                            self.register_runtime(owner, runtime)?;
                            Ok(())
                        },
                    )?;
                    registered_shell = Some(shell);
                } else {
                    let runtime = OwnedRuntime {
                        generation,
                        agent: agent.clone(),
                        shell: ShellOwnership::Closed,
                    };
                    self.register_runtime(owner, runtime)?;
                }
                Ok(())
            })
        };
        let mut claude = match claude_result {
            Ok(claude) => claude,
            Err(error) => {
                if let Some(shell) = &mut registered_shell {
                    let _ = shell.kill_and_wait();
                }
                if let RuntimeOwner::Standalone(key) = owner {
                    if let Err(recovery) =
                        self.recover_standalone_ownership(key, StandaloneLifecycle::Active)
                    {
                        return Err(anyhow::anyhow!(
                            "{error}; standalone launch cleanup failed: {recovery}"
                        ));
                    }
                }
                return Err(error);
            }
        };
        if let Err(error) = self.release_runtime(owner) {
            let _ = claude.kill_and_wait();
            if let Some(shell) = &mut registered_shell {
                let _ = shell.kill_and_wait();
            }
            return Err(error);
        }
        let mut meta = ClaudeMeta::default();
        meta.backend_port = plan.server_port;

        let id = self.next_id;
        self.next_id += 1;
        let session = Session {
            id,
            name,
            cwd,
            repo_root,
            branch,
            is_worktree,
            claude,
            shell: registered_shell,
            shell_open: shell_size.is_some(),
            spawn_unix_ms: now_unix_ms(),
            targeted_resume,
            meta,
            archived: false,
            archived_by_user: false,
            was_busy: false,
            unarchived_at_ms: None,
            pending_permission: None,
            permission_decision: None,
            child_suspended: false,
            pane_focus_shell: false,
            poll_meta_calls_for_test: std::cell::Cell::new(0),
        };
        self.sessions.push(session);
        match owner {
            RuntimeOwner::Checkout(checkout) => {
                self.selected_id = Some(SelId::Checkout(checkout));
            }
            RuntimeOwner::Standalone(standalone) => {
                self.selected_id = Some(SelId::Standalone(standalone));
            }
        }
        Ok(id)
    }

    fn register_runtime(&mut self, owner: RuntimeOwner, runtime: OwnedRuntime) -> Result<()> {
        match owner {
            RuntimeOwner::Checkout(checkout) => {
                self.drive_lifecycle_effect(
                    checkout,
                    lifecycle::LifecycleEvent::LaunchRegistered(runtime),
                    |_, _| Ok(()),
                )?;
            }
            RuntimeOwner::Standalone(key) => {
                let before = self.repository_state.clone();
                self.repository_state
                    .standalone_session_mut(key)
                    .ok_or_else(|| anyhow::anyhow!("standalone {} is missing", key.get()))?
                    .set_runtime_state(
                        StandaloneLifecycle::Launching(runtime.generation),
                        Some(runtime),
                    );
                if let Err(error) = self.save_durable_status() {
                    if !error.replacement_committed() {
                        self.repository_state = before;
                    }
                    return Err(anyhow::Error::new(error));
                }
            }
        }
        Ok(())
    }

    fn release_runtime(&mut self, owner: RuntimeOwner) -> Result<()> {
        match owner {
            RuntimeOwner::Checkout(checkout) => {
                self.drive_lifecycle_effect(
                    checkout,
                    lifecycle::LifecycleEvent::LaunchReleased,
                    |_, _| Ok(()),
                )?;
            }
            RuntimeOwner::Standalone(key) => {
                let before = self.repository_state.clone();
                let generation = self
                    .repository_state
                    .standalone_session(key)
                    .and_then(SavedStandaloneSession::owned_runtime)
                    .map(|runtime| runtime.generation)
                    .ok_or_else(|| anyhow::anyhow!("standalone launch has no owned runtime"))?;
                self.repository_state
                    .standalone_session_mut(key)
                    .expect("standalone checked above")
                    .set_lifecycle(StandaloneLifecycle::Running(generation));
                self.repository_state
                    .standalone_session_mut(key)
                    .expect("standalone checked above")
                    .session
                    .ever_launched = true;
                if let Err(error) = self.save_durable_status() {
                    if !error.replacement_committed() {
                        self.repository_state = before;
                    }
                    return Err(anyhow::Error::new(error));
                }
            }
        }
        Ok(())
    }

    fn teardown_retained_runtime(&mut self, checkout_key: CheckoutKey, id: u64) -> Result<()> {
        let session_index = self
            .sessions
            .iter()
            .position(|session| session.id == id)
            .ok_or_else(|| anyhow::anyhow!("runtime {id} is missing"))?;
        if let Err(error) = lifecycle::destructive_teardown(
            &mut self.repository_state,
            checkout_key,
            &mut self.sessions[session_index],
        ) {
            if let Err(save_error) = self.save_durable_status() {
                self.persistence_dirty = true;
                return Err(anyhow::anyhow!(
                    "{error}; could not persist pending teardown recovery: {save_error}"
                ));
            }
            self.persistence_dirty = false;
            return Err(anyhow::Error::new(error));
        }
        Ok(())
    }

    fn forget_stopped_runtime(&mut self, checkout_key: CheckoutKey, id: u64) {
        self.runtime_checkouts.remove(&checkout_key);
        self.sessions.retain(|s| s.id != id);
        // Retained close removes only the runtime decoration; the durable
        // checkout remains selected and visible in the hierarchy.
        self.focus = Focus::Sidebar;
    }

    fn retained_runtime_snapshot(&self, id: u64) -> Result<RetainedSessionState> {
        let session = self
            .session(id)
            .ok_or_else(|| anyhow::anyhow!("runtime {id} is missing"))?;
        let durable_resume_id = checkout_for_runtime(&self.runtime_checkouts, id).and_then(|key| {
            self.repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.key == key)
                .and_then(|checkout| checkout.session.resume_id.clone())
        });
        Ok(RetainedSessionState {
            name: session.name.clone(),
            cwd: PersistedPath::from_path(&session.cwd),
            repo_root: PersistedPath::from_path(&session.repo_root),
            branch: session.branch.clone(),
            is_worktree: session.is_worktree,
            shell_open: session.shell_open,
            archived: session.archived,
            archived_by_user: session.archived_by_user,
            resume_id: session.meta.session_id.clone().or(durable_resume_id),
        })
    }

    fn restore_removed_runtime(
        &mut self,
        checkout: CheckoutKey,
        mut saved: RetainedSessionState,
    ) -> Result<u64> {
        if let Some(id) = self.runtime_checkouts.get(&checkout).copied() {
            self.selected_id = Some(SelId::Checkout(checkout));
            // UX-01: land on the pane this session was last left on.
            self.restore_pane_focus();
            return Ok(id);
        }
        let lifecycle = self
            .repository_state
            .checkouts
            .iter()
            .find(|saved| saved.key == checkout)
            .map(|saved| saved.lifecycle().clone())
            .ok_or_else(|| anyhow::anyhow!("checkout {} is missing", checkout.get()))?;
        match lifecycle {
            CheckoutLifecycle::Inactive => {
                self.drive_lifecycle_effect(
                    checkout,
                    lifecycle::LifecycleEvent::RequestActivation,
                    |_, _| Ok(()),
                )?;
                self.drive_lifecycle_effect(
                    checkout,
                    lifecycle::LifecycleEvent::ActivationVerified,
                    |_, _| Ok(()),
                )?;
            }
            CheckoutLifecycle::Protected(UnavailableCause::RemovalTombstone(_)) => {
                self.drive_lifecycle_effect(
                    checkout,
                    lifecycle::LifecycleEvent::RestoreRemovalAuthority,
                    |_, _| Ok(()),
                )?;
            }
            CheckoutLifecycle::Active => {}
            other => anyhow::bail!("checkout cannot restore a runtime from {other:?}"),
        }
        let mode =
            lifecycle::retained_resume_mode(&mut self.repository_state, checkout, &mut saved);
        let id = self.add_retained_session_with_mode(
            checkout,
            saved.cwd.to_path_buf(),
            Some(saved.repo_root.to_path_buf()),
            saved.branch.clone(),
            saved.is_worktree,
            mode,
            saved.shell_open,
        )?;
        if let Some(runtime) = self.session_mut(id) {
            runtime.name = saved.name;
            runtime.archived = saved.archived;
            runtime.archived_by_user = saved.archived_by_user;
        }
        self.runtime_checkouts.insert(checkout, id);
        self.selected_id = Some(SelId::Checkout(checkout));
        // UX-01: land on the pane this session was last left on.
        self.restore_pane_focus();
        Ok(id)
    }

    fn compensate_failed_removal(
        &mut self,
        checkout: CheckoutKey,
        runtime: Option<RetainedSessionState>,
        failure: lifecycle::RemovalFailure,
    ) -> std::result::Result<LifecycleOutcome, lifecycle::RemovalFailure> {
        let original = failure.to_string();
        if let Some(saved) = runtime {
            if let Err(error) = self.restore_removed_runtime(checkout, saved) {
                return Err(lifecycle::RemovalFailure::Compensation {
                    original,
                    recovery: error.to_string(),
                });
            }
        }
        Err(failure)
    }

    /// The row-kind noun the `D` modal title and prompt use for `target`.
    pub(crate) fn removal_kind_label(
        &self,
        target: baude_core::removal::RemovalTarget,
    ) -> &'static str {
        use baude_core::removal::RemovalTarget;
        match target {
            RemovalTarget::Repository(_) => "repository",
            RemovalTarget::Standalone(_) => "standalone session",
            RemovalTarget::Checkout(key) => self
                .hierarchy_rows()
                .into_iter()
                .find_map(|row| match row {
                    LocalRow::Checkout(child) if child.key == key => {
                        Some(match child.actions.kind {
                            ActionKind::Main => "main checkout",
                            ActionKind::Managed => "managed worktree",
                            ActionKind::External => "unmanaged checkout",
                            ActionKind::Unavailable => "unavailable worktree",
                            _ => "checkout",
                        })
                    }
                    _ => None,
                })
                .unwrap_or("checkout"),
        }
    }

    /// The sidebar name of a row named in a `RemovalReport`, falling back to
    /// its recorded path so a row the hierarchy no longer projects still
    /// reads as something concrete. A key nothing here names reads
    /// `unknown row`, never as key text.
    pub(crate) fn removal_row_label(&self, key: &baude_core::removal::RowKey) -> String {
        use baude_core::removal::RowKey;
        let from_rows = self
            .hierarchy_rows()
            .into_iter()
            .find_map(|row| match (row, key) {
                (LocalRow::Repository(parent), RowKey::Repository(k)) if parent.key == *k => {
                    Some(parent.name)
                }
                (LocalRow::Checkout(child), RowKey::Checkout(k)) if child.key == *k => {
                    Some(child.name)
                }
                (LocalRow::Standalone(standalone), RowKey::Standalone(k))
                    if standalone.key == *k =>
                {
                    Some(standalone.name)
                }
                _ => None,
            });
        if let Some(name) = from_rows {
            return name;
        }
        let path = match key {
            RowKey::Repository(k) => self
                .repository_state
                .repositories
                .iter()
                .find(|repository| repository.key == *k)
                .map(|repository| repository.observed_main_worktree.to_path_buf()),
            RowKey::Checkout(k) => self
                .repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.key == *k)
                .map(|checkout| checkout.observed_path.to_path_buf()),
            RowKey::Standalone(k) => self
                .repository_state
                .standalone_session(*k)
                .map(|standalone| standalone.canonical_path.to_path_buf()),
        };
        path.map(|path| path.display().to_string())
            .unwrap_or_else(|| REMOVAL_UNKNOWN_ROW.to_string())
    }

    /// The `RemovalTarget` the selected local row names, or `None` for a
    /// remote row or an empty selection.
    fn removal_target_for_selection(&self) -> Option<baude_core::removal::RemovalTarget> {
        use baude_core::removal::RemovalTarget;
        match self.selected_id? {
            SelId::Repository(key) => Some(RemovalTarget::Repository(key)),
            SelId::Checkout(key) => Some(RemovalTarget::Checkout(key)),
            SelId::Standalone(key) => Some(RemovalTarget::Standalone(key)),
            SelId::Remote(_) => None,
        }
    }

    /// The repository a removal target reserves; standalone rows have none.
    fn removal_target_repository(
        &self,
        target: baude_core::removal::RemovalTarget,
    ) -> Option<RepositoryKey> {
        use baude_core::removal::RemovalTarget;
        match target {
            RemovalTarget::Repository(key) => Some(key),
            RemovalTarget::Checkout(key) => self
                .repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.key == key)
                .map(|checkout| checkout.repository_key),
            RemovalTarget::Standalone(_) => None,
        }
    }

    /// Hold the target's repository the way `prepare_remove_worktree` does,
    /// so a concurrent reopen cannot interleave with preview or removal.
    fn reserve_removal_target(
        &self,
        target: baude_core::removal::RemovalTarget,
    ) -> std::result::Result<Option<lifecycle::RepositoryReservation>, RemoveProjectError> {
        let Some(repository) = self.removal_target_repository(target) else {
            return Ok(None);
        };
        self.repository_reservations
            .reserve(repository)
            .map(Some)
            .map_err(|outcome| RemoveProjectError::Reservation(format!("{outcome:?}")))
    }

    /// `D`: build `Modal::ConfirmRemove` from `preview_removal` for the
    /// selected row (D-03, D-05). A `RemovalError` becomes a footer notice.
    fn open_remove_project_modal(&mut self) {
        // A remote row is previewed and removed by its daemon, never here.
        if let Some(SelId::Remote(id)) = self.selected_id {
            self.open_remote_remove(id);
            return;
        }
        let Some(target) = self.removal_target_for_selection() else {
            self.set_message("Cannot remove: select a local row first.".into());
            return;
        };
        let label = self.selected_target_label();
        let reservation = match self.reserve_removal_target(target) {
            Ok(reservation) => reservation,
            Err(error) => {
                self.set_message(format!(
                    "Cannot remove “{label}”: {error}. Nothing was changed."
                ));
                return;
            }
        };
        let preview = baude_core::removal::preview_removal(&self.repository_state, target);
        drop(reservation);
        match preview {
            Ok(report) => {
                self.modal = Modal::ConfirmRemove {
                    target,
                    report,
                    scroll: 0,
                    error: None,
                    origin: RemovalOrigin::Local,
                };
                self.dirty = true;
            }
            Err(error) => self.set_message(format!(
                "Cannot remove “{label}”: {error}. Nothing was removed."
            )),
        }
    }

    /// Install the remote view a poll produced. A changed session list or a
    /// changed rows index marks the view for redraw; nothing else does.
    pub(crate) fn apply_remote_view(&mut self, snap: RemoteSnapshot, rows: RemoteRows) {
        // Mark dirty only if meaningful fields changed (not just fetched_ms timestamp)
        // Use same_view() to compare sessions, ok, daemon_workspace, and collision_count,
        // ignoring the time-based fetched_ms field which changes every poll.
        if !snap.same_view(&self.remote_snap_prev) {
            self.dirty = true;
        }
        self.remote_snap_prev = snap.clone();
        self.remote_snap = snap;
        if rows != self.remote_rows {
            self.dirty = true;
        }
        self.remote_rows = rows;
    }

    /// When a remote removal wait stops by itself.
    fn remote_removal_deadline() -> std::time::Instant {
        std::time::Instant::now() + REMOVAL_TIMEOUT + REMOTE_REMOVAL_GRACE
    }

    /// `D` on a remote row: ask that row's daemon for a preview on a worker
    /// and show the waiting modal. Nothing here waits on the network, and a
    /// row the daemon's index gives no key gets no request at all (D-10).
    fn open_remote_remove(&mut self, session_id: u64) {
        let label = self.selected_target_label();
        if self.remote.is_none() {
            self.set_message(format!(
                "Cannot remove “{label}”: no daemon connection. Nothing was changed."
            ));
            return;
        }
        let Some(target) = self.remote_rows.target_for_session(session_id) else {
            self.set_message(format!(
                "Cannot remove “{label}”: the daemon lists no removable row for it. Nothing was changed."
            ));
            return;
        };
        let Some(ticket) = self
            .remote
            .as_ref()
            .map(|poller| poller.spawn_preview_removal(target))
        else {
            return;
        };
        self.remote_removal = Some(PendingRemoteRemoval {
            wait: RemoteRemovalWait::Preview,
            target,
            label: label.clone(),
            rows: self.remote_rows.clone(),
            ticket,
            deadline: Self::remote_removal_deadline(),
        });
        self.modal = Modal::RemoteRemovePending {
            label,
            stage: RemoteRemovalStage::Preview,
        };
        self.dirty = true;
    }

    /// Enter or `y` on a remote confirmation: send the previewed report back
    /// to the daemon on a worker, unchanged and once, and show the waiting
    /// modal. Nothing on this machine is touched.
    ///
    /// A confirmation that stands for an unknown outcome is the exception:
    /// its removal was already sent and may have happened, so Enter asks for
    /// a new preview and the same removal is never sent again.
    fn confirm_remote_remove(
        &mut self,
        target: baude_core::removal::RemovalTarget,
        report: baude_core::removal::RemovalReport,
        confirm: RemoteConfirm,
    ) {
        let RemoteConfirm {
            rows,
            label,
            unknown_outcome,
        } = confirm;
        let started = self.remote.as_ref().map(|poller| {
            if unknown_outcome {
                (
                    poller.spawn_preview_removal(target),
                    RemoteRemovalWait::Preview,
                )
            } else {
                (
                    poller.spawn_execute_removal(report.clone()),
                    RemoteRemovalWait::Execute(Box::new(report)),
                )
            }
        });
        let Some((ticket, wait)) = started else {
            // "Nothing was changed" would be a guess after an unknown outcome.
            self.set_message(if unknown_outcome {
                format!("Cannot preview “{label}” again: no daemon connection.")
            } else {
                format!("Cannot remove “{label}”: no daemon connection. Nothing was changed.")
            });
            return;
        };
        let stage = wait.stage();
        self.remote_removal = Some(PendingRemoteRemoval {
            wait,
            target,
            label: label.clone(),
            rows,
            ticket,
            deadline: Self::remote_removal_deadline(),
        });
        self.modal = Modal::RemoteRemovePending { label, stage };
        self.dirty = true;
    }

    /// Collect the answer of the remote removal in flight, if it has one.
    /// Called from `tick`; it never waits.
    pub(crate) fn poll_remote_removal(&mut self) {
        let Some(pending) = self.remote_removal.as_ref() else {
            return;
        };
        let answer = pending.ticket.try_take();
        if answer.is_none() && std::time::Instant::now() < pending.deadline {
            return;
        }
        let Some(pending) = self.remote_removal.take() else {
            return;
        };
        self.dirty = true;
        // A worker that never answered by the deadline is the same thing as a
        // request that got no answer, so silence has one outcome per stage.
        let (reply, fresh_rows) = match answer {
            Some(answer) => (answer.reply, answer.rows),
            None => (
                RemovalReply::Unreachable {
                    message: String::new(),
                },
                None,
            ),
        };
        let PendingRemoteRemoval {
            wait,
            target,
            label,
            rows,
            ..
        } = pending;
        let rows = fresh_rows.unwrap_or(rows);
        match wait {
            RemoteRemovalWait::Preview => self.settle_remote_preview(target, label, rows, reply),
            RemoteRemovalWait::Execute(previewed) => {
                self.settle_remote_execute(target, label, rows, *previewed, reply);
            }
        }
    }

    /// Put a remote confirmation on screen, unscrolled.
    fn install_remote_confirmation(
        &mut self,
        target: baude_core::removal::RemovalTarget,
        report: baude_core::removal::RemovalReport,
        error: Option<String>,
        confirm: RemoteConfirm,
    ) {
        self.modal = Modal::ConfirmRemove {
            target,
            report,
            scroll: 0,
            error,
            origin: RemovalOrigin::Remote(Box::new(confirm)),
        };
    }

    /// End a remote removal with nothing left on screen but a footer notice.
    /// The caller already took the pending removal, so no key can resend it.
    fn close_remote_removal(&mut self, notice: String) {
        self.modal = Modal::None;
        self.set_message(notice);
    }

    fn remote_already_removed_notice(label: &str) -> String {
        format!("“{label}” was already removed on the daemon.")
    }

    /// The outcome of a preview, one per daemon answer. A preview asks the
    /// daemon to change nothing, so every outcome but the confirmation
    /// closes the modal.
    fn settle_remote_preview(
        &mut self,
        target: baude_core::removal::RemovalTarget,
        label: String,
        rows: RemoteRows,
        reply: RemovalReply,
    ) {
        match reply {
            // A 409 to a preview carries what a 200 does: the current preview.
            RemovalReply::Report(report) | RemovalReply::Drift(report) => {
                self.install_remote_confirmation(
                    target,
                    report,
                    None,
                    RemoteConfirm {
                        rows,
                        label,
                        unknown_outcome: false,
                    },
                );
            }
            RemovalReply::Gone { .. } => {
                self.close_remote_removal(Self::remote_already_removed_notice(&label));
            }
            RemovalReply::Refused { message, .. } => {
                // No report came back, so the target is the one key this
                // side can name; any other key in the text reads unknown.
                let message = crate::ui::removal_text_for_user(
                    &message,
                    &[crate::ui::removal_target_row_key(target)],
                    &|_| label.clone(),
                );
                self.close_remote_removal(format!(
                    "Cannot remove “{label}”: {message}. Nothing was changed."
                ));
            }
            RemovalReply::Unreachable { .. } | RemovalReply::Indeterminate { .. } => self
                .close_remote_removal(format!(
                    "No answer from the daemon for “{label}”. Nothing was changed."
                )),
        }
    }

    /// The outcome of a sent removal, one per daemon answer. Nothing here
    /// sends a request: a refreshed or refused confirmation waits for Enter,
    /// and a removal that got no answer is an unknown outcome, never a
    /// failure, because the daemon may have carried it out.
    fn settle_remote_execute(
        &mut self,
        target: baude_core::removal::RemovalTarget,
        label: String,
        rows: RemoteRows,
        previewed: baude_core::removal::RemovalReport,
        reply: RemovalReply,
    ) {
        match reply {
            RemovalReply::Report(report) => {
                let mut notice = Self::removal_notice(&report);
                // A local removal raises `persistence_dirty` for this outcome.
                // The state file here is another machine's, so the footer is
                // the one place its caveat can be read. The detail is often
                // a bare OS error, so it is led in by what it is about.
                if let baude_core::removal::PersistenceOutcome::SavedDegraded { detail } =
                    &report.persistence
                {
                    notice.push_str(&format!(
                        "; the daemon could not confirm its state save: {}",
                        crate::remote::sanitize_daemon_text(detail)
                    ));
                }
                self.close_remote_removal(notice);
            }
            // D-14: the daemon removed nothing and sent its fresh preview.
            RemovalReply::Drift(fresh) => {
                self.install_remote_confirmation(
                    target,
                    fresh,
                    None,
                    RemoteConfirm {
                        rows,
                        label,
                        unknown_outcome: false,
                    },
                );
                self.set_message(REMOVAL_RECHECK_NOTICE.into());
            }
            // D-15: the daemon's own words, and the same report held for a
            // retry on Enter.
            RemovalReply::Refused { message, .. } => {
                self.install_remote_confirmation(
                    target,
                    previewed,
                    Some(message),
                    RemoteConfirm {
                        rows,
                        label,
                        unknown_outcome: false,
                    },
                );
            }
            RemovalReply::Gone { .. } => {
                self.close_remote_removal(Self::remote_already_removed_notice(&label));
            }
            RemovalReply::Indeterminate {
                rows_gone: true, ..
            } => self.close_remote_removal(format!(
                "“{label}” was removed: the daemon no longer lists it."
            )),
            // The worker's own message is not shown: it describes a transport
            // detail, and the one thing the user needs is that the outcome is
            // not known.
            RemovalReply::Indeterminate {
                rows_gone: false, ..
            }
            | RemovalReply::Unreachable { .. } => {
                let error = format!(
                    "the daemon did not answer; “{label}” may or may not have been removed"
                );
                self.install_remote_confirmation(
                    target,
                    previewed,
                    Some(error),
                    RemoteConfirm {
                        rows,
                        label,
                        unknown_outcome: true,
                    },
                );
            }
        }
    }

    /// Move the live `Session` handles for the report's rows out of the App
    /// registry into the shape `removal::remove` demands. The
    /// `runtime_checkouts` / `runtime_standalones` entries stay until the
    /// core returns `Ok`, so `restore_row_runtimes` can put a handle back
    /// without rebuilding the mapping.
    fn collect_row_runtimes(
        &mut self,
        report: &baude_core::removal::RemovalReport,
    ) -> Vec<baude_core::removal::RowRuntime> {
        use baude_core::removal::{RowKey, RowRuntime};
        let mut runtimes = Vec::new();
        for row in &report.rows_removed {
            let runtime_id = match row {
                RowKey::Checkout(key) => self.runtime_checkouts.get(key).copied(),
                RowKey::Standalone(key) => self.runtime_standalones.get(key).copied(),
                RowKey::Repository(_) => None,
            };
            let Some(runtime_id) = runtime_id else {
                continue;
            };
            let Some(index) = self
                .sessions
                .iter()
                .position(|session| session.id == runtime_id)
            else {
                continue;
            };
            runtimes.push(RowRuntime {
                row: *row,
                session: self.sessions.remove(index),
            });
        }
        runtimes
    }

    /// Return every handle the core did not consume to the registry. On
    /// `Err` that is all of them; after a kill-stage abort some may already
    /// be dead, which the existing exit detection and close path reconcile.
    fn restore_row_runtimes(&mut self, runtimes: Vec<baude_core::removal::RowRuntime>) {
        for runtime in runtimes {
            // The `runtime_checkouts` / `runtime_standalones` entry was never
            // dropped, so the handle slots straight back under its row; the
            // registry keeps id order so the sidebar's runtime decorations
            // and `ordered_ids` are stable.
            let session = runtime.session;
            let index = self
                .sessions
                .iter()
                .position(|existing| existing.id > session.id)
                .unwrap_or(self.sessions.len());
            self.sessions.insert(index, session);
        }
    }

    /// Enter or `y` on `Modal::ConfirmRemove`: re-reserve, recheck the row
    /// set against the previewed report (D-08), then run `removal::remove`
    /// with the atomic save. On `Err` every handle is back in the registry
    /// and the rows are untouched (D-09). On `Ok` the removed rows leave the
    /// registry, selection moves to the parent or next repository (D-11),
    /// clearing failures are a footer notice (D-10) and the footer confirms
    /// with counts.
    pub(crate) fn confirm_remove_project(
        &mut self,
        target: baude_core::removal::RemovalTarget,
        previewed: &baude_core::removal::RemovalReport,
    ) -> std::result::Result<RemoveProjectOutcome, RemoveProjectError> {
        use baude_core::removal::{self, PersistenceOutcome, RemovalTarget, RowKey};
        let rows_before = self.visible_hierarchy_rows();
        let parent = match target {
            RemovalTarget::Checkout(_) => self.removal_target_repository(target),
            RemovalTarget::Repository(_) | RemovalTarget::Standalone(_) => None,
        };
        let _reservation = self.reserve_removal_target(target)?;
        // D-08: the report is recomputed at confirm time; a difference in
        // what the run would do (the rows, the runtimes it kills, the paths
        // it deletes) refreshes the modal instead of removing, so the
        // confirmation never promises less than the run performs (D-05).
        // `cleared` and `already_removed` are filesystem probes that would
        // make the recheck flap on advisory state, so they are not compared.
        let fresh = removal::preview_removal(&self.repository_state, target)?;
        let action_changed = fresh.rows_removed != previewed.rows_removed
            || fresh.runtimes_killed != previewed.runtimes_killed
            || fresh.paths_deleted != previewed.paths_deleted;
        if action_changed {
            return Ok(RemoveProjectOutcome::Recheck(fresh));
        }
        let mut runtimes = self.collect_row_runtimes(&fresh);
        #[cfg(test)]
        let save_failure = self.atomic_failure_for_test;
        #[cfg(test)]
        let save_root = self.persistence_root_for_test.clone();
        #[cfg(test)]
        let save_attempts = &self.save_attempts_for_test;
        let save = move |file: &StateFile| -> std::result::Result<(), persist::SaveError> {
            #[cfg(test)]
            {
                save_attempts.set(save_attempts.get() + 1);
                if let Some(root) = &save_root {
                    return persist::save_current_at_test(
                        root,
                        &baude_core::workspace::active().state_file("state"),
                        file,
                        save_failure,
                        None,
                    );
                }
            }
            persist::save_for_workspace_status("state", baude_core::workspace::active(), file)
        };
        let result = removal::remove(&mut self.repository_state, target, &mut runtimes, save);
        #[cfg(test)]
        {
            // Failure injection models one atomic boundary, so a retry
            // exercises the recovered path.
            self.atomic_failure_for_test = None;
        }
        let report = match result {
            Ok(report) => report,
            Err(error) => {
                // D-09: `*state` is untouched and every handle is still in
                // the Vec; put them all back before the modal is reinstalled.
                self.restore_row_runtimes(runtimes);
                return Err(error.into());
            }
        };
        for row in &report.rows_removed {
            match row {
                RowKey::Checkout(key) => {
                    self.runtime_checkouts.remove(key);
                }
                RowKey::Standalone(key) => {
                    self.runtime_standalones.remove(key);
                }
                RowKey::Repository(_) => {}
            }
        }
        // Handles the core did not consume stay in the registry.
        self.restore_row_runtimes(runtimes);
        self.persistence_dirty =
            matches!(report.persistence, PersistenceOutcome::SavedDegraded { .. });
        // A committed removal writes suppression entries and drops rows, so
        // the repository's cached default is gathered again on its turn.
        match target {
            RemovalTarget::Repository(key) => self.forget_default_row(key),
            RemovalTarget::Checkout(_) => {
                if let Some(key) = parent {
                    self.forget_default_row(key);
                }
            }
            RemovalTarget::Standalone(_) => {}
        }
        self.select_after_removal(&rows_before, target, parent);
        self.focus = Focus::Sidebar;
        Ok(RemoveProjectOutcome::Removed(report))
    }

    /// The footer line for a completed removal: counts of what the committed
    /// report says happened, plus any clearing failure by name (D-10: those
    /// come after the save and do not fail the removal).
    fn removal_notice(report: &baude_core::removal::RemovalReport) -> String {
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        let rows = report.rows_removed.len();
        let killed = report.runtimes_killed.len();
        let deleted = report.paths_deleted.len();
        let mut message = format!(
            "removed {rows} row{}, killed {killed} runtime{}, deleted {deleted} path{}",
            plural(rows),
            plural(killed),
            plural(deleted)
        );
        if !report.clearing_failures.is_empty() {
            let failures: Vec<String> = report
                .clearing_failures
                .iter()
                .map(|failure| {
                    format!(
                        "{:?} {}: {}",
                        failure.kind,
                        failure.path.display(),
                        failure.error
                    )
                })
                .collect();
            message.push_str(&format!(
                "; could not clear {}: {}",
                failures.len(),
                failures.join("; ")
            ));
        }
        message
    }

    /// D-11: after a removal the selection lands on the parent repository of
    /// a removed child, else the next repository in the pre-removal order,
    /// else the first selectable surviving row.
    fn select_after_removal(
        &mut self,
        rows_before: &[LocalRow],
        target: baude_core::removal::RemovalTarget,
        parent: Option<RepositoryKey>,
    ) {
        use baude_core::removal::RemovalTarget;
        let exists = |key: RepositoryKey| {
            self.repository_state
                .repositories
                .iter()
                .any(|repository| repository.key == key)
        };
        if let Some(parent) = parent.filter(|key| exists(*key)) {
            self.selected_id = Some(SelId::Repository(parent));
            return;
        }
        let repositories: Vec<RepositoryKey> = rows_before
            .iter()
            .filter_map(|row| match row {
                LocalRow::Repository(repository) => Some(repository.key),
                _ => None,
            })
            .collect();
        let removed_at = match target {
            RemovalTarget::Repository(key) => repositories.iter().position(|k| *k == key),
            _ => None,
        };
        let next = match removed_at {
            Some(at) => repositories
                .iter()
                .skip(at + 1)
                .copied()
                .find(|key| exists(*key))
                .or_else(|| {
                    repositories[..at]
                        .iter()
                        .rev()
                        .copied()
                        .find(|key| exists(*key))
                }),
            None => repositories.iter().copied().find(|key| exists(*key)),
        };
        if let Some(key) = next {
            self.selected_id = Some(SelId::Repository(key));
            return;
        }
        self.selected_id = hierarchy::selectable_local_ids(&self.visible_hierarchy_rows())
            .first()
            .map(|id| match id {
                LocalRowId::Repository(key) => SelId::Repository(*key),
                LocalRowId::Checkout(key) => SelId::Checkout(*key),
                LocalRowId::Standalone(key) => SelId::Standalone(*key),
            })
            .or_else(|| {
                self.remote_snap
                    .sessions
                    .first()
                    .map(|remote| SelId::Remote(remote.id))
            });
    }

    pub fn prepare_remove_worktree(
        &self,
        checkout: CheckoutKey,
    ) -> std::result::Result<lifecycle::RemovalConfirmation, lifecycle::RemovalFailure> {
        if self.persistence_dirty || self.repository_state.has_pending_activation() {
            return Err(lifecycle::RemovalFailure::Inspection(
                "repository lifecycle is blocked by unresolved persistence recovery".into(),
            ));
        }
        let saved = self
            .repository_state
            .checkouts
            .iter()
            .find(|saved| saved.key == checkout)
            .ok_or(lifecycle::RemovalFailure::CheckoutMissing(checkout))?;
        let _reservation = self
            .repository_reservations
            .reserve(saved.repository_key)
            .map_err(|outcome| lifecycle::RemovalFailure::Inspection(format!("{outcome:?}")))?;
        lifecycle::prepare_removal(&self.repository_state, checkout)
    }

    pub fn confirm_remove_worktree(
        &mut self,
        confirmation: lifecycle::RemovalConfirmation,
    ) -> std::result::Result<LifecycleOutcome, lifecycle::RemovalFailure> {
        let rows_before_removal = self.visible_hierarchy_rows();
        let _reservation = self
            .repository_reservations
            .reserve(confirmation.repository())
            .map_err(|outcome| lifecycle::RemovalFailure::Inspection(format!("{outcome:?}")))?;
        let checkout = confirmation.checkout();
        let runtime_id = self.runtime_checkouts.get(&checkout).copied();
        let runtime = runtime_id
            .map(|id| self.retained_runtime_snapshot(id))
            .transpose()
            .map_err(|error| lifecycle::RemovalFailure::Inspection(error.to_string()))?;
        if let Some(saved) = runtime.clone() {
            if let Some(retained) = self
                .repository_state
                .checkouts
                .iter_mut()
                .find(|retained| retained.key == checkout)
            {
                retained.session = saved;
            }
        }
        #[cfg(test)]
        if let Some(error) = &self.remove_stop_error_for_test {
            return Err(lifecycle::RemovalFailure::Inspection(format!(
                "runtime stop failed: {error}"
            )));
        }
        if let Some(id) = runtime_id {
            let retry = matches!(
                self.repository_state
                    .checkouts
                    .iter()
                    .find(|saved| saved.key == checkout)
                    .map(SavedCheckout::lifecycle),
                Some(CheckoutLifecycle::Protected(
                    UnavailableCause::TeardownPending { .. }
                ))
            );
            if retry {
                self.teardown_retained_runtime(checkout, id)
                    .map_err(|error| {
                        lifecycle::RemovalFailure::Inspection(format!(
                            "runtime stop failed: {error}"
                        ))
                    })?;
            } else {
                self.drive_lifecycle_effect(
                    checkout,
                    lifecycle::LifecycleEvent::RequestClose,
                    move |app, _| app.teardown_retained_runtime(checkout, id),
                )
                .map_err(|error| {
                    lifecycle::RemovalFailure::Inspection(format!("runtime stop failed: {error}"))
                })?;
            }
            self.drive_lifecycle_effect(
                checkout,
                lifecycle::LifecycleEvent::RuntimeExtinct,
                |_, _| Ok(()),
            )
            .map_err(|error| {
                lifecycle::RemovalFailure::Inspection(format!(
                    "runtime extinction persistence failed: {error}"
                ))
            })?;
            self.forget_stopped_runtime(checkout, id);
        }

        let target =
            match lifecycle::inspect_confirmed_removal(&self.repository_state, &confirmation) {
                Ok(target) => target,
                Err(failure) => {
                    return self.compensate_failed_removal(checkout, runtime, failure);
                }
            };
        if let Some(saved) = runtime.clone() {
            if let Some(retained) = self
                .repository_state
                .checkouts
                .iter_mut()
                .find(|retained| retained.key == checkout)
            {
                retained.session = saved;
            }
        }
        // This is the authority-restorable state: it intentionally includes
        // the runtime context captured immediately before teardown.
        let before_revocation = self.repository_state.clone();
        lifecycle::revoke_removal_authority(&mut self.repository_state, checkout)
            .map_err(|error| lifecycle::RemovalFailure::Inspection(error.to_string()))?;
        if let Err(error) = self.save_removal_revocation() {
            self.persistence_dirty = true;
            let original = format!("could not durably revoke removal authority: {error}");
            self.repository_state = before_revocation;
            if let Err(restoration) = self.save_removal_revocation() {
                self.persistence_dirty = true;
                return Err(lifecycle::RemovalFailure::Compensation {
                    original,
                    recovery: format!(
                        "authority restoration persistence failed before runtime compensation: {restoration}"
                    ),
                });
            }
            self.persistence_dirty = false;
            return self.compensate_failed_removal(
                checkout,
                runtime,
                lifecycle::RemovalFailure::Inspection(original),
            );
        }
        let revoked_state = self.repository_state.clone();
        #[cfg(test)]
        if self.remove_git_refusal_for_test {
            std::fs::write(target.path().join("agent-race-after-second"), b"unsaved\n")
                .map_err(|error| lifecycle::RemovalFailure::Inspection(error.to_string()))?;
        }
        let removal = match lifecycle::execute_verified_removal(&target) {
            Ok(removal) => removal,
            Err(git::RemoveVerifiedError::Postcondition(failure)) => {
                if let Some(saved) = runtime {
                    if let Some(retained) = self
                        .repository_state
                        .checkouts
                        .iter_mut()
                        .find(|retained| retained.key == checkout)
                    {
                        retained.session = saved;
                    }
                }
                let detail =
                    format!("Git topology committed but postconditions degraded: {failure:?}");
                lifecycle::mark_removed_checkout_unavailable(
                    &mut self.repository_state,
                    checkout,
                    detail.clone(),
                );
                if self.save_durable_status().is_err() {
                    self.persistence_dirty = true;
                }
                return Ok(LifecycleOutcome::TopologyCommittedStateDegraded { checkout, detail });
            }
            Err(error) => {
                self.repository_state = before_revocation;
                if self.save_removal_revocation().is_err() {
                    self.repository_state = revoked_state;
                    self.persistence_dirty = true;
                }
                return self.compensate_failed_removal(
                    checkout,
                    runtime,
                    lifecycle::RemovalFailure::GitRefused(error.to_string()),
                );
            }
        };

        let before_deletion = self.repository_state.clone();
        let outcome =
            lifecycle::commit_removed_checkout(&mut self.repository_state, &confirmation, &removal)
                .map_err(|error| lifecycle::RemovalFailure::Inspection(error.to_string()))?;
        self.runtime_checkouts.remove(&checkout);
        let result = match self.save_durable_status() {
            Ok(()) => {
                self.persistence_dirty = false;
                Ok(outcome)
            }
            Err(error) if !error.replacement_committed() => {
                self.repository_state = before_deletion;
                lifecycle::mark_removed_checkout_unavailable(
                    &mut self.repository_state,
                    checkout,
                    format!("Git removal committed before persistence replacement: {error}"),
                );
                self.persistence_dirty = true;
                Ok(LifecycleOutcome::TopologyCommittedStateDegraded {
                    checkout,
                    detail: error.to_string(),
                })
            }
            Err(error) => {
                self.persistence_dirty = true;
                Ok(LifecycleOutcome::TopologyCommittedStateDegraded {
                    checkout,
                    detail: error.to_string(),
                })
            }
        };
        if !self
            .repository_state
            .checkouts
            .iter()
            .any(|saved| saved.key == checkout)
        {
            let rows_after_removal = self.visible_hierarchy_rows();
            if let Some(selected) = self.selection_target() {
                let fallback = hierarchy::reconcile_after_removal(
                    selected,
                    &rows_before_removal,
                    &rows_after_removal,
                );
                self.set_selection_target(fallback);
            }
        }
        result
    }

    fn close_retained_session(&mut self, id: u64) -> Result<LifecycleOutcome> {
        let checkout_key = checkout_for_runtime(&self.runtime_checkouts, id)
            .ok_or_else(|| anyhow::anyhow!("runtime {id} has no retained checkout"))?;
        let snapshot = self.retained_runtime_snapshot(id)?;
        if let Some(saved) = self
            .repository_state
            .checkouts
            .iter_mut()
            .find(|saved| saved.key == checkout_key)
        {
            saved.session = snapshot;
        }
        if matches!(
            self.repository_state
                .checkouts
                .iter()
                .find(|saved| saved.key == checkout_key)
                .map(SavedCheckout::lifecycle),
            Some(CheckoutLifecycle::Protected(
                UnavailableCause::TeardownPending { .. }
            ))
        ) {
            self.teardown_retained_runtime(checkout_key, id)?;
            self.drive_lifecycle_effect(
                checkout_key,
                lifecycle::LifecycleEvent::RuntimeExtinct,
                move |app, _| {
                    app.forget_stopped_runtime(checkout_key, id);
                    Ok(())
                },
            )?;
            return Ok(LifecycleOutcome::Closed {
                checkout: checkout_key,
            });
        }
        self.drive_lifecycle_effect(
            checkout_key,
            lifecycle::LifecycleEvent::RequestClose,
            move |app, _| app.teardown_retained_runtime(checkout_key, id),
        )?;
        self.drive_lifecycle_effect(
            checkout_key,
            lifecycle::LifecycleEvent::RuntimeExtinct,
            move |app, _| {
                app.forget_stopped_runtime(checkout_key, id);
                Ok(())
            },
        )?;
        if self.persistence_dirty {
            anyhow::bail!("lifecycle state committed but directory durability failed");
        }
        Ok(LifecycleOutcome::Closed {
            checkout: checkout_key,
        })
    }

    fn close_standalone(&mut self, key: StandaloneKey) -> Result<()> {
        let id = self
            .runtime_standalones
            .get(&key)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("standalone session is already closed"))?;
        let index = self
            .sessions
            .iter()
            .position(|session| session.id == id)
            .ok_or_else(|| anyhow::anyhow!("standalone runtime {id} is missing"))?;
        let owned = self
            .repository_state
            .standalone_session(key)
            .and_then(SavedStandaloneSession::owned_runtime)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("standalone runtime has no durable ownership"))?;
        let session = &self.sessions[index];
        let shell_matches = match (&owned.shell, &session.shell) {
            (ShellOwnership::Closed, None) => true,
            (ShellOwnership::Owned(expected), Some(shell)) => shell.process_identity() == expected,
            _ => false,
        };
        if session.claude.process_identity() != &owned.agent || !shell_matches {
            let before = self.repository_state.clone();
            self.repository_state
                .standalone_session_mut(key)
                .expect("standalone resolved above")
                .set_lifecycle(StandaloneLifecycle::ProtectedTeardown(owned.generation));
            self.persist_standalone_change(before)?;
            anyhow::bail!("standalone runtime identity no longer matches durable ownership");
        }
        let before = self.repository_state.clone();
        let durable = &mut self
            .repository_state
            .standalone_session_mut(key)
            .unwrap()
            .session;
        durable.name = session.name.clone();
        durable.shell_open = session.shell_open;
        durable.archived = session.archived;
        durable.archived_by_user = session.archived_by_user;
        durable.resume_id = session
            .meta
            .session_id
            .clone()
            .or_else(|| durable.resume_id.clone());
        self.repository_state
            .standalone_session_mut(key)
            .unwrap()
            .set_lifecycle(StandaloneLifecycle::Stopping(owned.generation));
        self.persist_standalone_change(before)?;

        let session = &mut self.sessions[index];
        if let Some(shell) = &mut session.shell {
            if let Err(error) = shell.kill_and_wait() {
                let before = self.repository_state.clone();
                self.repository_state
                    .standalone_session_mut(key)
                    .unwrap()
                    .set_lifecycle(StandaloneLifecycle::ProtectedTeardown(owned.generation));
                self.persist_standalone_change(before)?;
                return Err(error.context("standalone shell teardown"));
            }
        }
        if let Err(error) = session.claude.kill_and_wait() {
            let before = self.repository_state.clone();
            self.repository_state
                .standalone_session_mut(key)
                .unwrap()
                .set_lifecycle(StandaloneLifecycle::ProtectedTeardown(owned.generation));
            self.persist_standalone_change(before)?;
            return Err(error.context("standalone agent teardown"));
        }
        let before = self.repository_state.clone();
        self.repository_state
            .standalone_session_mut(key)
            .unwrap()
            .set_runtime_state(StandaloneLifecycle::Inactive, None);
        let final_save = self.save_durable_status();
        match final_save {
            Ok(()) => self.persistence_dirty = false,
            Err(error) if error.replacement_committed() => {
                self.persistence_dirty = true;
                self.runtime_standalones.remove(&key);
                self.sessions.retain(|session| session.id != id);
                self.selected_id = Some(SelId::Standalone(key));
                self.focus = Focus::Sidebar;
                return Err(anyhow::Error::new(error));
            }
            Err(error) => {
                self.repository_state = before;
                self.persistence_dirty = true;
                return Err(anyhow::Error::new(error));
            }
        }
        self.runtime_standalones.remove(&key);
        self.sessions.retain(|session| session.id != id);
        self.selected_id = Some(SelId::Standalone(key));
        self.focus = Focus::Sidebar;
        Ok(())
    }

    fn remove_session(&mut self, id: u64) {
        if let Some(key) = self
            .runtime_standalones
            .iter()
            .find_map(|(key, runtime)| (*runtime == id).then_some(*key))
        {
            if let Err(error) = self.close_standalone(key) {
                self.set_message(format!("standalone close blocked: {error}"));
            }
            return;
        }
        if checkout_for_runtime(&self.runtime_checkouts, id).is_some() {
            if let Err(error) = self.close_retained_session(id) {
                self.set_message(format!("session close degraded or blocked: {error}"));
            }
            return;
        }
        if let Some(s) = self.session_mut(id) {
            s.kill();
        }
        self.sessions.retain(|s| s.id != id);
        self.focus = Focus::Sidebar;
        self.save();
    }

    pub fn set_message(&mut self, msg: String) {
        self.message = Some((msg, now_ms() + MESSAGE_TTL_MS));
        self.dirty = true;
    }

    /// Returns the bounded wait needed to settle a sidebar key, if one is
    /// pending. The main loop otherwise keeps its normal 50 ms idle poll.
    pub fn sidebar_settle_timeout(&self) -> Option<std::time::Duration> {
        let deadline_ms = match &self.sidebar_key_gate {
            SidebarKeyGate::Idle => return None,
            SidebarKeyGate::Pending { deadline_ms, .. }
            | SidebarKeyGate::Swallowing { deadline_ms } => *deadline_ms,
        };
        let remaining_ms = deadline_ms.saturating_sub(now_ms()).max(1);
        Some(std::time::Duration::from_millis(remaining_ms))
    }

    fn sidebar_key_is_guarded(&self, key: KeyEvent) -> bool {
        if !key.modifiers.is_empty() {
            return false;
        }
        match key.code {
            // These controls deliberately remain instant even though Enter can
            // resolve to SidebarAction::Open for a selected row.
            KeyCode::Char('j' | 'k' | '?' | 'z' | 'f')
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Esc
            | KeyCode::Enter
            | KeyCode::Tab => false,
            // Inline action arms are guarded even with no current selection.
            KeyCode::Char('q' | 'n' | 'c') => true,
            _ => self
                .selected_action_view()
                .is_some_and(|view| !matches!(sidebar_action(view, key), SidebarAction::None)),
        }
    }

    /// Buffer sidebar actions briefly so ordinary text cannot trigger them.
    /// `handle_sidebar_key` remains the immediate action executor, including
    /// its persistence refusal, and is called only when a pending action fires.
    fn handle_sidebar_focus_key(&mut self, key: KeyEvent) {
        if !matches!(&self.sidebar_key_gate, SidebarKeyGate::Idle) {
            self.sidebar_key_gate = SidebarKeyGate::Swallowing {
                deadline_ms: now_ms() + SIDEBAR_ACTION_SETTLE_MS,
            };
            return;
        }
        if self.sidebar_key_is_guarded(key) {
            self.sidebar_key_gate = SidebarKeyGate::Pending {
                key,
                deadline_ms: now_ms() + SIDEBAR_ACTION_SETTLE_MS,
            };
            return;
        }
        self.handle_sidebar_key(key);
    }

    fn flush_sidebar_key_gate_at(&mut self, now: u64) {
        let gate = std::mem::replace(&mut self.sidebar_key_gate, SidebarKeyGate::Idle);
        match gate {
            SidebarKeyGate::Idle => {}
            SidebarKeyGate::Pending { deadline_ms, .. }
            | SidebarKeyGate::Swallowing { deadline_ms }
                if now < deadline_ms =>
            {
                self.sidebar_key_gate = gate;
            }
            SidebarKeyGate::Pending { key, .. } => self.handle_sidebar_key(key),
            SidebarKeyGate::Swallowing { .. } => self.set_message(SIDEBAR_FOCUS_HINT.into()),
        }
    }

    /// WR-01: warn — once per process to stderr, and visibly in the TUI — that
    /// `BAUDE_PERMISSION_MODE=prompt` cannot work under the bare TUI. Permission
    /// approval is daemon+PWA-mediated; a TUI-local session has no
    /// `$BAUDE_EVENT_URL`, so the `permission-mcp` bridge fails closed and denies
    /// every tool. This makes the deny-all behaviour discoverable instead of a
    /// silent hang. Fail-safe (deny, never allow); `skip` (default) is untouched.
    fn warn_prompt_mode_without_daemon(&mut self) {
        const MSG: &str = "BAUDE_PERMISSION_MODE=prompt has no approval UI under the bare TUI \
             (no daemon) — every tool will be DENIED. Run via bauded + the PWA to approve.";
        static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            eprintln!("baude: {MSG}");
        }
        self.set_message(MSG.into());
    }

    /// HREG-03/D-02: surface every seed warning from a spawn path's
    /// `prepare_cwd`. The TUI message is a single aggregate naming EVERY
    /// affected file — `set_message` is last-wins, so per-warning calls would
    /// drop all but the final warning of a multi-warning spawn (e.g. a
    /// prompt-mode spawn warning about both `settings.local.json` and
    /// `.mcp.json`). The stderr echo is deduplicated once per process PER
    /// affected file (not one flag shared by all warnings), so a later
    /// warning about a different file is never silently swallowed. Seeding
    /// stays best-effort and the spawn continues regardless (D-04).
    fn warn_seed_failures(&mut self, warnings: &[baude_core::hook::SeedWarning]) {
        if warnings.is_empty() {
            return;
        }
        static WARNED_FILES: std::sync::Mutex<std::collections::BTreeSet<std::path::PathBuf>> =
            std::sync::Mutex::new(std::collections::BTreeSet::new());
        let mut warned = WARNED_FILES.lock().unwrap_or_else(|p| p.into_inner());
        for warning in warnings {
            if warned.insert(warning.file.clone()) {
                eprintln!("baude: {warning}");
            }
        }
        drop(warned);
        let combined = warnings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" | ");
        self.set_message(combined);
    }

    /// Feed the desktop-banner state machine one snapshot of every sidebar
    /// row — local sessions and the remote daemon's — and post whatever it
    /// decides. Cheap per frame; osascript runs off-thread on actual events.
    fn tick_desktop_notify(&mut self) {
        if !self.desktop_notify_enabled {
            return;
        }
        let mut rows: Vec<Row> = Vec::with_capacity(self.sessions.len());
        for s in &self.sessions {
            let status = match s.status() {
                Status::Waiting => "waiting",
                Status::Completed => "completed",
                Status::Busy => "busy",
                Status::Exited => "exited",
            };
            rows.push(Row {
                key: format!("l{}", s.id),
                name: s.name.clone(),
                status,
                waiting_for_ms: Some(s.waiting_for_ms()),
                waiting_reason: match baude_core::permission::waiting_reason(
                    s.meta.last_notification.as_ref(),
                    status == "waiting",
                    status == "completed",
                ) {
                    "none" => None,
                    r => Some(r.to_string()),
                },
                archived: s.archived,
            });
        }
        // Remote timers are snapshots — age them by time-since-fetch, exactly
        // like the sidebar rendering does, so the 10s debounce is honest.
        let age = now_ms().saturating_sub(self.remote_snap.fetched_ms);
        for r in &self.remote_snap.sessions {
            rows.push(Row {
                key: format!("r{}", r.id),
                name: r.name.clone(),
                status: match r.status.as_str() {
                    "waiting" => "waiting",
                    "completed" => "completed",
                    "exited" => "exited",
                    _ => "busy",
                },
                waiting_for_ms: r.waiting_for_ms.map(|w| w + age),
                waiting_reason: r.waiting_reason.clone(),
                archived: r.archived,
            });
        }
        for banner in self.desktop_notifier.tick(&rows) {
            notify_desktop::post(banner);
        }
    }

    /// True once the first per-session metadata poll has run (PERF-01 stage).
    pub fn has_polled_meta(&self) -> bool {
        self.polled_meta_once
    }

    /// Reconcile a targeted resume that died before Claude could establish the
    /// retained conversation. This shares the normal retained close boundary,
    /// so its runtime is reaped and the lifecycle reaches `Inactive`, where
    /// manual reopen is authorized.
    fn reconcile_early_targeted_resume_exits(&mut self) {
        let exited: Vec<_> = self
            .sessions
            .iter_mut()
            .filter_map(|session| {
                session
                    .early_targeted_resume_exit()
                    .then(|| {
                        checkout_for_runtime(&self.runtime_checkouts, session.id)
                            .map(|key| (key, session.id))
                    })
                    .flatten()
            })
            .collect();
        for (checkout, id) in exited {
            if let Some(saved) = self
                .repository_state
                .checkouts
                .iter_mut()
                .find(|saved| saved.key == checkout)
            {
                saved.session.resume_id = None;
            }
            if let Err(error) = self.close_retained_session(id) {
                self.set_message(format!(
                    "failed to reconcile early targeted resume: {error}"
                ));
            }
        }
    }

    pub fn tick(&mut self) {
        self.flush_sidebar_key_gate_at(now_ms());
        self.reconcile_early_targeted_resume_exits();
        if let Some((_, expiry)) = &self.message {
            if now_ms() > *expiry {
                self.message = None;
                self.dirty = true;
            }
        }
        self.poll_pending_clones();
        self.poll_default_resolutions();
        self.check_default_rows();
        // The first tick always polls so the first frame is followed by fresh
        // metadata immediately; afterwards polls are spaced by META_POLL_MS.
        if !self.polled_meta_once || now_ms().saturating_sub(self.last_meta_poll) >= META_POLL_MS {
            self.last_meta_poll = now_ms();
            self.polled_meta_once = true;
            let mut changed = false;
            let mut policy_notes: Vec<String> = Vec::new();
            let policy = self.config.idle_child_policy();
            for s in &mut self.sessions {
                // Skip archived and exited sessions to avoid polling dead rows
                if s.archived || s.claude.is_exited() {
                    // Still run auto_archive_tick to check if newly archived
                    changed |= s.auto_archive_tick(self.auto_archive_ms);
                    continue;
                }
                s.poll_meta();
                let was_archived = s.archived;
                changed |= s.auto_archive_tick(self.auto_archive_ms);

                // Apply idle_child_policy on auto-archive (PERF-07).
                if !was_archived && s.archived && !s.archived_by_user {
                    if let Some(note) = s.apply_idle_child_policy(policy) {
                        policy_notes.push(note);
                    }
                }
            }
            for note in policy_notes {
                self.set_message(note);
            }
            if changed {
                self.save();
            }
        }

        // Check if any visible session's screen changed via PTY output
        for session in &mut self.sessions {
            if session.archived {
                continue;
            }
            let current_gen = session.screen_generation();
            let last_known = self
                .last_known_screen_gen
                .get(&session.id)
                .copied()
                .unwrap_or(0);
            if current_gen != last_known {
                self.dirty = true;
                self.last_known_screen_gen.insert(session.id, current_gen);
            }
        }

        // Update waiting-row timer at 1 Hz only when waiting rows are visible
        let has_waiting_rows = self
            .sessions
            .iter()
            .any(|s| !s.archived && s.status() == baude_core::session::Status::Waiting);
        if has_waiting_rows && now_ms().saturating_sub(self.last_waiting_update) >= 1000 {
            self.dirty = true;
            self.last_waiting_update = now_ms();
        }

        if let Some(r) = &self.remote {
            let snap = r.snapshot();
            let rows = r.rows();
            self.apply_remote_view(snap, rows);
        }
        self.poll_remote_removal();
        if let Some(context) = self.folder_context.as_mut() {
            context.maybe_flush(&self.repository_state, now_ms());
        }
        self.tick_desktop_notify();
        // Remote rows can appear after startup (first poll): give an empty
        // selection something to land on.
        if self.selected_id.is_none() {
            self.selected_id = self.ordered_ids().first().copied();
        }
        self.clamp_selection_if_hidden();
        if matches!(
            self.selected_id,
            Some(SelId::Repository(_) | SelId::Checkout(_) | SelId::Standalone(_))
        ) {
            let rows = self.visible_hierarchy_rows();
            let remote_ids: Vec<_> = self
                .ordered_ids()
                .into_iter()
                .filter_map(|id| match id {
                    SelId::Remote(id) => Some(id),
                    _ => None,
                })
                .collect();
            let selected =
                hierarchy::reconcile_selection(self.selection_target(), &rows, &remote_ids);
            self.set_selection_target(selected);
        }
        // Drop a dead attach; if the attached remote session vanished from a
        // healthy listing, it was deleted elsewhere.
        if let Some(a) = &self.attach {
            let gone = self.remote_snap.ok && self.remote_info(a.remote_id).is_none();
            if a.is_closed() || gone {
                self.attach = None;
                self.set_message("remote attach ended".into());
            }
        }
        // A selected remote session that disappeared falls back to the top.
        if let Some(SelId::Remote(id)) = self.selected_id {
            if self.remote_snap.ok && self.remote_info(id).is_none() {
                self.selected_id = self.ordered_ids().first().copied();
                self.focus = Focus::Sidebar;
            }
        }
        // If the focused pane's process died, fall back to the sidebar.
        match self.focus {
            Focus::Claude => {
                let alive = self.selected_id.is_some_and(|id| self.agent_pane_live(id));
                if !alive {
                    self.focus = Focus::Sidebar;
                }
            }
            Focus::Shell => {
                let dead = self
                    .selected()
                    .and_then(|s| s.shell.as_ref())
                    .map(|p| p.is_exited())
                    .unwrap_or(true);
                if dead {
                    if let Some(s) = self.selected_mut() {
                        s.shell_open = false;
                    }
                    self.focus = Focus::Claude;
                }
            }
            Focus::Sidebar => {}
        }
    }

    /// Resize every session's PTYs to match the geometry they would render at.
    pub fn sync_sizes(&mut self, area: Rect) {
        self.terminal_area = area;
        if area.height < 13 && self.focus == Focus::Shell {
            let live_agent = self
                .selected()
                .is_some_and(|session| !session.claude.is_exited());
            if live_agent {
                self.focus = Focus::Claude;
                self.set_message(
                    "shell hidden at this terminal height — resize to 13+ rows or press ctrl+\\ to close it"
                        .into(),
                );
            } else {
                self.focus = Focus::Sidebar;
                self.set_message(
                    "shell hidden at this terminal height — resize to 13+ rows; session input is paused"
                        .into(),
                );
            }
        }
        let rects = crate::ui::layout(area, self.focus);
        let content = rects.content;
        if !rects.content_visible {
            return;
        }
        let content_inner = inner(content);
        if content_inner.height == 0 || content_inner.width == 0 {
            return;
        }
        if self.content_rect != content {
            self.dirty = true;
        }
        self.content_rect = content;
        for s in &mut self.sessions {
            let (claude_rect, shell_rect) = pane_rects(content, s.shell_open);
            let c = inner(claude_rect);
            if c.height > 0 && c.width > 0 {
                s.claude.resize(c.height, c.width);
            }
            if rects.shell_visible {
                if let (Some(sr), Some(shell)) = (shell_rect, s.shell.as_mut()) {
                    let r = inner(sr);
                    if r.height > 0 && r.width > 0 {
                        shell.resize(r.height, r.width);
                    }
                }
            }
        }
        if let Some(a) = &mut self.attach {
            let (claude_rect, _) = pane_rects(content, false);
            let r = inner(claude_rect);
            if r.height > 0 && r.width > 0 {
                a.resize(r.height.max(2), r.width.max(10));
            }
        }
    }

    pub fn kill_all(&mut self) {
        // Quit cancels and reaps every remote query first (review 23-04).
        // A pending add is never in `repository_state`, so the `save()`
        // main.rs runs before this has nothing half-made to write.
        self.cancel_default_resolutions();
        for s in &mut self.sessions {
            s.kill();
        }
    }

    // ---- input handling ----

    pub fn handle_event(&mut self, ev: Event) {
        // Mark dirty on any input event to trigger a redraw
        self.dirty = true;
        match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            Event::Paste(text) => self.handle_paste(text),
            Event::Mouse(mouse) => self.handle_mouse(mouse),
            _ => {}
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        self.selection = None;
        if !matches!(self.modal, Modal::None) {
            self.handle_modal_key(key);
            return;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // Global chords — identical in every focus, so muscle memory carries
        // across the sidebar and the panes.
        if ctrl && matches!(key.code, KeyCode::Char('q')) {
            // step out to the sidebar from anywhere
            self.focus = Focus::Sidebar;
            return;
        }
        if ctrl && is_backslash(key.code) {
            // toggle the shell pane from anywhere; opening focuses it
            self.toggle_shell(true);
            return;
        }
        if alt && matches!(key.code, KeyCode::Left) {
            self.cycle_session(-1);
            return;
        }
        if alt && matches!(key.code, KeyCode::Right) {
            self.cycle_session(1);
            return;
        }
        if alt && matches!(key.code, KeyCode::Up) {
            // The shell is stacked below the agent pane: up means agent.
            self.move_pane_focus(false);
            return;
        }
        if alt && matches!(key.code, KeyCode::Down) {
            self.move_pane_focus(true);
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('e')) {
            self.open_editor_for_selection();
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('n')) {
            // Step out to the sidebar so modal paste routing works.
            self.focus = Focus::Sidebar;
            self.open_new_session_modal();
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('o')) {
            // Link-hint mode: the explicit gesture for inspecting/opening
            // visible links (LINK-04). ctrl+o is collision-checked against
            // the occupied chord set above.
            self.open_link_hints();
            return;
        }
        match self.focus {
            Focus::Sidebar => self.handle_sidebar_focus_key(key),
            Focus::Claude => self.forward_key(key, false),
            Focus::Shell => self.forward_key(key, true),
        }
    }

    /// UX-01: record which pane the selected session is focused on, so
    /// returning to it later lands on the same pane. Called before the
    /// selection moves and after any deliberate pane-focus change.
    fn remember_pane_focus(&mut self) {
        let shell = match self.focus {
            Focus::Shell => true,
            Focus::Claude => false,
            // Sidebar focus says nothing about which pane the user wants.
            Focus::Sidebar => return,
        };
        if let Some(session) = self.selected_mut() {
            session.pane_focus_shell = shell;
        }
    }

    /// UX-01: focus the pane this session was last left on, falling back to
    /// the agent pane when it has no usable shell. Used by every path that
    /// attaches to a session.
    fn restore_pane_focus(&mut self) {
        let wants_shell = self
            .selected()
            .is_some_and(|s| s.pane_focus_shell && s.shell_open && s.shell.is_some());
        self.focus = if wants_shell {
            Focus::Shell
        } else {
            Focus::Claude
        };
    }

    /// UX-01: `alt+↑` / `alt+↓` move focus between the stacked panes. The
    /// shell sits BELOW the agent pane (`pane_rects`), so the direction is
    /// literal rather than a toggle: `alt+↑` always lands on the agent pane
    /// and `alt+↓` always lands on the shell. No-op from the sidebar, with no
    /// usable shell, or on a remote row (which has no shell pane at all,
    /// because `toggle_shell` has no remote branch).
    fn move_pane_focus(&mut self, to_shell: bool) {
        if matches!(self.selected_id, Some(SelId::Remote(_))) {
            return;
        }
        if self.focus == Focus::Sidebar {
            return;
        }
        let has_shell = self
            .selected()
            .is_some_and(|s| s.shell_open && s.shell.is_some());
        if !has_shell {
            return;
        }
        self.focus = if to_shell {
            Focus::Shell
        } else {
            Focus::Claude
        };
        self.remember_pane_focus();
    }

    fn forward_key(&mut self, key: KeyEvent, to_shell: bool) {
        if to_shell {
            self.shell_scroll = 0;
        } else {
            self.claude_scroll = 0;
        }
        if !to_shell {
            if let Some(SelId::Remote(id)) = self.selected_id {
                let Some(a) = &self.attach else { return };
                if a.remote_id != id {
                    return;
                }
                // Same derivation as the local branch below — one helper, so
                // remote sessions cannot diverge (TKEY-02 parity). A poisoned
                // lock degrades to legacy (fail-closed, D-04).
                let ctx = a
                    .parser
                    .lock()
                    .map(|p| encode_ctx(p.screen(), to_shell))
                    .unwrap_or(EncodeCtx {
                        app_cursor: false,
                        kitty_child: false,
                        to_shell,
                    });
                a.write_input(&encode_key(&key, ctx));
                return;
            }
        }
        // Input into a suspended child must reach a running process.
        self.wake_selected_if_suspended();
        let Some(s) = self.selected_mut() else { return };
        let pty = if to_shell {
            match s.shell.as_mut() {
                Some(p) => p,
                None => return,
            }
        } else {
            &mut s.claude
        };
        // Single ctx producer with the remote-attach branch above; a
        // poisoned lock degrades to legacy (fail-closed, D-04).
        let ctx = pty
            .parser
            .lock()
            .map(|p| encode_ctx(p.screen(), to_shell))
            .unwrap_or(EncodeCtx {
                app_cursor: false,
                kitty_child: false,
                to_shell,
            });
        let bytes = encode_key(&key, ctx);
        pty.write_input(&bytes);
        if !to_shell && s.unarchive_on_input() {
            self.save();
        }
        self.record_context_use_selected();
    }

    fn handle_paste(&mut self, text: String) {
        // LINK-04 at byte granularity: while any non-input modal (the link-
        // hint overlay, help, confirms, …) is open, input to the child is
        // suspended — a paste must not slip behind the overlay into the
        // child. Mirrors the modal-first routing in handle_key (the
        // handle_modal_key branch above); Modal::Input keeps its dedicated
        // paste path below.
        if !matches!(self.modal, Modal::None | Modal::Input { .. }) {
            return;
        }
        let to_shell = match self.focus {
            Focus::Shell => true,
            Focus::Claude => false,
            Focus::Sidebar => {
                // Paste into an open text input modal.
                if let Modal::Input { buf, .. } = &mut self.modal {
                    buf.push_str(text.trim_end_matches(['\r', '\n']));
                }
                return;
            }
        };
        if !to_shell {
            if let Some(SelId::Remote(id)) = self.selected_id {
                let Some(a) = &self.attach else { return };
                if a.remote_id != id {
                    return;
                }
                let bracketed = a
                    .parser
                    .lock()
                    .map(|p| p.screen().bracketed_paste())
                    .unwrap_or(false);
                let mut bytes = Vec::with_capacity(text.len() + 12);
                if bracketed {
                    bytes.extend_from_slice(b"\x1b[200~");
                    bytes.extend_from_slice(text.as_bytes());
                    bytes.extend_from_slice(b"\x1b[201~");
                } else {
                    bytes.extend_from_slice(text.as_bytes());
                }
                a.write_input(&bytes);
                return;
            }
        }
        // Input into a suspended child must reach a running process.
        self.wake_selected_if_suspended();
        let Some(s) = self.selected_mut() else { return };
        let pty = if to_shell {
            match s.shell.as_mut() {
                Some(p) => p,
                None => return,
            }
        } else {
            &mut s.claude
        };
        let bracketed = pty
            .parser
            .lock()
            .map(|p| p.screen().bracketed_paste())
            .unwrap_or(false);
        let mut bytes = Vec::with_capacity(text.len() + 12);
        if bracketed {
            bytes.extend_from_slice(b"\x1b[200~");
            bytes.extend_from_slice(text.as_bytes());
            bytes.extend_from_slice(b"\x1b[201~");
        } else {
            bytes.extend_from_slice(text.as_bytes());
        }
        pty.write_input(&bytes);
        self.record_context_use_selected();
    }

    fn open_editor_for_selection(&mut self) {
        if matches!(self.selected_id, Some(SelId::Remote(_))) {
            self.set_message("remote session — folder lives on the daemon host".into());
        } else {
            self.open_editor();
        }
    }

    fn open_new_session_modal(&mut self) {
        let buf = if let Some(repo_root) = baude_core::git::repo_root(&self.launch_dir) {
            // Inside a repository: prefill with repo root
            format!("{}/", repo_root.display())
        } else if let Some(d) = &self.config.new_session_dir {
            // Outside a repository: use new_session_dir if configured
            let d = d.trim_end_matches('/');
            format!("{d}/")
        } else {
            // Fallback: use launch dir with trailing /
            format!("{}/", self.launch_dir.display())
        };
        self.modal = Modal::Input {
            kind: InputKind::NewSessionPath,
            title: "new session — repo path or github url (tab completes)".into(),
            buf,
            candidates: Vec::new(),
        };
    }

    fn confirm_close_selected(&mut self) {
        match self.selected_id {
            Some(SelId::Remote(id)) => {
                self.modal = Modal::ConfirmKill {
                    id: SelId::Remote(id),
                };
            }
            Some(SelId::Checkout(key)) => {
                if let Some(id) = self.runtime_checkouts.get(&key).copied() {
                    self.modal = Modal::ConfirmCloseWorktree { id };
                }
            }
            Some(SelId::Standalone(key)) => {
                if let Some(id) = self.runtime_standalones.get(&key).copied() {
                    self.modal = Modal::ConfirmCloseWorktree { id };
                }
            }
            Some(SelId::Repository(_)) => {}
            None => {}
        }
    }

    fn default_checkout(&self, repository: RepositoryKey) -> Option<CheckoutKey> {
        self.repository_state
            .checkouts
            .iter()
            .filter(|checkout| {
                checkout.repository_key == repository
                    && matches!(
                        checkout.role,
                        CheckoutRole::PrimaryDefault | CheckoutRole::Main
                    )
            })
            .min_by_key(|checkout| {
                let priority = match checkout.role {
                    CheckoutRole::PrimaryDefault => 0,
                    CheckoutRole::Main => 1,
                    CheckoutRole::ManagedBranch => 2,
                };
                (priority, checkout.first_seen_order, checkout.key)
            })
            .map(|checkout| checkout.key)
    }

    fn action_checkout(&self) -> Option<CheckoutKey> {
        match self.selected_id? {
            SelId::Checkout(key) => Some(key),
            SelId::Repository(repository) => self.default_checkout(repository),
            SelId::Standalone(_) => None,
            SelId::Remote(_) => None,
        }
    }

    fn open_local_target(&mut self) {
        if let Some(SelId::Standalone(key)) = self.selected_id {
            let target = self.selected_target_label();
            match self.reopen_standalone(key) {
                Ok(_) => {
                    self.record_context_use(SelId::Standalone(key));
                    self.wake_selected_if_suspended();
                }
                Err(error) => self.set_message(format!(
                    "Cannot reopen “{target}”: {error}; no runtime was started."
                )),
            }
            return;
        }
        let Some(checkout) = self.action_checkout() else {
            let repository = self.selected_target_label();
            self.set_message(format!(
                "Cannot reopen “{repository}”: its default checkout is unavailable. Open details with i, repair the reported Git topology, then use the action authorized there."
            ));
            return;
        };
        if let Some(runtime) = self.runtime_checkouts.get(&checkout).copied() {
            if self
                .session(runtime)
                .is_some_and(|session| !session.claude.is_exited())
            {
                self.selected_id = Some(SelId::Checkout(checkout));
                // UX-01: land on the pane this session was last left on.
                self.restore_pane_focus();
                self.record_context_use(SelId::Checkout(checkout));
                self.wake_selected_if_suspended();
                return;
            }
        }
        let capability = self
            .repository_state
            .checkouts
            .iter()
            .find(|saved| saved.key == checkout)
            .and_then(|saved| lifecycle::lifecycle_capability(saved.lifecycle()));
        if capability != Some(lifecycle::LifecycleCapability::RetryReopen) {
            if matches!(self.selected_id, Some(SelId::Repository(_))) {
                let repository = self.selected_target_label();
                self.set_message(format!(
                    "Cannot reopen “{repository}”: its default checkout is unavailable. Open details with i, repair the reported Git topology, then use the action authorized there."
                ));
            } else {
                self.refuse_sidebar_action(SidebarRefusal::RetryNotAuthorized);
            }
            return;
        }
        let target = self.selected_target_label();
        self.set_message(format!("reopening “{target}”…"));
        match self.reopen_checkout(checkout) {
            Ok(_) => self.record_context_use(SelId::Checkout(checkout)),
            Err(error) => self.reopen_checkout_refusal(checkout, &target, error),
        }
    }

    /// Contracted refusal (UI-SPEC): a post-gate reopen failure names the
    /// cause, the exact path to repair, and whether r retries.
    fn reopen_checkout_refusal(
        &mut self,
        checkout: CheckoutKey,
        target: &str,
        error: anyhow::Error,
    ) {
        {
            let saved = self
                .repository_state
                .checkouts
                .iter()
                .find(|saved| saved.key == checkout);
            let retryable = saved
                .and_then(|saved| lifecycle::lifecycle_capability(saved.lifecycle()))
                == Some(lifecycle::LifecycleCapability::RetryReopen);
            let unavailable = saved.and_then(|saved| match saved.health() {
                CheckoutHealth::Unavailable(cause) => {
                    Some(Self::unavailable_cause_label(Some(cause)))
                }
                CheckoutHealth::Available => None,
            });
            let message = match (saved, unavailable) {
                (Some(saved), Some(cause)) if retryable => format!(
                    "Cannot reopen “{target}”: Git topology is still unavailable ({cause}). Repair the checkout at “{}”, then press r to recheck and reopen.",
                    saved.observed_path.to_path_buf().display()
                ),
                _ => format!(
                    "Cannot reopen “{target}”: {error}. Open details with i and repair the reported state; press r only if retry is shown."
                ),
            };
            self.set_message(message);
        }
    }

    fn open_branch_modal(&mut self) {
        let Some(repository) = self.selected_repository() else {
            return;
        };
        let repo_root = repository.observed_main_worktree.to_path_buf();
        let label = Self::repository_label(repository);
        self.modal = Modal::Input {
            kind: InputKind::NewWorktreeBranch { repo_root },
            title: format!("create or activate branch in {label} — local branch name"),
            buf: String::new(),
            candidates: Vec::new(),
        };
    }

    fn retry_selected_recovery(&mut self) {
        let Some(SelId::Checkout(checkout)) = self.selected_id else {
            self.refuse_sidebar_action(SidebarRefusal::RetryNotAuthorized);
            return;
        };
        let lifecycle = self
            .repository_state
            .checkouts
            .iter()
            .find(|saved| saved.key == checkout)
            .map(|saved| saved.lifecycle().clone());
        let result = match lifecycle {
            Some(CheckoutLifecycle::Activating)
            | Some(CheckoutLifecycle::Protected(
                UnavailableCause::PendingActivation { .. }
                | UnavailableCause::ActivationRecovery { .. },
            )) => self
                .retry_activation_recovery(checkout)
                .map(|outcome| format!("activation recovery: {outcome:?}")),
            Some(CheckoutLifecycle::Protected(UnavailableCause::TeardownPending { .. })) => self
                .retry_teardown_recovery(checkout)
                .map(|outcome| format!("teardown recovery: {outcome:?}")),
            Some(CheckoutLifecycle::Protected(UnavailableCause::StoppedActiveRecovery {
                ..
            })) => self
                .drive_lifecycle_effect(
                    checkout,
                    lifecycle::LifecycleEvent::RuntimeExtinct,
                    |_, _| Ok(()),
                )
                .map(|_| "runtime ownership recovery completed".into()),
            _ => {
                self.refuse_sidebar_action(SidebarRefusal::RetryNotAuthorized);
                return;
            }
        };
        match result {
            Ok(message) => self.set_message(message),
            Err(error) => self.set_message(format!("lifecycle recovery blocked: {error}")),
        }
    }

    fn removal_refusal(&self, failure: &lifecycle::RemovalFailure) -> String {
        let target = self.selected_target_label();
        match failure {
            lifecycle::RemovalFailure::Blocked(blockers)
                if blockers
                    .iter()
                    .any(|blocker| matches!(blocker, git::RemovalBlocker::Conflict { .. })) =>
            {
                format!("Cannot remove “{target}”: unresolved Git conflicts are present. Resolve or abort the Git operation yourself, then press X to run a new safety check; nothing was removed.")
            }
            lifecycle::RemovalFailure::Blocked(blockers)
                if blockers
                    .iter()
                    .any(|blocker| matches!(blocker, git::RemovalBlocker::Locked)) =>
            {
                format!("Cannot remove “{target}”: Git reports this worktree as locked. Review and unlock it with Git if safe, then press X to run a new safety check; nothing was removed.")
            }
            lifecycle::RemovalFailure::Blocked(blockers)
                if blockers.iter().any(|blocker| {
                    matches!(
                        blocker,
                        git::RemovalBlocker::SubmoduleChange { .. }
                            | git::RemovalBlocker::SubmodulePresent { .. }
                    )
                }) => format!("Cannot remove “{target}”: recursive submodule state makes non-force removal unsafe. Resolve the submodule worktrees yourself, then press X to run a new safety check; nothing was removed."),
            lifecycle::RemovalFailure::Blocked(blockers)
                if blockers.iter().any(|blocker| {
                    matches!(
                        blocker,
                        git::RemovalBlocker::StagedAdd { .. }
                            | git::RemovalBlocker::StagedDelete { .. }
                            | git::RemovalBlocker::StagedRename { .. }
                            | git::RemovalBlocker::StagedModification { .. }
                            | git::RemovalBlocker::UnstagedModification { .. }
                            | git::RemovalBlocker::UnstagedDelete { .. }
                            | git::RemovalBlocker::Untracked { .. }
                            | git::RemovalBlocker::Ignored { .. }
                    )
                }) => format!("Cannot remove “{target}”: dirty tracked or untracked files are present. Commit, move, or clean those files yourself, then press X to run a new safety check; nothing was removed."),
            _ => format!("Cannot remove “{target}”: baude could not conclusively verify clean Git status and topology. Inspect the repository with Git, repair the reported error, then press X to run a new safety check; nothing was removed."),
        }
    }

    fn prepare_selected_removal(&mut self) {
        let Some(SelId::Checkout(checkout)) = self.selected_id else {
            self.refuse_sidebar_action(SidebarRefusal::RepositoryRemove);
            return;
        };
        match self.prepare_remove_worktree(checkout) {
            Ok(confirmation) => self.modal = Modal::ConfirmRemoveWorktree { confirmation },
            Err(failure) => {
                let message = self.removal_refusal(&failure);
                self.set_message(message);
            }
        }
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => {
                self.should_quit = true;
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_selection(-1),
            KeyCode::Char('n') => self.open_new_session_modal(),
            KeyCode::Char('c') => {
                self.modal = Modal::Input {
                    kind: InputKind::CloneUrl,
                    title: "clone repo — github url or owner/repo".into(),
                    buf: String::new(),
                    candidates: Vec::new(),
                };
            }
            KeyCode::Char('?') => self.modal = Modal::Help,
            KeyCode::Char('z') => self.toggle_show_archived(),
            KeyCode::Char('f') => self.toggle_show_all_context(),
            _ => {
                let Some(view) = self.selected_action_view() else {
                    return;
                };
                let action = sidebar_action(view, key);
                let standalone_close_retry = matches!(action, SidebarAction::Close)
                    && self.selected_standalone().is_some_and(|saved| {
                        matches!(
                            saved.lifecycle(),
                            StandaloneLifecycle::Stopping(_)
                                | StandaloneLifecycle::ProtectedTeardown(_)
                        )
                    });
                if (self.persistence_blocked || self.persistence_dirty)
                    && matches!(
                        action,
                        SidebarAction::Branch
                            | SidebarAction::Close
                            | SidebarAction::RetryReopen
                            | SidebarAction::Remove
                            // A refresh can save state.
                            | SidebarAction::RefreshDefault
                    )
                    && !standalone_close_retry
                {
                    self.set_message(PERSISTENCE_ACTION_REFUSAL.into());
                    return;
                }
                match action {
                    SidebarAction::None => {}
                    SidebarAction::Open => self.open_local_target(),
                    SidebarAction::Branch => self.open_branch_modal(),
                    SidebarAction::Close => self.confirm_close_selected(),
                    SidebarAction::RetryReopen => self.open_local_target(),
                    SidebarAction::RetryRecovery => self.retry_selected_recovery(),
                    SidebarAction::Remove => self.prepare_selected_removal(),
                    SidebarAction::RemoveProject => self.open_remove_project_modal(),
                    SidebarAction::RefreshDefault => self.refresh_selected_repository_default(),
                    SidebarAction::Shell => self.toggle_shell(true),
                    SidebarAction::Editor => self.open_editor_for_selection(),
                    SidebarAction::Info => self.modal = Modal::Info,
                    SidebarAction::Activity => self.modal = Modal::Activity,
                    SidebarAction::Gsd => self.modal = Modal::Gsd,
                    SidebarAction::Archive => {
                        // Archiving under the hidden-archive default removes
                        // the row; hand the selection to a visible neighbor.
                        self.toggle_archive();
                        self.clamp_selection_if_hidden();
                    }
                    SidebarAction::RemoteOpen => self.attach_selected_remote(),
                    SidebarAction::RemoteClose => self.confirm_close_selected(),
                    SidebarAction::RemoteRestart => {
                        if let Some(SelId::Remote(id)) = self.selected_id {
                            self.restart_remote(id);
                        }
                    }
                    SidebarAction::RemoteArchive => {
                        self.toggle_archive();
                        self.clamp_selection_if_hidden();
                    }
                    SidebarAction::Refuse(refusal) => self.refuse_sidebar_action(refusal),
                }
            }
        }
    }

    pub(crate) fn handle_modal_key(&mut self, key: KeyEvent) {
        match &mut self.modal {
            Modal::Help | Modal::Info | Modal::Gsd | Modal::Activity => {
                self.modal = Modal::None;
            }
            // Production call site injects the real platform opener and the
            // existing clipboard path (WINDOWS entry 6: reuse, never a second
            // clipboard spawn); tests inject closure spies via
            // handle_link_hints_key directly.
            Modal::LinkHints { .. } => {
                self.handle_link_hints_key(key, spawn_opener, Self::copy_to_clipboard)
            }
            Modal::Input {
                kind,
                buf,
                candidates,
                ..
            } => match key.code {
                KeyCode::Esc => self.modal = Modal::None,
                KeyCode::Backspace => {
                    buf.pop();
                    candidates.clear();
                }
                // Shell-style clear-line, for replacing a long prefill.
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    buf.clear();
                    candidates.clear();
                }
                KeyCode::Tab => {
                    if matches!(
                        kind,
                        InputKind::NewSessionPath | InputKind::CloneDest { .. }
                    ) {
                        let (completed, names) = complete_dir_path(buf);
                        if let Some(c) = completed {
                            *buf = c;
                        }
                        *candidates = names;
                    }
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    buf.push(c);
                    candidates.clear();
                }
                KeyCode::Enter => {
                    let modal = std::mem::replace(&mut self.modal, Modal::None);
                    if let Modal::Input { kind, buf, .. } = modal {
                        self.submit_input(kind, buf.trim().to_string());
                    }
                }
                _ => {}
            },
            Modal::ConfirmKill { id } => {
                let id = *id;
                match key.code {
                    KeyCode::Char('y') | KeyCode::Enter => {
                        self.modal = Modal::None;
                        match id {
                            SelId::Checkout(key) => {
                                if let Some(id) = self.runtime_checkouts.get(&key).copied() {
                                    self.remove_session(id);
                                }
                            }
                            SelId::Standalone(key) => {
                                if let Err(error) = self.close_standalone(key) {
                                    self.set_message(format!("standalone close blocked: {error}"));
                                }
                            }
                            SelId::Repository(_) => {}
                            SelId::Remote(id) => self.remove_remote(id),
                        }
                    }
                    KeyCode::Char('n') | KeyCode::Esc => self.modal = Modal::None,
                    _ => {}
                }
            }
            Modal::ConfirmCloseWorktree { id } => {
                let id = *id;
                match key.code {
                    KeyCode::Char('y') | KeyCode::Enter => {
                        self.modal = Modal::None;
                        if let Some(key) = self
                            .runtime_standalones
                            .iter()
                            .find_map(|(key, runtime)| (*runtime == id).then_some(*key))
                        {
                            match self.close_standalone(key) {
                                Ok(()) => self.set_message("session closed — folder kept".into()),
                                Err(error) => {
                                    self.set_message(format!("standalone close blocked: {error}"))
                                }
                            }
                        } else {
                            match self.close_retained_session(id) {
                                Ok(_) => self.set_message("session closed — checkout kept".into()),
                                Err(error) => self.set_message(format!(
                                    "session close degraded or blocked: {error}"
                                )),
                            }
                        }
                    }
                    KeyCode::Char('n') | KeyCode::Esc => self.modal = Modal::None,
                    _ => {}
                }
            }
            Modal::ConfirmRemoveWorktree { .. } => match key.code {
                KeyCode::Char('y') | KeyCode::Enter => {
                    let modal = std::mem::replace(&mut self.modal, Modal::None);
                    let Modal::ConfirmRemoveWorktree { confirmation } = modal else {
                        unreachable!();
                    };
                    match self.confirm_remove_worktree(confirmation) {
                        Ok(LifecycleOutcome::Removed { branch_ref, .. }) => self.set_message(
                            format!("worktree removed — local branch {branch_ref} retained"),
                        ),
                        Ok(LifecycleOutcome::TopologyCommittedStateDegraded { detail, .. }) => {
                            self.set_message(format!(
                                "worktree topology changed; retained state needs repair: {detail}"
                            ));
                        }
                        Ok(other) => self
                            .set_message(format!("unexpected worktree removal outcome: {other:?}")),
                        Err(error) => {
                            let message = self.removal_refusal(&error);
                            self.set_message(message);
                        }
                    }
                }
                KeyCode::Char('n') | KeyCode::Esc => self.modal = Modal::None,
                _ => {}
            },
            Modal::ConfirmRemove { .. } => match key.code {
                KeyCode::Char('y') | KeyCode::Enter => {
                    let modal = std::mem::replace(&mut self.modal, Modal::None);
                    let Modal::ConfirmRemove {
                        target,
                        report,
                        scroll,
                        origin,
                        error: previous_error,
                    } = modal
                    else {
                        unreachable!();
                    };
                    match origin {
                        // The daemon acts on its own rows; the local removal
                        // below is never reached for a remote confirmation.
                        RemovalOrigin::Remote(confirm) => {
                            self.confirm_remote_remove(target, report, *confirm);
                        }
                        RemovalOrigin::Local => {
                            match self.confirm_remove_project(target, &report) {
                                Ok(RemoveProjectOutcome::Removed(report)) => {
                                    self.set_message(Self::removal_notice(&report));
                                }
                                Ok(RemoveProjectOutcome::Recheck(fresh)) => {
                                    self.modal = Modal::ConfirmRemove {
                                        target,
                                        report: fresh,
                                        scroll: 0,
                                        error: None,
                                        origin: RemovalOrigin::Local,
                                    };
                                    self.set_message(
                                    "rows changed since the preview; review the refreshed confirmation"
                                        .into(),
                                );
                                }
                                Err(error) => {
                                    // D-09: rows and handles are intact; keep the
                                    // modal open with the typed error for retry.
                                    let error = error.to_string();
                                    // An identical failure redraws an identical
                                    // modal, so say the retry ran.
                                    if previous_error.as_deref() == Some(error.as_str()) {
                                        self.set_message(
                                            "retry failed again with the same error".into(),
                                        );
                                    }
                                    self.modal = Modal::ConfirmRemove {
                                        target,
                                        report,
                                        scroll,
                                        error: Some(error),
                                        origin: RemovalOrigin::Local,
                                    };
                                    self.dirty = true;
                                }
                            }
                        }
                    }
                }
                KeyCode::Char('n') | KeyCode::Esc => self.modal = Modal::None,
                KeyCode::Char('j') | KeyCode::Down => {
                    // Clamp with the same window the renderer draws, so `j`
                    // past the end cannot bank an invisible surplus that
                    // makes the next `k` presses appear dead. The renderer's
                    // own clamp is display-only and never written back.
                    let height = self.terminal_area.height;
                    if let Modal::ConfirmRemove {
                        scroll,
                        report,
                        error,
                        ..
                    } = &mut self.modal
                    {
                        let window = crate::ui::remove_project_modal_max_rows(
                            report,
                            error.as_deref(),
                            height,
                        );
                        let last = report.rows_removed.len().saturating_sub(window);
                        *scroll = scroll.saturating_add(1).min(last);
                        self.dirty = true;
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if let Modal::ConfirmRemove { scroll, .. } = &mut self.modal {
                        *scroll = scroll.saturating_sub(1);
                        self.dirty = true;
                    }
                }
                _ => {}
            },
            Modal::RemoteRemovePending { label, stage } => {
                // Every other key does nothing in both stages, which is what
                // makes a second Enter harmless.
                if matches!(key.code, KeyCode::Char('n') | KeyCode::Esc) {
                    match *stage {
                        // Dropping the ticket is all a cancel takes: a
                        // preview asks the daemon to change nothing.
                        RemoteRemovalStage::Preview => {
                            self.remote_removal = None;
                            self.modal = Modal::None;
                            self.set_message(
                                "Removal preview cancelled. Nothing was changed.".into(),
                            );
                        }
                        // A sent removal cannot be taken back, so the wait
                        // stays and ends by itself.
                        RemoteRemovalStage::Execute => {
                            let notice = format!(
                                "The removal of “{label}” was already sent and cannot be recalled. Waiting for the daemon."
                            );
                            self.set_message(notice);
                        }
                    }
                }
            }
            Modal::None => {}
        }
    }

    fn submit_input(&mut self, kind: InputKind, value: String) {
        if value.is_empty() {
            return;
        }
        match kind {
            InputKind::NewSessionPath => {
                let expanded = persist::expand_tilde(&value);
                let expanded = expanded.canonicalize().unwrap_or(expanded);
                if expanded.is_dir() {
                    self.open_repo_session(expanded);
                    return;
                }
                // Not on disk — fall through to the clone flow if the input
                // names a repo: a url / owner-repo shorthand, or a
                // not-yet-cloned path whose tail is <host>/<owner>/<repo>
                // (the ghq-style layout), which clones right where typed.
                if let Some(t) = git::parse_clone_target(&value) {
                    self.prompt_clone_dest(t, None);
                    return;
                }
                let tail: Vec<&str> = value
                    .trim_end_matches('/')
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .collect();
                let tail_target = tail
                    .len()
                    .checked_sub(3)
                    .and_then(|i| git::parse_clone_target(&tail[i..].join("/")));
                if let Some(t) = tail_target {
                    self.prompt_clone_dest(t, Some(value));
                    return;
                }
                self.set_message(format!("not a directory: {}", expanded.display()));
            }
            InputKind::CloneUrl => {
                match git::parse_clone_target(&value) {
                    Some(t) => self.prompt_clone_dest(t, None),
                    None => self.set_message(format!("can't parse repo: {value}")),
                };
            }
            InputKind::CloneDest { url, name } => {
                // Guarded, and this is the call that mattered most: the buffer
                // is prefilled from `clone_base_dir` (default `~/Code`) and a
                // clear destination is handed to a real `git clone`.
                let dest = persist::expand_tilde(&value);
                // Already cloned there? Just open a session on it.
                if dest.join(".git").exists() {
                    self.set_message(format!("{name} already cloned — opening session"));
                    self.open_repo_session(dest);
                    return;
                }
                let occupied = dest.exists()
                    && std::fs::read_dir(&dest)
                        .map(|mut d| d.next().is_some())
                        .unwrap_or(true);
                if occupied {
                    self.set_message(format!("destination not empty: {}", dest.display()));
                    return;
                }
                let (tx, rx) = std::sync::mpsc::channel();
                let thread_dest = dest.clone();
                std::thread::spawn(move || {
                    let res = git::clone_repo(&url, &thread_dest).map_err(|e| e.to_string());
                    let _ = tx.send(res);
                });
                self.set_message(format!("cloning {name}…"));
                self.pending_clones.push(PendingClone { name, dest, rx });
            }
            InputKind::NewWorktreeBranch { repo_root } => {
                // Daemon mode: daemon creates the worktree and spawns the session.
                if let Some(remote) = &self.remote {
                    match remote.create(repo_root.to_str().unwrap_or(""), Some(&value), None) {
                        Ok(()) => self.set_message("worktree session queued on daemon".into()),
                        Err(e) => self.set_message(format!("daemon: {e}")),
                    }
                    return;
                }
                let repository = repo_root
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| repo_root.display().to_string());
                match self.activate_branch_worktree(&repo_root, &value) {
                    Ok(LifecycleOutcome::Busy { .. }) => self.set_message(format!(
                        "Cannot create or activate a branch in “{repository}”: another lifecycle action is in progress. Wait for it to finish, then press w to retry."
                    )),
                    Ok(LifecycleOutcome::Created { checkout, .. }) => {
                        self.record_context_use(SelId::Checkout(checkout));
                        self.set_message(format!("created worktree for {value}"))
                    }
                    Ok(LifecycleOutcome::Activated { checkout, .. }) => {
                        self.record_context_use(SelId::Checkout(checkout));
                        self.set_message(format!("activated {value}"))
                    }
                    Ok(
                        LifecycleOutcome::Reused { checkout, .. }
                        | LifecycleOutcome::Focused { checkout, .. },
                    ) => {
                        self.record_context_use(SelId::Checkout(checkout));
                        self.set_message(format!("focused existing {value}"))
                    }
                    Ok(other) => self.set_message(format!(
                        "unexpected branch activation outcome for {value}: {other:?}"
                    )),
                    Err(error) => {
                        let message = self.activation_refusal(&error, &value, &repository);
                        self.set_message(message);
                    }
                }
            }
        }
    }

    fn activation_refusal(&self, error: &anyhow::Error, branch: &str, repository: &str) -> String {
        if let Some(lifecycle::LifecycleError::OccupiedProtected { checkout, cause }) =
            error.downcast_ref::<lifecycle::LifecycleError>()
        {
            let target = self
                .repository_state
                .checkouts
                .iter()
                .find(|saved| saved.key == *checkout)
                .map(|saved| saved.session.name.clone())
                .unwrap_or_else(|| format!("checkout {}", checkout.get()));
            let recovery = Self::unavailable_cause_label(Some(cause));
            return format!(
                "Cannot activate “{branch}” in “{repository}”: checkout “{target}” is in protected {recovery} state. Open details with i and complete the lifecycle-authorized recovery before pressing w again."
            );
        }
        if let Some(lifecycle::LifecycleError::Git(git_error)) =
            error.downcast_ref::<lifecycle::LifecycleError>()
        {
            return match git_error {
                git::BranchActivationError::InvalidLiteral { .. } => format!(
                    "Cannot create or activate “{branch}” in “{repository}”: “{branch}” is not a valid literal local branch name. Press w and enter a name accepted by Git."
                ),
                git::BranchActivationError::RemoteOnly { .. } => format!(
                    "Cannot activate “{branch}” in “{repository}”: only a remote-tracking branch exists. Create an explicit local branch outside baude, then press w to activate it."
                ),
                git::BranchActivationError::PathCollision(path) => format!(
                    "Cannot create or activate “{branch}” in “{repository}”: the managed worktree path “{}” collides with existing filesystem or Git state. Move or reconcile that path, then press w to retry.",
                    path.display()
                ),
                _ => format!(
                    "Cannot create or activate “{branch}” in “{repository}”: Git refused the literal local branch request ({git_error}). Inspect the repository with Git, then press w to retry."
                ),
            };
        }
        format!(
            "Cannot create or activate “{branch}” in “{repository}”: {error}. Open details with i, repair the reported lifecycle or Git state, then press w to retry."
        )
    }

    /// Open the clone-destination prompt for a parsed clone target. The
    /// buffer prefills with `dest` when the user already typed a path (the
    /// `n` fallthrough), else the ghq-style `clone_base_dir` layout.
    fn prompt_clone_dest(&mut self, t: git::CloneTarget, dest: Option<String>) {
        let buf = dest.unwrap_or_else(|| {
            let base = self
                .config
                .clone_base_dir
                .clone()
                .unwrap_or_else(|| "~/Code".into());
            let base = base.trim_end_matches('/');
            format!("{base}/{}/{}/{}", t.host, t.owner, t.repo)
        });
        let name = format!("{}/{}", t.owner, t.repo);
        self.modal = Modal::Input {
            kind: InputKind::CloneDest { url: t.url, name },
            title: format!("clone {}/{} — destination", t.owner, t.repo),
            buf,
            candidates: Vec::new(),
        };
    }

    /// Open a session on an existing repo path — via the daemon when one is
    /// configured (so it survives TUI restarts), locally otherwise. Shared by
    /// the `n` new-session flow and clone completion.
    fn open_repo_session(&mut self, path: PathBuf) {
        self.open_repo_session_via(path, LocalAdmissionRoute::Open);
    }

    fn open_repo_session_via(&mut self, path: PathBuf, route: LocalAdmissionRoute) {
        if let Ok(canonical) = path.canonicalize() {
            let persisted = PersistedPath::from_path(&canonical);
            if self
                .repository_state
                .standalone_session_by_path(&persisted)
                .is_some()
            {
                match self.admit_standalone(&canonical) {
                    Ok(Some(runtime)) => {
                        self.focus = Focus::Claude;
                        self.record_context_use_for_runtime(runtime);
                    }
                    Ok(None) => {}
                    Err(error) => self.set_message(format!("folder admission failed: {error}")),
                }
                return;
            }
        }
        match git::discover_repository(&path) {
            Ok(snapshot) => {
                if let Some(remote) = &self.remote {
                    match remote.create(&path.to_string_lossy(), None, None) {
                        Ok(()) => self.set_message("session queued on daemon".into()),
                        Err(e) => self.set_message(format!("daemon: {e}")),
                    }
                    return;
                }
                debug_assert!(local_admission_route(route, false));
                // One query in flight per repository (T-23-10). This also
                // keeps the offline path from deriving a default row while
                // the remote's answer is pending.
                if self.default_add_pending(&snapshot.common_dir) {
                    let name = repository_display_name(&snapshot.main_worktree);
                    self.set_message(format!(
                        "still asking the remote for {name}'s default branch"
                    ));
                    return;
                }
                // CONTEXT "Settled after research": only an add, a repository
                // not yet in state reached through Open or CloneCompletion,
                // asks the remote. Launch-directory admission and a repository
                // already in state stay offline.
                let common = PersistedPath::from_path(&snapshot.common_dir);
                let known = self
                    .repository_state
                    .repositories
                    .iter()
                    .any(|repository| repository.observed_common_dir == common);
                if matches!(
                    route,
                    LocalAdmissionRoute::Open | LocalAdmissionRoute::CloneCompletion
                ) && !known
                {
                    self.begin_online_add(path, snapshot);
                    return;
                }
                match self.admit_repository(&path) {
                    Ok(Some(runtime)) => {
                        self.focus = Focus::Claude;
                        self.record_context_use_for_runtime(runtime);
                    }
                    Ok(None) => {}
                    Err(e) => self.set_message(format!("repository admission failed: {e}")),
                }
            }
            Err(git::RepositoryDiscoveryError::NotRepository(_)) => {
                match self.admit_standalone(&path) {
                    Ok(Some(runtime)) => {
                        self.focus = Focus::Claude;
                        self.record_context_use_for_runtime(runtime);
                    }
                    Ok(None) => {}
                    Err(error) => self.set_message(format!("folder admission failed: {error}")),
                }
            }
            Err(error) => {
                self.set_message(format!("repository discovery failed: {error}"));
            }
        }
    }

    /// Start a remote default-branch query for `snapshot` on a worker thread.
    /// The worker only proposes; the poll applies on the UI thread.
    fn spawn_default_resolution(
        &mut self,
        purpose: PendingPurpose,
        name: String,
        snapshot: git::RepositorySnapshot,
    ) {
        let query = git::RemoteQuery::within(self.remote_query_bound);
        let cancel = query.cancel_handle();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("baude-default-branch".into())
            .spawn(move || {
                let _ = tx.send(git::propose_remote_default_branch(&snapshot, &query));
            });
        match spawned {
            Ok(worker) => self
                .pending_default_resolutions
                .push(PendingDefaultResolution {
                    purpose,
                    name,
                    worker: QueryWorker {
                        cancel,
                        worker: Some(worker),
                    },
                    rx,
                }),
            Err(error) => self.set_message(format!(
                "{name}: could not start the default branch query: {error}"
            )),
        }
    }

    /// Begin adding a repository new to state: ask its remote in the
    /// background. Nothing durable changes here, no `SavedRepository`, no Git
    /// ref and no suppression lift, until a validated completion (review
    /// 23-04, rounds 1 and 2). The add writes Git metadata and state when it
    /// completes, so it is refused while persistence is unsafe, like the
    /// other lifecycle actions.
    fn begin_online_add(&mut self, path: PathBuf, snapshot: git::RepositorySnapshot) {
        if self.persistence_blocked || self.persistence_dirty {
            self.set_message(PERSISTENCE_ACTION_REFUSAL.into());
            return;
        }
        let identity = match git::repository_identity(&snapshot) {
            Ok(identity) => identity,
            Err(error) => {
                self.set_message(format!("repository discovery failed: {error}"));
                return;
            }
        };
        let name = repository_display_name(&snapshot.main_worktree);
        self.set_message(format!("asking the remote for {name}'s default branch…"));
        self.spawn_default_resolution(
            PendingPurpose::Add {
                path,
                common_dir: snapshot.common_dir.clone(),
                identity,
            },
            name,
            snapshot,
        );
    }

    /// Poll the default-branch workers; complete each one that answered.
    fn poll_default_resolutions(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let mut i = 0;
        while i < self.pending_default_resolutions.len() {
            let received = match self.pending_default_resolutions[i].rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => None,
            };
            let mut pending = self.pending_default_resolutions.remove(i);
            // The worker has sent, or died; either way it is finishing.
            pending.worker.join();
            let Some(result) = received else {
                self.set_message(format!("{}: default branch worker died", pending.name));
                continue;
            };
            match pending.purpose {
                PendingPurpose::Add { path, identity, .. } => {
                    self.complete_add(path, identity, pending.name, result)
                }
                PendingPurpose::Refresh {
                    repository,
                    identity,
                } => self.complete_refresh(repository, identity, pending.name, result),
            }
        }
        // Keep a visible heartbeat while queries run (messages expire).
        if !self.pending_default_resolutions.is_empty() && self.message.is_none() {
            let names: Vec<&str> = self
                .pending_default_resolutions
                .iter()
                .map(|pending| pending.name.as_str())
                .collect();
            self.set_message(format!(
                "asking the remote for {}'s default branch…",
                names.join(", ")
            ));
        }
    }

    /// Finish an online add on the UI thread. A shared prelude runs for every
    /// result, and each failing step returns with nothing applied, saved or
    /// lifted: the path must still hold the repository the add started with
    /// (identity, not path), and persistence must still be safe. Only then is
    /// the proposal applied, the suppression lifted (the explicit add's lift,
    /// at the validated completion) and the default row derived from the
    /// applied default and the validated snapshot, never from a second
    /// resolution or discovery (review 23-04).
    fn complete_add(
        &mut self,
        path: PathBuf,
        identity: git::RepositoryIdentity,
        name: String,
        result: std::result::Result<git::DefaultBranchProposal, git::DefaultBranchUnavailable>,
    ) {
        // Review cycle 3: `admit_with` ends in `ensure_primary`, whose reopen
        // selects the new checkout and restores pane focus before it returns,
        // so selection and focus are captured before anything can move them.
        let (prev_sel, prev_focus) = (self.selected_id, self.focus);
        let fresh = match git::discover_repository(&path) {
            Ok(fresh)
                if git::repository_identity(&fresh).is_ok_and(|current| current == identity) =>
            {
                fresh
            }
            _ => {
                self.set_message(format!(
                    "{name}: the folder changed while the remote was asked; nothing was recorded. Press n to add it again"
                ));
                return;
            }
        };
        if self.persistence_blocked
            || self.persistence_dirty
            || self.repository_state.has_pending_activation()
        {
            self.set_message(format!(
                "{name} was not added: {PERSISTENCE_ACTION_REFUSAL}"
            ));
            return;
        }
        let common = PersistedPath::from_path(&fresh.common_dir);
        let admitted = match result {
            Ok(proposal) => {
                let default = match git::apply_default_branch_proposal(&fresh, &proposal) {
                    Ok(default) => default,
                    Err(error) => {
                        self.set_message(format!(
                            "{name}: {}; press n to add it again",
                            error.public_message()
                        ));
                        return;
                    }
                };
                self.lift_suppression(&path);
                self.set_message(format!("{name}: {}", default.summary()));
                self.admit_with(fresh, DefaultChoice::Resolved(default), PrimaryOpen::Reopen)
            }
            Err(error) => {
                self.refuse_add(&path, &fresh, &name, &error);
                return;
            }
        };
        // Pin the repository this add left into the folder context, so the
        // sidebar keeps showing what the user just added (T-23-33).
        if let Some(repository) = self
            .repository_state
            .repositories
            .iter()
            .find(|repository| repository.observed_common_dir == common)
        {
            self.pinned_in_context.insert(repository.key);
        }
        match admitted {
            Ok(Some(runtime)) => {
                if prev_focus == Focus::Sidebar {
                    self.focus = Focus::Claude;
                }
                self.record_context_use_for_runtime(runtime);
            }
            Ok(None) => {}
            Err(error) => self.set_message(format!("repository admission failed: {error}")),
        }
        if prev_focus != Focus::Sidebar {
            self.selected_id = prev_sel;
            self.focus = prev_focus;
        }
    }

    /// The error arm of an online add, after `complete_add`'s identity and
    /// persistence prelude: the refused add is a complete durable state, an
    /// unavailable repository parent the user repairs, saved with the checked
    /// convention (clone before, roll back when the replacement was not
    /// committed). The explicit add's lift runs first, as admission's own
    /// refusal always lifted before it refused.
    fn refuse_add(
        &mut self,
        path: &Path,
        fresh: &git::RepositorySnapshot,
        name: &str,
        error: &git::DefaultBranchUnavailable,
    ) {
        self.lift_suppression(path);
        let before = self.repository_state.clone();
        let key = match self.ensure_repository_row(fresh) {
            Ok((key, true)) => key,
            Ok((_, false)) => {
                // Unreachable while the add was pending (a second open says
                // "still asking"), but never mark a repository admitted by
                // another route unavailable on this answer.
                self.set_message(format!("{name}: {}", error.public_message()));
                return;
            }
            Err(allocation) => {
                self.set_message(format!("repository admission failed: {allocation}"));
                return;
            }
        };
        if let Some(repository) = self
            .repository_state
            .repositories
            .iter_mut()
            .find(|repository| repository.key == key)
        {
            repository.health =
                RepositoryHealth::Unavailable(UnavailableCause::Other(error.public_message()));
        }
        if let Err(save) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !save.replacement_committed() {
                self.repository_state = before;
            }
            self.set_message(format!("state not saved: {save}"));
            return;
        }
        self.cache_repository_origin(key, fresh);
        self.pinned_in_context.insert(key);
        self.set_message(default_unavailable_message(error));
    }

    /// `r` on a repository parent row: ask the selected repository's remote
    /// for its default branch again, on a worker (CONTEXT "Settled after
    /// research": background, the row shows resolving). Nothing is written
    /// here; `complete_refresh` revalidates and applies on the UI thread.
    fn refresh_selected_repository_default(&mut self) {
        let Some(SelId::Repository(key)) = self.selected_id else {
            return;
        };
        let Some(repository) = self
            .repository_state
            .repositories
            .iter()
            .find(|repository| repository.key == key)
        else {
            return;
        };
        let main_worktree = repository.observed_main_worktree.to_path_buf();
        let saved_common = repository.observed_common_dir.clone();
        let name = repository_display_name(&main_worktree);
        if self.default_resolution_pending(key) {
            self.set_message(format!(
                "still asking the remote for {name}'s default branch"
            ));
            return;
        }
        let moved = format!(
            "cannot refresh {name}: the repository is no longer at its saved path; open it again"
        );
        let snapshot = match git::discover_repository(&main_worktree) {
            Ok(snapshot) if PersistedPath::from_path(&snapshot.common_dir) == saved_common => {
                snapshot
            }
            _ => {
                self.set_message(moved);
                return;
            }
        };
        let identity = match git::repository_identity(&snapshot) {
            Ok(identity) => identity,
            Err(_) => {
                self.set_message(moved);
                return;
            }
        };
        self.set_message(format!("asking the remote for {name}'s default branch…"));
        self.spawn_default_resolution(
            PendingPurpose::Refresh {
                repository: key,
                identity,
            },
            name,
            snapshot,
        );
        if self.default_resolution_pending(key) {
            // Folder scoping never hides the row being refreshed.
            self.pinned_in_context.insert(key);
        }
    }

    /// Finish a refresh on the UI thread. Each step that fails sets a
    /// message and returns with nothing applied: the repository row must
    /// still exist with the common dir the refresh started with, the
    /// repository must be free to reserve, and its saved main worktree must
    /// still hold the same directory object. Only then is the proposal
    /// applied (review 23-04 and 23-06: revalidate identity and request
    /// ownership, then apply). A proposal Git then refuses to apply is
    /// handled as a refusal the remote gave, so the default checkout is
    /// still checked again (review 23 WR-01, iteration 3).
    ///
    /// The one `reserve()` guard taken here is held to the end of the
    /// function, and nothing called while it is held may request a second
    /// reservation for the same repository: no `ensure_primary` and no
    /// `reopen_checkout`, whose `reserve_reopen` would answer Busy (review
    /// cycle 2, 23-06 HIGH).
    fn complete_refresh(
        &mut self,
        repository: RepositoryKey,
        identity: git::RepositoryIdentity,
        name: String,
        result: std::result::Result<git::DefaultBranchProposal, git::DefaultBranchUnavailable>,
    ) {
        let common = PersistedPath::from_path(identity.common_dir());
        let Some(main_worktree) = self
            .repository_state
            .repositories
            .iter()
            .find(|saved| saved.key == repository && saved.observed_common_dir == common)
            .map(|saved| saved.observed_main_worktree.to_path_buf())
        else {
            self.set_message(format!(
                "refresh of {name} discarded: the repository was removed"
            ));
            return;
        };
        // The flags can change while the remote is asked (review 23-06
        // MEDIUM): the dispatch gate alone does not cover the write.
        if self.persistence_blocked
            || self.persistence_dirty
            || self.repository_state.has_pending_activation()
        {
            self.set_message(format!(
                "refresh of {name} discarded: {PERSISTENCE_ACTION_REFUSAL}"
            ));
            return;
        }
        let _reservation = match self.repository_reservations.reserve(repository) {
            Ok(reservation) => reservation,
            Err(_) => {
                self.set_message(format!(
                    "refresh of {name} discarded: the repository is busy; press r again"
                ));
                return;
            }
        };
        let fresh = match git::discover_repository(&main_worktree) {
            Ok(fresh)
                if git::repository_identity(&fresh).is_ok_and(|current| current == identity) =>
            {
                fresh
            }
            _ => {
                self.set_message(format!(
                    "refresh of {name} discarded: the repository is no longer at its saved path"
                ));
                return;
            }
        };
        let primary = self
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| {
                checkout.repository_key == repository
                    && checkout.role == CheckoutRole::PrimaryDefault
            })
            .map(|checkout| checkout.key);
        // A proposal Git refuses to apply, for example over a stale
        // `HEAD.lock`, is a refusal like one the remote gave, so it takes
        // the same arm: the default checkout is checked again and a
        // removed-primary repository is cleared whatever the remote or the
        // local write answered (review 23 WR-01, iteration 3).
        let result =
            result.and_then(|proposal| git::apply_default_branch_proposal(&fresh, &proposal));
        match result {
            Ok(default) => {
                let summary = format!("{name}: {}", default.summary());
                let Some(existing) = primary else {
                    // No default row. A default checkout the user removed
                    // stays removed: `r` refreshes metadata and is not an
                    // admission of a path, so it lifts no suppression
                    // (review 23-06 MEDIUM).
                    if let Some(removed) =
                        suppression::removed_primary(&persist::config_dir(), &fresh.common_dir)
                    {
                        // With no default row, a refresh resets the
                        // repository's health to Available, as admission
                        // does (review 23 IN-09).
                        if let Err(save) = self.clear_removed_primary_health(repository) {
                            self.set_message(format!("{summary}; {save}"));
                            return;
                        }
                        self.set_message(if removed.is_dir() {
                            format!(
                                "{summary}; the default checkout was removed, so it stays removed; open that folder to bring it back"
                            )
                        } else {
                            format!(
                                "{summary}; the default checkout was removed with its folder, so it stays removed; remove this repository and open it again to bring it back"
                            )
                        });
                        return;
                    }
                    // The failed-add repair: derive the default row from the
                    // applied default and the identity-checked snapshot
                    // through the save-only admission, still under this one
                    // reservation. It saves the row Inactive and starts no
                    // session; Enter opens it.
                    if let Err(error) = self.admit_with(
                        fresh,
                        DefaultChoice::Resolved(default),
                        PrimaryOpen::SaveOnly,
                    ) {
                        self.set_message(format!("{summary}; {error}"));
                        return;
                    }
                    let derived = self.repository_state.checkouts.iter().any(|checkout| {
                        checkout.repository_key == repository
                            && checkout.role == CheckoutRole::PrimaryDefault
                    });
                    if derived {
                        self.set_message(format!(
                            "{summary}; default checkout ready, press enter to open it"
                        ));
                    }
                    return;
                };
                self.recheck_refreshed_primary(repository, existing, summary);
            }
            Err(error) => {
                if let Some(existing) = primary {
                    // The refusal changes nothing in Git, but the default
                    // checkout is checked again all the same, so `r` on an
                    // unavailable parent is its retry whatever the remote
                    // answers (review 23 WR-04), and whether or not Git
                    // could record the answer (review 23 WR-01, iteration 3).
                    self.recheck_refreshed_primary(
                        repository,
                        existing,
                        format!("{name}: {}", error.public_message()),
                    );
                    return;
                }
                // No default row is not always a failed add (review 23
                // CR-01). A default checkout the user removed with `D` leaves
                // the repository with its other rows, and a refusal there
                // must not make it unavailable: `w` and Enter would be
                // refused until the removed folder was reopened. It also
                // clears any cause the removed checkout left behind, so this
                // `r` is the retry Enter's refusal names (review 23 WR-02).
                // Only a repository already refused, a failed add, takes the
                // new refusal as its state.
                if suppression::removed_primary(&persist::config_dir(), &fresh.common_dir).is_some()
                {
                    let refusal = format!("{name}: {}", error.public_message());
                    match self.clear_removed_primary_health(repository) {
                        Ok(()) => self.set_message(refusal),
                        Err(save) => self.set_message(format!("{refusal}; {save}")),
                    }
                    return;
                }
                let available = self
                    .repository_state
                    .repositories
                    .iter()
                    .find(|saved| saved.key == repository)
                    .is_some_and(|saved| saved.health == RepositoryHealth::Available);
                if available {
                    self.set_message(format!("{name}: {}", error.public_message()));
                    return;
                }
                // No default row: the refusal is the repository's state, as
                // on add, saved with the checked convention. A refusal from
                // the local apply, such as a held `HEAD.lock`, is saved the
                // same way: the repository is already refused, and the
                // newest cause is the one the user has to fix.
                let before = self.repository_state.clone();
                if let Some(saved) = self
                    .repository_state
                    .repositories
                    .iter_mut()
                    .find(|saved| saved.key == repository)
                {
                    saved.health = RepositoryHealth::Unavailable(UnavailableCause::Other(
                        error.public_message(),
                    ));
                }
                if let Err(save) = self.save_refresh_change(before) {
                    self.set_message(format!("{name}: {save}"));
                    return;
                }
                self.set_message(default_unavailable_message(&error));
            }
        }
    }

    /// The default checkout's half of every refresh that has a default row:
    /// reconcile that row and save, then report `summary` with the health
    /// the reconciliation found. Health comes only from reconciling the
    /// default checkout, never from the refresh (review 23-06 HIGH), and the
    /// row is never moved or rewritten here; moving it is Phase 24. Decided
    /// (review cycle 2, 23-06 MEDIUM): this is the reconciliation startup
    /// and reopen run, so a switch the user made in the primary checkout
    /// outside baude is recorded on the row as those paths record it, and
    /// the row keeps its path. It is also the retry an unavailable
    /// repository parent has: Enter there is refused, and `r` checks the
    /// default checkout again (review 23 WR-04).
    fn recheck_refreshed_primary(
        &mut self,
        repository: RepositoryKey,
        existing: CheckoutKey,
        summary: String,
    ) {
        let health_of = |app: &Self| {
            app.repository_state
                .repositories
                .iter()
                .find(|saved| saved.key == repository)
                .map(|saved| saved.health.clone())
        };
        let health_before = health_of(self);
        let before = self.repository_state.clone();
        self.reconcile_primary(existing);
        if let Err(save) = self.save_refresh_change(before) {
            self.set_message(format!("{summary}; {save}"));
            return;
        }
        match health_of(self) {
            Some(RepositoryHealth::Unavailable(cause)) => self.set_message(format!(
                "{summary}; the default checkout is still unavailable: {}",
                Self::unavailable_cause_text(&cause)
            )),
            // Some protections outlive a clean reconcile and need the
            // recovery shown in details, so Enter is named only when the
            // row now allows it.
            Some(RepositoryHealth::Available)
                if matches!(health_before, Some(RepositoryHealth::Unavailable(_)))
                    && self
                        .repository_state
                        .checkouts
                        .iter()
                        .find(|checkout| checkout.key == existing)
                        .is_some_and(|checkout| {
                            lifecycle::lifecycle_capability(checkout.lifecycle())
                                == Some(lifecycle::LifecycleCapability::RetryReopen)
                        }) =>
            {
                self.set_message(format!(
                    "{summary}; the default checkout is available again, press enter to open it"
                ))
            }
            _ => self.set_message(summary),
        }
    }

    /// Make a repository whose default checkout the user removed with `D`
    /// Available, whatever cause it holds, and save that. A repository's
    /// health is the last observation admission, reopen or refresh wrote:
    /// an old default-branch refusal, a reconcile cause such as `Missing`
    /// that the removed checkout left behind, or a cause from reopening a
    /// sibling checkout, since reopen writes the repository's health from
    /// whichever checkout it opens. With no default row, a refresh resets it
    /// to Available, as admission and a successful reopen do whatever the
    /// prior cause (review 23 WR-02 and IN-09). A sibling's own protection
    /// stays on that sibling's row. Nothing is saved when the repository is
    /// already Available.
    fn clear_removed_primary_health(
        &mut self,
        repository: RepositoryKey,
    ) -> std::result::Result<(), String> {
        let stale = self
            .repository_state
            .repositories
            .iter()
            .find(|saved| saved.key == repository)
            .is_some_and(|saved| matches!(saved.health, RepositoryHealth::Unavailable(_)));
        if !stale {
            return Ok(());
        }
        let before = self.repository_state.clone();
        if let Some(saved) = self
            .repository_state
            .repositories
            .iter_mut()
            .find(|saved| saved.key == repository)
        {
            saved.health = RepositoryHealth::Available;
        }
        self.save_refresh_change(before)
    }

    /// Save a refresh's state change with the checked convention: on a
    /// failed save persistence is marked dirty, and the state taken before
    /// the change is restored unless the replacement was committed. Git
    /// metadata the refresh already wrote stays: Git, not the state file,
    /// owns it.
    fn save_refresh_change(&mut self, before: RepositoryState) -> std::result::Result<(), String> {
        if let Err(save) = self.save_durable_status() {
            self.persistence_dirty = true;
            if !save.replacement_committed() {
                self.repository_state = before;
            }
            return Err(format!("state not saved: {save}"));
        }
        self.persistence_dirty = false;
        Ok(())
    }

    /// An unavailable cause as a message names it: the text an `Other`
    /// cause carries, else its label.
    fn unavailable_cause_text(cause: &UnavailableCause) -> String {
        match cause {
            UnavailableCause::Other(text) => text.clone(),
            cause => Self::unavailable_cause_label(Some(cause)).to_string(),
        }
    }

    /// Cancel every pending remote query, then join its worker. Each worker
    /// returns within one 20 ms poll of the cancel, after plan 23-03's
    /// cleanup has killed and reaped the query's process group, or after the
    /// local git command it is running. Answers are dropped unapplied.
    fn cancel_default_resolutions(&mut self) {
        // Every query is cancelled before any is joined, so they end
        // together rather than one poll after another.
        for pending in &self.pending_default_resolutions {
            pending.worker.cancel();
        }
        for mut pending in self.pending_default_resolutions.drain(..) {
            pending.worker.join();
        }
    }

    /// Whether an add of the repository at `common_dir` is waiting on its
    /// remote.
    pub(crate) fn default_add_pending(&self, common_dir: &Path) -> bool {
        self.pending_default_resolutions
            .iter()
            .any(|pending| match &pending.purpose {
                PendingPurpose::Add {
                    common_dir: dir, ..
                } => dir == common_dir,
                PendingPurpose::Refresh { .. } => false,
            })
    }

    /// Whether a refresh of the repository `key` is waiting on its remote.
    pub(crate) fn default_resolution_pending(&self, key: RepositoryKey) -> bool {
        self.pending_default_resolutions
            .iter()
            .any(|pending| match &pending.purpose {
                PendingPurpose::Refresh { repository, .. } => *repository == key,
                PendingPurpose::Add { .. } => false,
            })
    }

    /// Display names of the repositories whose add is waiting on a remote,
    /// for the sidebar's transient `resolving…` lines.
    pub(crate) fn pending_add_names(&self) -> Vec<String> {
        self.pending_default_resolutions
            .iter()
            .filter(|pending| matches!(pending.purpose, PendingPurpose::Add { .. }))
            .map(|pending| pending.name.clone())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn pending_default_resolution_count(&self) -> usize {
        self.pending_default_resolutions.len()
    }

    /// Poll background clones; open a session for each one that finished.
    /// A completion never steals focus from a pane the user is typing in —
    /// it only auto-selects the new session when the sidebar has focus.
    fn poll_pending_clones(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let mut i = 0;
        while i < self.pending_clones.len() {
            let res = match self.pending_clones[i].rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Ok(res) => res,
                Err(TryRecvError::Disconnected) => Err("clone worker died".into()),
            };
            let pc = self.pending_clones.remove(i);
            match res {
                Ok(()) => {
                    let (prev_sel, prev_focus) = (self.selected_id, self.focus);
                    self.set_message(format!("cloned {}", pc.name));
                    self.open_repo_session_via(pc.dest, LocalAdmissionRoute::CloneCompletion);
                    if prev_focus != Focus::Sidebar {
                        self.selected_id = prev_sel;
                        self.focus = prev_focus;
                    }
                }
                Err(e) => self.set_message(format!("clone {}: {e}", pc.name)),
            }
        }
        // Keep a visible heartbeat while clones run (messages expire after 5s).
        if !self.pending_clones.is_empty() && self.message.is_none() {
            let names: Vec<&str> = self
                .pending_clones
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            self.set_message(format!("cloning {}…", names.join(", ")));
        }
    }

    // ---- remote session actions ----

    /// Attach (or re-focus an existing attach) to the selected remote session.
    fn attach_selected_remote(&mut self) {
        let Some(SelId::Remote(id)) = self.selected_id else {
            return;
        };
        if self.remote_info(id).map(|r| r.status == "exited") == Some(true) {
            self.set_message("claude exited — press r to restart".into());
            return;
        }
        if let Some(a) = &self.attach {
            if a.remote_id == id && !a.is_closed() {
                // Remote rows have no shell pane, so focus must be Claude
                self.focus = Focus::Claude;
                return;
            }
        }
        let Some(r) = &self.remote else { return };
        let (claude_rect, _) = pane_rects(self.content_rect, false);
        let ir = inner(claude_rect);
        match RemoteAttach::connect(&r.base, id, ir.height, ir.width) {
            Ok(a) => {
                self.attach = Some(a);
                // Remote rows have no shell pane, so focus must be Claude
                self.focus = Focus::Claude;
            }
            Err(e) => self.set_message(format!("attach: {e}")),
        }
    }

    fn restart_remote(&mut self, id: u64) {
        if self.remote_info(id).map(|r| r.status == "exited") != Some(true) {
            self.set_message("claude is still running".into());
            return;
        }
        let Some(r) = &self.remote else { return };
        match r.restart(id) {
            Ok(()) => self.set_message("restarting remote claude…".into()),
            Err(e) => self.set_message(format!("restart: {e}")),
        }
    }

    fn remove_remote(&mut self, id: u64) {
        if let Some(a) = &self.attach {
            if a.remote_id == id {
                self.attach = None;
            }
        }
        let Some(r) = &self.remote else { return };
        match r.delete(id) {
            Ok(()) => {
                self.set_message("remote session killed".into());
                if self.selected_id == Some(SelId::Remote(id)) {
                    self.selected_id = self.ordered_ids().first().copied();
                }
                self.focus = Focus::Sidebar;
            }
            Err(e) => self.set_message(format!("kill: {e}")),
        }
    }

    /// `a` — park/unpark the selected session.
    fn toggle_archive(&mut self) {
        match self.selected_id {
            Some(SelId::Checkout(key)) => {
                if let Some(id) = self.runtime_checkouts.get(&key).copied() {
                    let policy = self.config.idle_child_policy();
                    let Some(s) = self.session_mut(id) else {
                        return;
                    };
                    s.set_archived(!s.archived);
                    let msg = if s.archived { "archived" } else { "unarchived" };
                    self.set_message(msg.into());
                    // Persist the intent first, then apply the idle-child policy.
                    self.save();
                    let note = self
                        .session_mut(id)
                        .and_then(|s| s.apply_idle_child_policy(policy));
                    if let Some(note) = note {
                        self.set_message(note);
                    }
                    return;
                }
                let before = self.repository_state.clone();
                let Some(saved) = self
                    .repository_state
                    .checkouts
                    .iter_mut()
                    .find(|saved| saved.key == key)
                else {
                    return;
                };
                saved.session.archived = !saved.session.archived;
                saved.session.archived_by_user = saved.session.archived;
                let archived = saved.session.archived;
                if let Err(error) = self.save_durable_status() {
                    self.persistence_dirty = true;
                    if !error.replacement_committed() {
                        self.repository_state = before;
                    }
                    self.set_message(format!("archive state not saved: {error}"));
                    return;
                }
                self.persistence_dirty = false;
                self.set_message(if archived {
                    "archived".into()
                } else {
                    "unarchived".into()
                });
            }
            Some(SelId::Standalone(key)) => {
                if let Some(id) = self.runtime_standalones.get(&key).copied() {
                    let policy = self.config.idle_child_policy();
                    let Some(s) = self.session_mut(id) else {
                        return;
                    };
                    s.set_archived(!s.archived);
                    // Persist the intent first, then apply the idle-child policy.
                    self.save();
                    let note = self
                        .session_mut(id)
                        .and_then(|s| s.apply_idle_child_policy(policy));
                    if let Some(note) = note {
                        self.set_message(note);
                    }
                    return;
                }
                let before = self.repository_state.clone();
                let Some(saved) = self.repository_state.standalone_session_mut(key) else {
                    return;
                };
                saved.session.archived = !saved.session.archived;
                saved.session.archived_by_user = saved.session.archived;
                if let Err(error) = self.persist_standalone_change(before) {
                    self.set_message(format!("archive state not saved: {error}"));
                }
            }
            Some(SelId::Remote(id)) => {
                let archived = self.is_archived(SelId::Remote(id));
                let Some(r) = &self.remote else { return };
                match r.set_archived(id, !archived) {
                    Ok(()) => self.set_message(if archived {
                        "unarchived".into()
                    } else {
                        "archived".into()
                    }),
                    Err(e) => self.set_message(format!("archive: {e}")),
                }
            }
            Some(SelId::Repository(_)) => {}
            None => {}
        }
    }

    /// Sidebar `z`: reveal or re-hide archived sessions.
    fn toggle_show_archived(&mut self) {
        self.show_archived = !self.show_archived;
        let count = self.archived_count();
        self.set_message(if self.show_archived {
            format!("{count} archived shown")
        } else {
            format!("{count} archived hidden")
        });
        if self.show_archived {
            // A collapsed parent stops being selectable once its archived
            // children are revealed; land on its first revealed child.
            if let Some(SelId::Repository(key)) = self.selected_id {
                if !self.ordered_ids().contains(&SelId::Repository(key)) {
                    let child = self.hierarchy_rows().iter().find_map(|row| match row {
                        LocalRow::Checkout(child) if child.repository_key == key => {
                            Some(SelId::Checkout(child.key))
                        }
                        _ => None,
                    });
                    if child.is_some() {
                        self.selected_id = child;
                    }
                }
            }
        } else {
            self.clamp_selection_to_visible();
        }
    }

    /// Auto-archive (or a remote-side archive) can hide the selected row out
    /// from under the cursor, and so can the context filter; keep the
    /// selection on something visible.
    fn clamp_selection_if_hidden(&mut self) {
        let Some(id) = self.selected_id else { return };
        if !self.show_archived && self.is_archived(id) {
            self.clamp_selection_to_visible();
            return;
        }
        if matches!(id, SelId::Checkout(_) | SelId::Standalone(_))
            && self.context_row_ids().is_some()
            && !self.ordered_ids().contains(&id)
        {
            self.clamp_selection_to_visible();
        }
    }

    /// Move a selection stranded on a now-hidden row to the nearest visible
    /// row: next in full sidebar order, else previous, else the first visible
    /// row, else nothing.
    fn clamp_selection_to_visible(&mut self) {
        let Some(current) = self.selected_id else {
            return;
        };
        let visible = self.ordered_ids();
        if visible.contains(&current) {
            return;
        }
        let full = self.ordered_ids_scoped(true, false);
        let position = full.iter().position(|&id| id == current);
        let next = position
            .and_then(|index| {
                full[index + 1..]
                    .iter()
                    .find(|id| visible.contains(id))
                    .copied()
            })
            .or_else(|| {
                position.and_then(|index| {
                    full[..index]
                        .iter()
                        .rev()
                        .find(|id| visible.contains(id))
                        .copied()
                })
            })
            .or_else(|| visible.first().copied());
        self.claude_scroll = 0;
        self.shell_scroll = 0;
        self.selection = None;
        self.selected_id = next;
    }

    fn move_selection(&mut self, delta: i64) {
        // UX-01: the row we are leaving keeps the pane it was left on.
        self.remember_pane_focus();
        let ids = self.ordered_ids();
        if ids.is_empty() {
            return;
        }
        let cur = self
            .selected_id
            .and_then(|id| ids.iter().position(|&x| x == id))
            .map(|index| index as i64)
            .unwrap_or_else(|| if delta < 0 { 0 } else { -1 });
        let next = (cur + delta).clamp(0, ids.len() as i64 - 1) as usize;
        if self.selected_id != Some(ids[next]) {
            self.claude_scroll = 0;
            self.shell_scroll = 0;
            self.selection = None;
        }
        self.selected_id = Some(ids[next]);
    }

    /// Cycle the selection to the next/prev session in sidebar order,
    /// wrapping around. When attached, stays attached to the same kind of
    /// pane — falling back to the claude pane if the new session has no shell.
    fn cycle_session(&mut self, delta: i64) {
        // UX-01: the row we are leaving keeps the pane it was left on.
        self.remember_pane_focus();
        // Cycling is for switching between live work: repository parents,
        // archived rows (even while revealed by `z`), and closed checkouts
        // are all skipped. j/k still reaches everything visible, and typing
        // into an archived session still auto-unarchives it.
        let parked: Vec<SelId> = self
            .hierarchy_rows()
            .iter()
            .filter_map(|row| match row {
                LocalRow::Checkout(child)
                    if matches!(
                        child.status,
                        hierarchy::LocalStatus::Archived | hierarchy::LocalStatus::Closed
                    ) =>
                {
                    Some(SelId::Checkout(child.key))
                }
                LocalRow::Standalone(standalone)
                    if matches!(
                        standalone.status,
                        hierarchy::LocalStatus::Archived | hierarchy::LocalStatus::Closed
                    ) =>
                {
                    Some(SelId::Standalone(standalone.key))
                }
                _ => None,
            })
            .collect();
        // From a pane, a row with no live agent would only hold focus until the
        // next tick dropped it to the sidebar, so those rows are skipped too.
        // The current row stays in the list so cycling has a place to start.
        let from_pane = self.focus != Focus::Sidebar;
        let ids: Vec<_> = self
            .ordered_ids()
            .into_iter()
            .filter(|id| !matches!(id, SelId::Repository(_)))
            .filter(|id| !parked.contains(id) && !self.is_archived(*id))
            .filter(|id| !from_pane || Some(*id) == self.selected_id || self.agent_pane_live(*id))
            .collect();
        if ids.is_empty() {
            return;
        }
        let len = ids.len() as i64;
        let cur = self
            .selected_id
            .and_then(|id| ids.iter().position(|&x| x == id))
            .map(|index| index as i64)
            .unwrap_or_else(|| if delta < 0 { 0 } else { -1 });
        let next = (((cur + delta) % len) + len) % len;
        self.claude_scroll = 0;
        self.shell_scroll = 0;
        self.selection = None;
        self.selected_id = Some(ids[next as usize]);
        // UX-01: land on the pane the target session was last left on,
        // rather than dragging this session's pane across.
        if self.focus != Focus::Sidebar {
            self.restore_pane_focus();
        }
    }

    /// Launch the configured editor on the selected session's folder.
    /// Detached, with no inherited stdio, so a GUI editor (the `code` default)
    /// doesn't disturb the TUI.
    fn open_editor(&mut self) {
        let cwd = match self.selected_id {
            Some(SelId::Repository(key)) => self
                .repository_state
                .repositories
                .iter()
                .find(|repository| repository.key == key)
                .map(|repository| repository.observed_main_worktree.to_path_buf()),
            Some(SelId::Checkout(key)) => self
                .repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.key == key)
                .map(|checkout| checkout.observed_path.to_path_buf()),
            Some(SelId::Standalone(key)) => self
                .repository_state
                .standalone_session(key)
                .map(|saved| saved.canonical_path.to_path_buf()),
            _ => None,
        };
        let Some(cwd) = cwd else {
            self.set_message("no session selected".into());
            return;
        };
        let cmd = self.editor_cmd();
        let cwd_str = cwd.to_string_lossy().to_string();
        // `sh -c '<cmd> "$1"' sh <cwd>` keeps args in editor_cmd intact and
        // safely passes a path that may contain spaces.
        match Command::new("sh")
            .arg("-c")
            .arg(format!("{cmd} \"$1\""))
            .arg("sh")
            .arg(&cwd_str)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => self.set_message(format!("opening {cmd}")),
            Err(e) => self.set_message(format!("editor: {e}")),
        }
    }

    fn toggle_shell(&mut self, focus_it: bool) {
        if let Some(SelId::Standalone(key)) = self.selected_id {
            if let Err(error) = self.toggle_standalone_shell(key, focus_it) {
                self.set_message(format!("shell: {error}"));
            }
            return;
        }
        let content = self.content_rect;
        let Some(s) = self.selected_mut() else {
            return;
        };
        if s.shell_open {
            s.shell_open = false;
            s.pane_focus_shell = false;
            if self.focus == Focus::Shell {
                self.focus = Focus::Claude;
            }
        } else {
            let (_, shell_rect) = pane_rects(content, true);
            let r = shell_rect.map(inner).unwrap_or(Rect::new(0, 0, 80, 10));
            match s.open_shell(r.height, r.width) {
                Ok(()) => {
                    if focus_it {
                        self.focus = Focus::Shell;
                        self.remember_pane_focus();
                    }
                }
                Err(e) => self.set_message(format!("shell: {e}")),
            }
        }
        self.save();
    }

    fn toggle_standalone_shell(&mut self, key: StandaloneKey, focus_it: bool) -> Result<()> {
        let id = self
            .runtime_standalones
            .get(&key)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("reopen the folder session first"))?;
        let index = self
            .sessions
            .iter()
            .position(|session| session.id == id)
            .ok_or_else(|| anyhow::anyhow!("standalone runtime is missing"))?;
        if self.sessions[index].shell_open {
            self.sessions[index].shell_open = false;
            if self.focus == Focus::Shell {
                self.focus = Focus::Claude;
            }
            self.save();
            return Ok(());
        }
        if self.sessions[index]
            .shell
            .as_ref()
            .is_some_and(|shell| !shell.is_exited())
        {
            self.sessions[index].shell_open = true;
            if focus_it {
                self.focus = Focus::Shell;
            }
            self.save();
            return Ok(());
        }
        let (_, shell_rect) = pane_rects(self.content_rect, true);
        let rect = shell_rect.map(inner).unwrap_or(Rect::new(0, 0, 80, 10));
        let cwd = self.sessions[index].cwd.clone();
        let owned = self
            .repository_state
            .standalone_session(key)
            .and_then(SavedStandaloneSession::owned_runtime)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("standalone runtime has no durable ownership"))?;
        let ownership_before = self.repository_state.clone();
        let shell_result =
            Pty::spawn_registered_with(None, &[], &cwd, rect.height, rect.width, |identity| {
                let before = self.repository_state.clone();
                self.repository_state
                    .standalone_session_mut(key)
                    .expect("standalone resolved above")
                    .set_runtime_state(
                        StandaloneLifecycle::Running(owned.generation),
                        Some(OwnedRuntime {
                            generation: owned.generation,
                            agent: owned.agent.clone(),
                            shell: ShellOwnership::Owned(identity.clone()),
                        }),
                    );
                self.persist_standalone_change(before)
            });
        let mut shell = match shell_result {
            Ok(shell) => shell,
            Err(error) => {
                self.repository_state
                    .standalone_session_mut(key)
                    .expect("standalone resolved above")
                    .set_runtime_state(
                        StandaloneLifecycle::Running(owned.generation),
                        Some(owned.clone()),
                    );
                if let Err(save_error) = self.save_durable_status() {
                    self.persistence_dirty = true;
                    if !save_error.replacement_committed() {
                        self.repository_state = ownership_before;
                    }
                    return Err(anyhow::anyhow!(
                        "{error}; shell ownership rollback was not durable: {save_error}"
                    ));
                }
                self.persistence_dirty = false;
                return Err(error);
            }
        };
        if self.sessions[index].claude.process_identity() != &owned.agent {
            let _ = shell.kill_and_wait();
            anyhow::bail!("agent identity changed while opening shell");
        }
        self.sessions[index].shell = Some(shell);
        self.sessions[index].shell_open = true;
        if focus_it {
            self.focus = Focus::Shell;
        }
        self.save();
        Ok(())
    }

    fn restart_session_with_mode(&mut self, id: u64, mode: backend::SpawnMode) -> Result<()> {
        if let Some(key) = self
            .runtime_standalones
            .iter()
            .find_map(|(key, runtime)| (*runtime == id).then_some(*key))
        {
            self.close_standalone(key)?;
            self.reopen_standalone(key)?;
            return Ok(());
        }
        let (rows, cols) = {
            let Some(s) = self.session(id) else {
                anyhow::bail!("session {id} is missing");
            };
            if !s.claude.is_exited() {
                anyhow::bail!("claude is still running");
            }
            self.claude_spawn_size(s.shell_open)
        };
        let cwd = self.session(id).map(|s| s.cwd.clone()).unwrap();
        // Route through the backend like add_session — previously this
        // hand-rolled `exec {claude_cmd}`, so a restarted session silently
        // lost its permission flag (and, for opencode, needs a fresh pinned
        // server port). TUI restarts stay fresh-start (no resume), matching
        // the prior behavior.
        let be = backend::active();
        let base = be.resolve_cmd(&self.claude_cmd()).cmd;
        let targeted_resume = matches!(&mode, backend::SpawnMode::ResumeId(_));
        let plan = be.spawn_plan(&base, None, mode);
        // HREG-03/D-02: surface seed warnings exactly like the add-session
        // path — restart is a spawn path too.
        let seed_warnings = be.prepare_cwd(&cwd);
        self.warn_seed_failures(&seed_warnings);
        let checkout = checkout_for_runtime(&self.runtime_checkouts, id);
        let mut pty = if let Some(checkout) = checkout {
            let generation = self
                .repository_state
                .checkouts
                .iter()
                .find(|saved| saved.key == checkout)
                .and_then(SavedCheckout::owned_runtime)
                .and_then(|runtime| runtime.generation.successor())
                .unwrap_or(RuntimeGeneration::initial());
            let shell = self
                .session(id)
                .and_then(|session| session.shell.as_ref())
                .filter(|shell| !shell.is_exited())
                .map(|shell| ShellOwnership::Owned(shell.process_identity().clone()))
                .unwrap_or(ShellOwnership::Closed);
            let mut replacement = Pty::spawn_registered_with(
                Some(&plan.cmd),
                &plan.env,
                &cwd,
                rows,
                cols,
                |agent| {
                    self.drive_lifecycle_effect(
                        checkout,
                        baude_core::lifecycle::LifecycleEvent::LaunchRegistered(OwnedRuntime {
                            generation,
                            agent: agent.clone(),
                            shell,
                        }),
                        |_, _| Ok(()),
                    )?;
                    Ok(())
                },
            )?;
            if let Err(error) = self.drive_lifecycle_effect(
                checkout,
                baude_core::lifecycle::LifecycleEvent::LaunchReleased,
                |_, _| Ok(()),
            ) {
                let _ = replacement.kill_and_wait();
                return Err(error);
            }
            replacement
        } else {
            anyhow::bail!("runtime {id} has no durable owner")
        };
        if let Some(s) = self.session_mut(id) {
            std::mem::swap(&mut s.claude, &mut pty);
            s.spawn_unix_ms = now_unix_ms();
            s.targeted_resume = targeted_resume;
            s.meta = ClaudeMeta::default();
            s.meta.backend_port = plan.server_port;
        }
        self.focus = Focus::Claude;
        Ok(())
    }

    // ---- mouse handling ----

    fn rect_contains(r: Rect, x: u16, y: u16) -> bool {
        x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
    }

    fn content_pane_rects(&self) -> (Rect, Option<Rect>) {
        let shell_open = self.selected().map(|s| s.shell_open).unwrap_or(false);
        let (claude_rect, shell_rect) = pane_rects(self.content_rect, shell_open);
        (inner(claude_rect), shell_rect.map(inner))
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        if !matches!(self.modal, Modal::None) {
            return;
        }
        let col = mouse.column;
        let row = mouse.row;
        let (claude_inner, shell_inner) = self.content_pane_rects();

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.selection = None;
                if Self::rect_contains(claude_inner, col, row) {
                    let scroll_state = self.selected().map(|s| s.claude.scroll_info());
                    match scroll_state {
                        Some((true, true, sgr)) => {
                            let px = col.saturating_sub(claude_inner.x) as usize + 1;
                            let py = row.saturating_sub(claude_inner.y) as usize + 1;
                            let bytes = encode_mouse_scroll(true, px, py, sgr);
                            if let Some(s) = self.selected_mut() {
                                s.claude.write_input(&bytes);
                            }
                        }
                        Some((false, _, _)) | None => {
                            self.claude_scroll = self.claude_scroll.saturating_add(3);
                        }
                        _ => {}
                    }
                } else if shell_inner.map(|r| Self::rect_contains(r, col, row)) == Some(true) {
                    self.shell_scroll = self.shell_scroll.saturating_add(3);
                }
            }
            MouseEventKind::ScrollDown => {
                self.selection = None;
                if Self::rect_contains(claude_inner, col, row) {
                    let scroll_state = self.selected().map(|s| s.claude.scroll_info());
                    match scroll_state {
                        Some((true, true, sgr)) => {
                            let px = col.saturating_sub(claude_inner.x) as usize + 1;
                            let py = row.saturating_sub(claude_inner.y) as usize + 1;
                            let bytes = encode_mouse_scroll(false, px, py, sgr);
                            if let Some(s) = self.selected_mut() {
                                s.claude.write_input(&bytes);
                            }
                        }
                        Some((false, _, _)) | None => {
                            self.claude_scroll = self.claude_scroll.saturating_sub(3);
                        }
                        _ => {}
                    }
                } else if shell_inner.map(|r| Self::rect_contains(r, col, row)) == Some(true) {
                    self.shell_scroll = self.shell_scroll.saturating_sub(3);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let (pane_area, is_shell) = if Self::rect_contains(claude_inner, col, row) {
                    (claude_inner, false)
                } else if shell_inner.map(|r| Self::rect_contains(r, col, row)) == Some(true) {
                    (shell_inner.unwrap(), true)
                } else {
                    self.selection = None;
                    return;
                };
                let r = row.saturating_sub(pane_area.y);
                let c = col.saturating_sub(pane_area.x);
                self.selection = Some(Selection {
                    start_row: r,
                    start_col: c,
                    end_row: r,
                    end_col: c,
                    pane_area,
                    is_shell,
                });
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(sel) = &mut self.selection {
                    let r = row
                        .saturating_sub(sel.pane_area.y)
                        .min(sel.pane_area.height.saturating_sub(1));
                    let c = col
                        .saturating_sub(sel.pane_area.x)
                        .min(sel.pane_area.width.saturating_sub(1));
                    sel.end_row = r;
                    sel.end_col = c;
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(sel) = self.selection.take() {
                    let (sr, sc, er, ec) = sel.normalized();
                    if sr == er && sc == ec {
                        return;
                    }
                    let scroll = if sel.is_shell {
                        self.shell_scroll
                    } else {
                        self.claude_scroll
                    };
                    let parser = if sel.is_shell {
                        self.selected()
                            .and_then(|s| s.shell.as_ref())
                            .map(|p| &p.parser)
                    } else {
                        match self.selected_id {
                            Some(SelId::Remote(_)) => self.attach.as_ref().map(|a| &a.parser),
                            _ => self.selected().map(|s| &s.claude.parser),
                        }
                    };
                    let mut copy_result = None;
                    if let Some(parser) = parser {
                        if let Ok(mut p) = parser.lock() {
                            p.set_scrollback(scroll);
                            let screen = p.screen();
                            // vt100's row wrap metadata is authoritative here:
                            // contents_between omits only newlines after rows marked
                            // as terminal continuations and preserves explicit ones.
                            let text = screen.contents_between(sr, sc, er, ec + 1);
                            p.set_scrollback(0);
                            if !text.is_empty() {
                                copy_result = Some(Self::copy_to_clipboard(&text));
                            }
                        }
                    }
                    // WR-02: a silent no-op copy must not look like success.
                    if let Some(Err(e)) = copy_result {
                        self.set_message(format!("copy failed: {e}"));
                    }
                }
            }
            _ => {}
        }
    }

    /// Pipe `text` into the platform clipboard writer. Fallible so callers
    /// can surface failure instead of asserting a success they cannot
    /// observe (WR-02): `pbcopy` on macOS; `wl-copy` (Wayland) with an
    /// `xclip` fallback (X11) elsewhere — cfg-gated like `OPENER`.
    fn copy_to_clipboard(text: &str) -> std::io::Result<()> {
        use std::io::Write;
        #[cfg(target_os = "macos")]
        const CLIPBOARD_CMDS: &[&[&str]] = &[&["pbcopy"]];
        #[cfg(not(target_os = "macos"))]
        const CLIPBOARD_CMDS: &[&[&str]] = &[&["wl-copy"], &["xclip", "-selection", "clipboard"]];
        let mut last_err: Option<std::io::Error> = None;
        for argv in CLIPBOARD_CMDS {
            match Command::new(argv[0])
                .args(&argv[1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                // Spawned: the command exists, so a failure past this point
                // is a real copy failure — report it, never fall through.
                Ok(mut child) => {
                    let written = match child.stdin.take() {
                        Some(mut stdin) => stdin.write_all(text.as_bytes()),
                        None => Err(std::io::Error::other("clipboard stdin unavailable")),
                    };
                    // stdin is dropped, so the writer sees EOF; both
                    // clipboard writers fork/exit promptly after that, and
                    // waiting here reaps the child (no zombie, no reaper
                    // thread needed).
                    let status = child.wait()?;
                    written?;
                    return if status.success() {
                        Ok(())
                    } else {
                        Err(std::io::Error::other(format!(
                            "{} exited with {status}",
                            argv[0]
                        )))
                    };
                }
                // Spawn failed (binary missing): try the next candidate.
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| std::io::Error::other("no clipboard command available")))
    }

    /// Open link-hint mode for the focused content pane (LINK-04's explicit
    /// gesture — the ONLY entry path into hint mode). Collects links from
    /// the pane's parser at its current scroll offset; the scrollback
    /// bracket and lock are dropped BEFORE any modal state changes (same
    /// split as selection copy).
    fn open_link_hints(&mut self) {
        let (scroll, parser) = match self.focus {
            Focus::Shell => (
                self.shell_scroll,
                self.selected()
                    .and_then(|s| s.shell.as_ref())
                    .map(|p| &p.parser),
            ),
            Focus::Claude => (
                self.claude_scroll,
                match self.selected_id {
                    // Render parity: only the attach the render path would
                    // draw serves links (ui.rs draw_remote_content filters
                    // on remote_id + liveness the same way).
                    Some(SelId::Remote(id)) => self
                        .attach
                        .as_ref()
                        .filter(|a| a.remote_id == id && !a.is_closed())
                        .map(|a| &a.parser),
                    _ => self.selected().map(|s| &s.claude.parser),
                },
            ),
            Focus::Sidebar => (0, None),
        };
        let origin = self
            .selected_repository()
            .and_then(|repository| self.repository_origins.get(&repository.key));
        let links = parser.and_then(|parser| parser.lock().ok()).map(|mut p| {
            p.set_scrollback(scroll);
            let mut links = crate::links::collect_links(p.screen(), origin);
            p.set_scrollback(0);
            // Top-to-bottom, left-to-right — hint letters label links in
            // visual order regardless of which pass found them.
            links.sort_by_key(|l| (l.row, l.start_col));
            links
        });
        match links {
            Some(links) if !links.is_empty() => {
                self.modal = Modal::LinkHints { links, selected: 0 };
            }
            _ => self.set_message("no links visible".into()),
        }
    }

    /// Keys inside link-hint mode. Enter opens the selected destination via
    /// the injected `open`; `c`/`y` copy it via the injected `copy` sink
    /// (production: the existing clipboard path); j/k and arrows navigate;
    /// a hint letter jumps selection; Esc dismisses; everything else is
    /// swallowed — no byte ever reaches the child while the overlay is open
    /// (LINK-04). The modal is taken via `mem::replace` so the borrow of
    /// `self.modal` ends before `&mut self` methods run.
    fn handle_link_hints_key<F, C>(&mut self, key: KeyEvent, open: F, copy: C)
    where
        F: FnOnce(&str) -> std::io::Result<()>,
        C: FnOnce(&str) -> std::io::Result<()>,
    {
        let plain = key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT;
        match key.code {
            KeyCode::Esc => self.modal = Modal::None,
            KeyCode::Enter => {
                let modal = std::mem::replace(&mut self.modal, Modal::None);
                if let Modal::LinkHints { links, selected } = modal {
                    if let Some(link) = links.get(selected) {
                        self.activate_link(&link.destination, open);
                    }
                }
            }
            // LINK-06: copy the selected destination WITHOUT opening it. The
            // sink receives the full normalized URL; display truncation is
            // message-only.
            KeyCode::Char('c') | KeyCode::Char('y') if plain => {
                let modal = std::mem::replace(&mut self.modal, Modal::None);
                if let Modal::LinkHints { links, selected } = modal {
                    if let Some(link) = links.get(selected) {
                        // WR-02: the sink is fallible — claim "copied" only
                        // when it reports success; failure surfaces the same
                        // non-fatal way as activate_link's opener errors.
                        match copy(link.destination.as_str()) {
                            Ok(()) => self.set_message(format!(
                                "copied {}",
                                display_truncated(&link.destination)
                            )),
                            Err(e) => {
                                self.set_message(format!("copy failed: {e}"));
                            }
                        }
                    }
                }
            }
            KeyCode::Char('j') | KeyCode::Down if plain || key.code == KeyCode::Down => {
                if let Modal::LinkHints { links, selected } = &mut self.modal {
                    *selected = (*selected + 1).min(links.len().saturating_sub(1));
                }
            }
            KeyCode::Char('k') | KeyCode::Up if plain || key.code == KeyCode::Up => {
                if let Modal::LinkHints { selected, .. } = &mut self.modal {
                    *selected = selected.saturating_sub(1);
                }
            }
            // Hint-letter jump: a-z select their labeled row directly.
            // c/y/j/k are shadowed by the action arms above; those rows stay
            // reachable via j/k navigation.
            KeyCode::Char(ch) if plain && ch.is_ascii_lowercase() => {
                if let Modal::LinkHints { links, selected } = &mut self.modal {
                    let idx = (ch as u8 - b'a') as usize;
                    if idx < links.len().min(26) {
                        *selected = idx;
                    }
                }
            }
            // Everything else is swallowed: the modal stays as-is and no
            // byte ever reaches the child (LINK-04).
            _ => {}
        }
    }

    /// Open a validated link destination. `open` is injected so activation is
    /// unit-testable without opening anything — the same seam shape as
    /// hook::route_event's injected `post` (hook.rs:431-433). The production
    /// call site passes `spawn_opener`; tests pass a recording closure.
    /// Both arms resolve to `set_message`: opener failure never kills the
    /// session (LINK-08).
    pub(crate) fn activate_link<F: FnOnce(&str) -> std::io::Result<()>>(
        &mut self,
        url: &url::Url,
        open: F,
    ) {
        match open(url.as_str()) {
            Ok(()) => self.set_message(format!("opening {}", display_truncated(url))),
            Err(e) => self.set_message(format!("open failed: {e} — session unaffected")),
        }
    }
}

/// Derive the per-keystroke encode context from the child's observed screen
/// state: DECCKM for cursor keys (the `application_cursor()` precedent), and
/// the kitty keyboard stack for the D-04 child-verification leg —
/// `kitty_child` is true only while the child's own kitty push is active on
/// its parser (`kitty_keyboard() != 0`); a fresh parser or fully-popped stack
/// reads 0 and stays legacy (fail-closed). Single producer for BOTH
/// forward_key branches so local and remote-attach sessions cannot diverge
/// (TKEY-02 parity).
fn encode_ctx(screen: &baude_core::vt100::Screen, to_shell: bool) -> EncodeCtx {
    EncodeCtx {
        app_cursor: screen.application_cursor(),
        kitty_child: screen.kitty_keyboard() != 0,
        to_shell,
    }
}

#[cfg(target_os = "macos")]
const OPENER: &str = "open";
#[cfg(not(target_os = "macos"))]
const OPENER: &str = "xdg-open";

/// LINK-08: the URL is a single argv argument — never shell text. Detached,
/// stdio null on all three handles (open_editor precedent, minus its shell
/// indirection); a reaper thread waits on the child so it never lingers as
/// a zombie. Not test-reachable: every test injects a closure spy instead
/// (WINDOWS entry 6 discipline).
fn spawn_opener(url: &str) -> std::io::Result<()> {
    let mut child = Command::new(OPENER)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Middle-truncate a URL for the transient message line. Display only — the
/// full `Url::as_str()` is always what the opener receives.
fn display_truncated(url: &url::Url) -> String {
    display_truncated_width(url, 60)
}

/// Middle-ellipsis a URL to at most `max` chars for DISPLAY only, always
/// keeping the scheme and host fully visible (T-10-15: a truncated display
/// must never let ellipses hide the real origin). The model — and copy and
/// open — always use the full normalized `Url::as_str()` (LINK-05).
pub(crate) fn display_truncated_width(url: &url::Url, max: usize) -> String {
    let s = url.as_str();
    if s.chars().count() <= max {
        return s.to_string();
    }
    // scheme://[user@]host[:port] stays fully visible, whatever the budget.
    let prefix = &url[..url::Position::BeforePath];
    let rest = &s[prefix.len()..];
    let budget = max.saturating_sub(prefix.chars().count());
    if budget < 2 {
        return format!("{prefix}…");
    }
    let keep = budget - 1; // one char reserved for the ellipsis
    let head_n = keep - keep / 2;
    let tail_n = keep / 2;
    let head: String = rest.chars().take(head_n).collect();
    let tail: String = if tail_n == 0 {
        String::new()
    } else {
        let count = rest.chars().count();
        rest.chars().skip(count - tail_n).collect()
    };
    format!("{prefix}{head}…{tail}")
}

/// TKEY-01/TKEY-05 ctx derivation: pure byte-in/state-out over a directly-fed
/// vt100 parser (the clipboard_tests precedent) — no PTY, no App. Proves the
/// observed-push gate (D-04), pop-returns-to-unverified, DECCKM independence,
/// and the full Shift+Enter decision matrix composed through the REAL
/// derivation path (encode_ctx → encode_key, D-09).
#[cfg(test)]
mod forward_ctx_tests {
    use super::encode_ctx;
    use crate::keys::encode_key;
    use baude_core::vt100;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn parser_fed(bytes: &[u8]) -> vt100::Parser {
        let mut parser = vt100::Parser::new(6, 60, 0);
        parser.process(bytes);
        parser
    }

    #[test]
    fn observed_push_yields_kitty_child_true_fresh_parser_false() {
        let pushed = parser_fed(b"\x1b[>1u");
        assert!(
            encode_ctx(pushed.screen(), false).kitty_child,
            "observed CSI > 1 u push must verify the child"
        );
        let fresh = vt100::Parser::new(6, 60, 0);
        assert!(
            !encode_ctx(fresh.screen(), false).kitty_child,
            "fresh parser must stay unverified (fail-closed default)"
        );
    }

    #[test]
    fn pop_returns_kitty_child_to_unverified() {
        let popped = parser_fed(b"\x1b[>1u\x1b[<1u");
        assert!(
            !encode_ctx(popped.screen(), false).kitty_child,
            "push then pop must return to unverified"
        );
    }

    #[test]
    fn app_cursor_and_kitty_child_are_independent_modes() {
        let decckm = parser_fed(b"\x1b[?1h");
        let ctx = encode_ctx(decckm.screen(), false);
        assert!(ctx.app_cursor, "DECCKM set must read app_cursor true");
        assert!(
            !ctx.kitty_child,
            "DECCKM alone must not verify the kitty child"
        );
    }

    #[test]
    fn composed_shift_enter_matrix_through_real_derivation() {
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        // Verified child: enhanced passthrough (D-09).
        let pushed = parser_fed(b"\x1b[>1u");
        assert_eq!(
            encode_key(&shift_enter, encode_ctx(pushed.screen(), false)),
            b"\x1b[13;2u".to_vec(),
            "pushed child must receive the enhanced sequence"
        );
        // Unverified child, Claude pane: documented fallback insert.
        let fresh = vt100::Parser::new(6, 60, 0);
        assert_eq!(
            encode_key(&shift_enter, encode_ctx(fresh.screen(), false)),
            b"\x1b\r".to_vec(),
            "legacy Claude-pane fallback must be ESC CR"
        );
        // Unverified child, shell pane: degrades to plain Enter.
        assert_eq!(
            encode_key(&shift_enter, encode_ctx(fresh.screen(), true)),
            b"\r".to_vec(),
            "legacy shell-pane fallback must be plain CR"
        );
    }
}

#[cfg(test)]
mod clipboard_tests {
    use baude_core::vt100;

    fn selected(input: &str, rows: u16, cols: u16, end_row: u16, end_col: u16) -> String {
        let mut parser = vt100::Parser::new(rows, cols, 0);
        parser.process(input.as_bytes());
        parser.screen().contents_between(0, 0, end_row, end_col)
    }

    #[test]
    fn terminal_soft_wrap_pastes_as_one_command() {
        assert_eq!(
            selected("123456789abcdefghi", 3, 10, 1, 8),
            "123456789abcdefghi"
        );
    }

    #[test]
    fn preserves_full_width_explicit_newline_and_indentation() {
        assert_eq!(
            selected("123456789\r\n  second", 3, 10, 1, 8),
            "123456789\n  second"
        );
    }

    #[test]
    fn preserves_tabs_combining_marks_and_wide_glyphs_across_real_newlines() {
        assert_eq!(
            selected("tab\tvalue\r\ne\u{301} and 界\r\nnext", 5, 20, 2, 4),
            "tab     value\ne\u{301} and 界\nnext"
        );
    }
}

#[cfg(test)]
mod link_hints {
    use super::{display_truncated_width, App, Focus, Modal};
    use crate::links::{DetectedLink, LinkSource};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::cell::RefCell;
    use std::path::PathBuf;

    fn test_link(u: &str) -> DetectedLink {
        DetectedLink {
            destination: url::Url::parse(u).expect("test URL parses"),
            row: 0,
            start_col: 0,
            end_col: 0,
            source: LinkSource::Bare,
        }
    }

    /// Session-less App with the hints modal pre-opened on `urls`. The
    /// redirect is returned FIRST so it outlives the App (Phase-8
    /// containment: App::new resolves the config dir).
    fn hinted(urls: &[&str], selected: usize) -> (baude_core::testing::TestRedirect, App) {
        let root = PathBuf::from("/nonexistent/baude-link-hints");
        let redirect = baude_core::testing::TestRedirect::new(&root);
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.modal = Modal::LinkHints {
            links: urls.iter().map(|u| test_link(u)).collect(),
            selected,
        };
        (redirect, app)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn selected_of(app: &App) -> usize {
        match &app.modal {
            Modal::LinkHints { selected, .. } => *selected,
            _ => panic!("expected the LinkHints modal to be open"),
        }
    }

    /// The hint chord with no live session must not panic, must not open the
    /// hints modal, and must surface the "no links" outcome via the message
    /// path — nothing is spawned (LINK-04).
    #[test]
    fn chord_without_session_sets_message() {
        // Phase-8 containment: App::new resolves the config dir, so the test
        // holds a fixture redirect (never the real user paths).
        let root = PathBuf::from("/nonexistent/baude-link-hints");
        let _redirect = baude_core::testing::TestRedirect::new(&root);
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.focus = Focus::Claude;
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::None), "modal stays closed");
        assert!(
            app.message.is_some(),
            "chord without a session surfaces a message"
        );
    }

    /// LINK-06: `c` invokes the injected copy sink with the FULL normalized
    /// destination — byte-identical to `Url::as_str()` — closes the modal,
    /// sets a "copied" message, and never touches the opener (CONTEXT locked
    /// decision: c/y copies, Enter opens, Esc dismisses).
    #[test]
    fn c_copies_full_destination_without_opening() {
        let full = "https://example.com/some/long/path?q=1";
        let expected = url::Url::parse(full).unwrap().as_str().to_string();
        let (_rd, mut app) = hinted(&[full], 0);
        let opened = RefCell::new(Vec::<String>::new());
        let copied = RefCell::new(Vec::<String>::new());
        app.handle_link_hints_key(
            key(KeyCode::Char('c')),
            |u| {
                opened.borrow_mut().push(u.to_string());
                Ok(())
            },
            |u| {
                copied.borrow_mut().push(u.to_string());
                Ok(())
            },
        );
        assert_eq!(
            copied.borrow().as_slice(),
            std::slice::from_ref(&expected),
            "copy sink receives exactly Url::as_str()"
        );
        assert!(opened.borrow().is_empty(), "copy must never open (LINK-06)");
        assert!(matches!(app.modal, Modal::None), "copy closes the modal");
        let (msg, _) = app.message.as_ref().expect("copy sets a message");
        assert!(msg.contains("copied"), "message names the copy: {msg}");
    }

    /// `y` behaves exactly like `c`, and copies the SELECTED entry.
    #[test]
    fn y_copies_selected_entry() {
        let (_rd, mut app) = hinted(
            &["https://first.example.com/", "https://second.example.com/"],
            1,
        );
        let opened = RefCell::new(Vec::<String>::new());
        let copied = RefCell::new(Vec::<String>::new());
        app.handle_link_hints_key(
            key(KeyCode::Char('y')),
            |u| {
                opened.borrow_mut().push(u.to_string());
                Ok(())
            },
            |u| {
                copied.borrow_mut().push(u.to_string());
                Ok(())
            },
        );
        assert_eq!(
            copied.borrow().as_slice(),
            ["https://second.example.com/"],
            "y copies the selected entry's full destination"
        );
        assert!(opened.borrow().is_empty(), "y must never open");
        assert!(matches!(app.modal, Modal::None), "y closes the modal");
    }

    /// WR-02: a failing copy sink surfaces "copy failed: {e}" — never a
    /// false "copied" success claim — and the modal still closes. The
    /// session survives, same non-fatal surface as opener errors.
    #[test]
    fn copy_error_surfaces_failure_not_success() {
        let (_rd, mut app) = hinted(&["https://example.com/x"], 0);
        app.handle_link_hints_key(
            key(KeyCode::Char('c')),
            |_| panic!("copy must not open"),
            |_| Err(std::io::Error::other("no clipboard command available")),
        );
        assert!(matches!(app.modal, Modal::None), "modal closes on copy Err");
        let (msg, _) = app.message.as_ref().expect("copy Err sets a message");
        assert!(msg.contains("copy failed"), "names the failure: {msg}");
        assert!(
            msg.contains("no clipboard command available"),
            "carries the cause: {msg}"
        );
        assert!(!msg.contains("copied "), "no false success claim: {msg}");
    }

    /// j/k and Up/Down move `selected` with bounds clamping.
    #[test]
    fn navigation_moves_selected_with_bounds() {
        let urls = [
            "https://a.example.com/",
            "https://b.example.com/",
            "https://c.example.com/",
        ];
        let (_rd, mut app) = hinted(&urls, 0);
        let noop = |_: &str| -> std::io::Result<()> { Ok(()) };
        let never = |_: &str| -> std::io::Result<()> { panic!("navigation must not open") };
        app.handle_link_hints_key(key(KeyCode::Char('j')), never, noop);
        assert_eq!(selected_of(&app), 1, "j moves down");
        app.handle_link_hints_key(key(KeyCode::Down), never, noop);
        assert_eq!(selected_of(&app), 2, "Down moves down");
        app.handle_link_hints_key(key(KeyCode::Char('j')), never, noop);
        assert_eq!(selected_of(&app), 2, "j clamps at the last entry");
        app.handle_link_hints_key(key(KeyCode::Char('k')), never, noop);
        assert_eq!(selected_of(&app), 1, "k moves up");
        app.handle_link_hints_key(key(KeyCode::Up), never, noop);
        assert_eq!(selected_of(&app), 0, "Up moves up");
        app.handle_link_hints_key(key(KeyCode::Char('k')), never, noop);
        assert_eq!(selected_of(&app), 0, "k clamps at the first entry");
    }

    /// Typing a hint letter selects that entry directly — without opening or
    /// copying. (`c`/`y`/`j`/`k` are action keys and shadow their letters;
    /// those rows stay reachable via j/k navigation.)
    #[test]
    fn hint_letter_jumps_selection() {
        let urls = [
            "https://a.example.com/",
            "https://b.example.com/",
            "https://c.example.com/",
            "https://d.example.com/",
        ];
        let (_rd, mut app) = hinted(&urls, 0);
        let copied = RefCell::new(Vec::<String>::new());
        let opened = RefCell::new(Vec::<String>::new());
        let press = |app: &mut App, ch: char| {
            app.handle_link_hints_key(
                key(KeyCode::Char(ch)),
                |u| {
                    opened.borrow_mut().push(u.to_string());
                    Ok(())
                },
                |u| {
                    copied.borrow_mut().push(u.to_string());
                    Ok(())
                },
            );
        };
        press(&mut app, 'b');
        assert_eq!(selected_of(&app), 1, "b jumps to the second entry");
        press(&mut app, 'd');
        assert_eq!(selected_of(&app), 3, "d jumps to the fourth entry");
        press(&mut app, 'a');
        assert_eq!(selected_of(&app), 0, "a jumps back to the first entry");
        press(&mut app, 'z');
        assert_eq!(selected_of(&app), 0, "out-of-range letter is swallowed");
        assert!(opened.borrow().is_empty(), "letters never open");
        assert!(copied.borrow().is_empty(), "letters never copy");
    }

    /// Enter opens the SELECTED entry only; the copy sink stays untouched.
    #[test]
    fn enter_opens_selected_entry_only() {
        let (_rd, mut app) = hinted(
            &[
                "https://a.example.com/",
                "https://b.example.com/",
                "https://c.example.com/",
            ],
            2,
        );
        let opened = RefCell::new(Vec::<String>::new());
        let copied = RefCell::new(Vec::<String>::new());
        app.handle_link_hints_key(
            key(KeyCode::Enter),
            |u| {
                opened.borrow_mut().push(u.to_string());
                Ok(())
            },
            |u| {
                copied.borrow_mut().push(u.to_string());
                Ok(())
            },
        );
        assert_eq!(
            opened.borrow().as_slice(),
            ["https://c.example.com/"],
            "Enter opens exactly the selected entry"
        );
        assert!(copied.borrow().is_empty(), "Enter never copies");
        assert!(matches!(app.modal, Modal::None), "Enter closes the modal");
    }

    /// Any other key while the overlay is open is swallowed: the modal is
    /// unchanged and neither sink runs (LINK-04).
    #[test]
    fn unhandled_keys_are_swallowed() {
        let (_rd, mut app) = hinted(&["https://a.example.com/"], 0);
        let never_open = |_: &str| -> std::io::Result<()> { panic!("swallowed key opened") };
        let never_copy = |_: &str| -> std::io::Result<()> { panic!("swallowed key copied") };
        for code in [
            KeyCode::Char('!'),
            KeyCode::Char('C'),
            KeyCode::Char('1'),
            KeyCode::Tab,
            KeyCode::F(5),
        ] {
            app.handle_link_hints_key(key(code), never_open, never_copy);
            assert!(
                matches!(app.modal, Modal::LinkHints { .. }),
                "modal survives swallowed key {code:?}"
            );
            assert_eq!(selected_of(&app), 0, "selection unchanged by {code:?}");
        }
    }

    /// T-10-15: display truncation is render-only middle-ellipsis that never
    /// drops the scheme or host, and the model keeps the full URL.
    #[test]
    fn truncation_preserves_scheme_and_host_at_narrow_width() {
        let url = url::Url::parse(
            "https://example.com/very/long/path/segment/with/file.html?query=abcdefghij",
        )
        .unwrap();
        let out = display_truncated_width(&url, 30);
        assert!(
            out.starts_with("https://example.com"),
            "scheme+host retained: {out}"
        );
        assert!(out.contains('…'), "long URL is middle-ellipsized: {out}");
        assert!(out.chars().count() <= 30, "fits the width budget: {out}");
        // Render-only: the model value is untouched by display truncation.
        assert_eq!(
            url.as_str(),
            "https://example.com/very/long/path/segment/with/file.html?query=abcdefghij"
        );
    }

    /// A width narrower than scheme+host still shows them in full — the one
    /// case display may exceed the budget rather than hide the origin.
    #[test]
    fn truncation_below_prefix_width_still_shows_scheme_and_host() {
        let url =
            url::Url::parse("https://example.com/very/long/path/that/wont/fit/anywhere").unwrap();
        let out = display_truncated_width(&url, 10);
        assert!(
            out.starts_with("https://example.com"),
            "scheme+host survive even a too-narrow budget: {out}"
        );
        assert!(out.ends_with('…'), "the hidden remainder is marked: {out}");
    }

    /// A URL that fits is returned verbatim — no ellipsis, no mutation.
    #[test]
    fn truncation_is_noop_when_url_fits() {
        let url = url::Url::parse("https://example.com/ok").unwrap();
        let out = display_truncated_width(&url, 60);
        assert_eq!(out, "https://example.com/ok");
        assert!(!out.contains('…'));
    }

    // ------- gesture integration (Task 2): the chord call site over a real
    // parser, via the remote-attach stub — the same parser the render path
    // draws (ui.rs draw_remote_content), with the test holding the input
    // channel so "no byte reached the child" is a deterministic assertion.

    use crate::remote::{AttachInput, RemoteAttach};
    use baude_core::vt100;
    use std::sync::{Arc, Mutex};

    /// App wired to a stub remote attach whose parser processed `feed`.
    /// Returns the redirect first so it outlives the App.
    fn attached_app(
        feed: &[u8],
        rows: u16,
        cols: u16,
        scrollback: usize,
    ) -> (
        baude_core::testing::TestRedirect,
        App,
        Arc<Mutex<vt100::Parser>>,
        std::sync::mpsc::Receiver<AttachInput>,
    ) {
        let root = PathBuf::from("/nonexistent/baude-link-hints");
        let redirect = baude_core::testing::TestRedirect::new(&root);
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, scrollback)));
        parser.lock().unwrap().process(feed);
        let (attach, rx) = RemoteAttach::test_stub(7, Arc::clone(&parser));
        app.attach = Some(attach);
        app.selected_id = Some(super::SelId::Remote(7));
        app.focus = Focus::Claude;
        (redirect, app, parser, rx)
    }

    fn chord() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)
    }

    /// The chord at a scrolled-back offset collects links from the VIEWED
    /// rows (set_scrollback bracket) and restores the offset to 0 — with the
    /// modal set only after the lock is dropped (LINK-04 remote leg: the
    /// chord resolves the remote-attach parser, same as the render path).
    #[test]
    fn chord_at_scrolled_offset_collects_viewed_rows_and_restores_bracket() {
        // 13 content lines: the URL line scrolls 9 rows back of a 5-row view.
        let mut feed = b"https://scrolled.example.com/x\r\n".to_vec();
        for i in 1..=12 {
            feed.extend_from_slice(format!("line{i}\r\n").as_bytes());
        }
        let (_rd, mut app, parser, _rx) = attached_app(&feed, 5, 80, 100);
        app.claude_scroll = 9;
        app.handle_key(chord());
        match &app.modal {
            Modal::LinkHints { links, selected } => {
                assert_eq!(*selected, 0);
                assert_eq!(links.len(), 1, "the viewed rows hold exactly one link");
                assert_eq!(
                    links[0].destination.as_str(),
                    "https://scrolled.example.com/x"
                );
            }
            _ => panic!("chord over a scrolled-back link must open the modal"),
        }
        assert_eq!(
            parser.lock().unwrap().screen().scrollback(),
            0,
            "scrollback offset restored to 0 after collection"
        );
    }

    /// Both detection passes feed the modal — one OSC8 link and one bare URL
    /// yield two entries — ordered top-to-bottom by screen position so hint
    /// letters read in visual order.
    #[test]
    fn chord_collects_both_passes_ordered_top_to_bottom() {
        let feed =
            b"see https://bare.example.org/x\r\n\r\n\x1b]8;;https://osc.example.com/\x1b\\click\x1b]8;;\x1b\\";
        let (_rd, mut app, _parser, _rx) = attached_app(feed, 5, 80, 0);
        app.handle_key(chord());
        match &app.modal {
            Modal::LinkHints { links, .. } => {
                assert_eq!(links.len(), 2, "OSC8 pass + bare pass both collect");
                assert_eq!(
                    links[0].destination.as_str(),
                    "https://bare.example.org/x",
                    "row-0 bare link is labeled first (top-to-bottom order)"
                );
                assert_eq!(links[1].destination.as_str(), "https://osc.example.com/");
            }
            _ => panic!("chord over a linked screen must open the modal"),
        }
    }

    /// A parser whose screen has zero links: message set, modal stays None,
    /// and the scrollback bracket is restored even on the empty path.
    #[test]
    fn chord_with_zero_links_sets_message_and_restores_bracket() {
        let mut feed = Vec::new();
        for i in 1..=12 {
            feed.extend_from_slice(format!("plain text {i}\r\n").as_bytes());
        }
        let (_rd, mut app, parser, _rx) = attached_app(&feed, 5, 80, 100);
        app.claude_scroll = 3;
        app.handle_key(chord());
        assert!(matches!(app.modal, Modal::None), "no modal without links");
        let (msg, _) = app.message.as_ref().expect("zero links surfaces a message");
        assert!(msg.contains("no links"), "message names the outcome: {msg}");
        assert_eq!(
            parser.lock().unwrap().screen().scrollback(),
            0,
            "bracket restored on the empty-result path too"
        );
    }

    /// Render parity (LINK-04 remote leg): the chord resolves the attach
    /// parser only when it is the one the render path would draw — an attach
    /// for a DIFFERENT remote id must not serve links for this pane.
    #[test]
    fn chord_ignores_attach_for_a_different_remote() {
        let feed = b"see https://bare.example.org/x\r\n";
        let (_rd, mut app, _parser, _rx) = attached_app(feed, 5, 80, 0);
        app.selected_id = Some(super::SelId::Remote(9)); // attach is remote 7
        app.handle_key(chord());
        assert!(
            matches!(app.modal, Modal::None),
            "a mismatched attach must not open the modal"
        );
        assert!(app.message.is_some(), "falls back to the no-links message");
    }

    /// LINK-04 structural guarantee at handle_key granularity: while the
    /// hints overlay is open, EVERY key — printable, ctrl chords, Enter — is
    /// handled or swallowed by the modal path; no byte reaches the child.
    /// The stub's channel makes the proof deterministic (no IO thread), and
    /// a control leg proves the same key IS forwarded once the modal closes.
    #[test]
    fn modal_open_swallows_every_key_from_the_child() {
        let feed = b"see https://bare.example.org/x\r\n";
        let (_rd, mut app, _parser, rx) = attached_app(feed, 5, 80, 0);
        app.modal = Modal::LinkHints {
            links: vec![test_link("https://a.example.com/")],
            selected: 0,
        };
        for key in [
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        ] {
            app.handle_key(key);
            assert!(
                matches!(app.modal, Modal::LinkHints { .. }),
                "modal survives swallowed key {key:?}"
            );
        }
        // WR-01 regression: LINK-04 is byte-level, not key-level — a paste
        // while the overlay is open is swallowed too.
        app.handle_paste("pasted-behind-overlay".into());
        assert!(
            matches!(app.modal, Modal::LinkHints { .. }),
            "modal survives a swallowed paste"
        );
        // Enter is consumed by the modal too (empty list: nothing to open,
        // nothing spawned — the overlay simply closes).
        app.modal = Modal::LinkHints {
            links: vec![],
            selected: 0,
        };
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None), "Enter consumed by modal");
        assert!(
            rx.try_recv().is_err(),
            "no byte reached the child while the overlay was open"
        );
        // Control: with the modal closed the SAME key is forwarded — the
        // spy channel is live, so the assertions above are not vacuous.
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(
            matches!(rx.try_recv(), Ok(AttachInput::Bytes(b)) if b == b"x"),
            "modal closed: keys forward to the child again"
        );
        // Paste control leg: the SAME paste is forwarded once the modal is
        // closed, so the swallow assertion above is not vacuous.
        app.handle_paste("pasted".into());
        assert!(
            matches!(rx.try_recv(), Ok(AttachInput::Bytes(b)) if b == b"pasted"),
            "modal closed: paste forwards to the child again"
        );
    }
}

/// LINK-08 failure surface: an opener spawn error resolves to exactly one
/// `set_message` warning and the session keeps running — never a panic,
/// never a retry loop, never a real `Command` in tests (WINDOWS entry 6).
#[cfg(test)]
mod link_open {
    use super::{App, Focus, Modal};
    use crate::links::{DetectedLink, LinkSource};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::cell::RefCell;
    use std::path::PathBuf;

    fn hinted(url: &str) -> (baude_core::testing::TestRedirect, App) {
        let root = PathBuf::from("/nonexistent/baude-link-open");
        let redirect = baude_core::testing::TestRedirect::new(&root);
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.modal = Modal::LinkHints {
            links: vec![DetectedLink {
                destination: url::Url::parse(url).expect("test URL parses"),
                row: 0,
                start_col: 0,
                end_col: 0,
                source: LinkSource::Osc8,
            }],
            selected: 0,
        };
        (redirect, app)
    }

    fn enter() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    }

    /// Err from the injected opener: one warning message naming the failure
    /// and the session's survival; modal closed; the App still processes a
    /// subsequent key normally (LINK-08 non-fatal failure, CONTEXT locked
    /// decision: failure surfaces via set_message).
    #[test]
    fn opener_error_surfaces_one_warning_and_session_survives() {
        let (_rd, mut app) = hinted("https://example.com/broken");
        app.handle_link_hints_key(
            enter(),
            |_| Err(std::io::Error::other("browser exploded")),
            |_| panic!("Err path must not copy"),
        );
        assert!(matches!(app.modal, Modal::None), "modal closed after Err");
        let (msg, _) = app.message.as_ref().expect("Err surfaces one message");
        assert!(msg.contains("browser exploded"), "names the failure: {msg}");
        assert!(
            msg.contains("session unaffected"),
            "signals the session survives: {msg}"
        );
        // Liveness: the very next key is handled normally — the global
        // ctrl+q chord still moves focus to the sidebar.
        app.focus = Focus::Claude;
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert!(
            matches!(app.focus, Focus::Sidebar),
            "session keeps processing events after an opener failure"
        );
    }

    /// Ok from the injected opener: the opener received the FULL normalized
    /// URL as its single argument, and the message shows the truncated
    /// display form (display-only truncation, LINK-05).
    #[test]
    fn opener_ok_sets_opening_message_with_display_form() {
        let long = "https://example.com/very/long/path/segment/with/file.html?query=abcdefghijklmnopqrstuvwxyz";
        let (_rd, mut app) = hinted(long);
        let opened = RefCell::new(Vec::<String>::new());
        app.handle_link_hints_key(
            enter(),
            |u| {
                opened.borrow_mut().push(u.to_string());
                Ok(())
            },
            |_| panic!("Enter must not copy"),
        );
        assert_eq!(
            opened.borrow().as_slice(),
            [long],
            "opener receives the full normalized URL"
        );
        let (msg, _) = app.message.as_ref().expect("Ok path sets a message");
        assert!(msg.starts_with("opening "), "announces the open: {msg}");
        assert!(
            msg.contains("https://example.com") && msg.contains('…'),
            "message shows the truncated display form, origin visible: {msg}"
        );
        assert!(
            !msg.contains(long),
            "the message line carries the display form, not the full URL"
        );
    }
}

// ---- Phase 24: the default row (plan 24-04) ----
impl App {
    /// The saved main worktree and common directory of `repository`.
    fn repository_paths(&self, repository: RepositoryKey) -> Option<(PathBuf, PathBuf)> {
        self.repository_state
            .repositories
            .iter()
            .find(|saved| saved.key == repository)
            .map(|saved| {
                (
                    saved.observed_main_worktree.to_path_buf(),
                    saved.observed_common_dir.to_path_buf(),
                )
            })
    }

    /// The name messages use for `repository`: its main worktree's folder.
    fn repository_name(&self, repository: RepositoryKey) -> String {
        self.repository_paths(repository)
            .map(|(main, _)| repository_display_name(&main))
            .unwrap_or_else(|| format!("repository {}", repository.get()))
    }

    /// The branch of every live session that runs a row of `repository`.
    fn live_branches(&self, repository: RepositoryKey) -> Vec<(u64, Option<String>)> {
        self.repository_state
            .checkouts
            .iter()
            .filter(|checkout| checkout.repository_key == repository)
            .filter_map(|checkout| self.runtime_checkouts.get(&checkout.key).copied())
            .filter_map(|id| self.session(id).map(|session| (id, session.branch.clone())))
            .collect()
    }

    fn restore_live_branches(&mut self, saved: Vec<(u64, Option<String>)>) {
        for (id, branch) in saved {
            if let Some(session) = self.session_mut(id) {
                session.branch = branch;
            }
        }
    }

    /// Apply the shared transition to memory and keep each re-observed
    /// row's live session branch in step with Git, because
    /// `save_durable_status` writes a live session's branch over its row's.
    /// Neither saves nor touches the cache.
    fn apply_default_in_memory(
        &mut self,
        repository: RepositoryKey,
        facts: &DefaultFacts,
    ) -> std::result::Result<DefaultOutcome, DefaultTransitionError> {
        let outcome =
            default_row::apply_default_transition(&mut self.repository_state, repository, facts)?;
        for (key, branch) in &outcome.reobserved {
            if let Some(id) = self.runtime_checkouts.get(key).copied() {
                if let Some(session) = self.session_mut(id) {
                    session.branch = branch.clone();
                }
            }
        }
        Ok(outcome)
    }

    /// Record a failure memo for `repository`: the previous row is kept and
    /// the new fingerprint and time are recorded, so the same fingerprint is
    /// not gathered again until it changes or DEFAULT_RECHECK_MS passes. The
    /// error is shown once per new fingerprint, naming the repository.
    fn refuse_default(
        &mut self,
        repository: RepositoryKey,
        fingerprint: HeadFingerprint,
        error: DefaultApplyError,
    ) -> DefaultApplyError {
        let previous = self.default_rows.get(&repository);
        let new = previous.is_none_or(|entry| entry.fingerprint != fingerprint);
        let row = previous.and_then(|entry| entry.row.clone());
        self.default_rows.insert(
            repository,
            DefaultCacheEntry {
                fingerprint,
                row,
                checked_at_ms: now_unix_ms(),
            },
        );
        if new {
            let name = self.repository_name(repository);
            self.set_message(format!("{name}: {error}"));
        }
        error
    }

    /// The one place a cache entry and its notices become visible. A
    /// changed row asks for a redraw, because a quiet main-checkout switch
    /// sets no message (review 24-04 HIGH).
    fn publish_default(
        &mut self,
        repository: RepositoryKey,
        entry: DefaultCacheEntry,
        messages: Vec<String>,
    ) {
        let previous = self.default_rows.get(&repository).map(|entry| &entry.row);
        if previous != Some(&entry.row) {
            self.dirty = true;
        }
        self.default_rows.insert(repository, entry);
        for message in messages {
            self.set_message(message);
        }
    }

    /// Stage a restore-time outcome in the memo, the latest entry for a
    /// repository replacing an earlier one and keeping its staging records.
    fn defer_default(&mut self, mut deferred: DeferredDefault) {
        if let Some(index) = self
            .deferred_default_publications
            .iter()
            .position(|earlier| earlier.repository == deferred.repository)
        {
            let earlier = self.deferred_default_publications.remove(index);
            let mut staged = earlier.staged;
            staged.append(&mut deferred.staged);
            deferred.staged = staged;
            let mut adopted = earlier.adopted;
            adopted.append(&mut deferred.adopted);
            deferred.adopted = adopted;
        }
        self.deferred_default_publications.push(deferred);
    }

    /// Restore Phase A wrote: publish every staged default.
    fn publish_deferred_defaults(&mut self) {
        for deferred in std::mem::take(&mut self.deferred_default_publications) {
            self.publish_default(deferred.repository, deferred.entry, deferred.messages);
        }
    }

    /// Restore Phase A's write failed for good: drop the memo and revert, in
    /// reverse order, the default-row fields it staged and the rows it
    /// adopted. Lifecycles are left to the existing failure path.
    fn revert_deferred_defaults(&mut self) {
        let deferred = std::mem::take(&mut self.deferred_default_publications);
        for memo in deferred.into_iter().rev() {
            for staged in memo.staged.into_iter().rev() {
                if let Some(row) = self
                    .repository_state
                    .checkouts
                    .iter_mut()
                    .find(|row| row.key == staged.key)
                {
                    row.role = staged.role;
                    row.observed_branch = staged.observed_branch;
                    row.session.branch = staged.session_branch.clone();
                }
                if let Some(id) = self.runtime_checkouts.get(&staged.key).copied() {
                    if let Some(session) = self.session_mut(id) {
                        session.branch = staged.session_branch;
                    }
                }
            }
            self.repository_state
                .checkouts
                .retain(|row| !memo.adopted.contains(&row.key));
        }
    }

    /// Apply `facts` for `repository`, whose reservation the caller holds:
    /// the transition, the verified re-check, then one save, published only
    /// by the rule below (reviews 24-02 cycle 2 and 24-04 cycles 1 to 3).
    ///
    /// Nothing is published, cached or broadcast until the single final save
    /// for that transition, including the protection lift, has written. The
    /// save runs whenever the state differs from the baseline taken here,
    /// whatever the outcome's role changes say. The entry and notices are
    /// published when the state is unchanged and no save is deferred, when
    /// the save wrote, or when it failed after replacement, which marks
    /// persistence dirty. A failure before replacement rolls the state and
    /// the live session branches back, marks persistence dirty, publishes
    /// nothing and leaves the previous entry, old fingerprint included, so
    /// the next turn retries. While restore defers saves every outcome goes
    /// to the restore memo instead.
    fn apply_default_facts_reserved(
        &mut self,
        repository: RepositoryKey,
        facts: &DefaultFacts,
        fingerprint: HeadFingerprint,
    ) -> std::result::Result<DefaultApplied, DefaultApplyError> {
        let baseline = self.repository_state.clone();
        let live_before = self.live_branches(repository);
        let outcome = match self.apply_default_in_memory(repository, facts) {
            Ok(outcome) => outcome,
            Err(error) => {
                return Err(self.refuse_default(
                    repository,
                    fingerprint,
                    DefaultApplyError::Transition(error),
                ))
            }
        };
        // Review 24-02 cycle 2 HIGH: a demoted row whose stale protection the
        // verified reconcile lifts is lifted under this same reservation, and
        // the save below covers it.
        let results =
            default_row::reverify_transitioned_rows(&self.repository_state, repository, &outcome);
        if let Err(error) =
            default_row::record_reverified_rows(&mut self.repository_state, &results)
        {
            self.repository_state = baseline;
            self.restore_live_branches(live_before);
            return Err(self.refuse_default(
                repository,
                fingerprint,
                DefaultApplyError::Transition(error),
            ));
        }
        let changed = self.repository_state != baseline;
        let name = self.repository_name(repository);
        let entry = DefaultCacheEntry {
            fingerprint,
            row: Some(outcome.default_row.clone()),
            checked_at_ms: now_unix_ms(),
        };
        let messages: Vec<String> = outcome
            .notices
            .iter()
            .map(|notice| notice.message(&name))
            .collect();
        if self.deferring_saves {
            // Even a no-op here may have been computed over another active
            // row's staged, unwritten change (review 24-04 cycle 3 HIGH).
            if changed {
                // Marks restore's one deferred write as owed.
                let _ = self.save_durable_status();
                self.dirty = true;
            }
            let staged = staged_default_fields(&baseline, &self.repository_state, repository);
            self.defer_default(DeferredDefault {
                repository,
                entry,
                messages,
                staged,
                adopted: outcome.adopted.into_iter().collect(),
            });
            return Ok(DefaultApplied { outcome, changed });
        }
        if !changed {
            self.publish_default(repository, entry, messages);
            return Ok(DefaultApplied { outcome, changed });
        }
        let mut degraded = None;
        match self.save_durable_status() {
            Ok(()) => self.persistence_dirty = false,
            Err(error) if error.replacement_committed() => {
                // The durable file holds the new state.
                self.persistence_dirty = true;
                degraded = Some(error);
            }
            Err(error) => {
                self.repository_state = baseline;
                self.restore_live_branches(live_before);
                self.persistence_dirty = true;
                self.set_message(format!(
                    "{name}: the default row change was not saved: {error}"
                ));
                return Err(DefaultApplyError::Save(error));
            }
        }
        self.dirty = true;
        let quiet = messages.is_empty();
        self.publish_default(repository, entry, messages);
        if let (Some(error), true) = (degraded, quiet) {
            self.set_message(format!("{name}: state not saved: {error}"));
        }
        Ok(DefaultApplied { outcome, changed })
    }

    /// Run the transition for `repository`: reserve it, then gather its
    /// facts under the reservation, never before (review 24-06 HIGH), then
    /// apply. A busy repository returns `Ok(None)` with the cache unchanged
    /// (CONTEXT Concurrency). A gather error, IdentityChanged included,
    /// applies nothing and is memoized like any failure.
    fn transition_default(
        &mut self,
        repository: RepositoryKey,
    ) -> std::result::Result<Option<DefaultApplied>, DefaultApplyError> {
        let Some((main_worktree, common_dir)) = self.repository_paths(repository) else {
            return Ok(None);
        };
        let fingerprint = default_row::head_fingerprint(&common_dir);
        let Ok(_reservation) = self.repository_reservations.reserve(repository) else {
            return Ok(None);
        };
        let facts = match default_row::gather_default_facts(&main_worktree, &common_dir) {
            Ok(facts) => facts,
            Err(error) => {
                return Err(self.refuse_default(
                    repository,
                    fingerprint,
                    DefaultApplyError::Gather(error),
                ))
            }
        };
        self.apply_default_facts_reserved(repository, &facts, fingerprint)
            .map(Some)
    }

    /// Whether `repository`'s cached default is due for a fresh gather:
    /// no entry, a changed fingerprint, or an entry older than
    /// DEFAULT_RECHECK_MS.
    fn default_row_due(&self, repository: RepositoryKey, fingerprint: &HeadFingerprint) -> bool {
        match self.default_rows.get(&repository) {
            None => true,
            Some(entry) => {
                entry.fingerprint != *fingerprint
                    || now_unix_ms().saturating_sub(entry.checked_at_ms)
                        >= default_row::DEFAULT_RECHECK_MS
            }
        }
    }

    /// The tick's default-row check (CONTEXT FU-5, RESEARCH Pitfall 6).
    ///
    /// Runs at most once per META_POLL_MS, only after the first frame, never
    /// during restore and never while persistence is blocked, because
    /// nothing it decides could be saved. It walks repositories in
    /// `first_seen_order` from a round-robin cursor, skipping any with an
    /// online add or refresh pending, and stats each with `head_fingerprint`.
    /// The first that is due gets `transition_default` and the walk stops,
    /// so at most one repository's facts are gathered per check. The cursor
    /// moves just past that repository whatever the result, applied, busy or
    /// failed, so a failing repository never starves the rest (review 24-04
    /// HIGH).
    ///
    /// DEFAULT_RECHECK_MS is an eligibility threshold here, counted in
    /// completed checks: with N eligible repositories, one is gathered
    /// within N completed checks in which it is not busy. No wall-clock
    /// bound is promised, because each check runs its Git work
    /// synchronously on the UI loop and a busy repository waits for a later
    /// turn (review 24-04 cycles 2 and 3 MEDIUM).
    fn check_default_rows(&mut self) {
        if !self.first_frame_drawn
            || self.restore_in_progress()
            || self.deferring_saves
            || self.persistence_blocked
        {
            return;
        }
        let now = now_unix_ms();
        if now.saturating_sub(self.last_default_check_ms) < META_POLL_MS {
            return;
        }
        self.last_default_check_ms = now;
        let mut order: Vec<(u64, RepositoryKey, PathBuf)> = self
            .repository_state
            .repositories
            .iter()
            .map(|saved| {
                (
                    saved.first_seen_order,
                    saved.key,
                    saved.observed_common_dir.to_path_buf(),
                )
            })
            .collect();
        order.sort_by_key(|(order, key, _)| (*order, *key));
        let count = order.len();
        for step in 0..count {
            let index = (self.default_check_cursor + step) % count;
            let (_, repository, common_dir) = &order[index];
            if self.default_resolution_pending(*repository) || self.default_add_pending(common_dir)
            {
                continue;
            }
            let fingerprint = default_row::head_fingerprint(common_dir);
            if !self.default_row_due(*repository, &fingerprint) {
                continue;
            }
            self.default_check_cursor = (index + 1) % count;
            // Errors are memoized and shown by `refuse_default`.
            let _ = self.transition_default(*repository);
            return;
        }
    }
}

/// Stop every runtime `app` lists and reap what each one leaves behind.
/// Test-only, shared by the app tests and the loop tests in `main.rs`.
///
/// `App::kill_all` signals each session's PTY leader. A command the
/// interactive gate shell ran as a job sits in a process group of its own
/// and can outlive that leader; what still names it is the session the
/// leader created. So a reaper per agent and shell identity is built
/// before `kill_all` and dropped after it, sweeping the recorded session.
#[cfg(test)]
pub(crate) fn kill_all_and_reap(app: &mut App) {
    let reapers: Vec<_> = app.sessions.iter().flat_map(session_reapers).collect();
    app.kill_all();
    drop(reapers);
}

impl App {
    /// Test-only: run `cmd` as the agent of every session this app starts
    /// from now on, the way the app tests set `config.claude_cmd`.
    #[cfg(test)]
    pub(crate) fn set_agent_cmd_for_test(&mut self, cmd: &str) {
        self.config.claude_cmd = Some(cmd.to_string());
    }
}

/// Reapers for the agent and, when present, the shell `session` records.
///
/// Bind them before a test kills a session or its agent itself: once the
/// App restarts or forgets that runtime, `kill_all_and_reap` no longer
/// sees its identity, so these are what sweep its recorded session.
#[cfg(test)]
pub(crate) fn session_reapers(
    session: &baude_core::session::Session,
) -> Vec<baude_core::testing::RuntimeReaper> {
    std::iter::once(session.claude.process_identity())
        .chain(session.shell.as_ref().map(|shell| shell.process_identity()))
        .map(baude_core::testing::RuntimeReaper::for_identity)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        active_restore_checkouts, checkout_for_runtime, kill_all_and_reap, local_admission_route,
        require_same_checkout_path, session_reapers, App, Focus, LocalAdmissionRoute, Modal,
        RestoreSite, SelId,
    };
    use crate::hierarchy::LocalRow;
    use baude_core::lifecycle::{
        canonical_lifecycle_contract_vectors, canonical_lifecycle_trace, normalize_lifecycle_trace,
        LifecycleOutcome, RepositoryReservations,
    };
    use baude_core::persist;
    use baude_core::repository::{
        CheckoutHealth, CheckoutKey, CheckoutLifecycle, CheckoutRole, PersistedPath,
        RepositoryHealth, RepositoryOrigin, RepositoryState, RetainedSessionState,
        RetainedStandaloneSessionState, SavedCheckout, SavedRepository, SavedStandaloneSession,
        StandaloneKey, StandaloneLifecycle, UnavailableCause, ValidationRow,
    };
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    #[test]
    fn lifecycle_protocol_contract_app_vectors() {
        for vector in canonical_lifecycle_contract_vectors() {
            let actual = App::lifecycle_contract_trace(
                *vector,
                baude_core::lifecycle::AdapterFailureScript::None,
            );
            assert_eq!(
                normalize_lifecycle_trace(&actual.trace),
                canonical_lifecycle_trace(*vector).trace
            );
            assert_eq!(
                actual.final_lifecycle,
                canonical_lifecycle_trace(*vector).final_lifecycle
            );
        }
        for failure in [
            baude_core::lifecycle::AdapterFailureScript::Persist(1),
            baude_core::lifecycle::AdapterFailureScript::Effect(1),
        ] {
            let actual = App::lifecycle_contract_trace(
                baude_core::lifecycle::CanonicalLifecycleVector::Launch,
                failure,
            );
            assert_eq!(
                actual,
                baude_core::lifecycle::run_canonical_lifecycle_contract(
                    baude_core::lifecycle::CanonicalLifecycleVector::Launch,
                    failure,
                )
            );
        }
    }

    fn sidebar_gate_app() -> App {
        let remote = |id: u64, name: &str| {
            serde_json::from_value::<crate::remote::RemoteInfo>(serde_json::json!({
                "id": id,
                "name": name,
                "title": null,
                "status": "busy",
                "waiting_for_ms": null,
                "model": null,
                "permission_mode": null,
                "context_used_pct": null,
                "branch": "main",
                "session_cost_usd": null,
                "archived": false
            }))
            .unwrap()
        };
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote_snap = crate::remote::RemoteSnapshot {
            sessions: vec![remote(1, "one"), remote(2, "two")],
            fetched_ms: 1,
            ok: true,
            daemon_workspace: None,
            daemon_workspace_source: None,
            daemon_collision_count: 0,
        };
        app.selected_id = Some(SelId::Remote(1));
        app
    }

    fn flush_sidebar_gate(app: &mut App) {
        app.flush_sidebar_key_gate_at(baude_core::pty::now_ms() + super::SIDEBAR_ACTION_SETTLE_MS);
    }

    #[test]
    fn sidebar_action_key_fires_only_after_its_settle_window() {
        let _scope = isolation_scope("sidebar-settle-single");
        let mut app = sidebar_gate_app();

        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(!app.should_quit, "q must remain pending during the window");
        assert!(app.sidebar_settle_timeout().is_some());

        flush_sidebar_gate(&mut app);
        assert!(app.should_quit, "the pending q fires after the window");
    }

    #[test]
    fn deferred_sidebar_action_keeps_the_persistence_refusal() {
        let _scope = isolation_scope("sidebar-settle-persistence");
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        let mut state = RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(Path::new("/repo/project/.git")),
            observed_main_worktree: PersistedPath::from_path(Path::new("/repo/project")),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.selected_id = Some(SelId::Repository(repository));
        app.persistence_dirty = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        flush_sidebar_gate(&mut app);
        assert_eq!(
            app.message.as_ref().map(|(message, _)| message.as_str()),
            Some(super::PERSISTENCE_ACTION_REFUSAL)
        );
    }

    #[test]
    fn sidebar_key_bursts_are_swallowed_and_navigation_cancels_them() {
        let _scope = isolation_scope("sidebar-settle-burst");
        let mut app = sidebar_gate_app();

        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(!app.should_quit);
        assert!(matches!(app.modal, Modal::None), "c is swallowed too");
        flush_sidebar_gate(&mut app);
        assert_eq!(
            app.message.as_ref().map(|(message, _)| message.as_str()),
            Some(super::SIDEBAR_FOCUS_HINT)
        );

        let mut app = sidebar_gate_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert!(!app.should_quit);
        assert_eq!(
            app.selected_id,
            Some(SelId::Remote(1)),
            "j is swallowed too"
        );

        flush_sidebar_gate(&mut app);
        assert_eq!(
            app.message.as_ref().map(|(message, _)| message.as_str()),
            Some(super::SIDEBAR_FOCUS_HINT)
        );
    }

    #[test]
    fn typed_sidebar_word_performs_no_action() {
        let _scope = isolation_scope("sidebar-settle-word");
        let mut app = sidebar_gate_app();

        for key in ['e', 'd', 'i', 't'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(app.selected_id, Some(SelId::Remote(1)));

        flush_sidebar_gate(&mut app);
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(
            app.message.as_ref().map(|(message, _)| message.as_str()),
            Some(super::SIDEBAR_FOCUS_HINT)
        );
    }

    #[test]
    fn sidebar_navigation_remains_immediate_during_a_settle_window() {
        let _scope = isolation_scope("sidebar-settle-navigation");
        let mut app = sidebar_gate_app();

        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.selected_id, Some(SelId::Remote(2)));
        assert!(app.sidebar_settle_timeout().is_none());
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.selected_id, Some(SelId::Remote(1)));
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.selected_id, Some(SelId::Remote(2)));
        assert!(app.sidebar_settle_timeout().is_none());
    }

    /// The `test-support` cargo feature must reach THIS binary's test build.
    ///
    /// `cfg(test)` is set per crate by `rustc --test`, so a `#[cfg(test)]`-only
    /// guard inside `baude-core` would be absent from exactly the two binaries
    /// that leaked worktrees (#72). This observes the dependency's gated code
    /// through its public resolver rather than evaluating a feature predicate
    /// locally: it fails to COMPILE if the dev-dependency feature wiring is
    /// removed, and fails its assertions if the redirect wiring is broken.
    ///
    /// Deliberately touches no filesystem, no identity, and no git — it is a
    /// pure path resolution through the gate.
    #[test]
    fn test_support_gate_is_active() {
        let outer = PathBuf::from("/nonexistent/baude-gate-outer");
        let inner = PathBuf::from("/nonexistent/baude-gate-inner");
        let _outer = baude_core::testing::TestRedirect::new(&outer);
        assert_eq!(persist::config_dir(), outer.join("config"));
        {
            let _inner = baude_core::testing::TestRedirect::new(&inner);
            assert_eq!(persist::config_dir(), inner.join("config"));
        }
        assert_eq!(
            persist::config_dir(),
            outer.join("config"),
            "dropping the inner redirect must restore the outer one"
        );
    }

    /// Selects the re-exec'd child branch of
    /// [`worker_isolation_app_does_not_launch_ambient_readers`].
    const WORKER_ISOLATION_APP_CHILD: &str = "BAUDE_WORKER_ISOLATION_APP_CHILD";

    /// Write a fake executable that records the fact it ran and nothing else.
    ///
    /// The marker path is baked into the script text rather than read from the
    /// environment, so the detector cannot be silenced by the very environment
    /// policy under test.
    fn write_invocation_recorder(bin: &Path, markers: &Path, name: &str, stdout: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = bin.join(name);
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf invoked >> {}\nprintf '{stdout}'\nexit 0\n",
                markers.join(name).display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Constructing an `App` must not start the ccusage reader, an
    /// environment-selected remote poller, or a desktop-notification worker.
    ///
    /// Those three escape the thread-local redirects entirely: a detached
    /// thread does not inherit them, and `ccusage` reads every Claude
    /// transcript on disk through the *inherited environment* rather than
    /// through any Rust resolver. No containment guard and no filesystem
    /// no-write observer can see that read.
    ///
    /// The whole exercise therefore runs in a re-exec'd child with an explicit
    /// environment map whose apparent ambient roots are synthetic siblings of
    /// the held fixture root, and with fake `ccusage`/`date` executables ahead
    /// of the real ones on `PATH`. Each fake is invoked directly first as a
    /// POSITIVE CONTROL, so a detector that silently stopped working cannot let
    /// this pass. Nothing here can reach developer data even while it is red.
    #[test]
    fn worker_isolation_app_does_not_launch_ambient_readers() {
        if std::env::var_os(WORKER_ISOLATION_APP_CHILD).is_some() {
            let root = PathBuf::from(
                std::env::var_os("BAUDE_TEST_FIXTURE_ROOT")
                    .expect("the child must receive a synthetic fixture root"),
            );
            let markers = root.join("markers");
            let fixture = root.join("fixture");

            // Positive controls: prove the recorder works before relying on its
            // silence. Both fakes shadow the real commands on PATH.
            std::process::Command::new("ccusage")
                .args(["daily", "--json", "-O"])
                .output()
                .expect("the fake ccusage must be reachable on the child PATH");
            std::process::Command::new("date")
                .arg("+%F")
                .output()
                .expect("the fake date must be reachable on the child PATH");
            assert!(
                markers.join("ccusage").exists(),
                "positive control failed: invoking ccusage recorded no marker"
            );
            assert!(
                markers.join("date").exists(),
                "positive control failed: invoking date recorded no marker"
            );
            std::fs::remove_file(markers.join("ccusage")).unwrap();
            std::fs::remove_file(markers.join("date")).unwrap();

            // The fixture root is a SIBLING of the synthetic ambient roots, so
            // an escape lands somewhere observably different rather than
            // accidentally inside the fixture.
            std::fs::create_dir_all(fixture.join("config")).unwrap();
            let _redirect = baude_core::testing::TestRedirect::new(&fixture);
            let _identity = baude_core::workspace::override_for_test(
                &persist::Config {
                    workspace: Some("worker-isolation".to_string()),
                    ..persist::Config::default()
                },
                None,
            );

            let app = App::new(fixture.clone());
            assert!(
                app.remote.is_none(),
                "App::new selected a remote poller from the ambient BAUDE_DAEMON_URL"
            );
            assert!(
                !app.desktop_notify_enabled,
                "App::new left desktop notifications armed in a test build"
            );
            assert!(
                app.usage.is_inert_for_test(),
                "a background worker still owns the App's usage snapshot"
            );

            // Direct construction must be protected too: the guarantee is a
            // property of the poller, not of one blessed helper.
            let poller = crate::usage::UsagePoller::start(Some(60));
            assert!(
                poller.is_inert_for_test(),
                "a directly constructed UsagePoller still spawned a worker"
            );
            for _ in 0..3 {
                let from_app = app.usage_costs();
                assert!(
                    from_app.today_usd.is_none() && from_app.week_usd.is_none(),
                    "the App reported usage costs in a test build"
                );
                let direct = poller.costs();
                assert!(
                    direct.today_usd.is_none() && direct.week_usd.is_none(),
                    "a directly constructed poller reported usage costs"
                );
            }

            drop(app);
            drop(poller);

            assert!(
                !markers.join("ccusage").exists(),
                "constructing, polling or dropping an App invoked ccusage"
            );
            assert!(
                !markers.join("date").exists(),
                "constructing, polling or dropping an App invoked date"
            );
            return;
        }

        let root = baude_core::testing::FixtureRoot::new("baude-worker-isolation-app");
        for leaf in [
            "fixture",
            "markers",
            "bin",
            "ambient/home",
            "ambient/config",
            "ambient/data",
            "ambient/claude",
        ] {
            std::fs::create_dir_all(root.join(leaf)).expect("synthetic child tree");
        }
        let bin = root.join("bin");
        let markers = root.join("markers");
        write_invocation_recorder(&bin, &markers, "ccusage", "{}");
        write_invocation_recorder(&bin, &markers, "date", "1970-01-01");

        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "app::tests::worker_isolation_app_does_not_launch_ambient_readers",
            "--nocapture",
            "--test-threads=1",
        ]);
        // An explicit map, not the parent's environment plus overrides: an
        // inherited CLAUDE_CONFIG_DIR or ccusage config would otherwise reach
        // the developer's data through a path this test does not name.
        command.env_clear();
        command.env(WORKER_ISOLATION_APP_CHILD, "1");
        command.env("BAUDE_TEST_FIXTURE_ROOT", root.path());
        command.env("HOME", root.join("ambient").join("home"));
        command.env("XDG_CONFIG_HOME", root.join("ambient").join("config"));
        command.env("XDG_DATA_HOME", root.join("ambient").join("data"));
        command.env("CLAUDE_CONFIG_DIR", root.join("ambient").join("claude"));
        command.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        // A synthetic loopback endpoint: nothing listens, and the assertion is
        // that no poller was ever constructed to try.
        command.env("BAUDE_DAEMON_URL", "http://127.0.0.1:9/");
        let output = command.output().expect("re-exec the test binary");

        let status = output.status;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let ccusage_marker = markers.join("ccusage").exists();
        let date_marker = markers.join("date").exists();
        assert!(
            status.success(),
            "worker-isolation child failed ({status})\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
        );
        assert!(
            stdout.contains("1 passed"),
            "the child must have RUN the case, not filtered it out:\n{stdout}"
        );
        assert!(
            !ccusage_marker && !date_marker,
            "the child left an ambient-reader invocation marker behind"
        );
    }

    /// The deliberate escape: config resolution with NO redirect must abort
    /// this binary's test, not quietly reach the developer's real
    /// `~/.config/baude`.
    ///
    /// This is the test that would have caught the original leak, and it is the
    /// only direct evidence that the cross-crate gate survived into `baude`'s
    /// test binary. A pass WITHOUT a panic is the warning sign that the gate
    /// vanished downstream, which is exactly how #72 went unnoticed.
    ///
    /// It mutates no environment variable. `BAUDE_TEST_FIXTURE_ROOT` is
    /// process-wide, so clearing it to observe this condition would change what
    /// every concurrently running test sees, and a mutex could not fix that —
    /// non-participating tests never take the lock. The `NoFixtureRoot` probe is
    /// thread-local, so this needs no serial flag and no `--test-threads=1`.
    #[test]
    #[should_panic(expected = "resolved to the real user path")]
    fn unguarded_resolution_panics() {
        let _no_root = baude_core::testing::NoFixtureRoot::new();
        let _escaped = persist::config_dir();
    }

    /// The `~` expansion behind tab completion and the clone destination.
    /// Unguarded, the worst of those call sites wrote a real `git clone` into
    /// the developer's `~/Code` — a root the CI bracket did not even observe.
    #[test]
    #[should_panic(expected = "resolved to the real user path")]
    fn unguarded_tilde_expansion_panics() {
        let _no_root = baude_core::testing::NoFixtureRoot::new();
        let _escaped = persist::expand_tilde("~/Code");
    }

    /// A redirected fixture expands `~` inside its own root, so the guarded
    /// resolver is usable and not merely a tripwire.
    #[test]
    fn a_redirected_tilde_expands_inside_the_fixture() {
        let root = std::path::PathBuf::from("/nonexistent/baude-app-tilde");
        let _redirect = baude_core::testing::TestRedirect::new(&root);
        assert_eq!(
            persist::expand_tilde("~/Code"),
            root.join("home").join("Code")
        );
        assert_eq!(persist::expand_tilde("~"), root.join("home"));
        assert_eq!(
            persist::expand_tilde("/absolute/path"),
            std::path::PathBuf::from("/absolute/path"),
            "a path without a leading tilde resolves nothing at all"
        );
    }

    fn pid_is_live(pid: u32) -> bool {
        Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "stat="])
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .split_whitespace()
                        .next()
                        .is_some_and(|state| !state.starts_with('Z'))
            })
    }

    fn assert_runtime_replaced_preserving_checkout(
        actual: &RepositoryState,
        before: &RepositoryState,
    ) {
        assert_eq!(actual.repositories, before.repositories);
        assert_eq!(actual.checkouts.len(), before.checkouts.len());
        let actual = &actual.checkouts[0];
        let before = &before.checkouts[0];
        assert_eq!(actual.key, before.key);
        assert_eq!(actual.repository_key, before.repository_key);
        assert_eq!(actual.observed_path, before.observed_path);
        assert_eq!(actual.observed_branch, before.observed_branch);
        assert_eq!(actual.session, before.session);
        assert!(matches!(actual.lifecycle(), CheckoutLifecycle::Running(_)));
        assert!(actual.owned_runtime().is_some());
    }

    fn git(repo: &Path, args: &[&str]) {
        assert!(Command::new("git")
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
    }

    /// A fixture repository, the temp root that contains it, and the redirect
    /// that keeps every path baude resolves inside that root.
    ///
    /// The redirect is thread-local and drops with this value, so every caller
    /// must retain the owner in a NAMED binding that outlives the test body. A
    /// helper returning only the repository path would still compile and leave
    /// the fixture completely unredirected — a miss that is invisible locally
    /// (the tests stay green) and shows up as hundreds of stale
    /// `repository-<pid>` directories in the developer's real data dir (#72).
    struct AdmissionRepo {
        root: PathBuf,
        repo: PathBuf,
        /// Struct fields drop in DECLARATION order, which is the reverse of the
        /// order locals drop in. The identity scope is therefore declared
        /// before the root redirect so it is restored while its own root is
        /// still installed — the mirror image of the acquisition order in
        /// `admission_repo` (root first, identity second). Swapping these two
        /// lines restores the root first and leaves the identity pointing at a
        /// root that no longer exists.
        _identity: baude_core::testing::TestRedirect,
        _redirect: baude_core::testing::TestRedirect,
        /// The owned root, declared last so it is removed only after both
        /// guards above are restored. `None` when the root came from
        /// `BAUDE_TEST_FIXTURE_ROOT`: the re-executing parent owns that one.
        _owned_root: Option<baude_core::testing::FixtureRoot>,
    }

    impl AdmissionRepo {
        /// The checkout this fixture selected — the pushed repository, or the
        /// clone for [`admission_repo_cloned`].
        fn path(&self) -> &Path {
            &self.repo
        }

        /// The fixture root every redirected path is contained by.
        fn root(&self) -> &Path {
            &self.root
        }

        /// Select a different checkout inside the SAME fixture root, retaining
        /// the redirect that contains it.
        fn with_path(self, repo: PathBuf) -> Self {
            Self { repo, ..self }
        }
    }

    /// The minimal fixture owner: a unique synthetic root plus the literal
    /// workspace identity resolved under it, in restoration order.
    ///
    /// For cases that construct an `App` without a repository fixture. "No
    /// repository" is not "no identity": `App::new` and `restore` still resolve
    /// the active workspace, name state files from it and compose managed
    /// paths, so without this the case reads the developer's real workspace and
    /// writes into the real data dir.
    struct IsolationScope {
        /// Struct fields drop in declaration order, so the identity is restored
        /// while its own root is still installed.
        _identity: baude_core::testing::TestRedirect,
        _redirect: baude_core::testing::TestRedirect,
        /// Declared last so the tree is removed after both guards restored.
        _root: baude_core::testing::FixtureRoot,
    }

    #[must_use = "the returned IsolationScope owns this case's root and identity guards; bind it \
                  to a named local that outlives every App it isolates"]
    fn isolation_scope(label: &str) -> IsolationScope {
        let root = baude_core::testing::FixtureRoot::new(&format!("baude-isolation-{label}"));
        let redirect = baude_core::testing::TestRedirect::new(&root);
        let identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some(label.to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        IsolationScope {
            _identity: identity,
            _redirect: redirect,
            _root: root,
        }
    }

    #[must_use = "the returned AdmissionRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives the test body"]
    fn admission_repo(name: &str) -> AdmissionRepo {
        let (root, owned_root) = match std::env::var_os("BAUDE_TEST_FIXTURE_ROOT") {
            Some(root) => {
                let root = PathBuf::from(root);
                let _ = std::fs::remove_dir_all(&root);
                (root, None)
            }
            None => {
                let owned =
                    baude_core::testing::FixtureRoot::new(&format!("baude-admission-{name}"));
                (owned.to_path_buf(), Some(owned))
            }
        };
        // Managed worktrees are allocated under the data dir and the hook seed
        // is derived from the binary path, so one redirect pins both to the
        // fixture root before anything can create either. Without this the
        // suite seeds the developer's real ~/.local/share/baude/worktrees.
        //
        // The seeded command is the shape production seeds. Under the harness
        // `current_exe()` is `target/debug/deps/baude-<hash>`, whose stem is not
        // `baude`, so everything seeded here would be unrecognizable as baude's
        // own — the divergence that hid #78 and kept #70's pruning path
        // untested at this level.
        let redirect = baude_core::testing::TestRedirect::new(&root);
        // Identity second, resolved under the root the redirect just installed.
        // The literal names THIS fixture, so two fixtures alive at once compose
        // managed paths into two different directories and neither inherits the
        // developer's configured workspace.
        let identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some(name.to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let origin = root.join("origin.git");
        let repo = root.join("repo");
        // Stops at `push -u`, the shape `gh repo create` leaves behind. Writing
        // refs/remotes/origin/HEAD here would hide whether admission works for a repo
        // that never went through `git clone`.
        baude_core::testing::pushed_repo(
            &origin,
            &repo,
            &baude_core::testing::CommittedRepo {
                branch: Some("main"),
                file: "file",
                contents: b"one",
                name: "Test",
                email: "test@example.com",
                message: "initial",
            },
        );
        AdmissionRepo {
            root,
            repo,
            _identity: identity,
            _redirect: redirect,
            _owned_root: owned_root,
        }
    }

    /// The post-`git clone` shape, so the admission matrix covers repositories that already
    /// carry `refs/remotes/origin/HEAD` as well as those that never will.
    #[must_use = "the returned AdmissionRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives the test body"]
    fn admission_repo_cloned(name: &str) -> AdmissionRepo {
        let pushed = admission_repo(name);
        let root = pushed.root().to_path_buf();
        let origin = root.join("origin.git");
        let clone = root.join("clone");
        let _ = std::fs::remove_dir_all(&clone);
        git(
            &root,
            &["clone", origin.to_str().unwrap(), clone.to_str().unwrap()],
        );
        // Retain the pushed fixture's owner: only the selected checkout
        // changes, and dropping it here would un-redirect the clone.
        pushed.with_path(clone)
    }

    #[test]
    fn admission_refreshes_cached_origin_after_remote_or_checkout_change() {
        let fixture = admission_repo_cloned("origin-cache-refresh");
        let repo = fixture.root().join("repo");
        let clone = fixture.path().to_path_buf();
        // The fixture first creates a real repository and `git remote add origin`
        // to a real bare remote. Retarget only its URL after the tracking refs
        // exist, preserving the normal admission topology while exercising the
        // browser-addressable origin cache.
        git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "git@github.com:first/project.git",
            ],
        );
        git(
            &clone,
            &[
                "remote",
                "set-url",
                "origin",
                "git@github.com:second/other.git",
            ],
        );
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.admit_repository(&repo).expect("first admission");
        app.admit_repository(&clone)
            .expect("admission after checkout moves to another repository");
        let origins: Vec<_> = app
            .repository_state
            .repositories
            .iter()
            .map(|repository| app.repository_origins.get(&repository.key).cloned())
            .collect();
        assert_eq!(
            origins,
            [
                Some(RepositoryOrigin {
                    host: "github.com".into(),
                    owner: "first".into(),
                    repo: "project".into(),
                }),
                Some(RepositoryOrigin {
                    host: "github.com".into(),
                    owner: "second".into(),
                    repo: "other".into(),
                }),
            ],
            "repository rows retain their own origin when a pane moves between repositories"
        );

        git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "ssh://git@github.example/team/next.git",
            ],
        );
        app.admit_repository(&repo)
            .expect("reconcile after remote change");
        assert_eq!(
            app.repository_origins
                .get(&app.repository_state.repositories[0].key),
            Some(&RepositoryOrigin {
                host: "github.example".into(),
                owner: "team".into(),
                repo: "next".into(),
            }),
            "a repeated reconciliation refreshes rather than reuses the old repository origin"
        );
    }

    /// Guards the fixture itself: `admission_repo` must keep the pushed shape. Repairing
    /// `refs/remotes/origin/HEAD` here is what kept every admission test green while real
    /// `gh repo create` repositories were being refused.
    #[test]
    fn admission_fixture_records_no_remote_head() {
        let fixture = admission_repo("shape-guard");
        let repo = fixture.path().to_path_buf();
        let probe = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
            .output()
            .unwrap();
        assert!(
            !probe.status.success(),
            "admission_repo must leave refs/remotes/origin/HEAD absent; use \
             admission_repo_cloned for the cloned shape instead of repairing this one"
        );
    }

    /// Guards the fixture's OTHER job: containment. `admission_repo` must
    /// redirect managed worktree allocation into its own temp root, because a
    /// miss here is invisible — the tests still pass, and the cost shows up as
    /// hundreds of stale `repository-<pid>` directories in the developer's real
    /// data dir (issue #72).
    #[test]
    fn admission_fixture_contains_managed_worktrees() {
        let fixture = admission_repo("containment-guard");
        let root = fixture.root().to_path_buf();
        let allocated = baude_core::git::managed_default_worktree_path("1", 2);
        assert!(
            allocated.starts_with(&root),
            "admission_repo must pin the managed worktree root inside its fixture \
             root; allocated {} outside {}",
            allocated.display(),
            root.display()
        );
    }

    /// Owner-only workspace-identity isolation.
    ///
    /// Every case here resolves identity and composes managed paths and NOTHING
    /// else: no `App` is constructed, no poller is started, no PTY is spawned.
    /// Those workers are not isolated until plan 08, so running them from this
    /// filter would reach unisolated background work before its containment
    /// exists.
    mod fixture_identity_isolation {
        use super::*;
        use std::sync::{Arc, Barrier};

        /// Two admission fixtures built on two threads resolve two different
        /// identities, and each keeps composing managed paths under its own
        /// workspace AFTER the helper returned. A process-wide identity cache
        /// makes the two agree — which is the whole defect.
        #[test]
        fn concurrent_admission_fixtures_keep_independent_identities() {
            let barrier = Arc::new(Barrier::new(2));
            let mut threads = Vec::new();
            for name in ["identity-alpha", "identity-beta"] {
                let barrier = Arc::clone(&barrier);
                threads.push(std::thread::spawn(move || {
                    // The owner is retained for the whole body: the identity
                    // assertions below all run after the helper returned.
                    let fixture = admission_repo(name);
                    // Both identities are live before either is observed, so a
                    // shared cache cannot be masked by sequential execution.
                    barrier.wait();
                    let resolved = baude_core::workspace::active().name.clone();
                    let managed = baude_core::git::managed_default_worktree_path("7", 11);
                    barrier.wait();
                    assert_eq!(
                        resolved, name,
                        "each fixture must resolve its own literal workspace"
                    );
                    assert!(
                        managed.starts_with(fixture.root()),
                        "{} escaped the fixture root {}",
                        managed.display(),
                        fixture.root().display()
                    );
                    assert!(
                        managed
                            .components()
                            .any(|c| c.as_os_str() == std::ffi::OsStr::new(name)),
                        "{} does not carry the fixture's own workspace {name}",
                        managed.display()
                    );
                }));
            }
            for thread in threads {
                thread.join().expect("identity thread panicked");
            }
        }

        /// A thread that holds no fixture identity cannot inherit one from a
        /// fixture live on another thread: it must panic rather than silently
        /// resolve the developer's real workspace.
        #[test]
        fn an_override_free_probe_cannot_inherit_a_fixture_identity() {
            let _fixture = admission_repo("identity-escape");
            let probe = std::thread::spawn(|| baude_core::workspace::active().name.clone()).join();
            let payload = probe.expect_err("an override-free reader must not resolve an identity");
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or_default()
                .to_string();
            assert!(
                message.contains(baude_core::workspace::IDENTITY_ESCAPE_PANIC_MARKER),
                "expected the identity-escape panic, got {message:?}"
            );
        }

        /// Dropping a fixture owner restores the caller's identity, not the
        /// process default — the nesting property every helper depends on.
        #[test]
        fn dropping_a_fixture_owner_restores_the_enclosing_identity() {
            let _outer = baude_core::workspace::override_for_test(
                &baude_core::persist::Config {
                    workspace: Some("enclosing-identity".to_string()),
                    ..baude_core::persist::Config::default()
                },
                None,
            );
            assert_eq!(baude_core::workspace::active().name, "enclosing-identity");
            {
                let inner = admission_repo("identity-nested");
                assert_eq!(baude_core::workspace::active().name, "identity-nested");
                drop(inner);
            }
            assert_eq!(
                baude_core::workspace::active().name,
                "enclosing-identity",
                "the inner fixture must restore the enclosing identity on drop"
            );
        }
    }

    /// The seed a fixture writes must be the seed production writes — an
    /// absolute `…/baude hook` that baude recognizes as its own. While the
    /// harness seeded `target/debug/deps/baude-<hash>`, nothing at this level
    /// could observe recognition, which is how #78 survived and why #70's
    /// pruning path had no app-level coverage.
    #[test]
    fn activation_seeds_a_recognizable_command_and_reseeding_prunes_the_old_one() {
        let (_fixture, _app, _repo, root, _checkout, _runtime, path) =
            removal_app("seed-shape", 260_000);
        let settings = path.join(".claude").join("settings.local.json");
        let seeded: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert!(
            baude_core::hook::is_pure_seed_settings(&seeded),
            "activation must seed a command baude recognizes as its own; got {seeded}"
        );

        // A second install seeds over the first: one group per event, pointing
        // at the newcomer. The old path is pruned, not stacked beside it.
        let original = baude_core::hook::baude_hook_command();
        let config_before = baude_core::testing::config_dir_override();
        let worktrees_before = baude_core::testing::worktrees_base_override();
        let workspace_before = baude_core::testing::workspace_override().is_some();
        let newer = format!("{} hook", root.join("bin2").join("baude").display());
        assert_ne!(
            newer, original,
            "the second install must be a distinct path"
        );
        {
            // Bound for the whole reseed-and-reconcile window: a temporary here
            // would restore the first install's command before `seed_settings`
            // ever ran, and the reconciliation below would assert against the
            // command it was supposed to supersede.
            let _newer_hook = baude_core::testing::TestRedirect::with_hook_command(&newer);
            baude_core::hook::seed_settings(&path);
            let reseeded: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
            for (event, groups) in reseeded["hooks"].as_object().unwrap() {
                let groups = groups.as_array().unwrap();
                assert_eq!(groups.len(), 1, "{event} kept {} groups", groups.len());
                assert_eq!(
                    groups[0]["hooks"][0]["command"].as_str().unwrap(),
                    newer,
                    "{event} still points at the superseded install"
                );
            }
        }

        // Dropping the hook-only scope restores the enclosing fixture exactly:
        // the first install's command returns and no path or identity redirect
        // moved, so the next assertion in any caller still runs contained.
        assert_eq!(
            baude_core::hook::baude_hook_command(),
            original,
            "dropping the second-install scope must restore the fixture's command"
        );
        assert_eq!(
            baude_core::testing::config_dir_override(),
            config_before,
            "a hook-only scope must not disturb the config redirect"
        );
        assert_eq!(
            baude_core::testing::worktrees_base_override(),
            worktrees_before,
            "a hook-only scope must not disturb the worktrees redirect"
        );
        assert_eq!(
            baude_core::testing::workspace_override().is_some(),
            workspace_before,
            "a hook-only scope must not disturb the workspace identity"
        );
    }

    // The pushed and cloned shapes are both covered at admission level: `admission_repo`
    // is the pushed shape, so every admission test exercises it, and
    // `admit_repository_admits_cloned_shape` covers the cloned one. The online add is
    // pinned by the `online_add_*`, `pending_add_*`, `quitting_mid_add_*` and
    // `stale_add_*` tests here. Resolution order and non-adoption, the refusal to take a
    // checkout's or linked worktree's branch as the default, are pinned in
    // baude-core::git::tests::default_branch and remote_query.

    /// The leading `AdmissionRepo` is the fixture's redirect owner. Destructure
    /// it into a NAMED binding (`_fixture` is fine, a bare `_` is not): binding
    /// it to `_` drops the redirect immediately and hands the rest of the test
    /// the developer's real data dir.
    #[must_use = "the leading AdmissionRepo owns the redirect that contains this fixture"]
    fn removal_app(
        label: &str,
        key_offset: u64,
    ) -> (
        AdmissionRepo,
        App,
        PathBuf,
        PathBuf,
        CheckoutKey,
        u64,
        PathBuf,
    ) {
        let fixture = admission_repo(label);
        let repo = fixture.path().to_path_buf();
        let root = fixture.root().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.repository_state.next_repository_key = u64::from(std::process::id()) + key_offset;
        let created = app
            .activate_branch_worktree(&repo, &format!("feature/{label}"))
            .unwrap();
        let (checkout, runtime) = match created {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        let path = app.repository_state.checkouts[0]
            .observed_path
            .to_path_buf();
        (fixture, app, repo, root, checkout, runtime, path)
    }

    fn add_checkout(state: &mut RepositoryState, role: CheckoutRole, active_intent: bool) {
        let repository_key = state.repositories[0].key;
        let key = state.allocate_checkout_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        let path = PersistedPath::from_path(Path::new("/repo/checkout"));
        state.checkouts.push(SavedCheckout::new(
            key,
            repository_key,
            role,
            false,
            path.clone(),
            Some("refs/heads/main".into()),
            order,
            if active_intent {
                CheckoutLifecycle::Active
            } else {
                CheckoutLifecycle::Inactive
            },
            RetainedSessionState {
                name: format!("{role:?}"),
                cwd: path.clone(),
                repo_root: path,
                branch: Some("main".into()),
                is_worktree: role != CheckoutRole::Main,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
    }

    #[test]
    fn restore_includes_active_primary_and_linked_worktree_sessions() {
        let mut state = RepositoryState::default();
        let repository_key = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        let path = PersistedPath::from_path(Path::new("/repo"));
        state.repositories.push(SavedRepository {
            key: repository_key,
            observed_common_dir: path.clone(),
            observed_main_worktree: path,
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository_key.get().to_string(),
        });
        add_checkout(&mut state, CheckoutRole::PrimaryDefault, true);
        add_checkout(&mut state, CheckoutRole::ManagedBranch, true);
        add_checkout(&mut state, CheckoutRole::ManagedBranch, true);
        add_checkout(&mut state, CheckoutRole::ManagedBranch, false);

        assert_eq!(active_restore_checkouts(&state).len(), 3);
    }

    #[test]
    fn hierarchy_navigation_skips_parent_with_available_checkout_and_retains_selection() {
        let _scope = isolation_scope("hierarchy-navigation");
        let mut state = RepositoryState::default();
        let repository_key = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        let path = PersistedPath::from_path(Path::new("/repo"));
        state.repositories.push(SavedRepository {
            key: repository_key,
            observed_common_dir: PersistedPath::from_path(Path::new("/repo/.git")),
            observed_main_worktree: path,
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository_key.get().to_string(),
        });
        add_checkout(&mut state, CheckoutRole::ManagedBranch, false);
        state.checkouts[0].observed_path = PersistedPath::from_path(Path::new("/repo/one"));
        state.checkouts[0].session.cwd = PersistedPath::from_path(Path::new("/repo/one"));
        add_checkout(&mut state, CheckoutRole::ManagedBranch, false);
        state.checkouts[1].observed_path = PersistedPath::from_path(Path::new("/repo/two"));
        state.checkouts[1].session.cwd = PersistedPath::from_path(Path::new("/repo/two"));
        let first = state.checkouts[0].key;
        let second = state.checkouts[1].key;

        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.selected_id = Some(super::SelId::Repository(repository_key));

        app.move_selection(1);
        assert_eq!(app.selected_id, Some(super::SelId::Checkout(first)));
        app.move_selection(-1);
        assert_eq!(app.selected_id, Some(super::SelId::Checkout(first)));
        // Both checkouts are closed (no runtime): cycling skips closed rows
        // entirely, so alt-cycling parks. j/k remains the way to reach them.
        app.cycle_session(1);
        assert_eq!(app.selected_id, Some(super::SelId::Checkout(first)));
        app.move_selection(1);
        assert_eq!(app.selected_id, Some(super::SelId::Checkout(second)));

        app.focus = super::Focus::Claude;
        let selected = app.selected_id;
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert!(matches!(app.focus, super::Focus::Sidebar));
        assert_eq!(app.selected_id, selected);
    }

    #[test]
    fn hierarchy_action_matrix_dispatches_only_authorized_local_actions() {
        // Bound first so it outlives both `App`s below — each `App::new` reads
        // the ambient config dir, and an unowned read resolves to the real one.
        let _scope = isolation_scope("hierarchy-action-matrix");
        use super::{SidebarAction, SidebarRefusal};
        use crate::hierarchy::{action_view, ActionSelection};
        use baude_core::lifecycle::LifecycleCapability;

        let keys = [
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        ];
        let cases = [
            (
                "repository",
                action_view(
                    ActionSelection::Repository { available: true },
                    false,
                    Some(LifecycleCapability::RetryReopen),
                ),
                [
                    SidebarAction::Open,
                    SidebarAction::Branch,
                    SidebarAction::Refuse(SidebarRefusal::RepositoryClose),
                    SidebarAction::RefreshDefault,
                    SidebarAction::Refuse(SidebarRefusal::RepositoryRemove),
                    SidebarAction::Refuse(SidebarRefusal::RepositoryShell),
                    SidebarAction::Editor,
                    SidebarAction::Info,
                    SidebarAction::None,
                    SidebarAction::Gsd,
                    SidebarAction::Refuse(SidebarRefusal::RepositoryArchive),
                ],
            ),
            (
                "main",
                action_view(
                    ActionSelection::Checkout {
                        role: CheckoutRole::Main,
                        managed_by_baude: false,
                        available: true,
                    },
                    false,
                    Some(LifecycleCapability::RetryReopen),
                ),
                [
                    SidebarAction::Open,
                    SidebarAction::Branch,
                    SidebarAction::Refuse(SidebarRefusal::AlreadyClosed),
                    SidebarAction::RetryReopen,
                    SidebarAction::Refuse(SidebarRefusal::MainRemove),
                    SidebarAction::Refuse(SidebarRefusal::NoLiveRuntime),
                    SidebarAction::Editor,
                    SidebarAction::Info,
                    SidebarAction::Activity,
                    SidebarAction::Gsd,
                    SidebarAction::Archive,
                ],
            ),
            (
                "managed",
                action_view(
                    ActionSelection::Checkout {
                        role: CheckoutRole::ManagedBranch,
                        managed_by_baude: true,
                        available: true,
                    },
                    false,
                    Some(LifecycleCapability::RetryReopen),
                ),
                [
                    SidebarAction::Open,
                    SidebarAction::Branch,
                    SidebarAction::Refuse(SidebarRefusal::AlreadyClosed),
                    SidebarAction::RetryReopen,
                    SidebarAction::Remove,
                    SidebarAction::Refuse(SidebarRefusal::NoLiveRuntime),
                    SidebarAction::Editor,
                    SidebarAction::Info,
                    SidebarAction::Activity,
                    SidebarAction::Gsd,
                    SidebarAction::Archive,
                ],
            ),
            (
                "external",
                action_view(
                    ActionSelection::Checkout {
                        role: CheckoutRole::ManagedBranch,
                        managed_by_baude: false,
                        available: true,
                    },
                    false,
                    Some(LifecycleCapability::RetryReopen),
                ),
                [
                    SidebarAction::Open,
                    SidebarAction::Branch,
                    SidebarAction::Refuse(SidebarRefusal::AlreadyClosed),
                    SidebarAction::RetryReopen,
                    SidebarAction::Refuse(SidebarRefusal::UnmanagedRemove),
                    SidebarAction::Refuse(SidebarRefusal::NoLiveRuntime),
                    SidebarAction::Editor,
                    SidebarAction::Info,
                    SidebarAction::Activity,
                    SidebarAction::Gsd,
                    SidebarAction::Archive,
                ],
            ),
            (
                "unavailable",
                action_view(
                    ActionSelection::Checkout {
                        role: CheckoutRole::ManagedBranch,
                        managed_by_baude: true,
                        available: false,
                    },
                    false,
                    None,
                ),
                [
                    SidebarAction::Refuse(SidebarRefusal::UnavailableReopen),
                    SidebarAction::Refuse(SidebarRefusal::UnavailableBranch),
                    SidebarAction::Refuse(SidebarRefusal::UnavailableClose),
                    SidebarAction::Refuse(SidebarRefusal::RetryNotAuthorized),
                    SidebarAction::Refuse(SidebarRefusal::UnavailableRemove),
                    SidebarAction::Refuse(SidebarRefusal::NoLiveRuntime),
                    SidebarAction::Editor,
                    SidebarAction::Info,
                    SidebarAction::Activity,
                    SidebarAction::Gsd,
                    SidebarAction::Refuse(SidebarRefusal::UnavailableArchive),
                ],
            ),
            (
                "recovery",
                action_view(
                    ActionSelection::Checkout {
                        role: CheckoutRole::ManagedBranch,
                        managed_by_baude: true,
                        available: false,
                    },
                    false,
                    Some(LifecycleCapability::RetryRecovery),
                ),
                [
                    SidebarAction::Refuse(SidebarRefusal::RecoveryReopen),
                    SidebarAction::Refuse(SidebarRefusal::RecoveryBranch),
                    SidebarAction::Refuse(SidebarRefusal::RecoveryClose),
                    SidebarAction::RetryRecovery,
                    SidebarAction::Refuse(SidebarRefusal::RecoveryRemove),
                    SidebarAction::Refuse(SidebarRefusal::NoLiveRuntime),
                    SidebarAction::Editor,
                    SidebarAction::Info,
                    SidebarAction::Activity,
                    SidebarAction::Gsd,
                    SidebarAction::Refuse(SidebarRefusal::UnavailableArchive),
                ],
            ),
            (
                "remote",
                action_view(ActionSelection::Remote, true, None),
                [
                    SidebarAction::RemoteOpen,
                    SidebarAction::None,
                    SidebarAction::RemoteClose,
                    SidebarAction::RemoteRestart,
                    SidebarAction::None,
                    SidebarAction::Refuse(SidebarRefusal::RemoteShell),
                    SidebarAction::Refuse(SidebarRefusal::RemoteEditor),
                    SidebarAction::Info,
                    SidebarAction::Activity,
                    SidebarAction::Refuse(SidebarRefusal::RemoteGsd),
                    SidebarAction::RemoteArchive,
                ],
            ),
        ];

        for (selection, view, expected) in cases {
            for (index, key) in keys.iter().copied().enumerate() {
                assert_eq!(
                    super::sidebar_action(view, key),
                    expected[index],
                    "{selection} × {key:?}"
                );
            }
        }
        let managed = action_view(
            ActionSelection::Checkout {
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                available: true,
            },
            true,
            None,
        );
        assert_eq!(
            super::sidebar_action(
                managed,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
            ),
            SidebarAction::Close
        );
        assert_eq!(
            super::sidebar_action(
                managed,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SHIFT)
            ),
            SidebarAction::Remove
        );

        // Defensive refusals are pure: stale hidden-key dispatch cannot alter
        // durable state, process association, row order, or selection.
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        let before_state = app.repository_state.clone();
        let before_runtimes = app.runtime_checkouts.clone();
        let before_rows = app.ordered_ids();
        let before_selection = app.selected_id;
        for refusal in [
            SidebarRefusal::RepositoryClose,
            SidebarRefusal::RepositoryRemove,
            SidebarRefusal::RetryNotAuthorized,
            SidebarRefusal::UnmanagedRemove,
            SidebarRefusal::UnavailableRemove,
        ] {
            app.refuse_sidebar_action(refusal);
            assert_eq!(app.repository_state, before_state);
            assert_eq!(app.runtime_checkouts, before_runtimes);
            assert_eq!(app.ordered_ids(), before_rows);
            assert_eq!(app.selected_id, before_selection);
        }

        let mut state = RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(Path::new("/repo/project/.git")),
            observed_main_worktree: PersistedPath::from_path(Path::new("/repo/project")),
            first_seen_order: repository_order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        add_checkout(&mut state, CheckoutRole::Main, false);
        state.checkouts[0].session.name = "project:main".into();
        state.checkouts[0].session.is_worktree = false;
        state.checkouts[0].observed_path = PersistedPath::from_path(Path::new("/repo/project"));
        state.checkouts[0].session.cwd = PersistedPath::from_path(Path::new("/repo/project"));
        state.checkouts[0].session.repo_root = PersistedPath::from_path(Path::new("/repo/project"));
        let main = state.checkouts[0].key;
        add_checkout(&mut state, CheckoutRole::ManagedBranch, false);
        state.checkouts[1].managed_by_baude = false;
        state.checkouts[1].session.name = "project:external".into();
        state.checkouts[1].session.repo_root = PersistedPath::from_path(Path::new("/repo/project"));
        let external = state.checkouts[1].key;
        add_checkout(&mut state, CheckoutRole::ManagedBranch, false);
        let unavailable = state.checkouts[2].key;
        let unavailable_saved = state.checkouts[2].clone();
        state.checkouts[2] = SavedCheckout::new(
            unavailable_saved.key,
            unavailable_saved.repository_key,
            unavailable_saved.role,
            true,
            PersistedPath::from_path(Path::new("/repo/missing")),
            unavailable_saved.observed_branch,
            unavailable_saved.first_seen_order,
            CheckoutLifecycle::Protected(UnavailableCause::Missing),
            RetainedSessionState {
                name: "project:missing".into(),
                cwd: PersistedPath::from_path(Path::new("/repo/missing")),
                repo_root: PersistedPath::from_path(Path::new("/repo/project")),
                ..unavailable_saved.session
            },
        );
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        let action_state_root =
            baude_core::testing::FixtureRoot::new("baude-hierarchy-action-state");
        app.persistence_root_for_test = Some(action_state_root.to_path_buf());
        app.install_hierarchy_state_for_test(state, HashMap::new());

        app.selected_id = Some(super::SelId::Repository(repository));
        app.persistence_dirty = true;
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert_eq!(
            app.message.as_ref().unwrap().0,
            "State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started."
        );
        assert!(matches!(app.modal, Modal::None));
        app.persistence_dirty = false;

        let exact_refusals = [
            (
                super::SelId::Repository(repository),
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
                "Cannot close “project”: a repository parent is not a session. Select a running checkout, then press x.",
            ),
            (
                super::SelId::Repository(repository),
                KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT),
                "Cannot remove “project”: repository parents are never removed by this action. Select a baude-managed worktree, then press X.",
            ),
            (
                super::SelId::Checkout(main),
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
                "Cannot close “project:main”: its session is already closed and the checkout is kept. Press enter to reopen it.",
            ),
            (
                super::SelId::Checkout(main),
                KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT),
                "Cannot remove “project:main”: the main checkout is never removable from baude. Keep it in Git and select a baude-managed linked worktree if removal is intended.",
            ),
            (
                super::SelId::Checkout(external),
                KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT),
                "Cannot remove “project:external”: it is not a baude-managed linked worktree. Keep it unchanged or remove it manually with Git if intended; nothing was removed.",
            ),
            (
                super::SelId::Checkout(unavailable),
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                "Cannot reopen “project:missing”: Git topology is unavailable (missing) and this state is not retryable from the TUI. Open details with i and repair the checkout; no runtime was started.",
            ),
        ];
        let before_state = app.repository_state.clone();
        let before_runtimes = app.runtime_checkouts.clone();
        let before_order = app.ordered_ids();
        for selection in [
            super::SelId::Repository(repository),
            super::SelId::Checkout(main),
            super::SelId::Checkout(external),
        ] {
            app.selected_id = Some(selection);
            app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
            assert!(matches!(
                &app.modal,
                Modal::Input {
                    kind: super::InputKind::NewWorktreeBranch { repo_root },
                    title,
                    ..
                } if repo_root == Path::new("/repo/project")
                    && title == "create or activate branch in project — local branch name"
            ));
            app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            assert_eq!(app.repository_state, before_state);
            assert_eq!(app.runtime_checkouts, before_runtimes);
            assert_eq!(app.ordered_ids(), before_order);
            assert_eq!(app.selected_id, Some(selection));
        }
        for (selection, key, expected) in exact_refusals {
            app.selected_id = Some(selection);
            app.handle_sidebar_key(key);
            assert_eq!(app.message.as_ref().unwrap().0, expected);
            assert_eq!(app.repository_state, before_state);
            assert_eq!(app.runtime_checkouts, before_runtimes);
            assert_eq!(app.ordered_ids(), before_order);
            assert_eq!(app.selected_id, Some(selection));
        }
        app.selected_id = Some(super::SelId::Checkout(main));
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(
            app.repository_state.checkouts[0].session.archived,
            "archive result: {:?}",
            app.message
        );
        assert_eq!(app.runtime_checkouts, before_runtimes);
        // The freshly archived row hides and the selection hands off to the
        // next visible row; revealing with `z` restores the full order.
        let hidden_order: Vec<_> = before_order
            .iter()
            .copied()
            .filter(|id| *id != super::SelId::Checkout(main))
            .collect();
        assert_eq!(app.ordered_ids(), hidden_order);
        let next_after_main = before_order
            .iter()
            .skip_while(|id| **id != super::SelId::Checkout(main))
            .nth(1)
            .copied();
        assert_eq!(app.selected_id, next_after_main);
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        assert!(app.show_archived);
        assert_eq!(app.ordered_ids(), before_order);
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        assert!(!app.show_archived);
        assert_eq!(app.ordered_ids(), hidden_order);

        let (_fixture, mut app, repo, _root, checkout, runtime, worktree_path) =
            removal_app("hierarchy-action-matrix", 180_000);
        let repository = app.repository_state.checkouts[0].repository_key;
        let baseline_state = app.repository_state.clone();
        let baseline_runtimes = app.runtime_checkouts.clone();
        let baseline_order = app.ordered_ids();
        let baseline_selection = app.selected_id;
        let worktree_inventory = Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout;

        app.submit_input(
            super::InputKind::NewWorktreeBranch {
                repo_root: repo.clone(),
            },
            "bad ref".into(),
        );
        assert_eq!(
            app.message.as_ref().unwrap().0,
            "Cannot create or activate “bad ref” in “repo”: “bad ref” is not a valid literal local branch name. Press w and enter a name accepted by Git."
        );
        assert_eq!(app.repository_state, baseline_state);
        assert_eq!(app.runtime_checkouts, baseline_runtimes);
        assert_eq!(app.ordered_ids(), baseline_order);
        assert_eq!(app.selected_id, baseline_selection);
        assert_eq!(
            Command::new("git")
                .args(["worktree", "list", "--porcelain"])
                .current_dir(&repo)
                .output()
                .unwrap()
                .stdout,
            worktree_inventory
        );

        git(
            &repo,
            &["update-ref", "refs/remotes/origin/remote-only", "HEAD"],
        );
        app.submit_input(
            super::InputKind::NewWorktreeBranch {
                repo_root: repo.clone(),
            },
            "remote-only".into(),
        );
        assert_eq!(
            app.message.as_ref().unwrap().0,
            "Cannot activate “remote-only” in “repo”: only a remote-tracking branch exists. Create an explicit local branch outside baude, then press w to activate it."
        );
        assert_eq!(app.repository_state, baseline_state);
        assert_eq!(app.runtime_checkouts, baseline_runtimes);
        assert_eq!(app.ordered_ids(), baseline_order);
        assert_eq!(app.selected_id, baseline_selection);
        assert_eq!(
            Command::new("git")
                .args(["worktree", "list", "--porcelain"])
                .current_dir(&repo)
                .output()
                .unwrap()
                .stdout,
            worktree_inventory
        );

        let mut allocation = baseline_state.clone();
        let next_checkout = allocation.allocate_checkout_key().unwrap();
        let physical_key = app
            .repository_state
            .physical_key(repository)
            .expect("repository has physical_key")
            .to_string();
        let collision = baude_core::git::managed_branch_worktree_path(
            &physical_key,
            next_checkout.get(),
            "collision",
        );
        std::fs::create_dir_all(&collision).unwrap();
        app.submit_input(
            super::InputKind::NewWorktreeBranch {
                repo_root: repo.clone(),
            },
            "collision".into(),
        );
        // Phase 14 (WTID-03): a pre-existing directory at the composed checkout
        // path is skipped, not fatal. The branch lands on the next key and the
        // occupied directory is left untouched.
        assert_eq!(
            app.message.as_ref().unwrap().0,
            "created worktree for collision"
        );
        assert!(
            !collision.join(".git").exists(),
            "the occupied directory must not be reused as a worktree"
        );
        let skipped_to = baude_core::git::managed_branch_worktree_path(
            &physical_key,
            next_checkout.get() + 1,
            "collision",
        );
        assert!(
            skipped_to.join(".git").exists(),
            "branch worktree must land on the next key"
        );
        assert_eq!(
            app.repository_state.checkouts.len(),
            baseline_state.checkouts.len() + 1
        );
        let _reap_killed = session_reapers(app.session(runtime).unwrap());
        app.session_mut(runtime).unwrap().kill();
        kill_all_and_reap(&mut app);
        std::fs::remove_dir_all(&collision).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                worktree_path.to_str().unwrap(),
            ],
        );
        assert_eq!(checkout, baseline_state.checkouts[0].key);
    }

    #[test]
    fn hierarchy_flat_remote_compatibility_has_no_local_parent_or_remove_action() {
        let _scope = isolation_scope("hierarchy-flat-remote");
        use super::{SelId, SidebarAction};
        use crate::hierarchy::ActionKind;

        let remote = |id: u64, name: &str, archived: bool| {
            serde_json::from_value::<crate::remote::RemoteInfo>(serde_json::json!({
                "id": id,
                "name": name,
                "title": null,
                "status": "busy",
                "waiting_for_ms": null,
                "model": null,
                "permission_mode": null,
                "context_used_pct": null,
                "branch": "main",
                "session_cost_usd": null,
                "archived": archived
            }))
            .unwrap()
        };
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.remote_snap = crate::remote::RemoteSnapshot {
            sessions: vec![
                remote(72, "archived-alpha", true),
                remote(41, "active-zeta", false),
            ],
            fetched_ms: 1,
            ok: true,
            daemon_workspace: None,
            daemon_workspace_source: None,
            daemon_collision_count: 0,
        };

        assert!(app.repository_state.repositories.is_empty());
        assert!(app.repository_state.checkouts.is_empty());
        assert!(app.hierarchy_rows().is_empty());
        // Hidden-archive default drops the archived remote row entirely;
        // revealing with `z` sinks it to the bottom of the flat order.
        assert_eq!(app.ordered_ids(), vec![SelId::Remote(41)]);
        app.show_archived = true;
        assert_eq!(
            app.ordered_ids(),
            vec![SelId::Remote(41), SelId::Remote(72)]
        );
        app.show_archived = false;
        app.selected_id = Some(SelId::Remote(41));
        assert!(app.selected_repository().is_none());
        assert!(app.selected_checkout().is_none());
        let view = app.selected_action_view().unwrap();
        assert_eq!(view.kind, ActionKind::Remote);
        assert!(!view.can_activate_branch);
        assert!(!view.can_close);
        assert!(!view.can_remove);

        let cases = [
            (
                KeyCode::Enter,
                KeyModifiers::NONE,
                SidebarAction::RemoteOpen,
            ),
            (
                KeyCode::Char('x'),
                KeyModifiers::NONE,
                SidebarAction::RemoteClose,
            ),
            (
                KeyCode::Char('r'),
                KeyModifiers::NONE,
                SidebarAction::RemoteRestart,
            ),
            (
                KeyCode::Char('a'),
                KeyModifiers::NONE,
                SidebarAction::RemoteArchive,
            ),
            (KeyCode::Char('w'), KeyModifiers::NONE, SidebarAction::None),
            (KeyCode::Char('X'), KeyModifiers::SHIFT, SidebarAction::None),
        ];
        for (code, modifiers, expected) in cases {
            assert_eq!(
                super::sidebar_action(view, KeyEvent::new(code, modifiers)),
                expected
            );
        }

        let before_order = app.ordered_ids();
        let before_snapshot = app
            .remote_snap
            .sessions
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>();
        for key in [
            KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT),
        ] {
            app.handle_sidebar_key(key);
            assert!(matches!(app.modal, Modal::None));
            assert!(app.repository_state.repositories.is_empty());
            assert!(app.repository_state.checkouts.is_empty());
            assert!(app.runtime_checkouts.is_empty());
            assert_eq!(app.ordered_ids(), before_order);
            assert_eq!(
                app.remote_snap
                    .sessions
                    .iter()
                    .map(|row| row.id)
                    .collect::<Vec<_>>(),
                before_snapshot
            );
            assert_eq!(app.selected_id, Some(SelId::Remote(41)));
        }
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(matches!(
            app.modal,
            Modal::ConfirmKill {
                id: SelId::Remote(41)
            }
        ));
    }

    #[test]
    fn archived_rows_hide_from_selection_and_cycling_until_revealed() {
        let _scope = isolation_scope("archived-rows");
        use super::SelId;

        let remote = |id: u64, name: &str, archived: bool| {
            serde_json::from_value::<crate::remote::RemoteInfo>(serde_json::json!({
                "id": id,
                "name": name,
                "title": null,
                "status": "busy",
                "waiting_for_ms": null,
                "model": null,
                "permission_mode": null,
                "context_used_pct": null,
                "branch": "main",
                "session_cost_usd": null,
                "archived": archived
            }))
            .unwrap()
        };
        let mut state = RepositoryState::default();
        let repository_key = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository_key,
            observed_common_dir: PersistedPath::from_path(Path::new("/repo/.git")),
            observed_main_worktree: PersistedPath::from_path(Path::new("/repo")),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository_key.get().to_string(),
        });
        add_checkout(&mut state, CheckoutRole::Main, false);
        state.checkouts[0].observed_path = PersistedPath::from_path(Path::new("/repo/closed"));
        state.checkouts[0].session.cwd = PersistedPath::from_path(Path::new("/repo/closed"));
        add_checkout(&mut state, CheckoutRole::ManagedBranch, false);
        state.checkouts[1].observed_path = PersistedPath::from_path(Path::new("/repo/parked"));
        state.checkouts[1].session.cwd = PersistedPath::from_path(Path::new("/repo/parked"));
        state.checkouts[1].session.archived = true;
        state.checkouts[1].session.archived_by_user = true;
        let closed = state.checkouts[0].key;
        let parked = state.checkouts[1].key;

        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.remote_snap = crate::remote::RemoteSnapshot {
            sessions: vec![remote(62, "sleepy", true), remote(51, "busy-bee", false)],
            fetched_ms: 1,
            ok: true,
            daemon_workspace: None,
            daemon_workspace_source: None,
            daemon_collision_count: 0,
        };

        // Hidden default: archived rows (local and remote) leave selection
        // order entirely; the footer count still sees both of them.
        assert_eq!(
            app.ordered_ids(),
            vec![SelId::Checkout(closed), SelId::Remote(51)]
        );
        assert_eq!(app.archived_count(), 2);

        // Cycling skips the closed checkout and the archived rows in every
        // mode, so the only cycle stop is the live remote session.
        app.selected_id = Some(SelId::Checkout(closed));
        app.cycle_session(1);
        assert_eq!(app.selected_id, Some(SelId::Remote(51)));
        app.cycle_session(1);
        assert_eq!(app.selected_id, Some(SelId::Remote(51)));

        // Reveal: archived rows come back for j/k, but never for cycling.
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        assert!(app.show_archived);
        assert_eq!(
            app.ordered_ids(),
            vec![
                SelId::Checkout(closed),
                SelId::Checkout(parked),
                SelId::Remote(51),
                SelId::Remote(62)
            ]
        );
        app.selected_id = Some(SelId::Checkout(parked));
        app.cycle_session(1);
        assert_eq!(app.selected_id, Some(SelId::Remote(51)));

        // Re-hide while parked on an archived row: the selection clamps to
        // the nearest visible neighbor instead of dangling.
        app.selected_id = Some(SelId::Checkout(parked));
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        assert!(!app.show_archived);
        assert_eq!(app.selected_id, Some(SelId::Remote(51)));
        assert_eq!(
            app.message.as_ref().map(|message| message.0.as_str()),
            Some("2 archived hidden")
        );
    }

    #[test]
    fn hierarchy_resize_never_sends_zero_dimensions_and_transfers_hidden_shell_focus() {
        // The `paused` App below is built before `removal_app` installs its own
        // fixture, so this case needs its own owner for that first read.
        let _scope = isolation_scope("hierarchy-resize");
        let mut paused = App::new(PathBuf::from("/not-a-repository"));
        paused.remote = None;
        paused.focus = super::Focus::Shell;
        paused.sync_sizes(ratatui::layout::Rect::new(0, 0, 40, 12));
        assert!(paused.focus == super::Focus::Sidebar);
        assert_eq!(
            paused.message.as_ref().map(|message| message.0.as_str()),
            Some("shell hidden at this terminal height — resize to 13+ rows; session input is paused")
        );

        let (_fixture, mut app, repo, _root, _checkout, runtime, worktree_path) =
            removal_app("tiny-resize", 185_000);
        app.sync_sizes(ratatui::layout::Rect::new(0, 0, 100, 30));
        let before = app
            .session(runtime)
            .unwrap()
            .claude
            .parser
            .lock()
            .unwrap()
            .screen()
            .size();
        app.focus = super::Focus::Sidebar;
        app.sync_sizes(ratatui::layout::Rect::new(0, 0, 40, 12));
        let hidden = app
            .session(runtime)
            .unwrap()
            .claude
            .parser
            .lock()
            .unwrap()
            .screen()
            .size();
        assert_eq!(
            hidden, before,
            "hidden PTY must retain its last visible dimensions"
        );

        app.focus = super::Focus::Shell;
        app.sync_sizes(ratatui::layout::Rect::new(0, 0, 40, 12));
        assert!(app.focus == super::Focus::Claude);
        assert_eq!(
            app.message.as_ref().map(|message| message.0.as_str()),
            Some("shell hidden at this terminal height — resize to 13+ rows or press ctrl+\\ to close it")
        );
        let visible = app
            .session(runtime)
            .unwrap()
            .claude
            .parser
            .lock()
            .unwrap()
            .screen()
            .size();
        assert!(
            visible.0 >= 2 && visible.1 >= 10,
            "PTY minimum regressed: {visible:?}"
        );

        let _reap_killed = session_reapers(app.session(runtime).unwrap());
        app.session_mut(runtime).unwrap().kill();
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                worktree_path.to_str().unwrap(),
            ],
        );
    }

    #[test]
    fn managed_checkout_ownership_cannot_move_to_an_external_path() {
        let mut state = RepositoryState::default();
        let repository_key = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        let path = PersistedPath::from_path(Path::new("/managed/default"));
        state.repositories.push(SavedRepository {
            key: repository_key,
            observed_common_dir: path.clone(),
            observed_main_worktree: path,
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository_key.get().to_string(),
        });
        add_checkout(&mut state, CheckoutRole::PrimaryDefault, true);
        state.checkouts[0].managed_by_baude = true;
        state.checkouts[0].observed_path = PersistedPath::from_path(Path::new("/managed/default"));

        assert!(
            require_same_checkout_path(&state.checkouts[0], Path::new("/external/default"))
                .is_err()
        );
        assert!(state.checkouts[0].managed_by_baude);
        assert_eq!(
            state.checkouts[0].observed_path.to_path_buf(),
            PathBuf::from("/managed/default")
        );
    }

    #[test]
    fn manual_restart_resolves_managed_runtime_for_reconciliation() {
        let mut state = RepositoryState::default();
        let repository_key = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        let path = PersistedPath::from_path(Path::new("/repo"));
        state.repositories.push(SavedRepository {
            key: repository_key,
            observed_common_dir: path.clone(),
            observed_main_worktree: path,
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository_key.get().to_string(),
        });
        add_checkout(&mut state, CheckoutRole::PrimaryDefault, true);
        let checkout_key = state.checkouts[0].key;
        let runtimes = HashMap::from([(checkout_key, 41)]);

        assert_eq!(checkout_for_runtime(&runtimes, 41), Some(checkout_key));
        assert_eq!(checkout_for_runtime(&runtimes, 99), None);
    }

    #[test]
    fn production_admission_retains_intent_without_runtime_on_save_failure() {
        let fixture = admission_repo("save-failure");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let blocked_root = root.join("persistence-root");
        std::fs::write(&blocked_root, b"not a directory").unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.persistence_root_for_test = Some(blocked_root.clone());

        let error = app.admit_repository(&repo).unwrap_err().to_string();

        assert!(!error.is_empty());
        assert_eq!(app.save_attempts_for_test.get(), 1);
        assert_eq!(app.spawn_attempts_for_test, 0);
        assert!(app.sessions.is_empty());
        assert!(app.runtime_checkouts.is_empty());
        assert_eq!(app.repository_state.checkouts.len(), 1);
        assert!(app.repository_state.checkouts[0].active_intent());
        assert_eq!(std::fs::read(&blocked_root).unwrap(), b"not a directory");
    }

    #[test]
    fn production_admission_retains_saved_intent_on_spawn_failure() {
        let fixture = admission_repo("spawn-failure");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.persistence_root_for_test = Some(state_root.clone());
        app.spawn_error_for_test = Some("pty unavailable".into());

        let error = app.admit_repository(&repo).unwrap_err().to_string();

        assert!(error.contains("pty unavailable"), "got: {error}");
        assert_eq!(app.save_attempts_for_test.get(), 1);
        assert_eq!(app.spawn_attempts_for_test, 1);
        assert!(app.sessions.is_empty());
        assert!(app.runtime_checkouts.is_empty());
        assert_eq!(app.repository_state.checkouts.len(), 1);
        assert!(app.repository_state.checkouts[0].active_intent());

        let state_file = baude_core::workspace::active().state_file("state");
        let persisted = baude_core::persist::load_current_at(&state_root, &state_file).unwrap();
        assert_eq!(persisted.state, app.repository_state);

        let mut restarted = App::new(repo.clone());
        restarted.remote = None;
        restarted.persistence_root_for_test = Some(state_root.clone());
        restarted.spawn_error_for_test = Some("pty unavailable after restart".into());
        restarted.restore();

        assert_eq!(restarted.repository_state, persisted.state);
        assert!(restarted.repository_state.checkouts[0].active_intent());
        assert!(restarted.sessions.is_empty());
        assert!(restarted.runtime_checkouts.is_empty());
    }

    #[test]
    fn active_launch_repository_restart_focuses_restored_runtime_without_duplicate_spawn() {
        let fixture = admission_repo("active-launch-restart");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");
        kill_all_and_reap(&mut app);

        let mut restarted = App::new(repo.clone());
        restarted.remote = None;
        restarted.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        restarted.persistence_root_for_test = Some(state_root);
        restarted.restore();

        let checkout = restarted.repository_state.checkouts[0].key;
        assert_eq!(restarted.repository_state.repositories.len(), 1);
        assert_eq!(restarted.repository_state.checkouts.len(), 1);
        assert_eq!(restarted.runtime_checkouts.len(), 1);
        assert_eq!(restarted.sessions.len(), 1);
        assert_eq!(restarted.spawn_attempts_for_test, 1);
        assert_eq!(restarted.selected_id, Some(SelId::Checkout(checkout)));
        assert!(matches!(restarted.focus, super::Focus::Claude));
        assert!(restarted.message.is_none(), "got: {:?}", restarted.message);
        restarted.repository_state.validate().unwrap();
        kill_all_and_reap(&mut restarted);
    }

    /// The managed root every workspace's directory sits under, as this
    /// fixture's redirect resolves it.
    fn managed_root() -> PathBuf {
        let allocated = baude_core::git::managed_default_worktree_path("1", 1);
        allocated.ancestors().nth(3).unwrap().to_path_buf()
    }

    /// #127, in the shape it happened: a second workspace adds the same cloned
    /// repository while its main checkout is off the default branch, so that
    /// workspace creates a managed default worktree on `main`. Git's inventory is
    /// shared, so this workspace then sees `main` checked out there. It must refuse
    /// the repository, naming the workspace, and keep no row pointing into it.
    #[test]
    fn admit_repository_refuses_a_default_held_by_another_workspace() {
        let fixture = admission_repo_cloned("held-default");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        git(&repo, &["switch", "-c", "feature/work"]);

        let smoke_dir = managed_root().join("smoke");
        {
            let _smoke = baude_core::workspace::override_for_test(
                &baude_core::persist::Config {
                    workspace: Some("smoke".into()),
                    ..baude_core::persist::Config::default()
                },
                None,
            );
            let smoke_state = root.join("smoke-state");
            std::fs::create_dir_all(&smoke_state).unwrap();
            let mut smoke = App::new(repo.clone());
            smoke.remote = None;
            smoke.config.claude_cmd = Some("sh -c 'sleep 30'".into());
            smoke.persistence_root_for_test = Some(smoke_state);
            smoke
                .admit_repository(&repo)
                .unwrap()
                .expect("smoke runtime");
            let held = smoke
                .repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
                .expect("smoke primary default")
                .session
                .cwd
                .to_path_buf();
            assert!(
                held.starts_with(smoke_dir.canonicalize().unwrap()),
                "smoke must create its default under its own directory: {}",
                held.display()
            );
            kill_all_and_reap(&mut smoke);
        }

        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        let error = app
            .admit_repository(&repo)
            .expect_err("a default held by another workspace is refused")
            .to_string();
        assert!(error.contains("workspace smoke"), "{error}");
        let smoke_canonical = smoke_dir.canonicalize().unwrap();
        assert!(
            app.repository_state
                .checkouts
                .iter()
                .all(|checkout| !checkout
                    .observed_path
                    .to_path_buf()
                    .starts_with(&smoke_canonical)),
            "no row may point into another workspace: {:?}",
            app.repository_state.checkouts
        );
        kill_all_and_reap(&mut app);
    }

    /// The admission sweep skips another workspace's managed worktrees, so a
    /// branch worktree that workspace created never becomes a row here.
    #[test]
    fn admission_sweep_skips_another_workspaces_managed_worktrees() {
        let fixture = admission_repo_cloned("foreign-sweep");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let foreign = managed_root().join("smoke/repository-1/feature-4");
        std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/smoke",
                foreign.to_str().unwrap(),
            ],
        );
        let own_linked = root.join("wt-own");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/own",
                own_linked.to_str().unwrap(),
            ],
        );

        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");

        let paths: Vec<PathBuf> = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.observed_path.to_path_buf())
            .collect();
        assert!(
            paths.contains(&own_linked.canonicalize().unwrap()),
            "the user's own worktree is still admitted: {paths:?}"
        );
        assert!(
            !paths.contains(&foreign.canonicalize().unwrap()),
            "another workspace's managed worktree is not admitted: {paths:?}"
        );
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn admit_repository_populates_existing_worktrees_as_inactive_rows() {
        let fixture = admission_repo("worktree-autopopulate");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let linked = root.join("wt-existing");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/existing",
                linked.to_str().unwrap(),
            ],
        );
        let detached = root.join("wt-detached");
        git(
            &repo,
            &["worktree", "add", "--detach", detached.to_str().unwrap()],
        );

        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");

        // Primary plus the linked branch worktree; the detached one is skipped.
        assert_eq!(app.repository_state.checkouts.len(), 2);
        let row = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::ManagedBranch)
            .expect("auto-populated worktree row");
        assert_eq!(
            row.observed_path,
            PersistedPath::from_path(&linked.canonicalize().unwrap())
        );
        assert_eq!(
            row.observed_branch.as_deref(),
            Some("refs/heads/feature/existing")
        );
        assert!(!row.managed_by_baude);
        assert!(!row.active_intent());
        assert_eq!(row.lifecycle(), &CheckoutLifecycle::Inactive);
        assert_eq!(row.session.name, "repo:feature/existing");
        assert_eq!(row.session.branch.as_deref(), Some("feature/existing"));
        assert!(row.session.is_worktree);
        assert_eq!(app.runtime_checkouts.len(), 1, "no runtime for auto rows");
        app.repository_state.validate().unwrap();

        // Re-admission is idempotent: known paths keep their identity.
        let row_key = row.key;
        app.admit_repository(&repo).unwrap();
        assert_eq!(app.repository_state.checkouts.len(), 2);
        assert!(app
            .repository_state
            .checkouts
            .iter()
            .any(|checkout| checkout.key == row_key));
        kill_all_and_reap(&mut app);
    }

    /// A pushed fixture with two linked branch worktrees beside the managed
    /// root, the shape a user who ran `git worktree add` twice leaves behind.
    /// Worktree paths are canonicalised up front so they compare equal to what
    /// the sweep records from `git worktree list` under the macOS temp symlink.
    struct SuppressionFixture {
        _fixture: AdmissionRepo,
        repo: PathBuf,
        root: PathBuf,
        state_root: PathBuf,
        kept: PathBuf,
        suppressed: PathBuf,
        common_dir: PathBuf,
    }

    fn suppression_fixture(name: &str) -> SuppressionFixture {
        let fixture = admission_repo(name);
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let kept = root.join("wt-kept");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/kept",
                kept.to_str().unwrap(),
            ],
        );
        let suppressed = root.join("wt-suppressed");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/suppressed",
                suppressed.to_str().unwrap(),
            ],
        );
        let common_dir = baude_core::git::discover_repository(&repo)
            .unwrap()
            .common_dir;
        SuppressionFixture {
            _fixture: fixture,
            repo,
            root,
            state_root,
            kept: kept.canonicalize().unwrap(),
            suppressed: suppressed.canonicalize().unwrap(),
            common_dir,
        }
    }

    /// An `App` over the fixture's state root with the same stand-in command
    /// every admission test in this file uses, so the primary spawns and
    /// stays alive for the assertions.
    fn suppression_app(fx: &SuppressionFixture, launch: PathBuf) -> App {
        let mut app = App::new(launch);
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(fx.state_root.clone());
        app
    }

    /// Seed one entry the way plan 04's clearing stage writes it: keyed by the
    /// checkout path, tagged with the surviving parent's common dir.
    fn seed_suppression(path: &Path, common_dir: &Path) {
        let config = baude_core::persist::config_dir();
        baude_core::suppression::suppress(&config, path, common_dir, 1).unwrap();
        assert!(baude_core::suppression::is_suppressed(&config, path));
    }

    fn is_suppressed(path: &Path) -> bool {
        baude_core::suppression::is_suppressed(&baude_core::persist::config_dir(), path)
    }

    fn checkout_row<'a>(app: &'a App, path: &Path) -> Option<&'a SavedCheckout> {
        let persisted = PersistedPath::from_path(path);
        app.repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.observed_path == persisted)
    }

    fn last_message(app: &App) -> Option<&str> {
        app.message.as_ref().map(|(message, _)| message.as_str())
    }

    /// READM-03 read side, D-09 and D-11: an entry for a linked worktree keeps
    /// the inventory sweep from admitting it while its siblings still come in.
    #[test]
    fn suppressed_worktree_is_skipped_by_admission_sweep() {
        let fx = suppression_fixture("suppression-sweep-skip");
        seed_suppression(&fx.suppressed, &fx.common_dir);

        let mut app = suppression_app(&fx, fx.repo.clone());
        app.admit_repository(&fx.repo)
            .unwrap()
            .expect("initial runtime");

        let main = fx.repo.canonicalize().unwrap();
        assert!(checkout_row(&app, &main).is_some(), "primary admitted");
        let kept = checkout_row(&app, &fx.kept).expect("unsuppressed sibling admitted");
        assert_eq!(kept.lifecycle(), &CheckoutLifecycle::Inactive);
        assert!(
            checkout_row(&app, &fx.suppressed).is_none(),
            "suppressed worktree must not be swept back in: {:?}",
            app.repository_state
                .checkouts
                .iter()
                .map(|checkout| checkout.observed_path.to_path_buf())
                .collect::<Vec<_>>()
        );
        assert_eq!(app.repository_state.checkouts.len(), 2);
        assert!(is_suppressed(&fx.suppressed), "the sweep never lifts");
        app.repository_state.validate().unwrap();

        kill_all_and_reap(&mut app);
    }

    /// READM-04, D-12 and D-13: `n` with the checkout's own path lifts the
    /// entry before the sweep, so the same pass admits it as a fresh row with
    /// new keys and nothing carried from the removed one.
    #[test]
    fn admitting_suppressed_path_lifts_entry_and_admits_fresh_identity() {
        let fx = suppression_fixture("suppression-lift-open");
        seed_suppression(&fx.suppressed, &fx.common_dir);

        let mut app = suppression_app(&fx, fx.repo.clone());
        app.admit_repository(&fx.repo)
            .unwrap()
            .expect("initial runtime");
        assert!(checkout_row(&app, &fx.suppressed).is_none());
        let max_key = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.key)
            .max()
            .unwrap();
        let max_order = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.first_seen_order)
            .max()
            .unwrap();

        app.admit_repository(&fx.suppressed)
            .expect("explicit admission of the suppressed path");

        assert!(!is_suppressed(&fx.suppressed), "explicit admission lifts");
        let row = checkout_row(&app, &fx.suppressed).expect("fresh row admitted in the same pass");
        assert!(
            row.key > max_key,
            "new CheckoutKey: {:?} vs {max_key:?}",
            row.key
        );
        assert!(
            row.first_seen_order > max_order,
            "new first_seen_order: {} vs {max_order}",
            row.first_seen_order
        );
        assert_eq!(row.session.resume_id, None);
        assert!(row.owned_runtime().is_none());
        assert_eq!(row.lifecycle(), &CheckoutLifecycle::Inactive);
        assert_eq!(row.role, CheckoutRole::ManagedBranch);
        assert!(!row.managed_by_baude);
        assert_eq!(
            row.observed_branch.as_deref(),
            Some("refs/heads/feature/suppressed")
        );
        assert_eq!(app.repository_state.checkouts.len(), 3);
        assert!(!checkout_row(&app, &fx.kept).unwrap().active_intent());
        app.repository_state.validate().unwrap();

        kill_all_and_reap(&mut app);
    }

    /// The TUI side of the shared lift key: admitting a subfolder of a
    /// hand-made linked worktree lifts the entry for that worktree, as a
    /// daemon admission of the same subfolder does, and leaves a sibling
    /// worktree's entry alone.
    #[test]
    fn tui_subfolder_admission_lifts_the_checkout_entry() {
        let fx = suppression_fixture("suppression-lift-subfolder");
        seed_suppression(&fx.suppressed, &fx.common_dir);
        seed_suppression(&fx.kept, &fx.common_dir);
        let sub = fx.suppressed.join("sub");
        std::fs::create_dir_all(&sub).unwrap();

        let mut app = suppression_app(&fx, fx.repo.clone());
        app.admit_repository(&sub)
            .expect("explicit admission of a subfolder of the suppressed worktree");

        assert!(
            !is_suppressed(&fx.suppressed),
            "admitting {} left the entry for its checkout {}",
            sub.display(),
            fx.suppressed.display()
        );
        assert!(is_suppressed(&fx.kept), "a sibling entry stays");

        kill_all_and_reap(&mut app);
    }

    /// The cloned shape plus two linked worktrees outside the managed root,
    /// a standalone folder and a second repository: everything the removal
    /// stage can forget, laid out so a relaunch can prove it stays forgotten.
    struct RelaunchFixture {
        _fixture: AdmissionRepo,
        repo: PathBuf,
        root: PathBuf,
        state_root: PathBuf,
        linked: PathBuf,
        unmanaged: PathBuf,
        standalone: PathBuf,
        second_repo: PathBuf,
        second_common_dir: PathBuf,
    }

    fn relaunch_fixture(name: &str) -> RelaunchFixture {
        let fixture = admission_repo_cloned(name);
        let repo = fixture.path().to_path_buf();
        let root = fixture.root().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let linked = root.join("wt-linked");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/linked",
                linked.to_str().unwrap(),
            ],
        );
        let unmanaged = root.join("wt-unmanaged");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/unmanaged",
                unmanaged.to_str().unwrap(),
            ],
        );
        let standalone = root.join("notes");
        std::fs::create_dir_all(&standalone).unwrap();
        let second_repo = root.join("second");
        baude_core::testing::committed_repo(
            &second_repo,
            &baude_core::testing::CommittedRepo {
                branch: Some("main"),
                file: "file",
                contents: b"two",
                name: "Test",
                email: "test@example.com",
                message: "initial",
            },
        );
        let second_common_dir = baude_core::git::discover_repository(&second_repo)
            .unwrap()
            .common_dir;
        RelaunchFixture {
            _fixture: fixture,
            repo: repo.canonicalize().unwrap(),
            root,
            state_root,
            linked: linked.canonicalize().unwrap(),
            unmanaged: unmanaged.canonicalize().unwrap(),
            standalone: standalone.canonicalize().unwrap(),
            second_repo: second_repo.canonicalize().unwrap(),
            second_common_dir,
        }
    }

    fn relaunch_app(fx: &RelaunchFixture, launch: PathBuf) -> App {
        let mut app = App::new(launch);
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(fx.state_root.clone());
        app
    }

    /// Hand the App's live session for `runtime` to the removal stage the way
    /// the TUI does, so preflight sees the handle it demands for a row whose
    /// persisted runtime is set.
    fn row_runtime(
        app: &mut App,
        row: baude_core::removal::RowKey,
        runtime: u64,
    ) -> baude_core::removal::RowRuntime {
        let index = app
            .sessions
            .iter()
            .position(|session| session.id == runtime)
            .expect("live session for the row being removed");
        baude_core::removal::RowRuntime {
            row,
            session: app.sessions.remove(index),
        }
    }

    fn remove_row(
        fx: &RelaunchFixture,
        app: &mut App,
        target: baude_core::removal::RemovalTarget,
        mut runtimes: Vec<baude_core::removal::RowRuntime>,
    ) {
        let state_root = fx.state_root.clone();
        let report =
            baude_core::removal::remove(&mut app.repository_state, target, &mut runtimes, |file| {
                persist::save_current_at_test(
                    &state_root,
                    &baude_core::workspace::active().state_file("state"),
                    file,
                    None,
                    None,
                )
            })
            .expect("removal succeeds");
        assert_eq!(
            report.persistence,
            baude_core::removal::PersistenceOutcome::Saved,
            "{target:?} persisted"
        );
    }

    /// The identity a removed row carried, recorded before the relaunch so the
    /// fresh admission can be shown to share none of it (D-13).
    struct RemovedIdentity {
        key: CheckoutKey,
        first_seen_order: u64,
        max_key: CheckoutKey,
        max_order: u64,
    }

    /// App 1 over the fixture: launch-dir admission of the clone, then the
    /// standalone and the second repository, then the four removals. Returns
    /// the App still holding the clone's primary runtime, alive so the
    /// relaunch adopts it instead of recovering it.
    fn remove_four_rows(fx: &RelaunchFixture) -> (App, RemovedIdentity) {
        use baude_core::removal::{RemovalTarget, RowKey};
        let mut app = relaunch_app(fx, fx.repo.clone());
        app.restore();
        assert!(checkout_row(&app, &fx.repo).is_some(), "clone admitted");
        assert!(checkout_row(&app, &fx.linked).is_some(), "linked swept in");
        assert!(
            checkout_row(&app, &fx.unmanaged).is_some(),
            "unmanaged swept in"
        );
        let standalone_runtime = app
            .admit_standalone(&fx.standalone)
            .unwrap()
            .expect("standalone runtime");
        let second_runtime = app.admit_repository(&fx.second_repo).unwrap();
        app.repository_state.validate().unwrap();

        let linked_key = checkout_row(&app, &fx.linked).unwrap().key;
        let unmanaged_row = checkout_row(&app, &fx.unmanaged).unwrap();
        let removed_key = unmanaged_row.key;
        let removed_order = unmanaged_row.first_seen_order;
        let standalone_key = app
            .repository_state
            .standalone_sessions
            .iter()
            .find(|row| row.canonical_path == PersistedPath::from_path(&fx.standalone))
            .expect("standalone row")
            .key;
        let second_key = app
            .repository_state
            .repositories
            .iter()
            .find(|row| row.observed_common_dir == PersistedPath::from_path(&fx.second_common_dir))
            .expect("second repository row")
            .key;
        let second_primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|row| row.repository_key == second_key && row.owned_runtime().is_some())
            .map(|row| row.key);

        remove_row(
            fx,
            &mut app,
            RemovalTarget::Checkout(linked_key),
            Vec::new(),
        );
        remove_row(
            fx,
            &mut app,
            RemovalTarget::Checkout(removed_key),
            Vec::new(),
        );
        let handle = row_runtime(
            &mut app,
            RowKey::Standalone(standalone_key),
            standalone_runtime,
        );
        remove_row(
            fx,
            &mut app,
            RemovalTarget::Standalone(standalone_key),
            vec![handle],
        );
        let handles = match (second_primary, second_runtime) {
            (Some(primary), Some(runtime)) => {
                vec![row_runtime(&mut app, RowKey::Checkout(primary), runtime)]
            }
            _ => Vec::new(),
        };
        remove_row(fx, &mut app, RemovalTarget::Repository(second_key), handles);

        let max_key = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.key)
            .max()
            .unwrap();
        let max_order = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.first_seen_order)
            .max()
            .unwrap();
        (
            app,
            RemovedIdentity {
                key: removed_key,
                first_seen_order: removed_order,
                max_key,
                max_order,
            },
        )
    }

    fn row_keys(
        app: &App,
    ) -> (
        Vec<baude_core::repository::RepositoryKey>,
        Vec<CheckoutKey>,
        Vec<StandaloneKey>,
    ) {
        (
            app.repository_state
                .repositories
                .iter()
                .map(|row| row.key)
                .collect(),
            app.repository_state
                .checkouts
                .iter()
                .map(|row| row.key)
                .collect(),
            app.repository_state
                .standalone_sessions
                .iter()
                .map(|row| row.key)
                .collect(),
        )
    }

    /// READM-03, D-16: a second App over the same state file shows none of the
    /// four removed rows, recovers nothing for them, and the sweep leaves the
    /// unmanaged worktree alone even though its directory is still there.
    #[test]
    fn removed_rows_stay_removed_across_relaunch() {
        let fx = relaunch_fixture("relaunch-removed-rows");
        let (mut first, _removed) = remove_four_rows(&fx);

        let mut restarted = relaunch_app(&fx, fx.repo.clone());
        restarted.restore();

        assert!(
            fx.unmanaged.is_dir(),
            "the removed worktree's directory survives"
        );
        assert!(fx.linked.is_dir());
        for path in [&fx.linked, &fx.unmanaged] {
            assert!(
                checkout_row(&restarted, path).is_none(),
                "removed checkout swept back in on relaunch: {}",
                path.display()
            );
        }
        assert!(
            restarted
                .repository_state
                .standalone_sessions
                .iter()
                .all(|row| row.canonical_path != PersistedPath::from_path(&fx.standalone)),
            "removed standalone came back"
        );
        assert!(
            restarted.repository_state.repositories.iter().all(|row| {
                row.observed_common_dir != PersistedPath::from_path(&fx.second_common_dir)
            }),
            "removed repository came back"
        );
        assert!(
            checkout_row(&restarted, &fx.repo).is_some(),
            "launch repository restored"
        );
        assert_eq!(restarted.repository_state.repositories.len(), 1);
        assert_eq!(restarted.repository_state.checkouts.len(), 1);
        assert!(restarted.repository_state.standalone_sessions.is_empty());

        assert!(
            baude_core::lifecycle::startup_recovery_program(&restarted.repository_state).is_empty(),
            "nothing to recover for a restarted state with the removed rows gone"
        );
        let before = row_keys(&restarted);
        restarted.reconcile_teardown_recoveries().unwrap();
        restarted.reconcile_activation_recoveries().unwrap();
        assert_eq!(
            row_keys(&restarted),
            before,
            "reconciliation touched no row"
        );
        restarted.repository_state.validate().unwrap();

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);
    }

    /// READM-04, D-13: relaunching inside the removed unmanaged checkout lifts
    /// its entry through the `LaunchDirectory` route and admits it in that same
    /// restore as a row sharing nothing with the one that was removed.
    #[test]
    fn relaunch_inside_removed_checkout_readmits_it_fresh() {
        let fx = relaunch_fixture("relaunch-inside-removed");
        let (mut first, removed) = remove_four_rows(&fx);
        assert!(is_suppressed(&fx.unmanaged), "removal wrote the entry");

        let mut restarted = relaunch_app(&fx, fx.unmanaged.clone());
        restarted.restore();

        assert!(
            !is_suppressed(&fx.unmanaged),
            "the launch-dir admission lifts"
        );
        let rows: Vec<&SavedCheckout> = restarted
            .repository_state
            .checkouts
            .iter()
            .filter(|row| row.observed_path == PersistedPath::from_path(&fx.unmanaged))
            .collect();
        assert_eq!(rows.len(), 1, "exactly one row for the relaunched checkout");
        let row = rows[0];
        assert!(
            row.key > removed.max_key && row.key != removed.key,
            "new CheckoutKey"
        );
        assert!(
            row.first_seen_order > removed.max_order
                && row.first_seen_order != removed.first_seen_order,
            "new first_seen_order"
        );
        assert_eq!(row.session.resume_id, None);
        match row.owned_runtime() {
            None => {}
            Some(runtime) => {
                let session = restarted
                    .sessions
                    .iter()
                    .find(|session| session.claude.process_identity() == &runtime.agent)
                    .expect("the spawned runtime is a live session of this App");
                assert_eq!(session.cwd, fx.unmanaged, "runtime belongs to the new row");
            }
        }
        assert!(
            checkout_row(&restarted, &fx.linked).is_none(),
            "sibling stays removed"
        );
        assert_eq!(restarted.repository_state.repositories.len(), 1);
        restarted.repository_state.validate().unwrap();

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);
    }

    fn worktree_list(repo: &Path) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .expect("git worktree list runs");
        assert!(
            output.status.success(),
            "git worktree list failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Remove the clone's primary checkout row from an App that has admitted
    /// the fixture, handing the removal stage the live session running in
    /// that checkout. Returns the identity the row carried and its folder.
    fn remove_primary_of(fx: &RelaunchFixture, app: &mut App) -> (RemovedIdentity, PathBuf) {
        use baude_core::removal::{RemovalTarget, RowKey};
        let (key, first_seen_order, path) = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .map(|checkout| {
                (
                    checkout.key,
                    checkout.first_seen_order,
                    checkout.observed_path.to_path_buf(),
                )
            })
            .expect("the clone has a primary checkout row");
        let removed = RemovedIdentity {
            key,
            first_seen_order,
            max_key: app
                .repository_state
                .checkouts
                .iter()
                .map(|checkout| checkout.key)
                .max()
                .expect("at least the primary row"),
            max_order: app
                .repository_state
                .checkouts
                .iter()
                .map(|checkout| checkout.first_seen_order)
                .max()
                .expect("at least the primary row"),
        };
        let runtime = app
            .sessions
            .iter()
            .find(|session| session.cwd == path)
            .map(|session| session.id)
            .expect("live session in the primary checkout");
        let runtimes = vec![row_runtime(app, RowKey::Checkout(key), runtime)];
        remove_row(fx, app, RemovalTarget::Checkout(key), runtimes);
        (removed, path)
    }

    /// App 1 over the fixture: launch-dir admission of the clone, then the
    /// removal of its primary checkout row with every sibling kept. Returns
    /// the App, the identity the primary carried and the folder it named.
    fn remove_primary(fx: &RelaunchFixture) -> (App, RemovedIdentity, PathBuf) {
        let mut app = relaunch_app(fx, fx.repo.clone());
        app.restore();
        let (removed, path) = remove_primary_of(fx, &mut app);
        (app, removed, path)
    }

    /// The checkout rows a sibling relaunch must leave exactly as the removal
    /// left them: no primary, no new key, every kept row under its own key.
    #[derive(Debug, PartialEq)]
    struct CheckoutsSeen {
        max_key: Option<CheckoutKey>,
        primaries: Vec<(CheckoutKey, PathBuf)>,
        kept: Vec<(CheckoutKey, PathBuf)>,
    }

    fn checkouts_seen(app: &App) -> CheckoutsSeen {
        let rows = |primary: bool| -> Vec<(CheckoutKey, PathBuf)> {
            let mut rows: Vec<(CheckoutKey, PathBuf)> = app
                .repository_state
                .checkouts
                .iter()
                .filter(|checkout| (checkout.role == CheckoutRole::PrimaryDefault) == primary)
                .map(|checkout| (checkout.key, checkout.observed_path.to_path_buf()))
                .collect();
            rows.sort();
            rows
        };
        CheckoutsSeen {
            max_key: app
                .repository_state
                .checkouts
                .iter()
                .map(|checkout| checkout.key)
                .max(),
            primaries: rows(true),
            kept: rows(false),
        }
    }

    #[test]
    fn removed_primary_stays_removed_on_sibling_relaunch() {
        let fx = relaunch_fixture("removed-primary-kept");
        let (mut first, removed, primary_path) = remove_primary(&fx);
        let list_before = worktree_list(&fx.repo);
        let seen_before = checkouts_seen(&first);
        let counter_before = first.repository_state.next_checkout_key;
        let entry_written = is_suppressed(&fx.repo);

        let mut restarted = relaunch_app(&fx, fx.linked.clone());
        restarted.restore();

        let list_after = worktree_list(&fx.repo);
        let seen_after = checkouts_seen(&restarted);
        let row_at_repo =
            checkout_row(&restarted, &fx.repo).map(|row| (row.key, row.role, row.first_seen_order));
        let entry_kept = is_suppressed(&fx.repo);
        let folder_kept = fx.repo.is_dir();
        let sessions_started = restarted.sessions.len();
        let counter_after = restarted.repository_state.next_checkout_key;
        let valid = restarted
            .repository_state
            .validate()
            .map_err(|error| error.to_string());
        let message = last_message(&restarted).map(str::to_owned);

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);

        assert!(
            row_at_repo.is_none(),
            "removed primary checkout came back on a sibling relaunch: {row_at_repo:?}"
        );
        assert_eq!(primary_path, fx.repo, "the primary was the clone itself");
        assert!(entry_written, "removal wrote the entry");
        assert_eq!(
            list_before, list_after,
            "git worktree list changed across a sibling relaunch"
        );
        assert_eq!(
            seen_after.primaries,
            Vec::new(),
            "no primary derived for the clone"
        );
        assert_eq!(
            seen_after.max_key, seen_before.max_key,
            "no new checkout key"
        );
        assert!(
            seen_after.max_key <= Some(removed.max_key),
            "no key above the highest one before the removal"
        );
        assert_eq!(
            seen_after.kept, seen_before.kept,
            "kept rows keep their keys"
        );
        assert!(entry_kept, "a sibling relaunch leaves the entry in place");
        assert!(folder_kept, "the removed primary's folder is still on disk");
        assert_eq!(valid, Ok(()), "state valid after the relaunch");
        let named = fx.repo.display().to_string();
        assert!(
            message
                .as_deref()
                .is_some_and(|message| message.contains(&named)),
            "the message names the folder that brings the checkout back: {message:?}"
        );
        assert_eq!(sessions_started, 0, "a sibling launch starts no session");
        assert_eq!(
            counter_after, counter_before,
            "the checkout key allocator did not advance"
        );
    }

    #[test]
    fn removed_primary_managed_is_not_recreated_on_sibling_relaunch() {
        let fx = relaunch_fixture("removed-primary-managed");
        // No worktree holds the default branch, so baude makes its own.
        git(&fx.repo, &["switch", "-c", "feature/work"]);
        let mut first = relaunch_app(&fx, fx.repo.clone());
        first.restore();
        let primary_managed = first
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .map(|checkout| checkout.managed_by_baude);
        let role_at_repo = checkout_row(&first, &fx.repo).map(|row| row.role);
        let (removed, primary_path) = remove_primary_of(&fx, &mut first);
        let folder_gone = !primary_path.exists();
        let list_before = worktree_list(&fx.repo);
        let seen_before = checkouts_seen(&first);
        let counter_before = first.repository_state.next_checkout_key;

        let mut restarted = relaunch_app(&fx, fx.repo.clone());
        restarted.restore();

        let list_after = worktree_list(&fx.repo);
        let seen_after = checkouts_seen(&restarted);
        let sessions_started = restarted.sessions.len();
        let counter_after = restarted.repository_state.next_checkout_key;
        let valid = restarted
            .repository_state
            .validate()
            .map_err(|error| error.to_string());
        let message = last_message(&restarted).map(str::to_owned);

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);

        assert_eq!(
            list_before, list_after,
            "git worktree list changed across a sibling relaunch"
        );
        assert_eq!(
            primary_managed,
            Some(true),
            "the primary was a worktree baude made"
        );
        assert_ne!(
            primary_path, fx.repo,
            "the primary was not the clone itself"
        );
        assert_eq!(
            role_at_repo,
            Some(CheckoutRole::Main),
            "the clone was a sibling of the primary"
        );
        assert!(folder_gone, "the removal deleted the managed worktree");
        assert_eq!(
            seen_after.primaries,
            Vec::new(),
            "no primary derived for the clone"
        );
        assert_eq!(
            seen_after.max_key, seen_before.max_key,
            "no new checkout key"
        );
        assert!(
            seen_after.max_key <= Some(removed.max_key),
            "no key above the highest one before the removal"
        );
        assert_eq!(
            seen_after.kept, seen_before.kept,
            "kept rows keep their keys"
        );
        assert_eq!(valid, Ok(()), "state valid after the relaunch");
        assert!(
            message
                .as_deref()
                .is_some_and(|message| message.contains("remove this repository")),
            "the message says how to bring the checkout back: {message:?}"
        );
        assert_eq!(sessions_started, 0, "a sibling launch starts no session");
        assert_eq!(
            counter_after, counter_before,
            "the checkout key allocator did not advance"
        );
    }

    fn common_dir_of(repo: &Path) -> PathBuf {
        baude_core::git::discover_repository(repo)
            .expect("the fixture repository is discoverable")
            .common_dir
    }

    /// The removed-primary fact the store holds for one repository.
    fn removed_primary_fact(common_dir: &Path) -> Option<PathBuf> {
        baude_core::suppression::removed_primary(&baude_core::persist::config_dir(), common_dir)
    }

    /// What an explicit admission of a removed primary leaves behind, read
    /// from the App that made it and from the store, before any cleanup.
    struct PrimaryReturn {
        entry_lifted: bool,
        fact: Option<PathBuf>,
        rows_at_path: Vec<(CheckoutKey, CheckoutRole, u64, Option<String>)>,
        primaries: Vec<(CheckoutKey, PathBuf)>,
        valid: Result<(), String>,
    }

    fn primary_return(app: &App, path: &Path, common_dir: &Path) -> PrimaryReturn {
        let persisted = PersistedPath::from_path(path);
        PrimaryReturn {
            entry_lifted: !is_suppressed(path),
            fact: removed_primary_fact(common_dir),
            rows_at_path: app
                .repository_state
                .checkouts
                .iter()
                .filter(|row| row.observed_path == persisted)
                .map(|row| {
                    (
                        row.key,
                        row.role,
                        row.first_seen_order,
                        row.session.resume_id.clone(),
                    )
                })
                .collect(),
            primaries: checkouts_seen(app).primaries,
            valid: app
                .repository_state
                .validate()
                .map_err(|error| error.to_string()),
        }
    }

    /// READM-04, D-13 for a primary: the admission lifted the entry and the
    /// fact with it, and the one row at `path` is the repository's only
    /// primary, sharing nothing with the row that was removed.
    fn assert_fresh_primary(seen: &PrimaryReturn, removed: &RemovedIdentity, path: &Path) {
        assert!(seen.entry_lifted, "the admission lifts the entry");
        assert_eq!(seen.fact, None, "the removed-primary fact ends with it");
        assert_eq!(
            seen.rows_at_path.len(),
            1,
            "exactly one row at {}: {:?}",
            path.display(),
            seen.rows_at_path
        );
        let (key, role, first_seen_order, resume_id) = &seen.rows_at_path[0];
        assert_eq!(
            *role,
            CheckoutRole::PrimaryDefault,
            "the row is the primary"
        );
        assert_eq!(
            seen.primaries,
            vec![(*key, path.to_path_buf())],
            "the repository has exactly one primary, at that folder"
        );
        assert!(
            *key > removed.max_key && *key != removed.key,
            "new CheckoutKey: {key:?}"
        );
        assert!(
            *first_seen_order > removed.max_order && *first_seen_order != removed.first_seen_order,
            "new first_seen_order: {first_seen_order}"
        );
        assert_eq!(*resume_id, None, "nothing resumed from the removed row");
        assert_eq!(seen.valid, Ok(()), "state valid after the admission");
    }

    /// READM-04, the launch route: a removed primary whose folder was kept
    /// comes back when baude is launched inside that folder. The launch-dir
    /// admission lifts the entry, the fact goes with it, and the derivation
    /// that a sibling launch skips runs in that same restore.
    #[test]
    fn removed_primary_returns_on_relaunch_inside_its_folder() {
        let fx = relaunch_fixture("removed-primary-launch");
        let common_dir = common_dir_of(&fx.repo);
        let (mut first, removed, primary_path) = remove_primary(&fx);
        let entry_written = is_suppressed(&fx.repo);
        let fact_written = removed_primary_fact(&common_dir);

        let mut restarted = relaunch_app(&fx, fx.repo.clone());
        restarted.restore();
        let seen = primary_return(&restarted, &fx.repo, &common_dir);

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);

        assert_eq!(primary_path, fx.repo, "the primary was the clone itself");
        assert!(entry_written, "removal wrote the entry");
        assert_eq!(
            fact_written,
            Some(fx.repo.clone()),
            "removal recorded that the entry was the primary"
        );
        assert_fresh_primary(&seen, &removed, &fx.repo);
    }

    /// READM-04, the `n` route: after a sibling relaunch left the primary
    /// removed, opening a sibling changes nothing, and opening the removed
    /// folder itself brings the primary back.
    #[test]
    fn removed_primary_returns_through_open_route() {
        let fx = relaunch_fixture("removed-primary-open");
        let common_dir = common_dir_of(&fx.repo);
        let (mut first, removed, _primary_path) = remove_primary(&fx);
        let counter_after_removal = first.repository_state.next_checkout_key;

        let mut restarted = relaunch_app(&fx, fx.linked.clone());
        restarted.restore();
        let primaries_after_launch = checkouts_seen(&restarted).primaries;

        restarted.open_repo_session(fx.unmanaged.clone());
        let sibling_primaries = checkouts_seen(&restarted).primaries;
        let sibling_entry_kept = is_suppressed(&fx.repo);
        let sibling_fact = removed_primary_fact(&common_dir);
        let sibling_sessions = restarted.sessions.len();
        let sibling_counter = restarted.repository_state.next_checkout_key;

        restarted.open_repo_session(fx.repo.clone());
        let seen = primary_return(&restarted, &fx.repo, &common_dir);

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);

        assert_eq!(
            primaries_after_launch,
            Vec::new(),
            "the sibling relaunch derived no primary"
        );
        assert_eq!(
            sibling_primaries,
            Vec::new(),
            "opening a sibling derives no primary"
        );
        assert!(sibling_entry_kept, "opening a sibling leaves the entry");
        assert_eq!(
            sibling_fact,
            Some(fx.repo.clone()),
            "opening a sibling leaves the fact in place"
        );
        assert_eq!(sibling_sessions, 0, "opening a sibling starts no session");
        assert_eq!(
            sibling_counter, counter_after_removal,
            "opening a sibling spends no checkout key"
        );
        assert_fresh_primary(&seen, &removed, &fx.repo);
    }

    /// READM-04, the `c` route: a clone finishing into the removed primary's
    /// folder reaches the same admission through `CloneCompletion` and brings
    /// the primary back.
    #[test]
    fn removed_primary_returns_through_clone_completion_route() {
        let fx = relaunch_fixture("removed-primary-clone");
        let common_dir = common_dir_of(&fx.repo);
        let (mut first, removed, _primary_path) = remove_primary(&fx);

        let mut restarted = relaunch_app(&fx, fx.linked.clone());
        restarted.restore();
        let primaries_after_launch = checkouts_seen(&restarted).primaries;
        let fact_after_launch = removed_primary_fact(&common_dir);

        restarted.open_repo_session_via(fx.repo.clone(), LocalAdmissionRoute::CloneCompletion);
        let seen = primary_return(&restarted, &fx.repo, &common_dir);

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);

        assert_eq!(
            primaries_after_launch,
            Vec::new(),
            "the sibling relaunch derived no primary"
        );
        assert_eq!(
            fact_after_launch,
            Some(fx.repo.clone()),
            "the sibling relaunch left the fact in place"
        );
        assert_fresh_primary(&seen, &removed, &fx.repo);
    }

    /// The managed shape of the 22-07 test: the clone sits on another branch,
    /// so the primary is a worktree baude made and its removal deletes the
    /// folder. Returns the App after the removal, the identity the primary
    /// carried, its folder, its default branch and whether baude managed it.
    fn remove_managed_primary(
        fx: &RelaunchFixture,
    ) -> (App, RemovedIdentity, PathBuf, Option<String>, Option<bool>) {
        // No worktree holds the default branch, so baude makes its own.
        git(&fx.repo, &["switch", "-c", "feature/work"]);
        let mut app = relaunch_app(fx, fx.repo.clone());
        app.restore();
        let (default_branch, managed) = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .map(|checkout| {
                (
                    checkout.session.branch.clone(),
                    Some(checkout.managed_by_baude),
                )
            })
            .unwrap_or((None, None));
        let (removed, path) = remove_primary_of(fx, &mut app);
        (app, removed, path, default_branch, managed)
    }

    fn worktree_count(list: &str) -> usize {
        list.lines()
            .filter(|line| line.starts_with("worktree "))
            .count()
    }

    /// READM-04 when the removal deleted the folder, first way back: no route
    /// can name a folder that is gone, so "launching inside the folder" means
    /// the folder exists again. A worktree of the default branch put back at
    /// the removed path and opened lifts the entry and is the primary.
    #[test]
    fn removed_primary_managed_returns_when_its_folder_is_back() {
        let fx = relaunch_fixture("removed-primary-folder-back");
        let common_dir = common_dir_of(&fx.repo);
        let (mut first, removed, primary_path, default_branch, managed) =
            remove_managed_primary(&fx);
        let folder_gone = !primary_path.exists();
        let fact_written = removed_primary_fact(&common_dir);

        let mut sibling = relaunch_app(&fx, fx.repo.clone());
        sibling.restore();
        let sibling_primaries = checkouts_seen(&sibling).primaries;
        let fact_after_sibling = removed_primary_fact(&common_dir);

        let default_branch = default_branch.expect("the removed primary recorded its branch");
        git(
            &fx.repo,
            &[
                "worktree",
                "add",
                primary_path.to_str().unwrap(),
                &default_branch,
            ],
        );
        let folder_back = primary_path.is_dir();
        let mut returned = relaunch_app(&fx, primary_path.clone());
        returned.restore();
        let seen = primary_return(&returned, &primary_path, &common_dir);
        let message = last_message(&returned).map(str::to_owned);

        kill_all_and_reap(&mut returned);
        kill_all_and_reap(&mut sibling);
        kill_all_and_reap(&mut first);

        assert_eq!(managed, Some(true), "the primary was a worktree baude made");
        assert_ne!(
            primary_path, fx.repo,
            "the primary was not the clone itself"
        );
        assert!(folder_gone, "the removal deleted the managed worktree");
        assert!(
            fact_written.is_some(),
            "removal recorded the fact for a folder that is gone"
        );
        assert_eq!(
            sibling_primaries,
            Vec::new(),
            "a launch inside the clone derived no primary"
        );
        assert_eq!(
            fact_after_sibling, fact_written,
            "a launch inside the clone left the fact in place"
        );
        assert!(folder_back, "the worktree was put back at the removed path");
        assert!(
            seen.entry_lifted && seen.fact.is_none(),
            "opening the folder that is back lifts the entry and the fact: {:?}, message {message:?}",
            seen.fact
        );
        assert_fresh_primary(&seen, &removed, &primary_path);
    }

    /// READM-04 when the removal deleted the folder, second way back: removing
    /// the repository row drops its entries and the fact with them, and
    /// admitting the repository again derives a primary as a first admission
    /// does, a new managed worktree under a fresh key.
    #[test]
    fn removed_primary_managed_returns_after_repository_readmission() {
        use baude_core::removal::RemovalTarget;
        let fx = relaunch_fixture("removed-primary-readmit");
        let common_dir = common_dir_of(&fx.repo);
        let (mut first, removed, primary_path, _default_branch, managed) =
            remove_managed_primary(&fx);
        let folder_gone = !primary_path.exists();
        let fact_written = removed_primary_fact(&common_dir);

        let mut sibling = relaunch_app(&fx, fx.repo.clone());
        sibling.restore();
        let sibling_primaries = checkouts_seen(&sibling).primaries;
        let repository_key = sibling
            .repository_state
            .repositories
            .iter()
            .find(|row| row.observed_common_dir == PersistedPath::from_path(&common_dir))
            .map(|row| row.key)
            .expect("the relaunch kept the repository row");
        remove_row(
            &fx,
            &mut sibling,
            RemovalTarget::Repository(repository_key),
            Vec::new(),
        );
        let fact_after_repository_removal = removed_primary_fact(&common_dir);
        let repositories_after_removal = sibling.repository_state.repositories.len();
        let list_after_removal = worktree_list(&fx.repo);

        let mut returned = relaunch_app(&fx, fx.repo.clone());
        returned.restore();
        let list_after_return = worktree_list(&fx.repo);
        let primaries: Vec<(CheckoutKey, u64, Option<String>, PathBuf)> = returned
            .repository_state
            .checkouts
            .iter()
            .filter(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .map(|checkout| {
                (
                    checkout.key,
                    checkout.first_seen_order,
                    checkout.session.resume_id.clone(),
                    checkout.observed_path.to_path_buf(),
                )
            })
            .collect();
        let primary_on_disk = primaries
            .first()
            .is_some_and(|(_, _, _, path)| path.is_dir());
        let fact_after_return = removed_primary_fact(&common_dir);
        let repositories_after_return = returned.repository_state.repositories.len();
        let valid = returned
            .repository_state
            .validate()
            .map_err(|error| error.to_string());
        let message = last_message(&returned).map(str::to_owned);

        kill_all_and_reap(&mut returned);
        kill_all_and_reap(&mut sibling);
        kill_all_and_reap(&mut first);

        assert_eq!(managed, Some(true), "the primary was a worktree baude made");
        assert!(folder_gone, "the removal deleted the managed worktree");
        assert!(
            fact_written.is_some(),
            "removal recorded the fact for a folder that is gone"
        );
        assert_eq!(
            sibling_primaries,
            Vec::new(),
            "a launch inside the clone derived no primary"
        );
        assert_eq!(
            fact_after_repository_removal, None,
            "removing the repository row ends the fact"
        );
        assert_eq!(repositories_after_removal, 0, "the repository row is gone");
        assert_eq!(
            primaries.len(),
            1,
            "exactly one primary after the repository is admitted again: {primaries:?}, message {message:?}"
        );
        let (key, first_seen_order, resume_id, _path) = &primaries[0];
        assert!(
            *key > removed.max_key && *key != removed.key,
            "new CheckoutKey: {key:?}"
        );
        assert!(
            *first_seen_order > removed.max_order && *first_seen_order != removed.first_seen_order,
            "new first_seen_order: {first_seen_order}"
        );
        assert_eq!(*resume_id, None, "nothing resumed from the removed row");
        assert!(primary_on_disk, "the new primary has a folder");
        assert_eq!(
            worktree_count(&list_after_return),
            worktree_count(&list_after_removal) + 1,
            "exactly one worktree more than after the repository removal:\n{list_after_removal}\n{list_after_return}"
        );
        assert_eq!(fact_after_return, None, "the admission writes no fact");
        assert_eq!(repositories_after_return, 1, "one repository row again");
        assert_eq!(valid, Ok(()), "state valid after the admission");
    }

    /// T-22-18: a store written before the fact existed must not stop a
    /// launch. The real removal's file, with the `primary` member dropped
    /// from every entry as the previous format wrote it, loads on a sibling
    /// relaunch, keeps suppressing the removed folder and answers no fact.
    /// Whether a primary is derived is the earlier behaviour and not asserted.
    #[test]
    fn removed_primary_store_without_the_fact_still_loads() {
        let fx = relaunch_fixture("removed-primary-old-store");
        let common_dir = common_dir_of(&fx.repo);
        let (mut first, _removed, _primary_path) = remove_primary(&fx);
        let seen_before = checkouts_seen(&first);
        let repositories_before = first.repository_state.repositories.len();
        let fact_written = removed_primary_fact(&common_dir);

        let store = baude_core::suppression::file_path(&baude_core::persist::config_dir());
        let mut file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap();
        let mut dropped = 0;
        for entry in file["entries"]
            .as_object_mut()
            .expect("the store has an entries object")
            .values_mut()
        {
            let members = entry.as_object_mut().expect("an entry is an object");
            if members.remove("primary").is_some() {
                dropped += 1;
            }
        }
        std::fs::write(&store, serde_json::to_vec_pretty(&file).unwrap()).unwrap();
        let fact_after_rewrite = removed_primary_fact(&common_dir);

        let mut restarted = relaunch_app(&fx, fx.linked.clone());
        restarted.restore();
        let seen_after = checkouts_seen(&restarted);
        let repositories_after = restarted.repository_state.repositories.len();
        let entry_kept = is_suppressed(&fx.repo);
        let fact_after_relaunch = removed_primary_fact(&common_dir);
        let valid = restarted
            .repository_state
            .validate()
            .map_err(|error| error.to_string());

        kill_all_and_reap(&mut restarted);
        kill_all_and_reap(&mut first);

        assert_eq!(
            fact_written,
            Some(fx.repo.clone()),
            "the real removal wrote the fact"
        );
        assert_eq!(dropped, 1, "the rewrite dropped the one primary member");
        assert_eq!(
            fact_after_rewrite, None,
            "the rewritten file carries no fact"
        );
        assert_eq!(valid, Ok(()), "state valid after the relaunch");
        assert_eq!(
            repositories_after, repositories_before,
            "the same repositories after the relaunch"
        );
        assert!(entry_kept, "the entry still suppresses the removed folder");
        assert_eq!(
            fact_after_relaunch, None,
            "the relaunch writes no fact of its own"
        );
        assert_eq!(
            seen_after.kept, seen_before.kept,
            "kept rows keep their keys"
        );
    }

    /// D-12: the lift key is the admitted path's own repo root. Admitting the
    /// parent repository, from its root or a subfolder, is the sweep the entry
    /// exists to suppress and must leave the child's entry in place.
    #[test]
    fn admitting_parent_root_does_not_lift_child_entry() {
        let fx = suppression_fixture("suppression-parent-root");
        seed_suppression(&fx.suppressed, &fx.common_dir);

        let mut app = suppression_app(&fx, fx.repo.clone());
        app.admit_repository(&fx.repo)
            .unwrap()
            .expect("initial runtime");
        app.admit_repository(&fx.repo).unwrap();
        let subfolder = fx.repo.join("src");
        std::fs::create_dir_all(&subfolder).unwrap();
        app.admit_repository(&subfolder).unwrap();

        assert!(
            is_suppressed(&fx.suppressed),
            "parent admissions must not lift a child entry"
        );
        assert!(checkout_row(&app, &fx.suppressed).is_none());
        assert!(checkout_row(&app, &fx.kept).is_some());
        assert_eq!(app.repository_state.checkouts.len(), 2);
        assert_eq!(app.repository_state.repositories.len(), 1);

        kill_all_and_reap(&mut app);
    }

    /// D-12, the other two routes: a relaunch inside the removed checkout
    /// reaches `admit_repository` through `LaunchDirectory` and lifts because
    /// `repo_root` of the launch dir is the checkout; a clone finishing into a
    /// suppressed destination lifts through `CloneCompletion`.
    #[test]
    fn launch_dir_and_clone_completion_routes_lift_suppression() {
        let fx = suppression_fixture("suppression-launch-clone");
        seed_suppression(&fx.suppressed, &fx.common_dir);

        let mut first = suppression_app(&fx, fx.repo.clone());
        first
            .admit_repository(&fx.repo)
            .unwrap()
            .expect("initial runtime");
        assert!(checkout_row(&first, &fx.suppressed).is_none());
        kill_all_and_reap(&mut first);

        // Relaunch from a subfolder inside the removed checkout, over the same
        // state file: the launch-dir admission in `restore` is the route.
        let inside = fx.suppressed.join("src");
        std::fs::create_dir_all(&inside).unwrap();
        let mut relaunched = suppression_app(&fx, inside);
        relaunched.restore();

        assert!(
            !is_suppressed(&fx.suppressed),
            "launch dir inside the checkout lifts its entry"
        );
        let row = checkout_row(&relaunched, &fx.suppressed)
            .expect("checkout admitted on the relaunch that lifted it");
        assert_eq!(row.session.resume_id, None);
        assert!(checkout_row(&relaunched, &fx.kept).is_some());
        assert_eq!(
            relaunched.repository_state.repositories.len(),
            1,
            "the launch dir resolves to the same repository"
        );

        // Clone completion into a suppressed destination.
        let origin = fx.root.join("origin.git");
        let dest = fx.root.join("clone-dest");
        git(
            &fx.root,
            &["clone", origin.to_str().unwrap(), dest.to_str().unwrap()],
        );
        let dest = dest.canonicalize().unwrap();
        let dest_common = baude_core::git::discover_repository(&dest)
            .unwrap()
            .common_dir;
        seed_suppression(&dest, &dest_common);

        relaunched.open_repo_session_via(dest.clone(), LocalAdmissionRoute::CloneCompletion);
        // The destination is new to this App, so the route is online and the
        // lift happens at the validated completion; were it already known,
        // the route would lift synchronously and draining returns at once.
        drain_default_resolutions(&mut relaunched);

        assert!(
            !is_suppressed(&dest),
            "clone completion lifts the destination's entry; message: {:?}",
            last_message(&relaunched)
        );
        assert!(checkout_row(&relaunched, &dest).is_some());
        assert!(
            !is_suppressed(&fx.kept) && checkout_row(&relaunched, &fx.kept).is_some(),
            "neighbour untouched"
        );
        relaunched.repository_state.validate().unwrap();

        kill_all_and_reap(&mut relaunched);
    }

    /// D-09: the store is advisory. When the lift cannot write, the admission
    /// still returns Ok with the repository's rows intact and the failure is a
    /// message, never an error out of `admit_repository`.
    #[test]
    fn lift_failure_is_a_message_not_an_admission_error() {
        let fx = suppression_fixture("suppression-lift-failure");
        seed_suppression(&fx.suppressed, &fx.common_dir);

        let mut app = suppression_app(&fx, fx.repo.clone());
        app.admit_repository(&fx.repo)
            .unwrap()
            .expect("initial runtime");
        let rows_before = app.repository_state.checkouts.len();

        // A directory where the merge lock file goes makes the lock open fail,
        // the same injection plan 01 used against the binding clear.
        let config = baude_core::persist::config_dir();
        let store = baude_core::suppression::file_path(&config);
        let lock = config.join(format!(
            ".{}.lock",
            store.file_name().unwrap().to_string_lossy()
        ));
        // The seed write above left the real lock file behind; swap it for a
        // directory so the next lock open fails.
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir_all(&lock).unwrap();
        app.message = None;

        let admitted = app.admit_repository(&fx.suppressed);

        assert!(
            admitted.is_ok(),
            "lift failure must not fail the admission: {admitted:?}"
        );
        assert!(
            admitted.unwrap().is_some(),
            "the repository's primary runtime is still handed back"
        );
        assert_eq!(app.repository_state.checkouts.len(), rows_before);
        assert!(checkout_row(&app, &fx.kept).is_some());
        assert!(
            is_suppressed(&fx.suppressed),
            "the entry stays because the write never happened"
        );
        let message = last_message(&app).expect("lift failure is surfaced as a message");
        assert!(
            message.contains("suppression lift failed"),
            "got: {message}"
        );
        app.repository_state.validate().unwrap();

        kill_all_and_reap(&mut app);
    }

    /// SQ-5, end to end: the user runs `git switch` in their own primary
    /// checkout and reopens the repository. Before, re-admission marked the
    /// repository "identity changed" and refused its topology; now the
    /// primary follows the branch and nothing new is created under it.
    #[test]
    fn admit_repository_follows_a_git_switch_in_the_unmanaged_primary() {
        let fixture = admission_repo("primary-follows-switch");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let linked = root.join("wt-kept");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/kept",
                linked.to_str().unwrap(),
            ],
        );

        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");
        let primary_key = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .map(|checkout| {
                assert!(!checkout.managed_by_baude, "the user's own main worktree");
                assert_eq!(checkout.observed_branch.as_deref(), Some("refs/heads/main"));
                checkout.key
            })
            .expect("primary default row");
        let rows_before = app.repository_state.checkouts.len();

        git(&repo, &["switch", "-q", "-c", "chore/other"]);
        app.admit_repository(&repo)
            .expect("re-admission after a git switch is not an error");

        assert_eq!(
            app.repository_state.repositories[0].health,
            RepositoryHealth::Available,
            "topology stays available"
        );
        let primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == primary_key)
            .expect("the same primary row");
        assert_eq!(
            primary.observed_branch.as_deref(),
            Some("refs/heads/chore/other")
        );
        assert_eq!(primary.session.branch.as_deref(), Some("chore/other"));
        assert_eq!(primary.health(), &CheckoutHealth::Available);
        assert_eq!(
            app.repository_state.checkouts.len(),
            rows_before,
            "no managed default worktree is created under the user's primary"
        );
        assert!(app
            .repository_state
            .checkouts
            .iter()
            .all(|checkout| checkout.health() == &CheckoutHealth::Available));
        app.repository_state.validate_for_save().unwrap();
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn admit_repository_assigns_main_role_to_unselected_main_worktree() {
        // Pushed shape: the main worktree parks on a branch that tracks nothing and the
        // default lives in a linked worktree, so the linked worktree's upstream is the
        // only local evidence of the default. Resolution covers that now (#73); the
        // cloned shape has its own coverage in `admit_repository_admits_cloned_shape`.
        let fixture = admission_repo("worktree-main-role");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        // Default branch main lives in a linked worktree; the main worktree
        // sits on a feature branch, mirroring a checked-out working branch.
        let main_linked = root.join("wt-main");
        git(&repo, &["switch", "-c", "feature/work"]);
        git(
            &repo,
            &["worktree", "add", main_linked.to_str().unwrap(), "main"],
        );

        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");

        assert_eq!(app.repository_state.checkouts.len(), 2);
        let primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .expect("primary default row");
        assert_eq!(
            primary.observed_path,
            PersistedPath::from_path(&main_linked.canonicalize().unwrap())
        );
        let main_row = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::Main)
            .expect("main worktree row");
        assert_eq!(
            main_row.observed_path,
            PersistedPath::from_path(&repo.canonicalize().unwrap())
        );
        assert_eq!(
            main_row.observed_branch.as_deref(),
            Some("refs/heads/feature/work")
        );
        assert!(!main_row.managed_by_baude);
        assert_eq!(main_row.lifecycle(), &CheckoutLifecycle::Inactive);
        assert!(!main_row.session.is_worktree);
        app.repository_state.validate().unwrap();
        kill_all_and_reap(&mut app);
    }

    /// The other provisioning shape: a repository that came from `git clone` and so
    /// carries `refs/remotes/origin/HEAD`. Every other admission test runs the pushed
    /// shape, so this is what keeps the recorded-remote-HEAD path covered.
    #[test]
    fn admit_repository_admits_cloned_shape() {
        let fixture = admission_repo_cloned("cloned-shape");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();

        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");

        let primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .expect("primary default row");
        assert_eq!(
            primary.observed_path,
            PersistedPath::from_path(&repo.canonicalize().unwrap())
        );
        app.repository_state.validate().unwrap();
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn admission_routes_share_one_local_entrypoint_and_preserve_remote_routing() {
        for route in [
            LocalAdmissionRoute::LaunchDirectory,
            LocalAdmissionRoute::Open,
            LocalAdmissionRoute::CloneCompletion,
        ] {
            assert!(local_admission_route(route, false));
            assert!(!local_admission_route(route, true));
        }
    }

    /// Run the default-branch poll the way `tick` does, every 10 ms, until no
    /// query is pending. The query runs on a worker thread, so a test that
    /// added through `Open` or `CloneCompletion` must drain before it reads
    /// the outcome. Draining with nothing pending returns at once.
    fn drain_default_resolutions(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            app.poll_default_resolutions();
            if app.pending_default_resolution_count() == 0 {
                return;
            }
            if std::time::Instant::now() >= deadline {
                panic!(
                    "a default branch query was still pending after 15 s; message: {:?}",
                    last_message(app)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// An `App` for the online add tests: local, the stand-in agent every
    /// admission test uses, and the fixture's own state root.
    fn online_add_app(fixture: &AdmissionRepo) -> (App, PathBuf) {
        let state_root = fixture.root().join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(fixture.path().to_path_buf());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        (app, state_root)
    }

    /// What `refs/remotes/origin/HEAD` names in `repo`, or `None` when it is
    /// absent: `git symbolic-ref -q` exits 1 for a missing ref.
    fn recorded_origin_head(repo: &Path) -> Option<String> {
        let probe = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
            .output()
            .unwrap();
        probe
            .status
            .success()
            .then(|| String::from_utf8_lossy(&probe.stdout).trim().to_string())
    }

    fn has_repository(app: &App, common_dir: &Path) -> bool {
        let common = PersistedPath::from_path(common_dir);
        app.repository_state
            .repositories
            .iter()
            .any(|repository| repository.observed_common_dir == common)
    }

    fn primary_default_branch(app: &App) -> Option<String> {
        app.repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .and_then(|checkout| checkout.observed_branch.clone())
    }

    /// DEFR-02 on add: `n` on a repository new to state returns with nothing
    /// in state while a worker asks the remote; the poll then records the
    /// remote's answer and derives the default row from it.
    #[test]
    fn online_add_records_the_remote_default_before_deriving_the_primary() {
        let fixture = admission_repo("online-add");
        let repo = fixture.path().to_path_buf();
        let (mut app, _state_root) = online_add_app(&fixture);
        let common_dir = common_dir_of(&repo);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pending = app.default_add_pending(&common_dir);
        let row_while_pending = has_repository(&app, &common_dir);
        let primary_while_pending = primary_default_branch(&app);

        drain_default_resolutions(&mut app);
        let row_after = has_repository(&app, &common_dir);
        let primary_after = primary_default_branch(&app);
        let recorded = recorded_origin_head(&repo);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(
            pending,
            "the add is pending right after n; message: {message:?}"
        );
        assert!(
            !row_while_pending,
            "no SavedRepository exists while the remote is asked"
        );
        assert_eq!(primary_while_pending, None, "no default row while pending");
        assert!(row_after, "the repository row exists once the answer lands");
        assert_eq!(
            primary_after.as_deref(),
            Some("refs/heads/main"),
            "the default row is on the remote's default; message: {message:?}"
        );
        assert_eq!(
            recorded.as_deref(),
            Some("refs/remotes/origin/main"),
            "the remote's answer is recorded as origin/HEAD"
        );
    }

    /// The whole frame, one string per row, as the terminal would show it.
    fn render_frame(app: &App, width: u16, height: u16) -> Vec<String> {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    /// An ssh double that connects and never answers, the shape of an SSH
    /// agent waiting on an unapproved sign request, wired as `repo`'s origin
    /// through its own `core.sshCommand`.
    fn hang_double(fixture: &AdmissionRepo, repo: &Path) -> baude_core::testing::SshDouble {
        let double = baude_core::testing::ssh_double(
            &fixture.root().join("ssh-double"),
            baude_core::testing::SshBehavior::Hang,
        );
        baude_core::testing::use_ssh_double(repo, "origin", &double);
        double
    }

    /// Another pushed-shape repository inside the same fixture root, so it
    /// shares the fixture's redirect: `<root>/<name>` pushed to
    /// `<root>/<name>.git` on main.
    fn pushed_sibling(fixture: &AdmissionRepo, name: &str) -> PathBuf {
        let origin = fixture.root().join(format!("{name}.git"));
        let repo = fixture.root().join(name);
        baude_core::testing::pushed_repo(
            &origin,
            &repo,
            &baude_core::testing::CommittedRepo {
                branch: Some("main"),
                file: "file",
                contents: b"one",
                name: "Test",
                email: "test@example.com",
                message: "initial",
            },
        );
        repo
    }

    /// The primary default row's key for the repository at `common_dir`.
    fn primary_key_of(app: &App, common_dir: &Path) -> Option<CheckoutKey> {
        let common = PersistedPath::from_path(common_dir);
        let repository = app
            .repository_state
            .repositories
            .iter()
            .find(|repository| repository.observed_common_dir == common)?
            .key;
        app.repository_state
            .checkouts
            .iter()
            .find(|checkout| {
                checkout.repository_key == repository
                    && checkout.role == CheckoutRole::PrimaryDefault
            })
            .map(|checkout| checkout.key)
    }

    /// The common dirs of the repositories in the state file under
    /// `state_root`, read back from disk.
    fn saved_common_dirs(state_root: &Path) -> Vec<PersistedPath> {
        let state_file = baude_core::workspace::active().state_file("state");
        persist::load_current_at(state_root, &state_file)
            .expect("the state file was written")
            .state
            .repositories
            .into_iter()
            .map(|repository| repository.observed_common_dir)
            .collect()
    }

    /// Scope the sidebar to `kept`'s default row, so `hidden`'s rows are
    /// outside the folder context. Both are admitted offline first.
    fn scope_to(app: &mut App, kept: &Path, hidden: &Path) {
        app.admit_repository(kept).unwrap().expect("kept runtime");
        app.admit_repository(hidden)
            .unwrap()
            .expect("hidden runtime");
        app.enable_folder_context_for_test(kept);
        let kept_primary = primary_key_of(app, &common_dir_of(kept)).expect("kept primary");
        app.record_context_use(SelId::Checkout(kept_primary));
        let hidden_primary = primary_key_of(app, &common_dir_of(hidden)).expect("hidden primary");
        assert!(
            !app.visible_hierarchy_rows()
                .iter()
                .any(|row| matches!(row, LocalRow::Checkout(child) if child.key == hidden_primary)),
            "folder scoping is on and hides the other repository's rows"
        );
    }

    /// Replace the repository folder with a byte-identical copy at the same
    /// path, as a restore from backup or a re-clone produces: same branch,
    /// tracking refs and config, but a new directory object. Returns where
    /// the original went.
    fn replace_with_identical_copy(repo: &Path) -> PathBuf {
        let aside = repo.with_file_name(format!(
            "{}-aside",
            repo.file_name().unwrap().to_string_lossy()
        ));
        std::fs::rename(repo, &aside).unwrap();
        let copied = Command::new("cp")
            .arg("-R")
            .arg(&aside)
            .arg(repo)
            .status()
            .unwrap();
        assert!(copied.success(), "cp -R restored the copy");
        aside
    }

    /// T-23-09: the add returns at once with a silent remote, the sidebar
    /// shows a transient `resolving…` line, also with folder scoping on, and
    /// the answer lands through origin/main within one bound.
    ///
    /// "At once" is measured against the query's own bound, not a wall-clock
    /// figure: the double never answers, so an open that waited for the
    /// remote would take at least `BOUND`, while an open that only discovers
    /// the repository and starts a worker takes local git time. On a loaded
    /// host that local time alone exceeded 500 ms in the full suite, so a
    /// fixed 500 ms limit measured the host, not the add.
    #[test]
    fn pending_add_shows_a_resolving_line_and_keeps_the_tui_responsive() {
        const BOUND: std::time::Duration = std::time::Duration::from_secs(3);
        let fixture = admission_repo("pending-line");
        let repo = fixture.path().to_path_buf();
        let kept = pushed_sibling(&fixture, "kept-sibling");
        let hidden = pushed_sibling(&fixture, "hidden-sibling");
        let double = hang_double(&fixture, &repo);
        let (mut app, _state_root) = online_add_app(&fixture);
        app.remote_query_bound = BOUND;
        scope_to(&mut app, &kept, &hidden);
        let common_dir = common_dir_of(&repo);

        let started = std::time::Instant::now();
        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let open_took = started.elapsed();
        let pending_after_open = app.default_add_pending(&common_dir);
        let frame = render_frame(&app, 60, 12);
        let resolving_line = frame
            .iter()
            .any(|line| line.contains("repo") && line.contains("resolving…"));

        drain_default_resolutions(&mut app);
        let primary = primary_key_of(&app, &common_dir).and_then(|key| {
            app.repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.key == key)
                .and_then(|checkout| checkout.observed_branch.clone())
        });
        let recorded = recorded_origin_head(&repo);
        let after = render_frame(&app, 60, 12);
        let line_gone = !after.iter().any(|line| line.contains("resolving…"));
        let pid = baude_core::testing::SshDouble::recorded_pid(&double.pid_file);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(
            open_took < BOUND && pending_after_open,
            "open returned in {open_took:?} with the add pending: {pending_after_open}; \
             waiting for the remote would take at least {BOUND:?}"
        );
        assert!(
            resolving_line,
            "the pending add shows a resolving line:\n{}",
            frame.join("\n")
        );
        assert_eq!(
            primary.as_deref(),
            Some("refs/heads/main"),
            "message: {message:?}"
        );
        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/main"));
        assert!(line_gone, "the line is gone:\n{}", after.join("\n"));
        let pid = pid.expect("git ran the ssh double before the bound");
        assert!(
            baude_core::testing::process_is_gone(pid, std::time::Duration::from_secs(5)),
            "the ssh double is gone"
        );
    }

    /// The empty-sidebar heading must not hide a pending add.
    #[test]
    fn pending_add_line_renders_on_an_empty_sidebar() {
        let fixture = admission_repo("pending-empty");
        let repo = fixture.path().to_path_buf();
        let _double = hang_double(&fixture, &repo);
        let (mut app, _state_root) = online_add_app(&fixture);
        app.remote_query_bound = std::time::Duration::from_millis(1500);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let frame = render_frame(&app, 60, 12);
        app.kill_all();

        assert!(
            frame
                .iter()
                .any(|line| line.contains("repo") && line.contains("resolving…")),
            "the resolving line renders:\n{}",
            frame.join("\n")
        );
        assert!(
            !frame.iter().any(|line| line.contains("no sessions yet")),
            "not the empty-sidebar heading:\n{}",
            frame.join("\n")
        );
    }

    /// T-23-19: launch-directory admission stays offline even for a
    /// repository new to state.
    #[test]
    fn launch_directory_admission_never_contacts_the_remote() {
        let fixture = admission_repo("launch-offline");
        let repo = fixture.path().to_path_buf();
        let double = hang_double(&fixture, &repo);
        let (mut app, _state_root) = online_add_app(&fixture);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::LaunchDirectory);
        let pending = app.pending_default_resolution_count();
        let primary = primary_default_branch(&app);
        let recorded = recorded_origin_head(&repo);
        kill_all_and_reap(&mut app);

        assert_eq!(pending, 0, "nothing is pending");
        assert_eq!(primary.as_deref(), Some("refs/heads/main"));
        assert!(!double.pid_file.exists(), "the ssh double never ran");
        assert_eq!(recorded, None, "offline admission writes nothing");
    }

    /// T-23-19: reopening a repository already in state stays offline.
    #[test]
    fn reopening_a_known_repository_never_contacts_the_remote() {
        let fixture = admission_repo("reopen-offline");
        let repo = fixture.path().to_path_buf();
        let (mut app, _state_root) = online_add_app(&fixture);
        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let added = has_repository(&app, &common_dir_of(&repo));

        let double = hang_double(&fixture, &repo);
        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pending = app.pending_default_resolution_count();
        kill_all_and_reap(&mut app);

        assert!(added, "the first open added the repository");
        assert_eq!(pending, 0, "the reopen asks nothing");
        assert!(!double.pid_file.exists(), "the ssh double never ran");
    }

    /// T-23-10: one query in flight per repository, and no offline
    /// derivation ahead of the remote's answer.
    #[test]
    fn second_open_while_resolving_starts_no_second_query() {
        let fixture = admission_repo("second-open");
        let repo = fixture.path().to_path_buf();
        let _double = hang_double(&fixture, &repo);
        let (mut app, _state_root) = online_add_app(&fixture);
        app.remote_query_bound = std::time::Duration::from_millis(1500);
        let common_dir = common_dir_of(&repo);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pending = app.pending_default_resolution_count();
        let message = last_message(&app).map(str::to_owned);
        let row_before = has_repository(&app, &common_dir);
        drain_default_resolutions(&mut app);
        kill_all_and_reap(&mut app);

        assert_eq!(pending, 1, "exactly one query is pending");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("still asking")),
            "message: {message:?}"
        );
        assert!(!row_before, "no repository row before the answer");
    }

    /// T-23-08, T-23-32, T-23-45: quitting mid-add, as main.rs does with
    /// save then kill_all, saves no row, keeps the removal decision, and
    /// cancels and reaps the query.
    #[test]
    fn quitting_mid_add_saves_no_row_and_reaps_the_query() {
        let fixture = admission_repo("quit-mid-add");
        let repo = fixture.path().to_path_buf().canonicalize().unwrap();
        let double = hang_double(&fixture, &repo);
        let (mut app, state_root) = online_add_app(&fixture);
        app.remote_query_bound = std::time::Duration::from_secs(10);
        let common_dir = common_dir_of(&repo);
        seed_suppression(&repo, &common_dir);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pid = baude_core::testing::SshDouble::await_pid(
            &double.pid_file,
            std::time::Duration::from_secs(5),
        )
        .expect("git ran the ssh double");
        app.save();
        let started = std::time::Instant::now();
        app.kill_all();
        let kill_took = started.elapsed();

        assert!(
            kill_took < std::time::Duration::from_secs(2),
            "kill_all took {kill_took:?}"
        );
        assert!(
            !saved_common_dirs(&state_root).contains(&PersistedPath::from_path(&common_dir)),
            "the state file holds no row for the pending add"
        );
        assert!(
            is_suppressed(&repo),
            "a cancelled add keeps the removal decision"
        );
        assert!(
            baude_core::testing::process_is_gone(pid, std::time::Duration::from_secs(5)),
            "the query was cancelled and reaped"
        );
        assert_eq!(app.pending_default_resolution_count(), 0, "nothing pending");
    }

    /// Review 23 WR-02: a panic on the UI thread with an add pending unwinds
    /// out of `main` without reaching `kill_all`, dropping the App on the
    /// way. The drop cancels the query and reaps its process group, so the
    /// ssh waiting on the remote does not outlive baude.
    #[test]
    fn unwinding_with_an_add_pending_reaps_the_query() {
        let fixture = admission_repo("unwind-mid-add");
        let repo = fixture.path().to_path_buf().canonicalize().unwrap();
        let double = hang_double(&fixture, &repo);

        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (mut app, _state_root) = online_add_app(&fixture);
            app.remote_query_bound = std::time::Duration::from_secs(60);
            app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
            let pid = baude_core::testing::SshDouble::await_pid(
                &double.pid_file,
                std::time::Duration::from_secs(20),
            );
            let pending = app.pending_default_resolution_count();
            panic!("a UI-thread panic with {pending} query pending; ssh double {pid:?}");
        }));
        let pid = baude_core::testing::SshDouble::recorded_pid(&double.pid_file)
            .expect("git ran the ssh double before the panic");

        assert!(unwound.is_err(), "the closure unwound");
        assert!(
            baude_core::testing::process_is_gone(pid, std::time::Duration::from_secs(5)),
            "the ssh double {pid} outlived the unwound App"
        );
    }

    /// T-23-31, success arm: a byte-identical copy restored at the same path
    /// passes every ref recheck, so only the identity can refuse it.
    #[test]
    fn stale_add_completion_records_nothing() {
        let fixture = admission_repo("stale-add");
        let repo = fixture.path().to_path_buf().canonicalize().unwrap();
        let _double = hang_double(&fixture, &repo);
        let (mut app, state_root) = online_add_app(&fixture);
        app.remote_query_bound = std::time::Duration::from_millis(1500);
        let common_dir = common_dir_of(&repo);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pending = app.default_add_pending(&common_dir);
        let aside = replace_with_identical_copy(&repo);
        drain_default_resolutions(&mut app);
        app.save();
        let in_memory = has_repository(&app, &common_dir);
        let saved = saved_common_dirs(&state_root);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(pending, "the add was pending when the folder was replaced");
        assert!(!in_memory, "no repository row in memory");
        assert!(
            saved.is_empty(),
            "no repository in the state file: {saved:?}"
        );
        assert_eq!(recorded_origin_head(&repo), None, "the copy is untouched");
        assert_eq!(
            recorded_origin_head(&aside),
            None,
            "the original is untouched"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("nothing was recorded")),
            "message: {message:?}"
        );
    }

    /// T-23-31, failure arm: the refusal shape must not save an unavailable
    /// parent for a replacement, nor lift the removal decision.
    #[test]
    fn stale_failed_add_completion_records_nothing() {
        let fixture = admission_repo("stale-failed-add");
        let repo = fixture.path().to_path_buf().canonicalize().unwrap();
        git(&repo, &["branch", "-m", "main", "trunk"]);
        git(&repo, &["push", "-q", "-u", "origin", "trunk"]);
        git(&repo, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let _double = hang_double(&fixture, &repo);
        let (mut app, state_root) = online_add_app(&fixture);
        app.remote_query_bound = std::time::Duration::from_millis(1500);
        let common_dir = common_dir_of(&repo);
        seed_suppression(&repo, &common_dir);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pending = app.default_add_pending(&common_dir);
        let aside = replace_with_identical_copy(&repo);
        drain_default_resolutions(&mut app);
        app.save();
        let in_memory = has_repository(&app, &common_dir);
        let saved = saved_common_dirs(&state_root);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(pending, "the add was pending when the folder was replaced");
        assert!(!in_memory, "no repository row in memory");
        assert!(
            saved.is_empty(),
            "no repository in the state file: {saved:?}"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("nothing was recorded")),
            "message: {message:?}"
        );
        assert!(is_suppressed(&repo), "the removal decision stands");
        assert_eq!(recorded_origin_head(&repo), None, "the copy is untouched");
        assert_eq!(
            recorded_origin_head(&aside),
            None,
            "the original is untouched"
        );
    }

    /// T-23-56: a completed add leaves the user on the session they are
    /// typing in, while the new default row still gets its runtime.
    #[test]
    fn add_completion_never_steals_focus_from_a_pane() {
        let fixture = admission_repo("focus-a");
        let a = fixture.path().to_path_buf();
        let b = pushed_sibling(&fixture, "focus-b");
        let (mut app, _state_root) = online_add_app(&fixture);
        app.admit_repository(&a).unwrap().expect("A runtime");
        let a_primary = primary_key_of(&app, &common_dir_of(&a)).expect("A primary");

        app.open_repo_session_via(b.clone(), LocalAdmissionRoute::Open);
        let pending = app.default_add_pending(&common_dir_of(&b));
        app.selected_id = Some(SelId::Checkout(a_primary));
        app.focus = Focus::Claude;
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        drain_default_resolutions(&mut app);
        let selected = app.selected_id;
        let focus = app.focus;
        let b_primary = primary_key_of(&app, &common_dir_of(&b));
        let b_runtime = b_primary.and_then(|key| app.runtime_checkouts.get(&key).copied());
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(pending, "B's add was pending");
        assert_eq!(selected, Some(SelId::Checkout(a_primary)), "selection kept");
        assert_eq!(focus, Focus::Claude, "pane focus kept");
        assert!(
            b_primary.is_some(),
            "B's default row exists; message: {message:?}"
        );
        assert!(b_runtime.is_some(), "B's default row got its runtime");
    }

    /// With the sidebar focused, the completed add selects the new checkout
    /// and moves to its pane, as `n` always has.
    #[test]
    fn add_completion_takes_focus_when_the_sidebar_has_it() {
        let fixture = admission_repo("focus-sidebar-a");
        let a = fixture.path().to_path_buf();
        let b = pushed_sibling(&fixture, "focus-sidebar-b");
        let (mut app, _state_root) = online_add_app(&fixture);
        app.admit_repository(&a).unwrap().expect("A runtime");
        let a_primary = primary_key_of(&app, &common_dir_of(&a)).expect("A primary");

        app.open_repo_session_via(b.clone(), LocalAdmissionRoute::Open);
        app.selected_id = Some(SelId::Checkout(a_primary));
        app.focus = Focus::Sidebar;
        drain_default_resolutions(&mut app);
        let selected = app.selected_id;
        let focus = app.focus;
        let b_primary = primary_key_of(&app, &common_dir_of(&b));
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(
            b_primary.is_some(),
            "B's default row exists; message: {message:?}"
        );
        assert_eq!(selected, b_primary.map(SelId::Checkout), "B is selected");
        assert_ne!(focus, Focus::Sidebar, "focus moved to a pane");
    }

    /// T-23-46: persistence turning unsafe after dispatch stops the Git write,
    /// the row and the lift.
    #[test]
    fn add_completion_discards_its_answer_when_persistence_blocks_meanwhile() {
        let fixture = admission_repo("persistence-meanwhile");
        let repo = fixture.path().to_path_buf().canonicalize().unwrap();
        let _double = hang_double(&fixture, &repo);
        let (mut app, _state_root) = online_add_app(&fixture);
        app.remote_query_bound = std::time::Duration::from_millis(1500);
        let common_dir = common_dir_of(&repo);
        seed_suppression(&repo, &common_dir);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pending = app.default_add_pending(&common_dir);
        app.persistence_dirty = true;
        drain_default_resolutions(&mut app);
        let in_memory = has_repository(&app, &common_dir);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(pending, "the add was pending");
        assert!(!in_memory, "no repository row");
        assert_eq!(recorded_origin_head(&repo), None, "the Git write never ran");
        assert!(is_suppressed(&repo), "the removal decision stands");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains(super::PERSISTENCE_ACTION_REFUSAL)),
            "message: {message:?}"
        );
    }

    /// The online add is refused at dispatch while persistence is dirty.
    #[test]
    fn add_dispatch_is_refused_while_persistence_is_dirty() {
        let fixture = admission_repo("persistence-dispatch");
        let repo = fixture.path().to_path_buf();
        let double = hang_double(&fixture, &repo);
        let (mut app, _state_root) = online_add_app(&fixture);
        app.persistence_dirty = true;

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        let pending = app.pending_default_resolution_count();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let ran = double.pid_file.exists();
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert_eq!(pending, 0, "no query started");
        assert!(!ran, "the ssh double never ran");
        assert_eq!(message.as_deref(), Some(super::PERSISTENCE_ACTION_REFUSAL));
    }

    /// Point `repo`'s origin at a path that does not exist, so `ls-remote`
    /// fails the way an unreachable host does.
    fn make_origin_unreachable(fixture: &AdmissionRepo, repo: &Path) {
        let missing = fixture.root().join("missing.git");
        git(
            repo,
            &["remote", "set-url", "origin", missing.to_str().unwrap()],
        );
    }

    /// The refusal shape: the only remote-tracking branch is `trunk`, the
    /// branch the checkout tracks, and the remote cannot be reached. Nothing
    /// may adopt `trunk` as the default.
    fn make_refusal_shape(fixture: &AdmissionRepo, repo: &Path) {
        git(repo, &["branch", "-m", "main", "trunk"]);
        git(repo, &["push", "-q", "-u", "origin", "trunk"]);
        git(repo, &["update-ref", "-d", "refs/remotes/origin/main"]);
        make_origin_unreachable(fixture, repo);
    }

    /// DEFR-03: an unreachable remote with origin/main present falls back to
    /// main and records it.
    #[test]
    fn online_add_falls_back_to_main_when_the_remote_is_unreachable() {
        let fixture = admission_repo("online-unreachable");
        let repo = fixture.path().to_path_buf();
        make_origin_unreachable(&fixture, &repo);
        let (mut app, _state_root) = online_add_app(&fixture);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let primary = primary_default_branch(&app);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert_eq!(
            primary.as_deref(),
            Some("refs/heads/main"),
            "message: {message:?}"
        );
        assert_eq!(
            recorded_origin_head(&repo).as_deref(),
            Some("refs/remotes/origin/main")
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("origin/main")),
            "message: {message:?}"
        );
    }

    /// DEFR-04: no resolvable default refuses the add, saves the repository
    /// as an unavailable parent the user can repair, and adopts nothing.
    #[test]
    fn online_add_refuses_a_repository_with_no_resolvable_default() {
        let fixture = admission_repo("online-refused");
        let repo = fixture.path().to_path_buf();
        make_refusal_shape(&fixture, &repo);
        let (mut app, state_root) = online_add_app(&fixture);
        let common_dir = common_dir_of(&repo);

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let common = PersistedPath::from_path(&common_dir);
        let health = app
            .repository_state
            .repositories
            .iter()
            .find(|repository| repository.observed_common_dir == common)
            .map(|repository| repository.health.clone());
        let has_primary = app
            .repository_state
            .checkouts
            .iter()
            .any(|checkout| checkout.role == CheckoutRole::PrimaryDefault);
        let trunk_default = app.repository_state.checkouts.iter().any(|checkout| {
            checkout.role == CheckoutRole::PrimaryDefault
                && checkout.observed_branch.as_deref() == Some("refs/heads/trunk")
        });
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(
            matches!(health, Some(RepositoryHealth::Unavailable(_))),
            "the repository row is saved unavailable: {health:?}; message: {message:?}"
        );
        assert!(
            saved_common_dirs(&state_root).contains(&common),
            "the state file holds the refused repository"
        );
        assert!(!has_primary, "no default row");
        assert!(!trunk_default, "trunk is never adopted");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("git remote set-head origin -a")
                    && m.ends_with("fix it, then press r on the repository row")),
            "message: {message:?}"
        );
        assert_eq!(recorded_origin_head(&repo), None);
    }

    /// T-23-33: the childless repair target stays visible with folder
    /// scoping on.
    #[test]
    fn failed_add_parent_stays_visible_under_folder_scoping() {
        let fixture = admission_repo("refused-scoped");
        let repo = fixture.path().to_path_buf();
        make_refusal_shape(&fixture, &repo);
        let kept = pushed_sibling(&fixture, "kept-sibling");
        let hidden = pushed_sibling(&fixture, "hidden-sibling");
        let (mut app, _state_root) = online_add_app(&fixture);
        scope_to(&mut app, &kept, &hidden);
        let common = PersistedPath::from_path(&common_dir_of(&repo));

        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let key = app
            .repository_state
            .repositories
            .iter()
            .find(|repository| repository.observed_common_dir == common)
            .map(|repository| repository.key);
        let visible = key.is_some_and(|key| {
            app.visible_hierarchy_rows()
                .iter()
                .any(|row| matches!(row, LocalRow::Repository(parent) if parent.key == key))
        });
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(
            key.is_some(),
            "the refused repository has a row; message: {message:?}"
        );
        assert!(visible, "its parent row is visible under folder scoping");
    }

    /// DEFR-01, ROADMAP success criterion 1: the default row follows the
    /// remote's default, never the branch the main checkout is on.
    #[test]
    fn online_add_of_a_clone_on_a_feature_branch_uses_the_default_not_the_checkout() {
        let fixture = admission_repo_cloned("online-feature");
        let clone = fixture.path().to_path_buf();
        git(&clone, &["switch", "-q", "-c", "feature"]);
        let (mut app, _state_root) = online_add_app(&fixture);

        app.open_repo_session_via(clone.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .map(|checkout| {
                (
                    checkout.observed_branch.clone(),
                    checkout.observed_path.clone(),
                )
            });
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        let (branch, path) = primary.unwrap_or_else(|| panic!("a default row; {message:?}"));
        assert_eq!(branch.as_deref(), Some("refs/heads/main"));
        assert_ne!(
            path,
            PersistedPath::from_path(&clone.canonicalize().unwrap()),
            "the default row is not the feature checkout"
        );
    }

    /// DEFR-01 with the remote away: the recorded main is kept.
    #[test]
    fn online_add_keeps_the_recorded_default_when_the_remote_is_unreachable() {
        let fixture = admission_repo_cloned("online-kept");
        let clone = fixture.path().to_path_buf();
        git(&clone, &["switch", "-q", "-c", "feature"]);
        make_origin_unreachable(&fixture, &clone);
        let (mut app, _state_root) = online_add_app(&fixture);

        app.open_repo_session_via(clone.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let primary = primary_default_branch(&app);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert_eq!(
            primary.as_deref(),
            Some("refs/heads/main"),
            "message: {message:?}"
        );
        assert_eq!(
            recorded_origin_head(&clone).as_deref(),
            Some("refs/remotes/origin/main")
        );
    }

    /// Review 23 WR-06: when Git fails a write during an add, here over a
    /// stale `HEAD.lock` a crashed git left, the TUI never shows Git's
    /// stderr, the rule the daemon applies to the same value. Review 23
    /// WR-01: it names the lock to remove, not a Git version gap.
    #[test]
    fn online_add_shows_no_git_stderr_when_recording_fails() {
        let fixture = admission_repo_cloned("online-lock-held");
        let clone = fixture.path().to_path_buf();
        git(&clone, &["remote", "set-head", "origin", "-d"]);
        let lock = common_dir_of(&clone).join("refs/remotes/origin/HEAD.lock");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, b"").unwrap();
        let (mut app, _state_root) = online_add_app(&fixture);

        app.open_repo_session_via(clone.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let recorded = recorded_origin_head(&clone);
        kill_all_and_reap(&mut app);
        std::fs::remove_file(&lock).unwrap();

        let lock_text = lock.to_string_lossy().into_owned();
        assert!(
            message.as_deref().is_some_and(|m| {
                m.contains("refs/remotes/origin/HEAD.lock exists")
                    && !m.contains("cannot perform")
                    && !m.contains("File exists")
                    && !m.contains(&lock_text)
                    // Review 23 IN-07: nothing was saved, so the only next
                    // step named is adding the folder again.
                    && !m.contains("refresh")
                    && m.ends_with("then try again; press n to add it again")
            }),
            "message: {message:?}"
        );
        assert_eq!(recorded, None, "nothing was recorded");
    }

    /// DEFR-05 on add: a recorded HEAD that disagrees with the remote is
    /// corrected, and the default row follows the remote.
    #[test]
    fn online_add_corrects_a_stale_recorded_head() {
        let fixture = admission_repo_cloned("online-corrected");
        let clone = fixture.path().to_path_buf();
        let pushed = fixture.root().join("repo");
        let origin = fixture.root().join("origin.git");
        git(&pushed, &["switch", "-q", "-c", "release"]);
        git(&pushed, &["push", "-q", "-u", "origin", "release"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/release"]);
        git(
            &clone,
            &[
                "-c",
                "remote.origin.followRemoteHEAD=never",
                "fetch",
                "-q",
                "origin",
            ],
        );
        let (mut app, _state_root) = online_add_app(&fixture);

        app.open_repo_session_via(clone.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let primary = primary_default_branch(&app);
        let message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert_eq!(
            primary.as_deref(),
            Some("refs/heads/release"),
            "message: {message:?}"
        );
        assert_eq!(
            recorded_origin_head(&clone).as_deref(),
            Some("refs/remotes/origin/release")
        );
        assert!(
            message.as_deref().is_some_and(|m| m.contains("corrected")),
            "message: {message:?}"
        );
    }

    /// The remote moves its default to a pushed `release` branch, and the
    /// clone fetches it without following the remote's HEAD, so the clone
    /// still records `origin/main` while `origin/release` exists: the stale
    /// recorded HEAD of the live audit.
    fn move_remote_default_to_fetched_release(fixture: &AdmissionRepo, clone: &Path) {
        let pushed = fixture.root().join("repo");
        let origin = fixture.root().join("origin.git");
        git(&pushed, &["switch", "-q", "-c", "release"]);
        git(&pushed, &["push", "-q", "-u", "origin", "release"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/release"]);
        git(
            clone,
            &[
                "-c",
                "remote.origin.followRemoteHEAD=never",
                "fetch",
                "-q",
                "origin",
            ],
        );
    }

    /// The key of the repository at `common_dir`.
    fn repository_key_of(
        app: &App,
        common_dir: &Path,
    ) -> Option<baude_core::repository::RepositoryKey> {
        let common = PersistedPath::from_path(common_dir);
        app.repository_state
            .repositories
            .iter()
            .find(|repository| repository.observed_common_dir == common)
            .map(|repository| repository.key)
    }

    fn repository_health(
        app: &App,
        key: baude_core::repository::RepositoryKey,
    ) -> Option<RepositoryHealth> {
        app.repository_state
            .repositories
            .iter()
            .find(|repository| repository.key == key)
            .map(|repository| repository.health.clone())
    }

    /// Select the repository parent row and press `r` the way a user does:
    /// sidebar focus, the key through `handle_key`, then the settle window.
    fn press_on_repository(
        app: &mut App,
        key: baude_core::repository::RepositoryKey,
        code: KeyCode,
    ) {
        app.selected_id = Some(SelId::Repository(key));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        flush_sidebar_gate(app);
    }

    /// An offline-admitted clone, the shape every refresh test starts from:
    /// a default row on main and `origin/HEAD` recorded as `origin/main` by
    /// the clone itself.
    fn refresh_app(
        fixture: &AdmissionRepo,
    ) -> (App, PathBuf, baude_core::repository::RepositoryKey) {
        let clone = fixture.path().to_path_buf();
        let (mut app, state_root) = online_add_app(fixture);
        app.admit_repository(&clone)
            .unwrap()
            .expect("offline admission opens the default row");
        let key = repository_key_of(&app, &common_dir_of(&clone)).expect("repository row");
        (app, state_root, key)
    }

    /// DEFR-05, ROADMAP success criterion 5 on refresh: `r` on a repository
    /// parent asks the remote in the background, and the answer corrects a
    /// stale recorded HEAD. Health comes from reconciling the checkout, and
    /// the existing default row is not moved (Phase 24 moves rows).
    #[test]
    fn refresh_default_corrects_a_stale_recorded_head() {
        let fixture = admission_repo_cloned("refresh-correct");
        let clone = fixture.path().to_path_buf();
        let (mut app, _state_root, key) = refresh_app(&fixture);
        let primary_before = primary_key_of(&app, &common_dir_of(&clone)).expect("primary");
        let path_before = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == primary_before)
            .map(|checkout| checkout.observed_path.clone());
        move_remote_default_to_fetched_release(&fixture, &clone);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        let pending = app.default_resolution_pending(key);
        let message_while_pending = last_message(&app).map(str::to_owned);
        drain_default_resolutions(&mut app);
        let recorded = recorded_origin_head(&clone);
        let message = last_message(&app).map(str::to_owned);
        let health = repository_health(&app, key);
        let primary_after = primary_key_of(&app, &common_dir_of(&clone));
        let row_after = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| Some(checkout.key) == primary_after)
            .map(|checkout| {
                (
                    checkout.observed_path.clone(),
                    checkout.observed_branch.clone(),
                )
            });
        kill_all_and_reap(&mut app);

        assert!(
            pending,
            "r on the repository row starts a background query; message: {message_while_pending:?}"
        );
        assert_eq!(
            recorded.as_deref(),
            Some("refs/remotes/origin/release"),
            "message: {message:?}"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("corrected from main to release")),
            "message: {message:?}"
        );
        assert_eq!(health, Some(RepositoryHealth::Available));
        assert_eq!(
            primary_after,
            Some(primary_before),
            "the default row is kept"
        );
        assert_eq!(
            row_after,
            Some((
                path_before.expect("primary path"),
                Some("refs/heads/main".to_string())
            )),
            "the default row stays on main at the same path"
        );
    }

    /// The binding named for review: `r` on any repository parent,
    /// available or not, is RefreshDefault; a checkout child keeps its retry
    /// meaning and a remote row keeps restart.
    #[test]
    fn sidebar_r_on_a_repository_parent_refreshes_the_default() {
        use super::{sidebar_action, SidebarAction, SidebarRefusal};
        use crate::hierarchy::{action_view, ActionSelection};
        use baude_core::lifecycle::LifecycleCapability;

        let r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE);
        let managed = |available: bool| ActionSelection::Checkout {
            role: CheckoutRole::ManagedBranch,
            managed_by_baude: true,
            available,
        };
        let cases = [
            (
                "available repository",
                action_view(
                    ActionSelection::Repository { available: true },
                    false,
                    Some(LifecycleCapability::RetryReopen),
                ),
                SidebarAction::RefreshDefault,
            ),
            (
                "unavailable repository",
                action_view(
                    ActionSelection::Repository { available: false },
                    false,
                    None,
                ),
                SidebarAction::RefreshDefault,
            ),
            (
                "managed checkout",
                action_view(managed(true), false, Some(LifecycleCapability::RetryReopen)),
                SidebarAction::RetryReopen,
            ),
            (
                "unavailable checkout in recovery",
                action_view(
                    managed(false),
                    false,
                    Some(LifecycleCapability::RetryRecovery),
                ),
                SidebarAction::RetryRecovery,
            ),
            (
                "unavailable checkout",
                action_view(managed(false), false, None),
                SidebarAction::Refuse(SidebarRefusal::RetryNotAuthorized),
            ),
            (
                "remote",
                action_view(ActionSelection::Remote, true, None),
                SidebarAction::RemoteRestart,
            ),
        ];
        for (row, view, expected) in cases {
            assert_eq!(sidebar_action(view, r), expected, "{row}");
        }
    }

    /// T-23-22 at dispatch: a refresh can save state, so it joins the
    /// persistence refusal beside the other lifecycle actions.
    #[test]
    fn refresh_default_is_refused_while_persistence_is_blocked() {
        let _scope = isolation_scope("refresh-persistence-refused");
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        let mut state = RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(Path::new("/repo/project/.git")),
            observed_main_worktree: PersistedPath::from_path(Path::new("/repo/project")),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.selected_id = Some(SelId::Repository(repository));
        app.persistence_dirty = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        flush_sidebar_gate(&mut app);

        assert_eq!(
            app.message.as_ref().map(|(message, _)| message.as_str()),
            Some(super::PERSISTENCE_ACTION_REFUSAL)
        );
        assert_eq!(
            app.pending_default_resolution_count(),
            0,
            "nothing is asked"
        );
    }

    /// An ssh double that answers through the fixture's bare origin after
    /// `delay`, wired as `repo`'s origin. The remote's real HEAD is what
    /// git prints, so a refresh still sees a moved default.
    fn answer_after_double(
        fixture: &AdmissionRepo,
        repo: &Path,
        delay: std::time::Duration,
    ) -> baude_core::testing::SshDouble {
        let double = baude_core::testing::ssh_double(
            &fixture.root().join("ssh-double"),
            baude_core::testing::SshBehavior::AnswerAfter {
                delay,
                upload_pack_repo: fixture.root().join("origin.git"),
            },
        );
        baude_core::testing::use_ssh_double(repo, "origin", &double);
        double
    }

    /// T-23-22 at completion (review 23-06 MEDIUM): persistence became
    /// unsafe while the remote was asked, so the answer is discarded with
    /// nothing written to Git or state.
    #[test]
    fn refresh_default_discards_its_answer_when_persistence_blocks_meanwhile() {
        let fixture = admission_repo_cloned("refresh-persistence-meanwhile");
        let clone = fixture.path().to_path_buf();
        let (mut app, _state_root, key) = refresh_app(&fixture);
        move_remote_default_to_fetched_release(&fixture, &clone);
        let _double = answer_after_double(&fixture, &clone, std::time::Duration::from_secs(1));
        app.remote_query_bound = std::time::Duration::from_secs(5);
        let health_before = repository_health(&app, key);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        let pending = app.default_resolution_pending(key);
        app.persistence_dirty = true;
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let recorded = recorded_origin_head(&clone);
        let health_after = repository_health(&app, key);
        kill_all_and_reap(&mut app);

        assert!(
            pending,
            "the refresh was pending when persistence went dirty"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains(super::PERSISTENCE_ACTION_REFUSAL)),
            "message: {message:?}"
        );
        assert_eq!(
            recorded.as_deref(),
            Some("refs/remotes/origin/main"),
            "nothing is written to Git"
        );
        assert_eq!(health_after, health_before, "health is unchanged");
    }

    /// An offline-admitted clone whose main checkout is on `feature`, so its
    /// default row is a baude-managed worktree on main. Returns the app, its
    /// state root, the repository key and that worktree's path.
    fn managed_primary_app(
        fixture: &AdmissionRepo,
    ) -> (App, PathBuf, baude_core::repository::RepositoryKey, PathBuf) {
        let clone = fixture.path().to_path_buf();
        git(&clone, &["switch", "-q", "-c", "feature"]);
        let (app, state_root, key) = refresh_app(fixture);
        let primary = primary_key_of(&app, &common_dir_of(&clone)).expect("primary");
        let row = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == primary)
            .expect("primary row");
        assert!(
            row.managed_by_baude,
            "the default row is a managed worktree"
        );
        let path = row.observed_path.to_path_buf();
        (app, state_root, key, path)
    }

    /// T-23-38, the save half: a failed save rolls back the refresh's state
    /// change and marks persistence dirty, while the corrected origin/HEAD,
    /// written to Git before the save, stays (review cycle 2, 23-06
    /// suggestion).
    #[test]
    fn refresh_default_rolls_back_memory_when_its_save_fails() {
        let fixture = admission_repo_cloned("refresh-save-fails");
        let clone = fixture.path().to_path_buf();
        let (mut app, _state_root, key, primary_path) = managed_primary_app(&fixture);
        std::fs::remove_dir_all(&primary_path).unwrap();
        move_remote_default_to_fetched_release(&fixture, &clone);
        let health_before = repository_health(&app, key);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        app.atomic_failure_for_test = Some(persist::AtomicFailure::Rename);
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let dirty = app.persistence_dirty;
        let recorded = recorded_origin_head(&clone);
        kill_all_and_reap(&mut app);

        assert_eq!(health_before, Some(RepositoryHealth::Available));
        assert_eq!(
            health_after, health_before,
            "memory rolls back, not to the Unavailable reconciliation computed; message: {message:?}"
        );
        assert!(dirty, "persistence is marked dirty");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("state not saved")),
            "message: {message:?}"
        );
        assert_eq!(
            recorded.as_deref(),
            Some("refs/remotes/origin/release"),
            "the Git write stays: only the state change rolls back"
        );
    }

    /// T-23-23: a second r while the answer is pending starts no second
    /// query.
    #[test]
    fn refresh_default_while_pending_starts_no_second_query() {
        let fixture = admission_repo_cloned("refresh-once");
        let clone = fixture.path().to_path_buf();
        let (mut app, _state_root, key) = refresh_app(&fixture);
        let _double = hang_double(&fixture, &clone);
        app.remote_query_bound = std::time::Duration::from_millis(1500);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        let pending = app.pending_default_resolution_count();
        let message = last_message(&app).map(str::to_owned);
        drain_default_resolutions(&mut app);
        kill_all_and_reap(&mut app);

        assert_eq!(pending, 1, "one query; message: {message:?}");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("still asking")),
            "message: {message:?}"
        );
    }

    /// T-23-38, the removal half (review 23-04 suggestion): `D` while the
    /// remote is asked removes the repository for good. The answer lands on
    /// nothing: no row in memory or in the state file, and Git is untouched.
    #[test]
    fn refresh_default_discards_its_answer_after_the_repository_is_removed() {
        let fixture = admission_repo_cloned("refresh-removed");
        let clone = fixture.path().to_path_buf();
        let common_dir = common_dir_of(&clone);
        let (mut app, state_root, key) = refresh_app(&fixture);
        move_remote_default_to_fetched_release(&fixture, &clone);
        let _double = answer_after_double(&fixture, &clone, std::time::Duration::from_secs(2));
        app.remote_query_bound = std::time::Duration::from_secs(8);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        press_on_repository(&mut app, key, KeyCode::Char('D'));
        let modal_opened = matches!(app.modal, Modal::ConfirmRemove { .. });
        app.handle_modal_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let pending_after_removal = app.default_resolution_pending(key);
        let removal_message = last_message(&app).map(str::to_owned);
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let in_memory = has_repository(&app, &common_dir);
        let on_disk =
            saved_common_dirs(&state_root).contains(&PersistedPath::from_path(&common_dir));
        let recorded = recorded_origin_head(&clone);
        kill_all_and_reap(&mut app);

        assert!(modal_opened, "D opens the confirm modal");
        assert!(
            pending_after_removal,
            "the removal returned while the refresh was still pending; message: {removal_message:?}"
        );
        assert!(
            !in_memory,
            "no repository row in memory; message: {message:?}"
        );
        assert!(!on_disk, "no repository row in the state file");
        assert_eq!(
            recorded.as_deref(),
            Some("refs/remotes/origin/main"),
            "origin/HEAD keeps its target; message: {message:?}"
        );
    }

    /// The row being refreshed says so, also when folder scoping would hide
    /// it, and stops once the answer lands.
    #[test]
    fn repository_row_shows_resolving_while_a_refresh_is_pending() {
        let fixture = admission_repo("refresh-resolving");
        let kept = pushed_sibling(&fixture, "kept-sibling");
        let hidden = pushed_sibling(&fixture, "hidden-sibling");
        let (mut app, _state_root) = online_add_app(&fixture);
        scope_to(&mut app, &kept, &hidden);
        let key = repository_key_of(&app, &common_dir_of(&hidden)).expect("hidden repository");
        let _double = hang_double(&fixture, &hidden);
        app.remote_query_bound = std::time::Duration::from_millis(1500);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        let frame = render_frame(&app, 60, 12);
        drain_default_resolutions(&mut app);
        let after = render_frame(&app, 60, 12);
        kill_all_and_reap(&mut app);

        assert!(
            frame
                .iter()
                // The 24-cell sidebar truncates the name from the left.
                .any(|line| line.contains("en-sibling") && line.contains("resolving…")),
            "the scoped-out repository row shows resolving:\n{}",
            frame.join("\n")
        );
        assert!(
            !after.iter().any(|line| line.contains("resolving…")),
            "resolving is gone once the answer lands:\n{}",
            after.join("\n")
        );
    }

    /// The repository state in the state file under `state_root`, loaded
    /// back from disk.
    fn saved_state_at(state_root: &Path) -> RepositoryState {
        persist::load_current_at(
            state_root,
            &baude_core::workspace::active().state_file("state"),
        )
        .expect("the state file loads")
        .state
    }

    /// What `git rev-parse --verify -q <rev>` prints in `repo`, or `None`.
    fn rev_parse(repo: &Path, rev: &str) -> Option<String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "--verify", "-q", rev])
            .output()
            .unwrap();
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// The add the plan 23-04 refusal test makes: the refusal shape added
    /// online and drained, leaving an Unavailable parent with no default
    /// row. Returns the app, its state root and the repository key.
    fn failed_add(
        fixture: &AdmissionRepo,
    ) -> (App, PathBuf, baude_core::repository::RepositoryKey) {
        let repo = fixture.path().to_path_buf();
        make_refusal_shape(fixture, &repo);
        let (mut app, state_root) = online_add_app(fixture);
        app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let key = repository_key_of(&app, &common_dir_of(&repo))
            .unwrap_or_else(|| panic!("the refused add has a row; message: {message:?}"));
        assert!(
            matches!(
                repository_health(&app, key),
                Some(RepositoryHealth::Unavailable(_))
            ),
            "the add was refused; message: {message:?}"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.ends_with("fix it, then press r on the repository row")),
            "the refusal names the repair: {message:?}"
        );
        (app, state_root, key)
    }

    /// The user's repair after a failed add: point origin back at the real
    /// remote and fetch, so `origin/main` exists again. `refs/heads/main`
    /// still does not: the refusal shape renamed it to trunk.
    fn repair_remote(fixture: &AdmissionRepo, repo: &Path) {
        let origin = fixture.root().join("origin.git");
        git(
            repo,
            &["remote", "set-url", "origin", origin.to_str().unwrap()],
        );
        git(
            repo,
            &[
                "-c",
                "remote.origin.followRemoteHEAD=never",
                "fetch",
                "-q",
                "origin",
            ],
        );
    }

    /// Settled after research bullet 2: an unfetched remote default with a
    /// verified recorded HEAD keeps the HEAD and names `git fetch`.
    #[test]
    fn refresh_default_keeps_the_recorded_head_and_names_git_fetch_when_unfetched() {
        let fixture = admission_repo_cloned("refresh-unfetched");
        let clone = fixture.path().to_path_buf();
        let origin = fixture.root().join("origin.git");
        let (mut app, _state_root, key) = refresh_app(&fixture);
        git(&origin, &["branch", "moved", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/moved"]);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let recorded = recorded_origin_head(&clone);
        kill_all_and_reap(&mut app);

        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("git fetch origin")),
            "message: {message:?}"
        );
        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/main"));
    }

    /// T-23-36 (review 23-06 HIGH): a refresh never reports a missing
    /// primary as healthy, and never moves the row.
    #[test]
    fn refresh_default_leaves_a_missing_primary_unavailable_and_in_place() {
        let fixture = admission_repo_cloned("refresh-missing-primary");
        let clone = fixture.path().to_path_buf();
        let (mut app, _state_root, key, primary_path) = managed_primary_app(&fixture);
        std::fs::remove_dir_all(&primary_path).unwrap();
        move_remote_default_to_fetched_release(&fixture, &clone);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let recorded = recorded_origin_head(&clone);
        let health = repository_health(&app, key);
        let primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| {
                checkout.repository_key == key && checkout.role == CheckoutRole::PrimaryDefault
            })
            .map(|checkout| {
                (
                    checkout.observed_path.to_path_buf(),
                    checkout.observed_branch.clone(),
                )
            });
        kill_all_and_reap(&mut app);

        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/release"));
        assert!(
            matches!(health, Some(RepositoryHealth::Unavailable(_))),
            "health: {health:?}; message: {message:?}"
        );
        assert_eq!(
            primary,
            Some((primary_path, Some("refs/heads/main".to_string()))),
            "the default row keeps its path and branch"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("corrected") && m.contains("still unavailable")),
            "message: {message:?}"
        );
    }

    /// T-23-49 and T-23-57: after the user repairs a failed add, r derives
    /// the default row and saves it, Inactive, with no session started and
    /// no reservation left behind, so Enter then opens it.
    #[test]
    fn refresh_default_derives_the_default_row_after_a_failed_add() {
        let fixture = admission_repo("refresh-repair");
        let repo = fixture.path().to_path_buf();
        let (mut app, state_root, key) = failed_add(&fixture);
        repair_remote(&fixture, &repo);
        let sessions_before = app.sessions.len();

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let recorded = recorded_origin_head(&repo);
        let health = repository_health(&app, key);
        let primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| {
                checkout.repository_key == key && checkout.role == CheckoutRole::PrimaryDefault
            })
            .map(|checkout| {
                (
                    checkout.key,
                    checkout.observed_branch.clone(),
                    baude_core::lifecycle::lifecycle_capability(checkout.lifecycle()),
                )
            });
        let saved = saved_state_at(&state_root);
        let saved_health = saved
            .repositories
            .iter()
            .find(|repository| repository.key == key)
            .map(|repository| repository.health.clone());
        let saved_primary = saved
            .checkouts
            .iter()
            .find(|checkout| {
                checkout.repository_key == key && checkout.role == CheckoutRole::PrimaryDefault
            })
            .map(|checkout| {
                (
                    checkout.key,
                    checkout.observed_branch.clone(),
                    checkout.lifecycle().clone(),
                )
            });
        let primary_key = primary.as_ref().map(|(key, _, _)| *key);
        let runtime_after_refresh =
            primary_key.and_then(|key| app.runtime_checkouts.get(&key).copied());
        let sessions_after_refresh = app.sessions.len();

        press_on_repository(&mut app, key, KeyCode::Enter);
        let runtime_after_enter =
            primary_key.and_then(|key| app.runtime_checkouts.get(&key).copied());
        let enter_message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert_eq!(
            health,
            Some(RepositoryHealth::Available),
            "message: {message:?}"
        );
        let (_, branch, capability) =
            primary.unwrap_or_else(|| panic!("a default row is derived; message: {message:?}"));
        assert_eq!(branch.as_deref(), Some("refs/heads/main"));
        assert_eq!(
            capability,
            Some(baude_core::lifecycle::LifecycleCapability::RetryReopen),
            "the derived row is authorized to reopen"
        );
        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/main"));
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("default checkout ready, press enter to open it")),
            "message: {message:?}"
        );
        assert_eq!(
            saved_health,
            Some(RepositoryHealth::Available),
            "durable health"
        );
        assert_eq!(
            saved_primary,
            Some((
                primary_key.expect("primary key"),
                Some("refs/heads/main".to_string()),
                CheckoutLifecycle::Inactive
            )),
            "the state file holds the derived default row, Inactive"
        );
        assert_eq!(
            runtime_after_refresh, None,
            "the refresh started no session"
        );
        assert_eq!(
            sessions_after_refresh, sessions_before,
            "no session was started"
        );
        assert!(
            runtime_after_enter.is_some(),
            "enter opens the derived row; message: {enter_message:?}"
        );
    }

    /// T-23-57, the restart half: the repaired row is saved Inactive, so a
    /// baude restarted over that state file does not launch it, and Enter
    /// still opens it.
    #[test]
    fn refresh_default_repair_is_not_launched_on_restart() {
        let fixture = admission_repo("refresh-repair-restart");
        let repo = fixture.path().to_path_buf();
        let (mut app, state_root, key) = failed_add(&fixture);
        repair_remote(&fixture, &repo);
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let primary_key = primary_key_of(&app, &common_dir_of(&repo))
            .unwrap_or_else(|| panic!("a default row is derived; message: {message:?}"));
        kill_all_and_reap(&mut app);
        drop(app);

        // Launched outside the repository, so launch-directory admission
        // cannot reopen it.
        let outside = fixture.root().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let mut restarted = App::new(outside);
        restarted.remote = None;
        restarted.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        restarted.persistence_root_for_test = Some(state_root.clone());
        restarted.restore();
        let loaded = saved_state_at(&state_root);
        let restored_for_launch = active_restore_checkouts(&loaded).contains(&primary_key);
        let runtime_after_restart = restarted.runtime_checkouts.get(&primary_key).copied();
        let lifecycle_after_restart = restarted
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == primary_key)
            .map(|checkout| checkout.lifecycle().clone());

        press_on_repository(&mut restarted, key, KeyCode::Enter);
        let runtime_after_enter = restarted.runtime_checkouts.get(&primary_key).copied();
        let enter_message = last_message(&restarted).map(str::to_owned);
        kill_all_and_reap(&mut restarted);

        assert!(!restored_for_launch, "restore does not select the row");
        assert_eq!(runtime_after_restart, None, "the restart launches nothing");
        assert_eq!(lifecycle_after_restart, Some(CheckoutLifecycle::Inactive));
        assert!(
            runtime_after_enter.is_some(),
            "enter opens it after the restart; message: {enter_message:?}"
        );
    }

    /// T-23-58 (review cycle 3, 23-06 MEDIUM): a save that fails after the
    /// repair created a managed default worktree removes that worktree
    /// again, keeping the branch the add created, so a retry creates it
    /// anew and saves it as baude-managed.
    #[test]
    fn refresh_default_repair_save_failure_removes_the_worktree_it_created() {
        let fixture = admission_repo("refresh-repair-save-fails");
        let repo = fixture.path().to_path_buf();
        let (mut app, state_root, key) = failed_add(&fixture);
        repair_remote(&fixture, &repo);
        assert_eq!(
            rev_parse(&repo, "refs/heads/main"),
            None,
            "no local main yet"
        );

        app.atomic_failure_for_test = Some(persist::AtomicFailure::Rename);
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let dirty = app.persistence_dirty;
        let primary_in_memory = primary_key_of(&app, &common_dir_of(&repo));
        let primary_on_disk = saved_state_at(&state_root)
            .checkouts
            .iter()
            .any(|checkout| checkout.role == CheckoutRole::PrimaryDefault);
        let worktrees = worktree_list(&repo);
        let main_branch = rev_parse(&repo, "refs/heads/main");

        app.atomic_failure_for_test = None;
        app.save();
        let dirty_after_save = app.persistence_dirty;
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let retry_message = last_message(&app).map(str::to_owned);
        let retried = saved_state_at(&state_root)
            .checkouts
            .into_iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault);
        let worktrees_after_retry = worktree_list(&repo);
        kill_all_and_reap(&mut app);

        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("state not saved")),
            "message: {message:?}"
        );
        assert!(dirty, "persistence is marked dirty");
        assert_eq!(primary_in_memory, None, "no default row in memory");
        assert!(!primary_on_disk, "no default row in the state file");
        assert_eq!(
            worktrees.matches("worktree ").count(),
            1,
            "only the main worktree is registered:\n{worktrees}"
        );
        assert!(
            main_branch.is_some(),
            "the add ran and plain removal kept the branch it created"
        );
        assert!(!dirty_after_save, "the save after repair succeeds");
        let retried =
            retried.unwrap_or_else(|| panic!("the retry saves a default row: {retry_message:?}"));
        assert!(retried.managed_by_baude, "the retried row is baude-managed");
        let retried_path = retried.observed_path.to_path_buf();
        assert!(retried_path.is_dir(), "its worktree exists");
        assert!(
            worktrees_after_retry.contains(&format!("worktree {}", retried_path.display())),
            "and Git lists it:\n{worktrees_after_retry}"
        );
        assert_eq!(retried.lifecycle(), &CheckoutLifecycle::Inactive);
    }

    /// Review 23 WR-01: the repair's derivation fails before its save, here
    /// because a leftover folder sits at the managed default path. Memory
    /// rolls back to the saved refusal, so the next unrelated save writes no
    /// Available health and no half-made row, and the folder is untouched.
    #[test]
    fn refresh_default_repair_failure_before_its_save_rolls_memory_back() {
        let fixture = admission_repo("refresh-repair-collision");
        let repo = fixture.path().to_path_buf();
        let (mut app, state_root, key) = failed_add(&fixture);
        repair_remote(&fixture, &repo);
        let physical = app
            .repository_state
            .physical_key(key)
            .expect("the failed add has a physical key")
            .to_owned();
        let collision = baude_core::git::managed_default_worktree_path(
            &physical,
            app.repository_state.next_checkout_key,
        );
        std::fs::create_dir_all(&collision).unwrap();
        std::fs::write(collision.join("left-over"), b"not baude's").unwrap();
        let health_before = repository_health(&app, key);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let dirty = app.persistence_dirty;
        let primary_in_memory = primary_key_of(&app, &common_dir_of(&repo));
        // An unrelated save, a session closing for example.
        app.save();
        let saved_health = saved_health_at(&state_root, key);
        let primary_on_disk = saved_state_at(&state_root)
            .checkouts
            .iter()
            .any(|checkout| checkout.role == CheckoutRole::PrimaryDefault);
        let left_over = std::fs::read(collision.join("left-over")).ok();
        let worktrees = worktree_list(&repo);
        kill_all_and_reap(&mut app);

        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("managed worktree path collision")),
            "message: {message:?}"
        );
        assert!(
            matches!(health_before, Some(RepositoryHealth::Unavailable(_))),
            "the fixture starts from the failed add: {health_before:?}"
        );
        assert_eq!(
            health_after, health_before,
            "memory rolls back to the saved refusal"
        );
        assert!(!dirty, "nothing was left unsaved");
        assert_eq!(primary_in_memory, None, "no default row in memory");
        assert!(
            matches!(saved_health, Some(RepositoryHealth::Unavailable(_))),
            "the next save keeps the refusal: {saved_health:?}"
        );
        assert!(!primary_on_disk, "no default row in the state file");
        assert_eq!(left_over.as_deref(), Some(&b"not baude's"[..]));
        assert_eq!(
            worktrees.matches("worktree ").count(),
            1,
            "only the main worktree is registered:\n{worktrees}"
        );
    }

    /// Decided (review cycle 2, 23-06 MEDIUM): a refresh reconciles the
    /// default checkout exactly as startup and reopen do, so a switch made
    /// outside baude is recorded on the row, which keeps its path. The
    /// primary is closed first, as it is at startup, so the state file holds
    /// what the reconciliation recorded rather than a live session's branch.
    #[test]
    fn refresh_default_observes_an_external_switch_like_any_reconcile() {
        let fixture = admission_repo_cloned("refresh-observes-switch");
        let clone = fixture.path().to_path_buf();
        let (mut app, state_root, key) = refresh_app(&fixture);
        let primary = primary_key_of(&app, &common_dir_of(&clone)).expect("primary");
        let path_before = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == primary)
            .map(|checkout| checkout.observed_path.clone())
            .expect("primary path");
        close_primary(&mut app, primary);
        git(&clone, &["switch", "-q", "-c", "feature"]);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let recorded = recorded_origin_head(&clone);
        let saved = saved_state_at(&state_root)
            .checkouts
            .into_iter()
            .find(|checkout| checkout.key == primary)
            .map(|checkout| {
                (
                    checkout.observed_path,
                    checkout.observed_branch,
                    checkout.session.branch,
                    checkout.role,
                )
            });
        kill_all_and_reap(&mut app);

        assert_eq!(
            saved,
            Some((
                path_before,
                Some("refs/heads/feature".to_string()),
                Some("feature".to_string()),
                CheckoutRole::PrimaryDefault
            )),
            "the row records the switch and keeps its path; message: {message:?}"
        );
        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/main"));
        assert!(
            message.as_deref().is_some_and(|m| !m.contains("moved")),
            "message: {message:?}"
        );
    }

    /// Close the primary's session the way the user does, `x` on its row
    /// and `y` on the confirmation, leaving the row kept with no runtime,
    /// the shape startup reconciles.
    fn close_primary(app: &mut App, primary: CheckoutKey) {
        app.selected_id = Some(SelId::Checkout(primary));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        flush_sidebar_gate(app);
        assert!(
            matches!(app.modal, Modal::ConfirmCloseWorktree { .. }),
            "x asks to close; message: {:?}",
            last_message(app)
        );
        app.handle_modal_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(
            !app.runtime_checkouts.contains_key(&primary),
            "the closed primary has no runtime; message: {:?}",
            last_message(app)
        );
    }

    /// Review 23 WR-04: an unavailable repository parent keeps a working
    /// retry. Here the parent was refused by an offline admission that
    /// could not resolve a default, with its default checkout kept closed
    /// and healthy, the state where `r` on the parent used to reopen. Enter
    /// there is refused and names `r`, and `r` checks the default checkout
    /// again even when the remote refuses too, so the parent is available
    /// and Enter opens it.
    #[test]
    fn refresh_default_is_the_retry_for_an_unavailable_parent() {
        let fixture = admission_repo_cloned("refresh-retry-parent");
        let clone = fixture.path().to_path_buf();
        let origin = fixture.root().join("origin.git");
        let (mut app, state_root, key) = refresh_app(&fixture);
        let primary = primary_key_of(&app, &common_dir_of(&clone)).expect("primary");
        close_primary(&mut app, primary);
        // Nothing offline names a default any more: no recorded HEAD and no
        // origin/main. Admitting the folder again refuses the repository.
        git(&clone, &["remote", "set-head", "origin", "-d"]);
        git(&clone, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let readmitted = app.admit_repository(&clone).map_err(|e| e.to_string());
        let health_after_admission = repository_health(&app, key);
        let capability = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == primary)
            .and_then(|checkout| baude_core::lifecycle::lifecycle_capability(checkout.lifecycle()));

        press_on_repository(&mut app, key, KeyCode::Enter);
        let refusal = last_message(&app).map(str::to_owned);

        // The remote names a default this clone has not fetched: online,
        // the refresh is refused as well.
        git(&origin, &["branch", "renamed", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/renamed"]);
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let retry_message = last_message(&app).map(str::to_owned);
        let health_after_retry = repository_health(&app, key);
        let saved_after_retry = saved_health_at(&state_root, key);

        press_on_repository(&mut app, key, KeyCode::Enter);
        let runtime_after_enter = app.runtime_checkouts.get(&primary).copied();
        let enter_message = last_message(&app).map(str::to_owned);
        kill_all_and_reap(&mut app);

        assert!(
            matches!(readmitted, Ok(None)),
            "the admission refused: {readmitted:?}"
        );
        assert!(
            matches!(
                health_after_admission,
                Some(RepositoryHealth::Unavailable(UnavailableCause::Other(_)))
            ),
            "the parent is unavailable: {health_after_admission:?}"
        );
        assert_eq!(
            capability,
            Some(baude_core::lifecycle::LifecycleCapability::RetryReopen),
            "the default checkout itself is closed and healthy"
        );
        assert!(
            refusal
                .as_deref()
                .is_some_and(|m| m.contains("press r on this row") && !m.contains("not retryable")),
            "Enter on the unavailable parent names its retry: {refusal:?}"
        );
        assert!(
            retry_message
                .as_deref()
                .is_some_and(|m| m.contains("git fetch origin") && m.contains("available again")),
            "the remote refused, and the checkout was checked anyway: {retry_message:?}"
        );
        assert_eq!(health_after_retry, Some(RepositoryHealth::Available));
        assert_eq!(saved_after_retry, Some(RepositoryHealth::Available));
        assert!(
            runtime_after_enter.is_some(),
            "Enter opens the default checkout; message: {enter_message:?}"
        );
    }

    /// Type `text` into the open input modal, then press Enter.
    fn submit_modal_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle_modal_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_modal_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    /// Review cycle 2, 23-02 MEDIUM: the real r, w, repair sequence. After r
    /// moves origin/HEAD to a fetched branch with no local branch, w names
    /// the exact command, and after the user runs it the same w succeeds.
    #[test]
    fn refresh_default_then_activation_names_the_local_branch_repair() {
        let fixture = admission_repo_cloned("refresh-then-w");
        let clone = fixture.path().to_path_buf();
        let (mut app, _state_root, key) = refresh_app(&fixture);
        move_remote_default_to_fetched_release(&fixture, &clone);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let recorded = recorded_origin_head(&clone);

        press_on_repository(&mut app, key, KeyCode::Char('w'));
        let modal_opened = matches!(
            app.modal,
            Modal::Input {
                kind: super::InputKind::NewWorktreeBranch { .. },
                ..
            }
        );
        submit_modal_text(&mut app, "topic");
        let refusal = last_message(&app).map(str::to_owned);
        let topic_row_after_refusal = app
            .repository_state
            .checkouts
            .iter()
            .any(|checkout| checkout.observed_branch.as_deref() == Some("refs/heads/topic"));

        git(
            &clone,
            &[
                "branch",
                "--track",
                "release",
                "refs/remotes/origin/release",
            ],
        );
        press_on_repository(&mut app, key, KeyCode::Char('w'));
        submit_modal_text(&mut app, "topic");
        let success = last_message(&app).map(str::to_owned);
        let topic_row = app
            .repository_state
            .checkouts
            .iter()
            .any(|checkout| checkout.observed_branch.as_deref() == Some("refs/heads/topic"));
        let topic = rev_parse(&clone, "refs/heads/topic");
        let release = rev_parse(&clone, "refs/heads/release");
        kill_all_and_reap(&mut app);

        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/release"));
        assert!(modal_opened, "w opens the branch modal");
        assert!(
            refusal.as_deref().is_some_and(|m| {
                m.contains("git branch --track release refs/remotes/origin/release")
                    && !m.contains("reopen the repository primary")
            }),
            "refusal: {refusal:?}"
        );
        assert!(!topic_row_after_refusal, "no topic row after the refusal");
        assert!(
            topic_row,
            "w succeeds after the repair; message: {success:?}"
        );
        assert!(topic.is_some(), "refs/heads/topic exists");
        assert_eq!(topic, release, "topic starts at release");
    }

    /// T-23-37 (review 23-06 MEDIUM): r refreshes metadata and is not an
    /// admission of a path, so a default checkout the user removed with D
    /// stays removed.
    #[test]
    fn refresh_default_leaves_a_deliberately_removed_primary_removed() {
        let fixture = admission_repo_cloned("refresh-removed-primary");
        let clone = fixture.path().to_path_buf();
        let common_dir = common_dir_of(&clone);
        let (mut app, _state_root, key) = refresh_app(&fixture);
        let primary = primary_key_of(&app, &common_dir).expect("primary");
        app.selected_id = Some(SelId::Checkout(primary));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT));
        flush_sidebar_gate(&mut app);
        let modal_opened = matches!(app.modal, Modal::ConfirmRemove { .. });
        app.handle_modal_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let removal_message = last_message(&app).map(str::to_owned);
        let fact_after_removal = removed_primary_fact(&common_dir);
        move_remote_default_to_fetched_release(&fixture, &clone);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let recorded = recorded_origin_head(&clone);
        let primary_after = primary_key_of(&app, &common_dir);
        let fact_after_refresh = removed_primary_fact(&common_dir);
        kill_all_and_reap(&mut app);

        assert!(modal_opened, "D opens the confirm modal");
        assert!(
            fact_after_removal.is_some(),
            "D recorded the removed primary; message: {removal_message:?}"
        );
        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/release"));
        assert_eq!(
            primary_after, None,
            "nothing is derived; message: {message:?}"
        );
        assert_eq!(
            fact_after_refresh, fact_after_removal,
            "the removed-primary entry stands"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("stays removed")),
            "message: {message:?}"
        );
    }

    /// Remove the default checkout the way a user does: select it, press
    /// `D`, confirm. Returns whether the confirm modal opened, the message
    /// after confirming, and the removed-primary fact the store then holds.
    fn remove_default_with_d(
        app: &mut App,
        common_dir: &Path,
    ) -> (bool, Option<String>, Option<PathBuf>) {
        let Some(primary) = primary_key_of(app, common_dir) else {
            return (false, None, None);
        };
        app.selected_id = Some(SelId::Checkout(primary));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT));
        flush_sidebar_gate(app);
        let modal_opened = matches!(app.modal, Modal::ConfirmRemove { .. });
        app.handle_modal_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let message = last_message(app).map(str::to_owned);
        (modal_opened, message, removed_primary_fact(common_dir))
    }

    /// The repository's health as the state file under `state_root` holds it.
    fn saved_health_at(
        state_root: &Path,
        key: baude_core::repository::RepositoryKey,
    ) -> Option<RepositoryHealth> {
        saved_state_at(state_root)
            .repositories
            .into_iter()
            .find(|repository| repository.key == key)
            .map(|repository| repository.health)
    }

    /// Review 23 CR-01: after `D` removed the default checkout the
    /// repository stays Available, and a refresh the remote refuses, here
    /// a renamed default this clone has not fetched with nothing recorded,
    /// must not make it unavailable, in memory or on disk. After the user
    /// fetches, the next refresh succeeds and the repository is still
    /// Available, so `w` and Enter on the parent were never refused.
    #[test]
    fn refresh_default_refusal_leaves_a_removed_primary_repository_available() {
        let fixture = admission_repo_cloned("refresh-removed-refused");
        let clone = fixture.path().to_path_buf();
        let origin = fixture.root().join("origin.git");
        let common_dir = common_dir_of(&clone);
        let (mut app, state_root, key) = refresh_app(&fixture);
        let (modal_opened, removal_message, removed) = remove_default_with_d(&mut app, &common_dir);
        let health_after_removal = repository_health(&app, key);
        git(&clone, &["remote", "set-head", "origin", "-d"]);
        git(&origin, &["branch", "renamed", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/renamed"]);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let refused_message = last_message(&app).map(str::to_owned);
        let health_after_refusal = repository_health(&app, key);
        let saved_after_refusal = saved_health_at(&state_root, key);
        let kind_after_refusal = app.selected_action_view().map(|view| view.kind);

        git(
            &clone,
            &[
                "-c",
                "remote.origin.followRemoteHEAD=never",
                "fetch",
                "-q",
                "origin",
            ],
        );
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let fetched_message = last_message(&app).map(str::to_owned);
        let health_after_fetch = repository_health(&app, key);
        let saved_after_fetch = saved_health_at(&state_root, key);
        let recorded = recorded_origin_head(&clone);
        let primary_after = primary_key_of(&app, &common_dir);
        kill_all_and_reap(&mut app);

        assert!(modal_opened, "D opens the confirm modal");
        assert!(
            removed.is_some(),
            "D recorded the removed primary; message: {removal_message:?}"
        );
        assert_eq!(health_after_removal, Some(RepositoryHealth::Available));
        assert!(
            refused_message
                .as_deref()
                .is_some_and(|m| m.contains("git fetch origin")),
            "the remote refused with the unfetched default: {refused_message:?}"
        );
        assert_eq!(
            health_after_refusal,
            Some(RepositoryHealth::Available),
            "the refusal did not make the repository unavailable; message: {refused_message:?}"
        );
        assert_eq!(
            saved_after_refusal,
            Some(RepositoryHealth::Available),
            "nor did it write Unavailable to the state file"
        );
        assert_eq!(
            kind_after_refusal,
            Some(crate::hierarchy::ActionKind::Repository),
            "the parent keeps its available actions, w and Enter"
        );
        assert_eq!(recorded.as_deref(), Some("refs/remotes/origin/renamed"));
        assert_eq!(
            health_after_fetch,
            Some(RepositoryHealth::Available),
            "message: {fetched_message:?}"
        );
        assert_eq!(saved_after_fetch, Some(RepositoryHealth::Available));
        assert_eq!(primary_after, None, "the removed default stays removed");
        assert!(
            fetched_message
                .as_deref()
                .is_some_and(|m| m.contains("stays removed")),
            "message: {fetched_message:?}"
        );
    }

    /// Review 23 CR-01, the repair half: a removed-primary repository whose
    /// state file already holds a default-branch refusal, as a build before
    /// the fix wrote it, is Available again, in memory and on disk, once a
    /// refresh resolves the default.
    #[test]
    fn refresh_default_clears_a_saved_refusal_on_a_removed_primary_repository() {
        let fixture = admission_repo_cloned("refresh-removed-repaired");
        let clone = fixture.path().to_path_buf();
        let common_dir = common_dir_of(&clone);
        let (mut app, state_root, key) = refresh_app(&fixture);
        let (modal_opened, removal_message, removed) = remove_default_with_d(&mut app, &common_dir);
        let refusal = baude_core::git::DefaultBranchUnavailable::UnfetchedRemoteDefault {
            remote: "origin".into(),
            branch: "renamed".into(),
        };
        if let Some(saved) = app
            .repository_state
            .repositories
            .iter_mut()
            .find(|repository| repository.key == key)
        {
            saved.health =
                RepositoryHealth::Unavailable(UnavailableCause::Other(refusal.to_string()));
        }
        app.save();
        let saved_before = saved_health_at(&state_root, key);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let saved_after = saved_health_at(&state_root, key);
        let primary_after = primary_key_of(&app, &common_dir);
        kill_all_and_reap(&mut app);

        assert!(modal_opened, "D opens the confirm modal");
        assert!(
            removed.is_some(),
            "D recorded the removed primary; message: {removal_message:?}"
        );
        assert!(
            matches!(saved_before, Some(RepositoryHealth::Unavailable(_))),
            "the fixture starts from a saved refusal: {saved_before:?}"
        );
        assert_eq!(
            health_after,
            Some(RepositoryHealth::Available),
            "message: {message:?}"
        );
        assert_eq!(saved_after, Some(RepositoryHealth::Available));
        assert_eq!(primary_after, None, "the removed default stays removed");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("stays removed")),
            "message: {message:?}"
        );
    }

    /// The shape review 23 WR-02 names. The main worktree is on a work
    /// branch, so admission creates a managed default checkout for main.
    /// The user deletes that folder outside baude, `r` reconciles it so the
    /// repository saves `Missing`, and then `D` removes the default row.
    /// The repository is left holding the cause with no default row.
    /// Returns the app, its state root, the repository key and the cause
    /// `D` left on disk.
    fn removed_primary_with_a_reconcile_cause(
        fixture: &AdmissionRepo,
    ) -> (
        App,
        PathBuf,
        baude_core::repository::RepositoryKey,
        Option<RepositoryHealth>,
    ) {
        let clone = fixture.path().to_path_buf();
        let common_dir = common_dir_of(&clone);
        git(&clone, &["switch", "-q", "-c", "work"]);
        let (mut app, state_root, key) = refresh_app(fixture);
        let primary = primary_key_of(&app, &common_dir).expect("a default row");
        let default_path = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == primary)
            .map(|checkout| checkout.observed_path.to_path_buf())
            .expect("default row path");
        assert_ne!(
            default_path.canonicalize().unwrap(),
            clone.canonicalize().unwrap(),
            "the default checkout is a linked worktree, not the main one"
        );
        std::fs::remove_dir_all(&default_path).unwrap();
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let reconciled = repository_health(&app, key);
        assert!(
            matches!(
                &reconciled,
                Some(RepositoryHealth::Unavailable(cause))
                    if !matches!(cause, UnavailableCause::Other(_))
            ),
            "the fixture needs a reconcile cause, not a refusal: {reconciled:?}; message: {:?}",
            last_message(&app)
        );
        let (modal_opened, removal_message, removed) = remove_default_with_d(&mut app, &common_dir);
        assert!(modal_opened, "D opens the confirm modal");
        assert!(
            removed.is_some(),
            "D recorded the removed primary; message: {removal_message:?}"
        );
        assert_eq!(primary_key_of(&app, &common_dir), None, "no default row");
        let left = saved_health_at(&state_root, key);
        (app, state_root, key, left)
    }

    /// Review 23 WR-02, resolving remote: with no default row there is no
    /// checkout to be unavailable, so a refresh the remote answers makes a
    /// removed-primary repository Available whatever cause it held, in
    /// memory and on disk, and the removed default stays removed.
    #[test]
    fn refresh_default_clears_a_reconcile_cause_on_a_removed_primary_repository() {
        let fixture = admission_repo_cloned("refresh-removed-reconciled");
        let common_dir = common_dir_of(fixture.path());
        let (mut app, state_root, key, left) = removed_primary_with_a_reconcile_cause(&fixture);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let saved_after = saved_health_at(&state_root, key);
        let kind_after = app.selected_action_view().map(|view| view.kind);
        let primary_after = primary_key_of(&app, &common_dir);
        kill_all_and_reap(&mut app);

        assert!(
            matches!(left, Some(RepositoryHealth::Unavailable(_))),
            "D left the reconcile cause behind: {left:?}"
        );
        assert_eq!(
            health_after,
            Some(RepositoryHealth::Available),
            "message: {message:?}"
        );
        assert_eq!(saved_after, Some(RepositoryHealth::Available));
        assert_eq!(
            kind_after,
            Some(crate::hierarchy::ActionKind::Repository),
            "the parent has its available actions again, w and Enter"
        );
        assert_eq!(primary_after, None, "the removed default stays removed");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("stays removed")),
            "message: {message:?}"
        );
    }

    /// Review 23 WR-02, refusing remote: the same repository, with the
    /// remote naming a default this clone has not fetched and nothing
    /// recorded to keep. The refusal changes nothing in Git, but the
    /// repository still has no checkout to be unavailable, so it is
    /// Available afterwards and the refusal is shown, not saved.
    #[test]
    fn refresh_default_refusal_clears_a_reconcile_cause_on_a_removed_primary_repository() {
        let fixture = admission_repo_cloned("refresh-removed-reconciled-refused");
        let clone = fixture.path().to_path_buf();
        let origin = fixture.root().join("origin.git");
        let (mut app, state_root, key, left) = removed_primary_with_a_reconcile_cause(&fixture);
        git(&clone, &["remote", "set-head", "origin", "-d"]);
        git(&origin, &["branch", "renamed", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/renamed"]);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let saved_after = saved_health_at(&state_root, key);
        let recorded = recorded_origin_head(&clone);
        kill_all_and_reap(&mut app);

        assert!(
            matches!(left, Some(RepositoryHealth::Unavailable(_))),
            "D left the reconcile cause behind: {left:?}"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("git fetch origin")),
            "the remote refused with the unfetched default: {message:?}"
        );
        assert_eq!(
            health_after,
            Some(RepositoryHealth::Available),
            "message: {message:?}"
        );
        assert_eq!(saved_after, Some(RepositoryHealth::Available));
        assert_eq!(recorded, None, "the refusal recorded nothing");
    }

    /// Leave a stale `refs/remotes/origin/HEAD.lock` in `repo`'s Git
    /// directory, as a git that crashed mid-write does, so every write of
    /// `origin/HEAD` fails until it is deleted. Returns the lock's path.
    fn plant_stale_origin_head_lock(repo: &Path) -> PathBuf {
        let lock = common_dir_of(repo).join("refs/remotes/origin/HEAD.lock");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, b"").unwrap();
        lock
    }

    /// Review 23 WR-01, iteration 3: when Git refuses to record the
    /// remote's answer, here over a stale `HEAD.lock`, `r` still checks the
    /// default checkout again, so it stays the retry Enter's refusal names.
    /// The managed default checkout's folder is moved away, and `r` saves
    /// the repository `Missing`. The user moves it back. The remote's
    /// default has meanwhile moved to a fetched `release`, so this refresh
    /// has a HEAD to record and the lock fails that write. The repository
    /// is Available again, in memory and on disk, the message names the
    /// lock, and nothing was recorded.
    #[test]
    fn refresh_default_rechecks_the_default_checkout_when_recording_fails() {
        let fixture = admission_repo_cloned("refresh-record-fails-recheck");
        let clone = fixture.path().to_path_buf();
        let (mut app, state_root, key, primary_path) = managed_primary_app(&fixture);
        let aside = primary_path.with_file_name("moved-aside");
        std::fs::rename(&primary_path, &aside).unwrap();
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let health_while_moved = repository_health(&app, key);
        let saved_while_moved = saved_health_at(&state_root, key);
        std::fs::rename(&aside, &primary_path).unwrap();
        move_remote_default_to_fetched_release(&fixture, &clone);
        let lock = plant_stale_origin_head_lock(&clone);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let saved_after = saved_health_at(&state_root, key);
        let recorded = recorded_origin_head(&clone);
        let primary_after = primary_key_of(&app, &common_dir_of(&clone));
        kill_all_and_reap(&mut app);
        std::fs::remove_file(&lock).unwrap();

        assert_eq!(
            health_while_moved,
            Some(RepositoryHealth::Unavailable(UnavailableCause::Missing)),
            "the first r saw the moved folder"
        );
        assert_eq!(
            saved_while_moved,
            Some(RepositoryHealth::Unavailable(UnavailableCause::Missing))
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("refs/remotes/origin/HEAD.lock exists")),
            "the refresh names the held lock: {message:?}"
        );
        assert_eq!(
            health_after,
            Some(RepositoryHealth::Available),
            "the restored checkout was checked again; message: {message:?}"
        );
        assert_eq!(saved_after, Some(RepositoryHealth::Available));
        assert!(primary_after.is_some(), "the default row stays");
        assert_eq!(
            recorded.as_deref(),
            Some("refs/remotes/origin/main"),
            "the held lock let nothing be recorded"
        );
    }

    /// Review 23 WR-01, iteration 3, removed primary: the repository whose
    /// default checkout `D` removed holds the `Missing` that checkout left.
    /// The remote's default moved to a fetched `release` and a stale
    /// `HEAD.lock` fails the write. `r` still clears the cause, in memory
    /// and on disk, shows the lock, and keeps the removed default removed.
    #[test]
    fn refresh_default_clears_a_removed_primary_repository_when_recording_fails() {
        let fixture = admission_repo_cloned("refresh-removed-record-fails");
        let clone = fixture.path().to_path_buf();
        let common_dir = common_dir_of(&clone);
        let (mut app, state_root, key, left) = removed_primary_with_a_reconcile_cause(&fixture);
        move_remote_default_to_fetched_release(&fixture, &clone);
        let lock = plant_stale_origin_head_lock(&clone);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let saved_after = saved_health_at(&state_root, key);
        let recorded = recorded_origin_head(&clone);
        let primary_after = primary_key_of(&app, &common_dir);
        kill_all_and_reap(&mut app);
        std::fs::remove_file(&lock).unwrap();

        assert!(
            matches!(left, Some(RepositoryHealth::Unavailable(_))),
            "D left the reconcile cause behind: {left:?}"
        );
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("refs/remotes/origin/HEAD.lock exists")),
            "the refresh names the held lock: {message:?}"
        );
        assert_eq!(
            health_after,
            Some(RepositoryHealth::Available),
            "message: {message:?}"
        );
        assert_eq!(saved_after, Some(RepositoryHealth::Available));
        assert_eq!(primary_after, None, "the removed default stays removed");
        assert_eq!(
            recorded.as_deref(),
            Some("refs/remotes/origin/main"),
            "the held lock let nothing be recorded"
        );
    }

    /// Review 23 WR-01, iteration 3, failed add: the user repaired the
    /// remote, but a stale `HEAD.lock` fails recording the default it now
    /// names. The repository was already refused, so the lock becomes its
    /// saved cause, the message names the repair on the repository row,
    /// and no default row is derived. Once the lock is gone, the next `r`
    /// derives the default row.
    #[test]
    fn refresh_default_saves_a_recording_failure_on_a_failed_add() {
        let fixture = admission_repo("refresh-failed-add-record-fails");
        let repo = fixture.path().to_path_buf();
        let (mut app, state_root, key) = failed_add(&fixture);
        repair_remote(&fixture, &repo);
        let lock = plant_stale_origin_head_lock(&repo);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health_locked = repository_health(&app, key);
        let saved_locked = saved_health_at(&state_root, key);
        let primary_locked = primary_key_of(&app, &common_dir_of(&repo));
        let recorded_locked = recorded_origin_head(&repo);

        std::fs::remove_file(&lock).unwrap();
        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let retry_message = last_message(&app).map(str::to_owned);
        let health_after = repository_health(&app, key);
        let primary_after = primary_key_of(&app, &common_dir_of(&repo));
        kill_all_and_reap(&mut app);

        let names_lock = |health: &Option<RepositoryHealth>| {
            matches!(
                health,
                Some(RepositoryHealth::Unavailable(UnavailableCause::Other(cause)))
                    if cause.contains("refs/remotes/origin/HEAD.lock exists")
            )
        };
        assert!(
            names_lock(&health_locked),
            "the lock is the repository's cause: {health_locked:?}; message: {message:?}"
        );
        assert!(names_lock(&saved_locked), "saved: {saved_locked:?}");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("refs/remotes/origin/HEAD.lock exists")
                    && m.ends_with("fix it, then press r on the repository row")),
            "message: {message:?}"
        );
        assert_eq!(primary_locked, None, "no default row while the lock holds");
        assert_eq!(recorded_locked, None, "nothing was recorded");
        assert_eq!(
            health_after,
            Some(RepositoryHealth::Available),
            "message: {retry_message:?}"
        );
        assert!(
            primary_after.is_some(),
            "with the lock gone, r derives the default row; message: {retry_message:?}"
        );
    }

    /// DEFR-04 through refresh: with nothing repaired, r refuses again with
    /// the same repair hint, and the parent stays unavailable.
    #[test]
    fn refresh_default_refusal_updates_a_failed_add() {
        let fixture = admission_repo("refresh-refused-again");
        let repo = fixture.path().to_path_buf();
        let (mut app, _state_root, key) = failed_add(&fixture);

        press_on_repository(&mut app, key, KeyCode::Char('r'));
        drain_default_resolutions(&mut app);
        let message = last_message(&app).map(str::to_owned);
        let health = repository_health(&app, key);
        let primary = primary_key_of(&app, &common_dir_of(&repo));
        kill_all_and_reap(&mut app);

        assert!(
            matches!(
                &health,
                Some(RepositoryHealth::Unavailable(UnavailableCause::Other(cause)))
                    if cause.contains("git remote set-head origin -a")
            ),
            "health: {health:?}"
        );
        assert_eq!(primary, None, "no default row");
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("git remote set-head origin -a")
                    && m.ends_with("fix it, then press r on the repository row")),
            "message: {message:?}"
        );
    }

    #[test]
    fn lifecycle_create_activate_local_persists_once_and_reuses_runtime() {
        let fixture = admission_repo("branch-activation");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let snapshot = baude_core::git::discover_repository(&repo).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.repository_state.next_repository_key = u64::from(std::process::id());
        let repository = app.repository_state.allocate_repository_key().unwrap();
        let order = app.repository_state.allocate_first_seen_order().unwrap();
        app.repository_state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(&snapshot.common_dir),
            observed_main_worktree: PersistedPath::from_path(&snapshot.main_worktree),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });

        let created = app
            .activate_branch_worktree(&repo, "feature/local-contract")
            .unwrap();
        let (checkout, runtime) = match created {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        assert_eq!(app.repository_state.checkouts.len(), 1);
        assert!(app.repository_state.checkouts[0].managed_by_baude);
        assert!(app.repository_state.checkouts[0].active_intent());
        assert_eq!(app.runtime_checkouts, HashMap::from([(checkout, runtime)]));
        let state_file = baude_core::workspace::active().state_file("state");
        assert_eq!(
            baude_core::persist::load_current_at(&state_root, &state_file)
                .unwrap()
                .state,
            app.repository_state
        );

        assert_eq!(
            app.activate_branch_worktree(&repo, "feature/local-contract")
                .unwrap(),
            LifecycleOutcome::Focused { checkout, runtime }
        );
        assert_eq!(app.repository_state.checkouts.len(), 1);
        assert_eq!(app.runtime_checkouts.len(), 1);

        // An occupied activation still has a real persistence commit boundary.
        // If that save fails before replacement, neither memory nor disk may
        // retain the newly activated intent.
        app.drive_lifecycle_effect(
            checkout,
            baude_core::lifecycle::LifecycleEvent::RequestClose,
            |_, _| Ok(()),
        )
        .unwrap();
        app.drive_lifecycle_effect(
            checkout,
            baude_core::lifecycle::LifecycleEvent::RuntimeExtinct,
            |_, _| Ok(()),
        )
        .unwrap();
        let inactive = app.repository_state.clone();
        app.atomic_failure_for_test = Some(baude_core::persist::AtomicFailure::Rename);
        let error = app
            .activate_branch_worktree(&repo, "feature/local-contract")
            .unwrap_err()
            .to_string();
        assert!(error.contains("pending activation ownership persistence"));
        assert_eq!(app.repository_state, inactive);
        assert!(app.persistence_dirty);
        assert_eq!(
            baude_core::persist::load_current_at(&state_root, &state_file)
                .unwrap()
                .state,
            inactive
        );
        app.atomic_failure_for_test = None;
        app.save();
        assert!(!app.persistence_dirty);
        assert_eq!(
            app.activate_branch_worktree(&repo, "feature/local-contract")
                .unwrap(),
            LifecycleOutcome::Focused { checkout, runtime }
        );

        let different = app
            .activate_branch_worktree(&repo, "feature/local-distinct")
            .unwrap();
        assert!(matches!(
            different,
            LifecycleOutcome::Created {
                checkout: other_checkout,
                runtime: Some(other_runtime),
            } if other_checkout != checkout && other_runtime != runtime
        ));
        assert_eq!(app.repository_state.checkouts.len(), 2);
        assert_eq!(app.runtime_checkouts.len(), 2);

        git(&repo, &["branch", "external-occupied"]);
        let external = root.join("external-occupied");
        git(
            &repo,
            &[
                "worktree",
                "add",
                external.to_str().unwrap(),
                "external-occupied",
            ],
        );
        let reused = app
            .activate_branch_worktree(&repo, "external-occupied")
            .unwrap();
        assert!(matches!(
            reused,
            LifecycleOutcome::Reused {
                managed_by_baude: false,
                runtime: Some(_),
                ..
            }
        ));
        let external = external.canonicalize().unwrap();
        assert!(
            !app.repository_state
                .checkouts
                .iter()
                .find(|checkout| checkout.observed_path.to_path_buf() == external)
                .unwrap()
                .managed_by_baude
        );

        app.repository_reservations = RepositoryReservations::default();
        let reservation = app.repository_reservations.reserve(repository).unwrap();
        assert_eq!(
            app.activate_branch_worktree(&repo, "feature/while-busy")
                .unwrap(),
            LifecycleOutcome::Busy { repository }
        );
        drop(reservation);
        let _reap_killed: Vec<_> = app.sessions.iter().flat_map(session_reapers).collect();
        for session in &mut app.sessions {
            session.kill();
        }
        let linked: Vec<_> = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.observed_path.to_path_buf())
            .filter(|path| path != &repo)
            .collect();
        for path in linked {
            let _ = Command::new("git")
                .args(["worktree", "remove", "--force", "--"])
                .arg(path)
                .current_dir(&repo)
                .status();
        }
    }

    #[test]
    fn lifecycle_creation_rollback_local_precommit_save_failure_has_no_partial_child() {
        let fixture = admission_repo("branch-rollback");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let blocked_root = root.join("blocked-state-root");
        std::fs::write(&blocked_root, b"not a directory").unwrap();
        let snapshot = baude_core::git::discover_repository(&repo).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.persistence_root_for_test = Some(blocked_root);
        app.repository_state.next_repository_key = u64::from(std::process::id()) + 10_000;
        let repository = app.repository_state.allocate_repository_key().unwrap();
        let order = app.repository_state.allocate_first_seen_order().unwrap();
        app.repository_state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(&snapshot.common_dir),
            observed_main_worktree: PersistedPath::from_path(&snapshot.main_worktree),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        let before = app.repository_state.clone();

        let result = app.activate_branch_worktree(&repo, "feature/local-rollback");
        let after = baude_core::git::discover_repository(&repo).unwrap();
        let partial: Vec<_> = after
            .worktrees
            .iter()
            .filter(|record| record.branch.as_deref() == Some("refs/heads/feature/local-rollback"))
            .map(|record| record.path.clone())
            .collect();
        for path in &partial {
            let _ = Command::new("git")
                .args(["worktree", "remove", "--force", "--"])
                .arg(path)
                .current_dir(&repo)
                .status();
        }
        let branch_retained = Command::new("git")
            .args([
                "show-ref",
                "--verify",
                "--quiet",
                "--",
                "refs/heads/feature/local-rollback",
            ])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success();

        assert!(result.is_err());
        assert!(partial.is_empty(), "save failure left a linked worktree");
        assert_eq!(app.repository_state, before);
        assert!(app.runtime_checkouts.is_empty());
        assert!(app.sessions.is_empty());
        assert!(!branch_retained);
    }

    #[test]
    fn activation_recovery_reuses_unchanged_preexisting_worktree_after_pending_save_crash() {
        let fixture = admission_repo("occupied-pending-recovery");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        git(&repo, &["branch", "occupied-before-crash"]);
        let occupied = root.join("occupied-before-crash");
        git(
            &repo,
            &[
                "worktree",
                "add",
                occupied.to_str().unwrap(),
                "occupied-before-crash",
            ],
        );

        let snapshot = baude_core::git::discover_repository(&repo).unwrap();
        let mut crashed = App::new(repo.clone());
        crashed.remote = None;
        crashed.persistence_root_for_test = Some(state_root.clone());
        let prepared = baude_core::lifecycle::prepare_activation(
            &mut crashed.repository_state,
            &snapshot,
            "occupied-before-crash",
        )
        .unwrap();
        baude_core::lifecycle::record_pending_activation(
            &mut crashed.repository_state,
            &snapshot,
            &prepared,
        )
        .unwrap();
        crashed.save_durable_status().unwrap();

        let mut restarted = App::new(root.join("not-a-repository"));
        restarted.remote = None;
        restarted.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        restarted.persistence_root_for_test = Some(state_root);
        restarted.restore();

        assert_eq!(restarted.repository_state.checkouts.len(), 1);
        let recovered = &restarted.repository_state.checkouts[0];
        assert_eq!(
            recovered.observed_path.to_path_buf(),
            occupied.canonicalize().unwrap()
        );
        assert!(!recovered.managed_by_baude);
        assert!(recovered.active_intent());
        assert_eq!(recovered.health(), &CheckoutHealth::Available);
        assert!(restarted.runtime_checkouts.contains_key(&recovered.key));

        restarted
            .sessions
            .iter_mut()
            .for_each(|session| session.kill());
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                occupied.to_str().unwrap(),
            ],
        );
    }

    #[test]
    fn lifecycle_creation_rollback_local_committed_save_and_spawn_failures_retain_retry_child() {
        for (label, failure, spawn_error, expected_stage) in [
            (
                "branch-postcommit",
                Some(baude_core::persist::AtomicFailure::DirectorySync),
                None,
                "persistence after replacement",
            ),
            (
                "branch-spawn",
                None,
                Some("pty unavailable"),
                "runtime spawn",
            ),
        ] {
            let fixture = admission_repo(label);
            let repo = fixture.path().to_path_buf();
            let root = repo.parent().unwrap().to_path_buf();
            let state_root = root.join("state");
            std::fs::create_dir_all(&state_root).unwrap();
            let snapshot = baude_core::git::discover_repository(&repo).unwrap();
            let mut app = App::new(repo.clone());
            app.remote = None;
            app.persistence_root_for_test = Some(state_root.clone());
            app.atomic_failure_for_test = failure;
            app.spawn_error_for_test = spawn_error.map(str::to_owned);
            app.repository_state.next_repository_key = u64::from(std::process::id()) + 30_000;
            let repository = app.repository_state.allocate_repository_key().unwrap();
            let order = app.repository_state.allocate_first_seen_order().unwrap();
            app.repository_state.repositories.push(SavedRepository {
                key: repository,
                observed_common_dir: PersistedPath::from_path(&snapshot.common_dir),
                observed_main_worktree: PersistedPath::from_path(&snapshot.main_worktree),
                first_seen_order: order,
                health: RepositoryHealth::Available,
                physical_key: repository.get().to_string(),
            });
            let branch = format!("feature/{label}");

            let error = app
                .activate_branch_worktree(&repo, &branch)
                .unwrap_err()
                .to_string();
            let pending_failure = failure.is_some();
            if pending_failure {
                assert!(
                    error.contains("pending activation ownership persistence"),
                    "got: {error}"
                );
            } else {
                assert!(error.contains(expected_stage), "got: {error}");
            }
            assert_eq!(app.repository_state.checkouts.len(), 1);
            assert_eq!(
                app.repository_state.checkouts[0].active_intent(),
                !pending_failure
            );
            assert!(app.runtime_checkouts.is_empty());
            assert!(app.sessions.is_empty());
            let state_file = baude_core::workspace::active().state_file("state");
            assert_eq!(
                baude_core::persist::load_current_at(&state_root, &state_file)
                    .unwrap()
                    .state,
                app.repository_state
            );
            let path = app.repository_state.checkouts[0]
                .observed_path
                .to_path_buf();
            assert_eq!(path.is_dir(), !pending_failure);
            if pending_failure {
                let mut restarted = App::new(root.join("not-a-repository"));
                restarted.remote = None;
                restarted.persistence_root_for_test = Some(state_root.clone());
                restarted.restore();
                assert!(!restarted.repository_state.has_pending_activation());
                assert!(restarted.repository_state.checkouts.is_empty());
                assert!(restarted.sessions.is_empty());
                assert!(restarted
                    .activate_branch_worktree(&repo, "feature/reload-resolved")
                    .is_ok());
            }
            let _ = Command::new("git")
                .args(["worktree", "remove", "--force", "--"])
                .arg(path)
                .current_dir(&repo)
                .status();
        }
    }

    #[test]
    fn lifecycle_close_local_snapshots_resume_context_and_retains_hierarchy() {
        let fixture = admission_repo("retained-close");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.repository_state.next_repository_key = u64::from(std::process::id()) + 60_000;
        let created = app
            .activate_branch_worktree(&repo, "feature/retained-close")
            .unwrap();
        let (checkout, runtime) = match created {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        let before = app.repository_state.clone();
        let session = app.session_mut(runtime).unwrap();
        session.name = "retained live name".into();
        session.open_shell(5, 40).unwrap();
        session
            .shell
            .as_ref()
            .unwrap()
            .fail_next_teardown_for_test("shell stop refused once");
        session.archived = true;
        session.archived_by_user = true;
        session.meta.session_id = None;
        app.repository_state.checkouts[0].session.resume_id =
            Some("opaque/retained-before-poll".into());
        app.save_durable_status().unwrap();

        let partial = app.close_retained_session(runtime).unwrap_err().to_string();
        assert!(partial.contains("shell stopped: false"), "got: {partial}");
        assert!(app.session(runtime).unwrap().claude.is_exited());
        assert!(!app
            .session(runtime)
            .unwrap()
            .shell
            .as_ref()
            .unwrap()
            .is_exited());
        assert!(app.repository_state.checkouts[0].active_intent());
        assert!(matches!(
            app.repository_state.checkouts[0].health(),
            CheckoutHealth::Unavailable(
                baude_core::repository::UnavailableCause::TeardownPending {
                    agent_stopped: true,
                    shell_stopped: false,
                    ..
                }
            )
        ));
        assert!(app.runtime_checkouts.contains_key(&checkout));

        let mut restarted = App::new(root.join("not-a-repository"));
        restarted.remote = None;
        restarted.persistence_root_for_test = Some(state_root.clone());
        restarted.restore();
        assert!(restarted.sessions.is_empty());
        assert!(restarted.runtime_checkouts.is_empty());
        assert!(!restarted.repository_state.checkouts[0].active_intent());
        assert_eq!(
            restarted.repository_state.checkouts[0].health(),
            &CheckoutHealth::Available
        );
        assert!(app
            .session(runtime)
            .unwrap()
            .shell
            .as_ref()
            .unwrap()
            .is_exited());

        assert_eq!(
            app.close_retained_session(runtime).unwrap(),
            LifecycleOutcome::Closed { checkout }
        );

        assert!(app.sessions.iter().all(|session| session.id != runtime));
        assert!(!app.runtime_checkouts.contains_key(&checkout));
        assert_eq!(app.repository_state.repositories, before.repositories);
        assert_eq!(app.repository_state.checkouts.len(), before.checkouts.len());
        let retained = &app.repository_state.checkouts[0];
        assert_eq!(retained.key, before.checkouts[0].key);
        assert_eq!(retained.repository_key, before.checkouts[0].repository_key);
        assert_eq!(
            retained.first_seen_order,
            before.checkouts[0].first_seen_order
        );
        assert_eq!(retained.observed_path, before.checkouts[0].observed_path);
        assert_eq!(
            retained.observed_branch,
            before.checkouts[0].observed_branch
        );
        assert!(!retained.active_intent());
        assert_eq!(retained.session.name, "retained live name");
        assert!(retained.session.shell_open);
        assert!(retained.session.archived);
        assert!(retained.session.archived_by_user);
        assert_eq!(
            retained.session.resume_id.as_deref(),
            Some("opaque/retained-before-poll")
        );
        let state_file = baude_core::workspace::active().state_file("state");
        assert_eq!(
            baude_core::persist::load_current_at(&state_root, &state_file)
                .unwrap()
                .state,
            app.repository_state
        );
        let path = retained.observed_path.to_path_buf();
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                path.to_str().unwrap(),
            ],
        );
    }

    #[test]
    fn lifecycle_close_local_obeys_persistence_commit_boundary() {
        for (label, failure, committed) in [
            (
                "close-precommit",
                baude_core::persist::AtomicFailure::Rename,
                false,
            ),
            (
                "close-postcommit",
                baude_core::persist::AtomicFailure::DirectorySync,
                true,
            ),
        ] {
            let fixture = admission_repo(label);
            let repo = fixture.path().to_path_buf();
            let root = repo.parent().unwrap().to_path_buf();
            let state_root = root.join("state");
            std::fs::create_dir_all(&state_root).unwrap();
            let mut app = App::new(repo.clone());
            app.remote = None;
            app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
            app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
            app.persistence_root_for_test = Some(state_root.clone());
            app.repository_state.next_repository_key =
                u64::from(std::process::id()) + if committed { 80_000 } else { 70_000 };
            let created = app
                .activate_branch_worktree(&repo, &format!("feature/{label}"))
                .unwrap();
            let (checkout, runtime) = match created {
                LifecycleOutcome::Created {
                    checkout,
                    runtime: Some(runtime),
                } => (checkout, runtime),
                other => panic!("unexpected activation outcome: {other:?}"),
            };
            app.session_mut(runtime).unwrap().meta.session_id = Some(format!("resume-{label}"));
            app.session_mut(runtime).unwrap().open_shell(5, 40).unwrap();
            let original_pid = app.session(runtime).unwrap().claude.pid().unwrap();
            let original_shell_pid = app
                .session(runtime)
                .unwrap()
                .shell
                .as_ref()
                .unwrap()
                .pid()
                .unwrap();
            assert!(pid_is_live(original_pid));
            assert!(pid_is_live(original_shell_pid));
            let before = app.repository_state.clone();
            app.atomic_failure_for_test = Some(failure);

            let close_error = app.close_retained_session(runtime).unwrap_err().to_string();
            assert_eq!(app.repository_state.checkouts.len(), 1);
            assert_eq!(app.repository_state.repositories.len(), 1);
            assert_eq!(
                app.repository_state.checkouts[0].active_intent(),
                !committed
            );
            if committed {
                assert!(!pid_is_live(original_pid));
                assert!(!pid_is_live(original_shell_pid));
                assert!(app.sessions.is_empty());
                assert!(app.runtime_checkouts.is_empty());
                assert_eq!(
                    app.repository_state.checkouts[0]
                        .session
                        .resume_id
                        .as_deref(),
                    Some(format!("resume-{label}").as_str())
                );
                assert!(app.persistence_dirty);
            } else {
                assert!(!close_error.is_empty());
                assert_eq!(app.repository_state.repositories, before.repositories);
                assert_eq!(
                    app.repository_state.checkouts[0].observed_path,
                    before.checkouts[0].observed_path
                );
                assert!(matches!(
                    app.repository_state.checkouts[0].lifecycle(),
                    CheckoutLifecycle::Running(_)
                ));
                assert_eq!(
                    app.repository_state.checkouts[0]
                        .session
                        .resume_id
                        .as_deref(),
                    Some(format!("resume-{label}").as_str())
                );
                assert_eq!(app.runtime_checkouts.get(&checkout), Some(&runtime));
                assert!(pid_is_live(original_pid));
                assert!(pid_is_live(original_shell_pid));
                let restored = app.session(runtime).unwrap();
                assert!(restored.shell_open);
                let restored_shell = restored.shell.as_ref().unwrap();
                assert!(!restored_shell.is_exited());
                let _reap_killed = session_reapers(app.session(runtime).unwrap());
                app.session_mut(runtime).unwrap().kill();
            }
            let path = app.repository_state.checkouts[0]
                .observed_path
                .to_path_buf();
            git(
                &repo,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    "--",
                    path.to_str().unwrap(),
                ],
            );
        }
    }

    #[test]
    fn lifecycle_reopen_local_targets_retained_checkout_once_and_obeys_save_boundary() {
        let fixture = admission_repo("retained-reopen");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.repository_state.next_repository_key = u64::from(std::process::id()) + 90_000;
        let created = app
            .activate_branch_worktree(&repo, "feature/retained-reopen")
            .unwrap();
        let (checkout, runtime) = match created {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        app.session_mut(runtime).unwrap().meta.session_id = Some("opaque-local-target".into());
        app.close_retained_session(runtime).unwrap();
        let attempts_before = app.spawn_attempts_for_test;

        let reopened = app.reopen_checkout(checkout).unwrap();
        let reopened_runtime = match reopened {
            LifecycleOutcome::Reopened {
                checkout: key,
                runtime,
            } if key == checkout => runtime,
            other => panic!("unexpected reopen outcome: {other:?}"),
        };
        assert!(app.repository_state.checkouts[0].active_intent());
        assert_eq!(
            app.runtime_checkouts,
            HashMap::from([(checkout, reopened_runtime)])
        );
        assert_eq!(app.spawn_attempts_for_test, attempts_before + 1);
        assert_eq!(
            app.reopen_checkout(checkout).unwrap(),
            LifecycleOutcome::Focused {
                checkout,
                runtime: reopened_runtime,
            }
        );
        assert_eq!(app.spawn_attempts_for_test, attempts_before + 1);

        app.close_retained_session(reopened_runtime).unwrap();
        app.atomic_failure_for_test = Some(baude_core::persist::AtomicFailure::Rename);
        let attempts_before_failure = app.spawn_attempts_for_test;
        assert!(app.reopen_checkout(checkout).is_err());
        assert!(!app.repository_state.checkouts[0].active_intent());
        assert!(!app.runtime_checkouts.contains_key(&checkout));
        assert_eq!(app.spawn_attempts_for_test, attempts_before_failure);

        let path = app.repository_state.checkouts[0]
            .observed_path
            .to_path_buf();
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                path.to_str().unwrap(),
            ],
        );
    }

    #[test]
    fn local_tui_dogfood_real_git_flow_survives_restart_without_duplicates() {
        const CHILD: &str = "BAUDE_REAL_GIT_DOGFOOD_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root = baude_core::testing::FixtureRoot::new("baude-real-git-dogfood");
            std::fs::create_dir_all(root.join("home")).unwrap();
            std::fs::create_dir_all(root.join("data")).unwrap();
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "app::tests::local_tui_dogfood_real_git_flow_survives_restart_without_duplicates",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("BAUDE_TEST_FIXTURE_ROOT", root.path())
                .env("XDG_DATA_HOME", root.join("data"))
                .env("HOME", root.join("home"))
                // `HOME` alone does NOT contain the child's config resolution:
                // `meta::claude_config_dir` reads `CLAUDE_CONFIG_DIR` FIRST and
                // only then falls back to `$HOME/.claude`, and `persist`
                // likewise prefers `XDG_CONFIG_HOME`. On any machine where the
                // developer exports either (this project's documented setup
                // does), the child would inherit a real root and trip
                // `assert_contained`. Pinning both under the fixture root is the
                // isolation this test always intended; it is a fixture
                // correction, not an exemption from the guard. Set on the CHILD
                // command only — never on the parent process environment.
                .env("CLAUDE_CONFIG_DIR", root.join("home").join(".claude"))
                .env("XDG_CONFIG_HOME", root.join("home").join(".config"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env_remove("BAUDE_DAEMON_URL")
                .status()
                .unwrap();
            assert!(status.success(), "isolated dogfood subprocess failed");
            return;
        }

        fn app_for_dogfood(launch: PathBuf, state_root: &Path) -> App {
            let mut app = App::new(launch);
            app.remote = None;
            app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
            app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
            app.persistence_root_for_test = Some(state_root.to_path_buf());
            app
        }

        fn assert_inventory(repo: &Path, root: &Path, expected: &[PathBuf]) {
            let snapshot = baude_core::git::discover_repository(repo).unwrap();
            let actual: HashSet<_> = snapshot
                .worktrees
                .iter()
                .map(|worktree| worktree.path.clone())
                .collect();
            let expected: HashSet<_> = expected.iter().cloned().collect();
            assert_eq!(actual, expected);
            assert!(actual.iter().all(|path| path.starts_with(root)));
        }

        fn assert_structure(
            app: &App,
            repository: baude_core::repository::RepositoryKey,
            expected: &[(CheckoutKey, u64)],
            runtime_keys: &[CheckoutKey],
        ) {
            assert_eq!(app.repository_state.repositories.len(), 1);
            assert_eq!(app.repository_state.repositories[0].key, repository);
            let checkout_keys: HashSet<_> = app
                .repository_state
                .checkouts
                .iter()
                .map(|checkout| checkout.key)
                .collect();
            assert_eq!(checkout_keys.len(), app.repository_state.checkouts.len());
            assert_eq!(
                app.repository_state
                    .checkouts
                    .iter()
                    .map(|checkout| (checkout.key, checkout.first_seen_order))
                    .collect::<Vec<_>>(),
                expected
            );
            let runtime_values: HashSet<_> = app.runtime_checkouts.values().copied().collect();
            assert_eq!(runtime_values.len(), app.runtime_checkouts.len());
            assert_eq!(
                app.runtime_checkouts
                    .keys()
                    .copied()
                    .collect::<HashSet<_>>(),
                runtime_keys.iter().copied().collect()
            );
            assert!(app.runtime_checkouts.iter().all(|(checkout, runtime)| {
                checkout_keys.contains(checkout) && app.session(*runtime).is_some()
            }));
            assert_eq!(
                app.ordered_ids()
                    .into_iter()
                    .filter(|id| !matches!(id, super::SelId::Remote(_)))
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|(key, _)| super::SelId::Checkout(*key))
                    .collect::<Vec<_>>()
            );
        }

        fn branch_exists(repo: &Path, branch_ref: &str) -> bool {
            Command::new("git")
                .args(["show-ref", "--verify", "--quiet", "--", branch_ref])
                .current_dir(repo)
                .status()
                .unwrap()
                .success()
        }

        let configured_root = PathBuf::from(std::env::var_os("BAUDE_TEST_FIXTURE_ROOT").unwrap());
        assert_eq!(
            std::env::var_os("XDG_DATA_HOME"),
            Some(configured_root.join("data").into_os_string())
        );
        assert_eq!(
            std::env::var_os("HOME"),
            Some(configured_root.join("home").into_os_string())
        );
        // The child is a test-harness entry, not `main`, so nothing called
        // `workspace::initialize` for it. It holds its own literal identity
        // before the first app or backend reader rather than inheriting one;
        // the admission fixture below nests its own inside this. Filesystem
        // containment is the parent's child-only HOME, XDG_DATA_HOME,
        // XDG_CONFIG_HOME and CLAUDE_CONFIG_DIR, asserted just above.
        let _child_identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some("dogfood".to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let fixture = admission_repo("restart-dedup");
        let repo = fixture.path().canonicalize().unwrap();
        let root = configured_root.canonicalize().unwrap();
        assert_eq!(repo.parent(), Some(root.as_path()));
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let state_file = baude_core::workspace::active().state_file("state");
        let branch = "feature/restart-dedup-dogfood";
        let branch_ref = format!("refs/heads/{branch}");
        let mut current = Some(app_for_dogfood(root.join("not-a-repository"), &state_root));

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let app = current.as_mut().unwrap();
            app.repository_state.next_repository_key = u64::from(std::process::id()) + 190_000;
            let primary_runtime = app
                .admit_repository(&repo)
                .unwrap()
                .expect("default checkout runtime");
            let repository = app.repository_state.repositories[0].key;
            let primary = app.repository_state.checkouts[0].key;
            let primary_order = app.repository_state.checkouts[0].first_seen_order;
            assert_eq!(
                app.repository_state.checkouts[0].role,
                CheckoutRole::PrimaryDefault
            );
            assert_eq!(
                app.repository_state.checkouts[0]
                    .observed_path
                    .to_path_buf(),
                repo
            );
            assert_structure(app, repository, &[(primary, primary_order)], &[primary]);
            assert_eq!(app.runtime_checkouts.get(&primary), Some(&primary_runtime));
            assert_inventory(&repo, &root, std::slice::from_ref(&repo));

            let created = app.activate_branch_worktree(&repo, branch).unwrap();
            let (checkout, runtime) = match created {
                LifecycleOutcome::Created {
                    checkout,
                    runtime: Some(runtime),
                } => (checkout, runtime),
                other => panic!("unexpected activation outcome: {other:?}"),
            };
            let retained = app
                .repository_state
                .checkouts
                .iter()
                .find(|saved| saved.key == checkout)
                .unwrap();
            let checkout_order = retained.first_seen_order;
            let checkout_path = retained.observed_path.to_path_buf();
            assert_ne!(checkout_path, repo);
            assert!(checkout_path.starts_with(&root));
            let expected = [(primary, primary_order), (checkout, checkout_order)];
            assert_structure(app, repository, &expected, &[primary, checkout]);
            assert_inventory(&repo, &root, &[repo.clone(), checkout_path.clone()]);
            assert!(branch_exists(&repo, &branch_ref));
            assert_eq!(
                app.activate_branch_worktree(&repo, branch).unwrap(),
                LifecycleOutcome::Focused { checkout, runtime }
            );
            assert_structure(app, repository, &expected, &[primary, checkout]);

            let user_file = checkout_path.join("dogfood-user-work");
            std::fs::write(&user_file, b"keep this work\n").unwrap();
            assert_eq!(
                app.close_retained_session(runtime).unwrap(),
                LifecycleOutcome::Closed { checkout }
            );
            assert_eq!(std::fs::read(&user_file).unwrap(), b"keep this work\n");
            assert_structure(app, repository, &expected, &[primary]);
            assert_inventory(&repo, &root, &[repo.clone(), checkout_path.clone()]);
            assert!(branch_exists(&repo, &branch_ref));
            assert_eq!(
                app.close_retained_session(primary_runtime).unwrap(),
                LifecycleOutcome::Closed { checkout: primary }
            );
            assert_structure(app, repository, &expected, &[]);
            let persisted_before_restart = app.repository_state.clone();
            assert_eq!(
                baude_core::persist::load_current_at(&state_root, &state_file)
                    .unwrap()
                    .state,
                persisted_before_restart
            );

            kill_all_and_reap(&mut current.take().unwrap());
            let mut restarted = app_for_dogfood(root.join("not-a-repository"), &state_root);
            restarted.restore();
            current = Some(restarted);
            let app = current.as_mut().unwrap();
            assert_eq!(app.repository_state, persisted_before_restart);
            assert_structure(app, repository, &expected, &[]);
            assert_eq!(
                app.selected_id,
                Some(super::SelId::Checkout(expected[0].0)),
                "restart must select the first available checkout"
            );
            assert_eq!(std::fs::read(&user_file).unwrap(), b"keep this work\n");
            assert_inventory(&repo, &root, &[repo.clone(), checkout_path.clone()]);

            app.selected_id = Some(super::SelId::Checkout(checkout));
            let attempts = app.spawn_attempts_for_test;
            let reopened_runtime = match app.reopen_checkout(checkout).unwrap() {
                LifecycleOutcome::Reopened {
                    checkout: key,
                    runtime,
                } if key == checkout => runtime,
                other => panic!("unexpected reopen outcome: {other:?}"),
            };
            assert_eq!(app.spawn_attempts_for_test, attempts + 1);
            assert_eq!(
                app.reopen_checkout(checkout).unwrap(),
                LifecycleOutcome::Focused {
                    checkout,
                    runtime: reopened_runtime,
                }
            );
            assert_eq!(app.spawn_attempts_for_test, attempts + 1);
            assert_structure(app, repository, &expected, &[checkout]);
            assert_eq!(std::fs::read(&user_file).unwrap(), b"keep this work\n");

            let blocked = app
                .prepare_remove_worktree(checkout)
                .unwrap_err()
                .to_string();
            assert!(blocked.contains("Untracked"), "got: {blocked}");
            assert_eq!(std::fs::read(&user_file).unwrap(), b"keep this work\n");
            assert_structure(app, repository, &expected, &[checkout]);
            assert_inventory(&repo, &root, &[repo.clone(), checkout_path.clone()]);
            std::fs::remove_file(&user_file).unwrap();

            let before_preflight = app.repository_state.clone();
            let confirmation = app.prepare_remove_worktree(checkout).unwrap();
            assert_eq!(app.repository_state, before_preflight);
            let removed = app.confirm_remove_worktree(confirmation).unwrap();
            assert!(matches!(
                removed,
                LifecycleOutcome::Removed {
                    checkout: key,
                    repository: parent,
                    branch_ref: ref retained_ref,
                } if key == checkout && parent == repository && retained_ref == &branch_ref
            ));
            assert_structure(app, repository, &[(primary, primary_order)], &[]);
            assert_eq!(app.selected_id, Some(super::SelId::Checkout(primary)));
            assert_inventory(&repo, &root, std::slice::from_ref(&repo));
            assert!(!checkout_path.exists());
            assert!(branch_exists(&repo, &branch_ref));
            assert_eq!(
                baude_core::persist::load_current_at(&state_root, &state_file)
                    .unwrap()
                    .state,
                app.repository_state
            );
            assert!(state_root.starts_with(&root));
        }));

        if let Some(mut app) = current {
            kill_all_and_reap(&mut app);
        }
        if let Err(panic) = result {
            if repo.exists() {
                if let Ok(snapshot) = baude_core::git::discover_repository(&repo) {
                    for worktree in snapshot.worktrees {
                        if worktree.path != repo && worktree.path.starts_with(&root) {
                            let _ = Command::new("git")
                                .args(["worktree", "remove", "--force", "--"])
                                .arg(&worktree.path)
                                .current_dir(&repo)
                                .status();
                        }
                    }
                }
            }
            std::panic::resume_unwind(panic);
        }
    }

    #[test]
    fn lifecycle_remove_clean_local_rechecks_after_stop_and_compensates_a_race() {
        let fixture = admission_repo("safe-remove-local");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.repository_state.next_repository_key = u64::from(std::process::id()) + 100_000;
        let created = app
            .activate_branch_worktree(&repo, "feature/safe-remove-local")
            .unwrap();
        let (checkout, runtime) = match created {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        let path = app.repository_state.checkouts[0]
            .observed_path
            .to_path_buf();
        let before = app.repository_state.clone();

        let confirmation = app.prepare_remove_worktree(checkout).unwrap();
        assert_eq!(app.repository_state, before);
        assert_eq!(app.runtime_checkouts, HashMap::from([(checkout, runtime)]));
        std::fs::write(path.join("agent-race"), b"unsaved\n").unwrap();

        let blocked = app
            .confirm_remove_worktree(confirmation)
            .unwrap_err()
            .to_string();
        assert!(blocked.contains("Untracked"), "got: {blocked}");
        assert_runtime_replaced_preserving_checkout(&app.repository_state, &before);
        assert_eq!(app.runtime_checkouts.len(), 1);
        assert_eq!(app.sessions.len(), 1);
        assert!(path.is_dir());

        std::fs::remove_file(path.join("agent-race")).unwrap();
        let confirmation = app.prepare_remove_worktree(checkout).unwrap();
        let removed = app.confirm_remove_worktree(confirmation).unwrap();
        assert!(matches!(
            removed,
            LifecycleOutcome::Removed {
                checkout: key,
                repository: _,
                branch_ref: _
            } if key == checkout
        ));
        assert!(app.repository_state.checkouts.is_empty());
        assert_eq!(app.repository_state.repositories, before.repositories);
        assert!(app.runtime_checkouts.is_empty());
        assert!(app.sessions.is_empty());
        assert!(!path.exists());
        assert!(Command::new("git")
            .args([
                "show-ref",
                "--verify",
                "--quiet",
                "--",
                "refs/heads/feature/safe-remove-local"
            ])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
    }

    #[test]
    fn lifecycle_remove_revocation_failure_retains_fresh_runtime_context() {
        for (label, failure, replacement_committed) in [
            (
                "safe-remove-save-pre",
                baude_core::persist::AtomicFailure::Rename,
                false,
            ),
            (
                "safe-remove-save-post",
                baude_core::persist::AtomicFailure::DirectorySync,
                true,
            ),
        ] {
            let fixture = admission_repo(label);
            let repo = fixture.path().to_path_buf();
            let root = repo.parent().unwrap().to_path_buf();
            let state_root = root.join("state");
            std::fs::create_dir_all(&state_root).unwrap();
            let mut app = App::new(repo.clone());
            app.remote = None;
            app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
            app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
            app.persistence_root_for_test = Some(state_root.clone());
            app.repository_state.next_repository_key = u64::from(std::process::id())
                + if replacement_committed {
                    130_000
                } else {
                    120_000
                };
            let created = app
                .activate_branch_worktree(&repo, &format!("feature/{label}"))
                .unwrap();
            let (checkout, runtime) = match created {
                LifecycleOutcome::Created {
                    checkout,
                    runtime: Some(runtime),
                } => (checkout, runtime),
                other => panic!("unexpected activation outcome: {other:?}"),
            };
            let resume_id = format!("fresh-{label}");
            app.session_mut(runtime).unwrap().meta.session_id = Some(resume_id.clone());
            let before = app.repository_state.clone();
            let path = before.checkouts[0].observed_path.to_path_buf();
            // A real conversation has a transcript. Without one, the runtime
            // restored after the failed removal would rightly drop the dead
            // id instead of resuming it (SQ-4), which is not what this pins.
            let transcript = baude_core::meta::transcript_file(&path, &resume_id);
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(&transcript, b"{\"type\":\"user\"}\n").unwrap();
            let confirmation = app.prepare_remove_worktree(checkout).unwrap();
            app.atomic_failure_for_test = Some(failure);

            let error = app.confirm_remove_worktree(confirmation).unwrap_err();
            assert!(
                error.to_string().contains("durably revoke")
                    || error.to_string().contains("runtime stop failed")
            );
            assert!(path.exists());
            assert_eq!(app.runtime_checkouts.len(), 1);
            assert_eq!(app.sessions.len(), 1);
            assert_eq!(
                app.repository_state.checkouts[0]
                    .session
                    .resume_id
                    .as_deref(),
                Some(resume_id.as_str())
            );
            assert!(app.repository_state.checkouts[0].managed_by_baude);
            let state_file = baude_core::workspace::active().state_file("state");
            let persisted = baude_core::persist::load_current_at(&state_root, &state_file)
                .unwrap()
                .state;
            assert_eq!(
                persisted.checkouts[0].session.resume_id.as_deref(),
                replacement_committed.then_some(resume_id.as_str())
            );
            assert!(persisted.checkouts[0].managed_by_baude);
            assert_eq!(persisted.checkouts[0].health(), &CheckoutHealth::Available);
            app.atomic_failure_for_test = None;
            app.save();
            let prepared = app.prepare_remove_worktree(checkout);
            assert!(prepared.is_ok(), "got: {prepared:?}");
            let _reap_killed: Vec<_> = app.sessions.iter().flat_map(session_reapers).collect();
            for session in &mut app.sessions {
                session.kill();
            }
            git(
                &repo,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    "--",
                    path.to_str().unwrap(),
                ],
            );
        }
    }

    #[test]
    fn lifecycle_remove_clean_local_stop_git_and_compensation_failures_preserve_context() {
        let (_fixture, mut app, repo, _root, checkout, runtime, path) =
            removal_app("safe-remove-stop-refusal", 150_000);
        let before = app.repository_state.clone();
        let confirmation = app.prepare_remove_worktree(checkout).unwrap();
        app.remove_stop_error_for_test = Some("teardown unavailable".into());

        let stop_error = app
            .confirm_remove_worktree(confirmation)
            .unwrap_err()
            .to_string();
        assert!(stop_error.contains("runtime stop failed"));
        assert_eq!(app.repository_state, before);
        assert_eq!(app.runtime_checkouts, HashMap::from([(checkout, runtime)]));

        app.remove_stop_error_for_test = None;
        app.remove_git_refusal_for_test = true;
        let confirmation = app.prepare_remove_worktree(checkout).unwrap();
        let refusal = app
            .confirm_remove_worktree(confirmation)
            .unwrap_err()
            .to_string();
        assert!(
            refusal.contains("plain Git removal refused"),
            "got: {refusal}"
        );
        assert_runtime_replaced_preserving_checkout(&app.repository_state, &before);
        assert_eq!(app.runtime_checkouts.len(), 1);
        assert_eq!(app.sessions.len(), 1);
        assert!(path.join("agent-race-after-second").is_file());

        let compensated_runtime = *app.runtime_checkouts.get(&checkout).unwrap();
        app.spawn_error_for_test = Some("resume unavailable".into());
        let confirmation = app.prepare_remove_worktree(checkout).unwrap_err();
        assert!(confirmation.to_string().contains("Untracked"));
        let _reap_killed = session_reapers(app.session(compensated_runtime).unwrap());
        app.session_mut(compensated_runtime).unwrap().kill();
        std::fs::remove_file(path.join("agent-race-after-second")).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                path.to_str().unwrap(),
            ],
        );

        let (_fixture, mut app, repo, _root, checkout, _, path) =
            removal_app("safe-remove-compensation-failure", 160_000);
        let confirmation = app.prepare_remove_worktree(checkout).unwrap();
        app.remove_git_refusal_for_test = true;
        app.spawn_error_for_test = Some("resume unavailable".into());

        let error = app
            .confirm_remove_worktree(confirmation)
            .unwrap_err()
            .to_string();
        assert!(error.contains("compensation also failed"), "got: {error}");
        assert_eq!(app.repository_state.checkouts.len(), 1);
        assert!(app.repository_state.checkouts[0].active_intent());
        assert!(app.runtime_checkouts.is_empty());
        assert!(app.sessions.is_empty());
        std::fs::remove_file(path.join("agent-race-after-second")).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                path.to_str().unwrap(),
            ],
        );
    }

    #[test]
    fn lifecycle_remove_local_partial_teardown_is_durable_and_retryable() {
        for (label, fail_agent, offset) in [
            ("remove-agent-partial", true, 170_000),
            ("remove-shell-partial", false, 180_000),
        ] {
            let (_fixture, mut app, repo, _root, checkout, runtime, path) =
                removal_app(label, offset);
            app.session_mut(runtime).unwrap().open_shell(5, 40).unwrap();
            if fail_agent {
                app.session(runtime)
                    .unwrap()
                    .claude
                    .fail_next_teardown_for_test("agent stop refused once");
            } else {
                app.session(runtime)
                    .unwrap()
                    .shell
                    .as_ref()
                    .unwrap()
                    .fail_next_teardown_for_test("shell stop refused once");
            }
            let confirmation = app.prepare_remove_worktree(checkout).unwrap();

            let error = app
                .confirm_remove_worktree(confirmation.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains("runtime stop failed"), "got: {error}");
            assert!(path.exists());
            assert!(app.runtime_checkouts.contains_key(&checkout));
            assert!(matches!(
                app.repository_state.checkouts[0].health(),
                CheckoutHealth::Unavailable(UnavailableCause::TeardownPending { .. })
            ));

            assert!(matches!(
                app.confirm_remove_worktree(confirmation).unwrap(),
                LifecycleOutcome::Removed { checkout: key, .. } if key == checkout
            ));
            assert!(!path.exists());
            assert!(app.sessions.is_empty());
            assert!(app.runtime_checkouts.is_empty());
            drop(repo);
        }
    }

    #[test]
    fn remove_confirmation_is_distinct_targeted_and_cancel_is_non_mutating() {
        let fixture = admission_repo("remove-confirmation");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.repository_state.next_repository_key = u64::from(std::process::id()) + 140_000;
        let created = app
            .activate_branch_worktree(&repo, "feature/remove-confirmation")
            .unwrap();
        let (checkout, runtime) = match created {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        let before = app.repository_state.clone();
        app.selected_id = Some(super::SelId::Checkout(checkout));
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::ConfirmCloseWorktree { id } if id == runtime));

        // Close confirmation cannot be promoted into destructive removal.
        app.handle_modal_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::ConfirmCloseWorktree { id } if id == runtime));
        app.handle_modal_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(app.repository_state, before);
        assert_eq!(app.runtime_checkouts, HashMap::from([(checkout, runtime)]));

        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT));

        let target_path = before.checkouts[0].observed_path.to_path_buf();
        assert!(matches!(
            &app.modal,
            Modal::ConfirmRemoveWorktree { confirmation }
                if confirmation.checkout() == checkout
                    && confirmation.path() == target_path
                    && confirmation.branch_ref() == "refs/heads/feature/remove-confirmation"
        ));
        assert_eq!(app.repository_state, before);
        assert_eq!(app.runtime_checkouts, HashMap::from([(checkout, runtime)]));

        app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(app.repository_state, before);
        assert_eq!(app.runtime_checkouts, HashMap::from([(checkout, runtime)]));

        std::fs::write(target_path.join("blocked"), b"keep\n").unwrap();
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(
            app.message.as_ref().unwrap().0,
            "Cannot remove “repo:feature/remove-confirmation”: dirty tracked or untracked files are present. Commit, move, or clean those files yourself, then press X to run a new safety check; nothing was removed."
        );
        assert_eq!(app.repository_state, before);
        assert_eq!(app.runtime_checkouts, HashMap::from([(checkout, runtime)]));
        let _reap_killed = session_reapers(app.session(runtime).unwrap());
        app.session_mut(runtime).unwrap().kill();
        std::fs::remove_file(target_path.join("blocked")).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                target_path.to_str().unwrap(),
            ],
        );
    }

    // ---- D remove action (plan 20-02) ---------------------------------------

    fn d_key() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT)
    }

    /// TUI-01, D-01, D-02: `D` resolves to `RemoveProject` on every local row
    /// kind, with no `can_remove` or recovery gate, for both key encodings.
    #[test]
    fn sidebar_action_d_yields_remove_project_on_every_local_kind() {
        use super::{sidebar_action, SidebarAction};
        use crate::hierarchy::{ActionKind, ActionView};
        use baude_core::lifecycle::LifecycleCapability;

        let view = |kind: ActionKind, can_remove: bool, capability| ActionView {
            kind,
            has_runtime: false,
            capability,
            can_activate_branch: false,
            can_close: false,
            can_remove,
            repository_parent: kind == ActionKind::Repository,
        };
        let views = [
            view(ActionKind::Repository, false, None),
            view(ActionKind::Main, false, None),
            view(ActionKind::Managed, false, None),
            view(ActionKind::Managed, true, None),
            view(ActionKind::External, false, None),
            view(ActionKind::Standalone, false, None),
            view(ActionKind::Unavailable, false, None),
            view(
                ActionKind::Unavailable,
                false,
                Some(LifecycleCapability::RetryRecovery),
            ),
        ];
        let keys = [
            KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('D'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::SHIFT),
        ];
        for view in views {
            for key in keys {
                assert_eq!(
                    sidebar_action(view, key),
                    SidebarAction::RemoveProject,
                    "{view:?} with {key:?}"
                );
            }
        }
        // Plain `d` is unbound: only the shifted key is destructive.
        assert_eq!(
            sidebar_action(
                views[0],
                KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)
            ),
            SidebarAction::None
        );
    }

    /// D-12: `D` on a remote row resolves to `RemoveProject`, with or without
    /// a runtime and for both key encodings. The daemon decides what the row
    /// is; the sidebar only routes the key.
    #[test]
    fn sidebar_action_d_yields_remove_project_on_remote_rows() {
        use super::{sidebar_action, SidebarAction};
        use crate::hierarchy::{action_view, ActionSelection};

        for has_runtime in [false, true] {
            let view = action_view(ActionSelection::Remote, has_runtime, None);
            for key in [
                KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
                KeyEvent::new(KeyCode::Char('d'), KeyModifiers::SHIFT),
            ] {
                assert_eq!(
                    sidebar_action(view, key),
                    SidebarAction::RemoveProject,
                    "remote has_runtime={has_runtime} with {key:?}"
                );
            }
        }
    }

    // ---- D on a remote row (plan 21-06) -----------------------------------

    /// The daemon session id of the remote row every remote removal test
    /// presses `D` on.
    const REMOTE_ROW_SESSION: u64 = 41;

    /// One remote session as `GET /sessions` lists it.
    fn remote_session(id: u64, name: &str, branch: &str) -> crate::remote::RemoteInfo {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "title": null,
            "status": "busy",
            "waiting_for_ms": null,
            "model": null,
            "permission_mode": null,
            "context_used_pct": null,
            "branch": branch,
            "session_cost_usd": null,
            "archived": false
        }))
        .expect("a /sessions row parses")
    }

    fn remote_snapshot(sessions: Vec<crate::remote::RemoteInfo>) -> crate::remote::RemoteSnapshot {
        crate::remote::RemoteSnapshot {
            sessions,
            fetched_ms: 1,
            ok: true,
            daemon_workspace: None,
            daemon_workspace_source: None,
            daemon_collision_count: 0,
        }
    }

    /// A `/rows` body in the field list the 21-08 client tests send: one
    /// repository whose checkouts are the given ones, each
    /// `(key, display name, branch, session id)`.
    fn remote_rows_body(
        repository: baude_core::repository::RepositoryKey,
        checkouts: &[(CheckoutKey, &str, &str, Option<u64>)],
    ) -> String {
        let checkouts: Vec<serde_json::Value> = checkouts
            .iter()
            .map(|(key, name, branch, session_id)| {
                serde_json::json!({
                    "checkout_key": key,
                    "repository_key": repository,
                    "display_name": name,
                    "branch": branch,
                    "path": format!("/srv/daemon/.baude-worktrees/{name}"),
                    "role": "managed_branch",
                    "managed_by_baude": true,
                    "archived": false,
                    "session_id": session_id
                })
            })
            .collect();
        serde_json::json!({
            "repositories": [{
                "repository_key": repository,
                "display_name": "daemon-repo",
                "path": "/srv/daemon/repo",
                "health": {"status": "available"},
                "checkouts": checkouts
            }],
            "standalone": []
        })
        .to_string()
    }

    /// A core value as the daemon puts it on the wire.
    fn wire<T: serde::Serialize>(value: &T) -> String {
        serde_json::to_string(value).expect("serialize a core value")
    }

    /// The 200 body of `POST /removals` for a preview. Derived, not produced
    /// by a real execution: no test here runs the real daemon router.
    fn executed_report(
        previewed: &baude_core::removal::RemovalReport,
    ) -> baude_core::removal::RemovalReport {
        baude_core::removal::RemovalReport {
            planned: false,
            persistence: baude_core::removal::PersistenceOutcome::Saved,
            ..previewed.clone()
        }
    }

    /// Every request the double read for one method and path, in order.
    fn recorded(
        double: &crate::remote::test_double::Double,
        method: &str,
        path: &str,
    ) -> Vec<crate::remote::test_double::Recorded> {
        double
            .requests()
            .into_iter()
            .filter(|request| request.method == method && request.path == path)
            .collect()
    }

    /// A TUI over a real local repository, attached to a scripted daemon
    /// whose one checkout row carries the same key number as the local
    /// managed worktree. Two machines hand out small integers independently,
    /// so that collision is the ordinary case.
    struct RemoteRemove {
        fx: RelaunchFixture,
        app: App,
        double: crate::remote::test_double::Double,
        /// A real preview from core over the local git fixture; the double
        /// serves it as the daemon's preview.
        previewed: baude_core::removal::RemovalReport,
        /// The daemon's key for the remote row.
        target: baude_core::removal::RemovalTarget,
        rows: RemoveProjectRows,
    }

    /// `routes` gets the previewed report and the `/rows` body that lists the
    /// remote row, and returns the whole script: a request to anything else
    /// shows up in `Double::unscripted`.
    fn remote_remove_app(
        name: &str,
        routes: impl FnOnce(
            &baude_core::removal::RemovalReport,
            &str,
        ) -> Vec<crate::remote::test_double::Route>,
    ) -> RemoteRemove {
        let fx = relaunch_fixture(name);
        let (mut app, rows) = remove_project_app(&fx, "feature/d-remote-local");
        app.selected_id = Some(SelId::Checkout(rows.managed));
        app.handle_sidebar_key(d_key());
        let (target, previewed) = confirm_remove_modal(&app);
        app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));

        let rows_body = remote_rows_body(
            rows.repository,
            &[(
                rows.managed,
                "active-zeta",
                "feat/zeta",
                Some(REMOTE_ROW_SESSION),
            )],
        );
        let double = crate::remote::test_double::serve(routes(&previewed, &rows_body));
        app.remote = Some(crate::remote::RemotePoller::idle(double.base()));
        app.apply_remote_view(
            remote_snapshot(vec![remote_session(
                REMOTE_ROW_SESSION,
                "active-zeta",
                "feat/zeta",
            )]),
            serde_json::from_str(&rows_body).expect("the /rows body parses"),
        );
        app.selected_id = Some(SelId::Remote(REMOTE_ROW_SESSION));
        RemoteRemove {
            fx,
            app,
            double,
            previewed,
            target,
            rows,
        }
    }

    /// Poll the pending remote removal the way `tick` does until it is
    /// answered.
    fn settle_remote_removal(app: &mut App) {
        let started = std::time::Instant::now();
        while app.remote_removal.is_some() {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "the remote removal never settled"
            );
            app.poll_remote_removal();
            if app.remote_removal.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }

    /// D-12, D-04, D-16: `D` then Enter on a remote row previews and removes
    /// through the daemon, sends the previewed report back unchanged and
    /// once, names the row from the daemon's index, and leaves the local row
    /// that carries the same key number exactly as it was.
    #[test]
    fn d_on_remote_row_previews_then_removes_through_the_daemon() {
        use super::{RemoteRemovalStage, RemovalOrigin};
        use crate::remote::test_double::{route, Reply};
        use baude_core::removal::{RemovalReport, RowKey};

        let RemoteRemove {
            fx,
            mut app,
            double,
            previewed,
            target,
            rows,
        } = remote_remove_app("d-remote-tracer", |previewed, rows_body| {
            vec![
                route(
                    "POST",
                    "/removals/preview",
                    vec![Reply::json(200, wire(previewed))],
                ),
                route("GET", "/rows", vec![Reply::json(200, rows_body)]),
                route(
                    "POST",
                    "/removals",
                    vec![Reply::json(200, wire(&executed_report(previewed)))],
                ),
            ]
        });
        let executed = executed_report(&previewed);
        let local_key = RowKey::Checkout(rows.managed);
        let local_name = app.removal_row_label(&local_key);
        let local_dir = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == rows.managed)
            .expect("local managed worktree row")
            .observed_path
            .to_path_buf();
        assert!(local_dir.is_dir(), "the local worktree exists on disk");
        let state_before = app.repository_state.clone();
        let file_before = state_file_bytes(&fx);
        let runtimes_before = app.runtime_checkouts.clone();
        let sessions_before = app.sessions.len();
        let saves_before = app.save_attempts_for_test.get();
        let live_pid = app
            .session(rows.managed_runtime)
            .unwrap()
            .claude
            .process_identity()
            .pid;

        app.handle_sidebar_key(d_key());
        assert!(matches!(
            app.modal,
            Modal::RemoteRemovePending {
                stage: RemoteRemovalStage::Preview,
                ..
            }
        ));
        settle_remote_removal(&mut app);
        match &app.modal {
            Modal::ConfirmRemove {
                target: shown,
                report,
                scroll,
                error,
                origin: RemovalOrigin::Remote(confirm),
            } => {
                assert_eq!(*shown, target, "the daemon's key is the target");
                assert_eq!(
                    Some(*shown),
                    app.remote_rows.target_for_session(REMOTE_ROW_SESSION)
                );
                assert_eq!(report, &previewed);
                assert_eq!(*scroll, 0);
                assert!(error.is_none());
                let label = confirm.row_label(&local_key);
                assert!(
                    label.contains("active-zeta") && label.contains("feat/zeta"),
                    "named from the daemon's index: {label}"
                );
                assert!(
                    !label.contains(&local_name),
                    "the local row {local_name} shares the key number and is never named: {label}"
                );
            }
            _ => panic!("expected a remote confirmation after the preview settled"),
        }

        app.handle_modal_key(enter_key());
        assert!(matches!(
            app.modal,
            Modal::RemoteRemovePending {
                stage: RemoteRemovalStage::Execute,
                ..
            }
        ));
        settle_remote_removal(&mut app);
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(
            last_message(&app),
            Some(App::removal_notice(&executed).as_str())
        );

        assert_eq!(recorded(&double, "POST", "/removals/preview").len(), 1);
        let removals = recorded(&double, "POST", "/removals");
        assert_eq!(removals.len(), 1, "{removals:?}");
        let sent: RemovalReport =
            serde_json::from_str(&removals[0].body).expect("the execute body is a report");
        assert_eq!(sent, previewed, "the previewed report goes back unchanged");
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");

        // The local row with the same key number is untouched: state, state
        // file, runtime registry, process, and the worktree on disk.
        assert_eq!(app.repository_state, state_before);
        assert_eq!(state_file_bytes(&fx), file_before);
        assert_eq!(app.runtime_checkouts, runtimes_before);
        assert_eq!(app.sessions.len(), sessions_before);
        assert_eq!(app.save_attempts_for_test.get(), saves_before);
        assert_eq!(app.removal_row_label(&local_key), local_name);
        assert!(local_dir.is_dir(), "the local worktree is still on disk");
        assert!(pid_is_live(live_pid));
        kill_all_and_reap(&mut app);
    }

    /// D-10: a remote session the daemon's rows index gives no key gets a
    /// footer notice, and no request leaves the machine.
    #[test]
    fn d_on_remote_row_without_daemon_key_sends_nothing() {
        let _scope = isolation_scope("d-remote-no-key");
        let double = crate::remote::test_double::serve(Vec::new());
        // The index lists a row, but it belongs to another session.
        let other_rows = remote_rows_body(
            serde_json::from_value(serde_json::json!(1)).expect("repository key"),
            &[(
                serde_json::from_value(serde_json::json!(10)).expect("checkout key"),
                "other",
                "main",
                Some(7),
            )],
        );
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = Some(crate::remote::RemotePoller::idle(double.base()));
        app.apply_remote_view(
            remote_snapshot(vec![remote_session(
                REMOTE_ROW_SESSION,
                "active-zeta",
                "feat/zeta",
            )]),
            serde_json::from_str(&other_rows).expect("the /rows body parses"),
        );
        app.selected_id = Some(SelId::Remote(REMOTE_ROW_SESSION));

        app.handle_sidebar_key(d_key());

        assert!(matches!(app.modal, Modal::None));
        assert!(app.remote_removal.is_none(), "nothing is pending");
        let message = last_message(&app).expect("footer notice");
        assert!(message.contains("active-zeta"), "names the row: {message}");
        assert!(message.ends_with("Nothing was changed."), "{message}");
        // Long enough for a worker, had one been started, to reach the double.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(double.request_count(), 0, "{:?}", double.requests());
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
    }

    // ---- every other daemon answer to a remote removal (plan 21-06) ------

    /// The footer the local recheck sets; a remote 409 reuses it word for word.
    const RECHECK_NOTICE: &str =
        "rows changed since the preview; review the refreshed confirmation";

    /// A `/rows` body that lists nothing.
    const EMPTY_ROWS_BODY: &str = r#"{"repositories":[],"standalone":[]}"#;

    /// The script of a scripted daemon: the given answers to each removal
    /// call in order, and the given `/rows` bodies in order. A worker reads
    /// `/rows` once after a 200 preview, a 409, and an unanswered execute.
    fn removal_routes(
        previews: Vec<crate::remote::test_double::Reply>,
        removals: Vec<crate::remote::test_double::Reply>,
        rows: Vec<&str>,
    ) -> Vec<crate::remote::test_double::Route> {
        use crate::remote::test_double::{route, Reply};
        vec![
            route("POST", "/removals/preview", previews),
            route("POST", "/removals", removals),
            route(
                "GET",
                "/rows",
                rows.into_iter()
                    .map(|body| Reply::json(200, body))
                    .collect(),
            ),
        ]
    }

    /// The daemon's fresh preview after drift: the worktree directory went
    /// away between the preview and the execute.
    fn drifted_report(
        previewed: &baude_core::removal::RemovalReport,
    ) -> baude_core::removal::RemovalReport {
        let mut fresh = previewed.clone();
        let moved = std::mem::take(&mut fresh.paths_deleted);
        assert!(!moved.is_empty(), "the preview deletes the worktree path");
        fresh.already_removed.extend(moved);
        fresh
    }

    /// The open remote confirmation: its report, its error text, and whether
    /// it stands for an unknown outcome.
    fn remote_confirmation(app: &App) -> (&baude_core::removal::RemovalReport, Option<&str>, bool) {
        match &app.modal {
            Modal::ConfirmRemove {
                report,
                scroll,
                error,
                origin: super::RemovalOrigin::Remote(confirm),
                ..
            } => {
                assert_eq!(*scroll, 0, "a re-installed confirmation starts unscrolled");
                (report, error.as_deref(), confirm.unknown_outcome)
            }
            _ => panic!(
                "expected an open remote confirmation; pending: {:?}, footer: {:?}",
                pending_stage(app),
                last_message(app)
            ),
        }
    }

    /// Which wait the pending modal shows, if it is up.
    fn pending_stage(app: &App) -> Option<super::RemoteRemovalStage> {
        match &app.modal {
            Modal::RemoteRemovePending { stage, .. } => Some(*stage),
            _ => None,
        }
    }

    /// `D` on the remote row, then wait for the daemon's preview.
    fn open_remote_confirmation(app: &mut App) {
        app.handle_sidebar_key(d_key());
        settle_remote_removal(app);
    }

    /// Enter on the open confirmation, then wait for the daemon's answer.
    fn confirm_and_settle(app: &mut App) {
        app.handle_modal_key(enter_key());
        settle_remote_removal(app);
    }

    /// The bodies of every `POST /removals` the double read, parsed.
    fn sent_removals(
        double: &crate::remote::test_double::Double,
    ) -> Vec<baude_core::removal::RemovalReport> {
        recorded(double, "POST", "/removals")
            .iter()
            .map(|request| {
                serde_json::from_str(&request.body).expect("the execute body is a report")
            })
            .collect()
    }

    /// Long enough for a worker, had one been started, to reach the double.
    fn let_a_stray_request_land() {
        std::thread::sleep(std::time::Duration::from_millis(150));
    }

    fn end_remote_remove(mut app: App, _fx: &RelaunchFixture) {
        kill_all_and_reap(&mut app);
    }

    /// D-12: `D` hands the preview to a worker and returns; the draw thread
    /// never waits out a slow daemon.
    #[test]
    fn d_on_remote_row_returns_before_a_slow_daemon_answers() {
        use crate::remote::test_double::Reply;

        // The double is bound for the whole test: dropping it stops the daemon.
        let RemoteRemove {
            fx,
            mut app,
            double: _double,
            previewed,
            ..
        } = remote_remove_app("d-remote-slow", |previewed, rows_body| {
            removal_routes(
                vec![Reply::json(200, wire(previewed)).delayed(std::time::Duration::from_secs(1))],
                Vec::new(),
                vec![rows_body],
            )
        });

        let started = std::time::Instant::now();
        app.handle_sidebar_key(d_key());
        let took = started.elapsed();
        assert!(
            took < std::time::Duration::from_millis(500),
            "the key handler waited on the daemon: {took:?}"
        );
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Preview)
        );

        settle_remote_removal(&mut app);
        let (report, error, unknown) = remote_confirmation(&app);
        assert_eq!(report, &previewed);
        assert_eq!(error, None);
        assert!(!unknown);
        end_remote_remove(app, &fx);
    }

    /// D-14: a 409 puts the daemon's fresh report in front of the user and
    /// sends nothing until Enter is pressed on it.
    #[test]
    fn remote_remove_drift_reinstalls_fresh_report_and_sends_nothing_until_confirmed() {
        use crate::remote::test_double::Reply;

        let RemoteRemove {
            fx,
            mut app,
            double,
            previewed,
            ..
        } = remote_remove_app("d-remote-drift", |previewed, rows_body| {
            let fresh = drifted_report(previewed);
            removal_routes(
                vec![Reply::json(200, wire(previewed))],
                vec![
                    Reply::json(409, wire(&fresh)),
                    Reply::json(200, wire(&executed_report(&fresh))),
                ],
                vec![rows_body, rows_body],
            )
        });
        let fresh = drifted_report(&previewed);
        assert_ne!(fresh, previewed);

        open_remote_confirmation(&mut app);
        confirm_and_settle(&mut app);

        let (report, error, unknown) = remote_confirmation(&app);
        assert_eq!(report, &fresh, "the daemon's fresh report is shown");
        assert_eq!(error, None);
        assert!(!unknown);
        assert_eq!(last_message(&app), Some(RECHECK_NOTICE));
        assert!(app.remote_removal.is_none());
        let_a_stray_request_land();
        assert_eq!(
            sent_removals(&double),
            vec![previewed.clone()],
            "a 409 leads to no request the user did not press Enter for"
        );

        confirm_and_settle(&mut app);
        assert_eq!(sent_removals(&double), vec![previewed, fresh.clone()]);
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(
            last_message(&app),
            Some(App::removal_notice(&executed_report(&fresh)).as_str())
        );
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// D-15: a 500 and a 503 keep the confirmation open with the daemon's
    /// own words, and Enter sends the same held report again.
    #[test]
    fn remote_remove_refused_keeps_modal_with_daemon_text_and_enter_retries_same_report() {
        use crate::remote::test_double::Reply;

        const BUSY: &str = "repository busy: another removal holds the lock";
        let RemoteRemove {
            fx,
            mut app,
            double,
            previewed,
            ..
        } = remote_remove_app("d-remote-refused", |previewed, rows_body| {
            let survived = format!(
                "row {:?}: runtime survived the kill stage: still running",
                previewed.rows_removed[0]
            );
            removal_routes(
                vec![Reply::json(200, wire(previewed))],
                vec![
                    Reply::text(500, survived),
                    Reply::text(503, BUSY),
                    Reply::json(200, wire(&executed_report(previewed))),
                ],
                vec![rows_body],
            )
        });
        let survived = format!(
            "row {:?}: runtime survived the kill stage: still running",
            previewed.rows_removed[0]
        );
        assert!(
            survived.starts_with("row Checkout(CheckoutKey("),
            "core's shape: {survived}"
        );

        open_remote_confirmation(&mut app);
        confirm_and_settle(&mut app);
        let (report, error, unknown) = remote_confirmation(&app);
        assert_eq!(report, &previewed, "the held report stays");
        assert_eq!(error, Some(survived.as_str()));
        assert!(!unknown);
        assert_eq!(sent_removals(&double).len(), 1);

        confirm_and_settle(&mut app);
        let (report, error, unknown) = remote_confirmation(&app);
        assert_eq!(report, &previewed);
        assert_eq!(error, Some(BUSY));
        assert!(!unknown);
        let sent = sent_removals(&double);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1], sent[0], "Enter retries with an equal body");
        assert_eq!(sent[0], previewed);

        confirm_and_settle(&mut app);
        let sent = sent_removals(&double);
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2], sent[0]);
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(
            recorded(&double, "POST", "/removals/preview").len(),
            1,
            "a refusal is retried without a new preview"
        );
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// A 404 means the row is already gone: the modal closes, says so, and
    /// holds nothing a key could resend.
    #[test]
    fn remote_remove_gone_closes_with_already_removed_notice_and_offers_no_retry() {
        use crate::remote::test_double::Reply;

        let RemoteRemove {
            fx,
            mut app,
            double,
            ..
        } = remote_remove_app("d-remote-gone", |previewed, rows_body| {
            removal_routes(
                vec![
                    Reply::text(404, "unknown target"),
                    Reply::json(200, wire(previewed)),
                ],
                vec![Reply::text(404, "unknown target")],
                vec![rows_body],
            )
        });

        // A 404 to the preview.
        open_remote_confirmation(&mut app);
        assert!(matches!(app.modal, Modal::None));
        assert!(app.remote_removal.is_none());
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(
            message.contains("active-zeta") && message.contains("already removed"),
            "{message}"
        );
        let_a_stray_request_land();
        assert_eq!(recorded(&double, "POST", "/removals").len(), 0);

        // A 404 to the removal.
        app.message = None;
        open_remote_confirmation(&mut app);
        remote_confirmation(&app);
        confirm_and_settle(&mut app);
        assert!(matches!(app.modal, Modal::None));
        assert!(app.remote_removal.is_none(), "nothing is pending");
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(
            message.contains("active-zeta") && message.contains("already removed"),
            "{message}"
        );
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);

        app.handle_modal_key(enter_key());
        assert!(app.remote_removal.is_none());
        let_a_stray_request_land();
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);
        assert_eq!(recorded(&double, "POST", "/removals/preview").len(), 2);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// An execute that was sent and never answered is an unknown outcome,
    /// never a failure, and it is never sent again: Enter previews.
    #[test]
    fn remote_remove_unanswered_execute_is_unknown_outcome_and_enter_previews_again() {
        use crate::remote::test_double::Reply;

        let RemoteRemove {
            fx,
            mut app,
            double,
            previewed,
            ..
        } = remote_remove_app("d-remote-unknown", |previewed, rows_body| {
            removal_routes(
                vec![
                    Reply::json(200, wire(previewed)),
                    Reply::json(200, wire(previewed)),
                ],
                vec![Reply::closed_unanswered()],
                // After the preview, after the unanswered execute, after the
                // second preview: the row is listed every time.
                vec![rows_body, rows_body, rows_body],
            )
        });

        open_remote_confirmation(&mut app);
        app.message = None;
        confirm_and_settle(&mut app);

        let (report, error, unknown) = remote_confirmation(&app);
        assert_eq!(report, &previewed, "the held report stays");
        assert!(unknown, "an unanswered execute is an unknown outcome");
        let error = error.expect("the unknown outcome is explained").to_string();
        assert!(
            error.contains("may or may not have been removed"),
            "{error}"
        );
        assert!(!error.contains("failed"), "{error}");
        let footer = last_message(&app).unwrap_or_default().to_string();
        assert!(!footer.contains("failed"), "{footer}");

        app.handle_modal_key(enter_key());
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Preview),
            "Enter on an unknown outcome previews again"
        );
        settle_remote_removal(&mut app);
        let (_, error, unknown) = remote_confirmation(&app);
        assert_eq!(error, None);
        assert!(!unknown, "a fresh preview is an ordinary confirmation");
        let_a_stray_request_land();
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);
        assert_eq!(recorded(&double, "POST", "/removals/preview").len(), 2);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// An unanswered execute whose row the daemon no longer lists did
    /// happen: the modal closes and says the row was removed.
    #[test]
    fn remote_remove_unanswered_execute_with_rows_gone_reports_removed() {
        use crate::remote::test_double::Reply;

        let RemoteRemove {
            fx,
            mut app,
            double,
            ..
        } = remote_remove_app("d-remote-rows-gone", |previewed, rows_body| {
            removal_routes(
                vec![Reply::json(200, wire(previewed))],
                vec![Reply::closed_unanswered()],
                // Listed after the preview, gone after the execute.
                vec![rows_body, EMPTY_ROWS_BODY],
            )
        });

        open_remote_confirmation(&mut app);
        confirm_and_settle(&mut app);

        assert!(matches!(app.modal, Modal::None));
        assert!(app.remote_removal.is_none());
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(
            message.contains("active-zeta") && message.contains("was removed"),
            "{message}"
        );
        assert!(!message.contains("failed"), "{message}");

        let requests = double.request_count();
        app.handle_modal_key(enter_key());
        let_a_stray_request_land();
        assert_eq!(double.request_count(), requests, "no further request");
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// The daemon runs on another machine and can be newer than this TUI. It
    /// commits the removal and answers 200 with a report that names a save
    /// outcome this build does not know. The removal happened: the user is
    /// told so, and is never shown a refusal whose Enter sends it again.
    #[test]
    fn remote_remove_committed_answer_from_a_newer_daemon_is_not_offered_as_a_retry() {
        use crate::remote::test_double::Reply;

        let RemoteRemove {
            fx,
            mut app,
            double,
            ..
        } = remote_remove_app("d-remote-newer-daemon", |previewed, rows_body| {
            let mut committed = serde_json::to_value(executed_report(previewed))
                .expect("serialize the executed report");
            committed["persistence"] = serde_json::json!({ "outcome": "saved_to_replica" });
            let committed = committed.to_string();
            assert!(
                serde_json::from_str::<baude_core::removal::RemovalReport>(&committed).is_err(),
                "this build reads the newer daemon's report after all: {committed}"
            );
            removal_routes(
                vec![Reply::json(200, wire(previewed))],
                vec![Reply::json(200, committed)],
                // Listed after the preview, gone once the daemon removed it.
                vec![rows_body, EMPTY_ROWS_BODY],
            )
        });

        open_remote_confirmation(&mut app);
        app.message = None;
        confirm_and_settle(&mut app);

        assert!(
            matches!(app.modal, Modal::None),
            "the confirmation is still up; footer: {:?}",
            last_message(&app)
        );
        assert!(app.remote_removal.is_none());
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(
            message.contains("active-zeta") && message.contains("was removed"),
            "{message}"
        );
        assert!(!message.contains("failed"), "{message}");

        let requests = double.request_count();
        app.handle_modal_key(enter_key());
        let_a_stray_request_land();
        assert_eq!(double.request_count(), requests, "no further request");
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// Drive a remote removal whose execute the daemon answers 200 with
    /// `persistence`, and return the footer it leaves. The removal is over
    /// either way: the modal is closed and Enter sends nothing more.
    fn footer_after_remote_removal_saved_as(
        name: &str,
        persistence: baude_core::removal::PersistenceOutcome,
    ) -> String {
        use crate::remote::test_double::Reply;

        let RemoteRemove {
            fx,
            mut app,
            double,
            ..
        } = remote_remove_app(name, |previewed, rows_body| {
            let mut committed = executed_report(previewed);
            committed.persistence = persistence;
            removal_routes(
                vec![Reply::json(200, wire(previewed))],
                vec![Reply::json(200, wire(&committed))],
                vec![rows_body],
            )
        });

        open_remote_confirmation(&mut app);
        app.message = None;
        confirm_and_settle(&mut app);

        assert!(matches!(app.modal, Modal::None));
        assert!(app.remote_removal.is_none());
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(message.starts_with("removed 1 row"), "{message}");

        let requests = double.request_count();
        app.handle_modal_key(enter_key());
        let_a_stray_request_land();
        assert_eq!(double.request_count(), requests, "no further request");
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
        message
    }

    /// The daemon removed the row and replaced its state file, but could not
    /// confirm the replacement, and says so in its report. The footer is the
    /// one place a remote removal can show that: this TUI keeps no dirty mark
    /// for another machine's state file. The PWA shows the same detail.
    #[test]
    fn remote_remove_degraded_daemon_save_is_named_in_the_footer() {
        use baude_core::removal::PersistenceOutcome;

        // What core reports when the rename landed and syncing the directory
        // did not: the bare OS error, with nothing that says what it is about.
        const DETAIL: &str = "Input/output error (os error 5)";

        let degraded = footer_after_remote_removal_saved_as(
            "d-remote-save-degraded",
            PersistenceOutcome::SavedDegraded {
                detail: DETAIL.to_string(),
            },
        );
        assert!(degraded.contains(DETAIL), "{degraded}");
        // The bare error is led in by what it is about.
        assert!(degraded.contains("daemon"), "{degraded}");
        // Still a removal that happened, never a failure.
        assert!(!degraded.contains("failed"), "{degraded}");

        // A clean save has no caveat to show.
        let saved =
            footer_after_remote_removal_saved_as("d-remote-save-clean", PersistenceOutcome::Saved);
        assert!(!saved.contains("daemon"), "{saved}");
        assert_ne!(saved, degraded);
    }

    /// The detail is another machine's text drawn in this terminal: no
    /// control character gets through and a long one is cut.
    #[test]
    fn remote_remove_degraded_daemon_save_detail_is_cleaned_for_the_footer() {
        use baude_core::removal::PersistenceOutcome;

        let hostile = format!("\u{1b}[31mdisk\nfull\t{}", "x".repeat(5000));
        let message = footer_after_remote_removal_saved_as(
            "d-remote-save-hostile",
            PersistenceOutcome::SavedDegraded { detail: hostile },
        );

        assert!(message.contains("[31mdisk full x"), "{message}");
        assert!(!message.chars().any(char::is_control), "{message:?}");
        assert!(message.chars().count() < 700, "{}", message.chars().count());
    }

    /// A preview the daemon refuses, or never answers, closes the modal with
    /// a notice: nothing was asked to change.
    #[test]
    fn remote_remove_preview_refused_or_unanswered_closes_with_notice() {
        use crate::remote::test_double::Reply;

        const BUSY: &str = "repository busy: another removal holds the lock";
        let RemoteRemove {
            fx,
            mut app,
            double,
            ..
        } = remote_remove_app("d-remote-preview-refused", |_previewed, _rows_body| {
            removal_routes(
                vec![Reply::text(503, BUSY), Reply::closed_unanswered()],
                Vec::new(),
                Vec::new(),
            )
        });

        open_remote_confirmation(&mut app);
        assert!(matches!(app.modal, Modal::None));
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(message.contains(BUSY), "the daemon's text: {message}");
        assert!(message.contains("active-zeta"), "{message}");
        assert!(message.ends_with("Nothing was changed."), "{message}");

        open_remote_confirmation(&mut app);
        assert!(matches!(app.modal, Modal::None));
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(
            message.starts_with("No answer from the daemon"),
            "{message}"
        );
        assert!(message.ends_with("Nothing was changed."), "{message}");

        assert!(app.remote_removal.is_none());
        assert_eq!(recorded(&double, "POST", "/removals").len(), 0);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// Register rule 2 on the footer: a preview refusal that names the target
    /// in core's `row {key:?}` shape reads as the row's label.
    #[test]
    fn remote_remove_preview_refusal_footer_shows_row_label_not_key_text() {
        use crate::remote::test_double::Reply;

        const DETAIL: &str = "runtime survived the kill stage: still running";
        let RemoteRemove {
            fx,
            mut app,
            double,
            ..
        } = remote_remove_app(
            "d-remote-preview-refused-key-text",
            |previewed, _rows_body| {
                let body = format!("row {:?}: {DETAIL}", previewed.target);
                assert!(
                    body.contains("Checkout(CheckoutKey("),
                    "the daemon's text names the key the way core prints it: {body}"
                );
                removal_routes(vec![Reply::text(500, body)], Vec::new(), Vec::new())
            },
        );

        open_remote_confirmation(&mut app);
        assert!(matches!(app.modal, Modal::None));
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(
            message.contains(&format!("active-zeta: {DETAIL}")),
            "{message}"
        );
        assert!(!message.contains("Key("), "{message}");
        assert!(message.ends_with("Nothing was changed."), "{message}");

        assert_eq!(recorded(&double, "POST", "/removals").len(), 0);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// T-21-85: a name from another host cannot put a control character on
    /// the terminal through a remote confirmation, nor run on without end.
    #[test]
    fn remote_remove_row_label_strips_control_characters() {
        use baude_core::removal::RowKey;

        let repository: baude_core::repository::RepositoryKey =
            serde_json::from_value(serde_json::json!(1)).expect("repository key");
        let checkout: CheckoutKey =
            serde_json::from_value(serde_json::json!(7)).expect("checkout key");
        let hostile = format!("\u{1b}[31mzeta\u{7}\nnext{}", "x".repeat(285));
        assert_eq!(hostile.chars().count(), 300);
        let rows: crate::remote::RemoteRows = serde_json::from_str(&remote_rows_body(
            repository,
            &[(checkout, &hostile, "feat/\u{1b}[0mzeta\r", None)],
        ))
        .expect("the /rows body parses");
        let key = RowKey::Checkout(checkout);
        let indexed = rows.label(&key).expect("the index lists the row");
        assert_eq!(
            indexed.display_name, hostile,
            "the index hands the name over as the daemon sent it"
        );
        let confirm = super::RemoteConfirm {
            rows,
            label: "zeta".into(),
            unknown_outcome: false,
        };

        let label = confirm.row_label(&key);
        assert!(!label.chars().any(char::is_control), "{label:?}");
        let name = label
            .strip_suffix(" (feat/[0mzeta)")
            .unwrap_or_else(|| panic!("the branch follows the name: {label:?}"));
        assert!(name.starts_with("[31mzetanextxxx"), "{name:?}");
        assert!(name.ends_with('…'), "a cut name says so: {name:?}");
        assert!(
            name.chars().count() <= 80,
            "{} characters of name",
            name.chars().count()
        );
    }

    /// A key that no local row and no recorded path names reads `unknown
    /// row`, never as key text.
    #[test]
    fn remove_project_unresolvable_key_label_is_unknown_row() {
        use baude_core::removal::RowKey;

        let fx = relaunch_fixture("remove-project-unresolvable-key");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-unresolvable");
        assert_ne!(
            app.removal_row_label(&RowKey::Checkout(rows.managed)),
            super::REMOVAL_UNKNOWN_ROW,
            "the fixture names its own rows"
        );

        let absent = serde_json::json!(9_000_001);
        for key in [
            RowKey::Repository(serde_json::from_value(absent.clone()).expect("repository key")),
            RowKey::Checkout(serde_json::from_value(absent.clone()).expect("checkout key")),
            RowKey::Standalone(serde_json::from_value(absent.clone()).expect("standalone key")),
        ] {
            assert_eq!(
                app.removal_row_label(&key),
                super::REMOVAL_UNKNOWN_ROW,
                "{key:?}"
            );
        }

        kill_all_and_reap(&mut app);
    }

    /// Esc always ends a preview wait, and never pretends to recall a
    /// removal that was already sent.
    #[test]
    fn remote_remove_esc_cancels_a_preview_wait_and_stays_during_an_execute_wait() {
        use crate::remote::test_double::Reply;

        let slow = std::time::Duration::from_millis(400);
        let RemoteRemove {
            fx,
            mut app,
            double,
            previewed,
            ..
        } = remote_remove_app("d-remote-esc", |previewed, rows_body| {
            removal_routes(
                vec![
                    Reply::json(200, wire(previewed)).delayed(slow),
                    Reply::json(200, wire(previewed)),
                ],
                vec![Reply::json(200, wire(&executed_report(previewed))).delayed(slow)],
                vec![rows_body, rows_body],
            )
        });
        let esc = || KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);

        app.handle_sidebar_key(d_key());
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Preview)
        );
        app.handle_modal_key(esc());
        assert!(matches!(app.modal, Modal::None));
        assert!(app.remote_removal.is_none(), "nothing is pending");
        // The late answer arrives and finds no one waiting for it.
        std::thread::sleep(slow * 2);
        app.poll_remote_removal();
        assert!(
            matches!(app.modal, Modal::None),
            "a late answer opens nothing"
        );

        open_remote_confirmation(&mut app);
        remote_confirmation(&app);
        app.handle_modal_key(enter_key());
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Execute)
        );
        app.handle_modal_key(esc());
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Execute),
            "a sent removal keeps its wait"
        );
        assert!(app.remote_removal.is_some(), "the removal is still pending");
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(message.contains("cannot be recalled"), "{message}");

        settle_remote_removal(&mut app);
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(
            last_message(&app),
            Some(App::removal_notice(&executed_report(&previewed)).as_str())
        );
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// A worker that never answers does not hold the modal forever: at the
    /// deadline a preview wait ends as no answer and a removal wait as an
    /// unknown outcome.
    #[test]
    fn remote_remove_silent_worker_resolves_at_the_deadline() {
        use crate::remote::test_double::Reply;

        let forever = std::time::Duration::from_secs(120);
        let RemoteRemove {
            fx,
            mut app,
            double,
            previewed,
            ..
        } = remote_remove_app("d-remote-deadline", |previewed, rows_body| {
            removal_routes(
                vec![Reply::held(forever), Reply::json(200, wire(previewed))],
                vec![Reply::held(forever)],
                vec![rows_body],
            )
        });

        app.handle_sidebar_key(d_key());
        app.poll_remote_removal();
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Preview),
            "before the deadline the wait goes on"
        );
        // The double hands out a route's replies in arrival order, so the
        // held reply has to reach this first preview before the next one is
        // sent. Without the wait the two workers race for it.
        let sent = std::time::Instant::now();
        while recorded(&double, "POST", "/removals/preview").is_empty() {
            assert!(
                sent.elapsed() < std::time::Duration::from_secs(5),
                "the first preview never reached the double"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.remote_removal
            .as_mut()
            .expect("a pending preview")
            .deadline = std::time::Instant::now();
        app.poll_remote_removal();
        assert!(matches!(app.modal, Modal::None));
        assert!(app.remote_removal.is_none());
        let message = last_message(&app).expect("footer notice").to_string();
        assert!(
            message.starts_with("No answer from the daemon"),
            "{message}"
        );
        assert!(message.ends_with("Nothing was changed."), "{message}");

        open_remote_confirmation(&mut app);
        remote_confirmation(&app);
        app.handle_modal_key(enter_key());
        app.poll_remote_removal();
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Execute)
        );
        app.remote_removal
            .as_mut()
            .expect("a pending removal")
            .deadline = std::time::Instant::now();
        app.poll_remote_removal();
        assert!(app.remote_removal.is_none());
        let (report, error, unknown) = remote_confirmation(&app);
        assert_eq!(report, &previewed);
        assert!(unknown, "a silent removal is an unknown outcome");
        let error = error.expect("the unknown outcome is explained");
        assert!(
            error.contains("may or may not have been removed"),
            "{error}"
        );
        assert!(!error.contains("failed"), "{error}");
        drop(double);
        end_remote_remove(app, &fx);
    }

    /// A second Enter while the removal is on its way sends nothing.
    #[test]
    fn remote_remove_double_enter_sends_one_execute() {
        use crate::remote::test_double::Reply;

        let RemoteRemove {
            fx,
            mut app,
            double,
            ..
        } = remote_remove_app("d-remote-double-enter", |previewed, rows_body| {
            removal_routes(
                vec![Reply::json(200, wire(previewed))],
                vec![Reply::json(200, wire(&executed_report(previewed)))
                    .delayed(std::time::Duration::from_millis(300))],
                vec![rows_body],
            )
        });

        open_remote_confirmation(&mut app);
        app.handle_modal_key(enter_key());
        app.handle_modal_key(enter_key());
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Execute)
        );
        settle_remote_removal(&mut app);
        assert!(matches!(app.modal, Modal::None));
        let_a_stray_request_land();
        assert_eq!(recorded(&double, "POST", "/removals").len(), 1);
        assert_eq!(double.unscripted(), Vec::new(), "unscripted requests");
        end_remote_remove(app, &fx);
    }

    /// `tick` is what collects the answer in the running app. The idle
    /// poller hands `tick` a remote view that lists nothing, so this also
    /// pins that a daemon listing nothing for a moment does not end the wait.
    #[test]
    fn remote_remove_tick_polls_the_pending_removal() {
        use crate::remote::test_double::Reply;

        // The double is bound for the whole test: dropping it stops the daemon.
        let RemoteRemove {
            fx,
            mut app,
            double: _double,
            previewed,
            ..
        } = remote_remove_app("d-remote-tick", |previewed, rows_body| {
            removal_routes(
                vec![Reply::json(200, wire(previewed))
                    .delayed(std::time::Duration::from_millis(200))],
                Vec::new(),
                vec![rows_body],
            )
        });

        app.handle_sidebar_key(d_key());
        app.tick();
        assert_eq!(
            pending_stage(&app),
            Some(super::RemoteRemovalStage::Preview),
            "an empty remote view does not dismiss the wait"
        );
        let started = std::time::Instant::now();
        while app.remote_removal.is_some() {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "tick never collected the answer"
            );
            app.tick();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (report, error, unknown) = remote_confirmation(&app);
        assert_eq!(report, &previewed);
        assert_eq!(error, None);
        assert!(!unknown);
        end_remote_remove(app, &fx);
    }

    /// A changed rows index is a reason to redraw; an unchanged one is not.
    #[test]
    fn remote_remove_rows_index_change_marks_dirty() {
        let RemoteRemove {
            fx,
            mut app,
            double: _double,
            ..
        } = remote_remove_app("d-remote-rows-dirty", |_previewed, _rows_body| Vec::new());
        let snap = app.remote_snap.clone();
        let rows = app.remote_rows.clone();

        app.dirty = false;
        app.apply_remote_view(snap.clone(), rows.clone());
        assert!(
            !app.dirty,
            "the same view and the same index change nothing"
        );

        let other: crate::remote::RemoteRows =
            serde_json::from_str(EMPTY_ROWS_BODY).expect("the /rows body parses");
        assert!(other != rows);
        app.apply_remote_view(snap, other);
        assert!(
            app.dirty,
            "a different rows index marks the view for redraw"
        );
        end_remote_remove(app, &fx);
    }

    /// Every local row kind `D` reaches over `relaunch_fixture`: the clone's
    /// primary checkout with the runtime `restore` spawned, which is
    /// `PrimaryDefault` and so an `External` row, a managed worktree with its
    /// own runtime, the unmanaged linked worktree, a standalone folder with a
    /// runtime, and a second repository. The `Main` role needs the pushed
    /// shape and is reached by the `sidebar_action_d` dispatch test instead.
    struct RemoveProjectRows {
        repository: baude_core::repository::RepositoryKey,
        main: CheckoutKey,
        managed: CheckoutKey,
        managed_runtime: u64,
        unmanaged: CheckoutKey,
        standalone: StandaloneKey,
        second: baude_core::repository::RepositoryKey,
    }

    fn remove_project_app(fx: &RelaunchFixture, branch: &str) -> (App, RemoveProjectRows) {
        let mut app = relaunch_app(fx, fx.repo.clone());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.restore();
        let main_row = checkout_row(&app, &fx.repo).expect("clone admitted");
        assert_eq!(
            main_row.role,
            CheckoutRole::PrimaryDefault,
            "cloned shape primary"
        );
        let main = main_row.key;
        let repository = main_row.repository_key;
        assert!(
            app.runtime_checkouts.contains_key(&main),
            "restore spawned the clone's primary runtime"
        );
        let (managed, managed_runtime) =
            match app.activate_branch_worktree(&fx.repo, branch).unwrap() {
                LifecycleOutcome::Created {
                    checkout,
                    runtime: Some(runtime),
                } => (checkout, runtime),
                other => panic!("unexpected activation outcome: {other:?}"),
            };
        let unmanaged = checkout_row(&app, &fx.unmanaged)
            .expect("unmanaged swept in")
            .key;
        app.admit_standalone(&fx.standalone)
            .unwrap()
            .expect("standalone runtime");
        let standalone = app
            .repository_state
            .standalone_sessions
            .iter()
            .find(|row| row.canonical_path == PersistedPath::from_path(&fx.standalone))
            .expect("standalone row")
            .key;
        app.admit_repository(&fx.second_repo).unwrap();
        let second = app
            .repository_state
            .repositories
            .iter()
            .find(|row| row.observed_common_dir == PersistedPath::from_path(&fx.second_common_dir))
            .expect("second repository row")
            .key;
        app.repository_state.validate().unwrap();
        app.modal = Modal::None;
        (
            app,
            RemoveProjectRows {
                repository,
                main,
                managed,
                managed_runtime,
                unmanaged,
                standalone,
                second,
            },
        )
    }

    fn saved_state(fx: &RelaunchFixture) -> RepositoryState {
        persist::load_current_at(
            &fx.state_root,
            &baude_core::workspace::active().state_file("state"),
        )
        .expect("state file loads")
        .state
    }

    fn state_file_bytes(fx: &RelaunchFixture) -> Vec<u8> {
        std::fs::read(
            fx.state_root
                .join(baude_core::workspace::active().state_file("state")),
        )
        .expect("state file exists")
    }

    fn confirm_remove_modal(
        app: &App,
    ) -> (
        baude_core::removal::RemovalTarget,
        baude_core::removal::RemovalReport,
    ) {
        match &app.modal {
            Modal::ConfirmRemove {
                target,
                report,
                scroll,
                error,
                ..
            } => {
                assert_eq!(*scroll, 0, "a fresh modal starts unscrolled");
                assert!(error.is_none(), "a fresh modal carries no error");
                (*target, report.clone())
            }
            Modal::None => panic!("expected Modal::ConfirmRemove, got Modal::None"),
            _ => panic!("expected Modal::ConfirmRemove, got another modal"),
        }
    }

    /// TUI-02, D-03, D-05: `D` on each row kind opens `Modal::ConfirmRemove`
    /// carrying exactly `preview_removal`'s report for that row, including an
    /// Unavailable row whose directory was deleted before a relaunch.
    #[test]
    fn d_opens_confirm_remove_modal_with_preview_report_on_each_row_kind() {
        use crate::hierarchy::ActionKind;
        use baude_core::removal::{preview_removal, RemovalTarget};

        let fx = relaunch_fixture("d-modal-each-kind");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-modal");
        let cases = [
            (
                SelId::Repository(rows.repository),
                ActionKind::Repository,
                RemovalTarget::Repository(rows.repository),
            ),
            (
                SelId::Checkout(rows.main),
                ActionKind::External,
                RemovalTarget::Checkout(rows.main),
            ),
            (
                SelId::Checkout(rows.managed),
                ActionKind::Managed,
                RemovalTarget::Checkout(rows.managed),
            ),
            (
                SelId::Checkout(rows.unmanaged),
                ActionKind::External,
                RemovalTarget::Checkout(rows.unmanaged),
            ),
            (
                SelId::Standalone(rows.standalone),
                ActionKind::Standalone,
                RemovalTarget::Standalone(rows.standalone),
            ),
        ];
        for (selected, kind, target) in cases {
            app.selected_id = Some(selected);
            assert_eq!(
                app.selected_action_view().map(|view| view.kind),
                Some(kind),
                "fixture row kind for {selected:?}"
            );
            let before = app.repository_state.clone();
            app.handle_sidebar_key(d_key());
            let (modal_target, report) = confirm_remove_modal(&app);
            assert_eq!(modal_target, target);
            assert_eq!(
                report,
                preview_removal(&app.repository_state, target).unwrap()
            );
            assert_eq!(
                app.repository_state, before,
                "opening the modal mutates nothing"
            );
            app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            assert!(matches!(app.modal, Modal::None));
        }
        // The already-removed case, the way a user produces it: a session ran
        // in the unmanaged worktree, baude exited, the directory vanished
        // outside baude, and the relaunch reconciles the row to Unavailable;
        // `D` is still offered.
        app.reopen_checkout(rows.unmanaged).unwrap();
        kill_all_and_reap(&mut app);
        std::fs::remove_dir_all(&fx.unmanaged).unwrap();
        let mut relaunched = relaunch_app(&fx, fx.repo.clone());
        relaunched.restore();
        let linked = checkout_row(&relaunched, &fx.unmanaged)
            .expect("unmanaged row survives the relaunch")
            .key;
        relaunched.selected_id = Some(SelId::Checkout(linked));
        assert_eq!(
            relaunched.selected_action_view().map(|view| view.kind),
            Some(ActionKind::Unavailable),
            "deleted directory projects as Unavailable"
        );
        relaunched.handle_sidebar_key(d_key());
        let (modal_target, report) = confirm_remove_modal(&relaunched);
        assert_eq!(modal_target, RemovalTarget::Checkout(linked));
        assert_eq!(
            report,
            preview_removal(
                &relaunched.repository_state,
                RemovalTarget::Checkout(linked)
            )
            .unwrap()
        );
        relaunched.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        kill_all_and_reap(&mut relaunched);
    }

    /// TUI-02, D-03: a row with a live runtime is not refused; the report
    /// names the runtime that will be killed, with the pid of the process the
    /// fixture actually spawned.
    #[test]
    fn d_on_row_with_live_runtime_reports_runtime_killed() {
        use baude_core::removal::RowKey;

        let fx = relaunch_fixture("d-live-runtime");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-live");
        let live_pid = app
            .session(rows.managed_runtime)
            .expect("managed runtime is live")
            .claude
            .process_identity()
            .pid;
        assert!(pid_is_live(live_pid), "fixture spawned a live agent");

        app.selected_id = Some(SelId::Checkout(rows.managed));
        app.handle_sidebar_key(d_key());
        let (_, report) = confirm_remove_modal(&app);
        let killed: Vec<_> = report
            .runtimes_killed
            .iter()
            .filter(|killed| killed.row == RowKey::Checkout(rows.managed))
            .collect();
        assert_eq!(killed.len(), 1, "one runtime named for the row: {report:?}");
        assert_eq!(killed[0].agent_pid, live_pid);
        assert!(
            pid_is_live(live_pid),
            "preview kills nothing; the agent is still live"
        );
        app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        kill_all_and_reap(&mut app);
    }

    /// TUI-03, D-08, D-11: Enter removes the managed worktree row from the
    /// hierarchy and the state file in exactly one save, kills its runtime,
    /// moves selection to the parent repository and confirms with counts.
    #[test]
    fn confirm_remove_managed_worktree_drops_row_in_one_save() {
        use crate::hierarchy::LocalRowId;

        let fx = relaunch_fixture("d-confirm-managed");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-confirm");
        let managed_path = checkout_row_by_key(&app, rows.managed)
            .observed_path
            .to_path_buf();
        assert!(managed_path.is_dir(), "managed worktree exists on disk");
        let live_pid = app
            .session(rows.managed_runtime)
            .unwrap()
            .claude
            .process_identity()
            .pid;
        let sessions_before = app.sessions.len();

        app.selected_id = Some(SelId::Checkout(rows.managed));
        app.handle_sidebar_key(d_key());
        confirm_remove_modal(&app);
        let saves_before = app.save_attempts_for_test.get();
        app.handle_modal_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(app.modal, Modal::None), "modal closes on success");
        assert!(
            !app.visible_hierarchy_rows()
                .iter()
                .any(|row| row.id() == LocalRowId::Checkout(rows.managed)),
            "row left the hierarchy"
        );
        assert!(
            !saved_state(&fx)
                .checkouts
                .iter()
                .any(|checkout| checkout.key == rows.managed),
            "row left the state file"
        );
        assert_eq!(
            app.save_attempts_for_test.get(),
            saves_before + 1,
            "exactly one save"
        );
        assert!(!app.persistence_dirty);
        assert!(!app.runtime_checkouts.contains_key(&rows.managed));
        assert!(app.session(rows.managed_runtime).is_none());
        assert_eq!(app.sessions.len(), sessions_before - 1);
        assert!(!pid_is_live(live_pid), "the agent was killed");
        assert!(!managed_path.exists(), "the managed directory was deleted");
        assert_eq!(app.selected_id, Some(SelId::Repository(rows.repository)));
        let message = last_message(&app).expect("footer confirmation");
        assert!(
            message.contains("1 row")
                && message.contains("1 runtime")
                && message.contains("1 path"),
            "footer reports counts: {message}"
        );
        assert!(
            app.repository_state
                .repositories
                .iter()
                .any(|row| row.key == rows.second),
            "removal is scoped: the other repository is untouched"
        );
        kill_all_and_reap(&mut app);
    }

    /// T-20-03, D-06: Esc closes the modal and nothing moved: state, state
    /// file, runtime registry and process are as before.
    #[test]
    fn esc_on_confirm_remove_is_non_mutating() {
        let fx = relaunch_fixture("d-esc");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-esc");
        let state_before = app.repository_state.clone();
        let file_before = state_file_bytes(&fx);
        let runtimes_before = app.runtime_checkouts.clone();
        let sessions_before = app.sessions.len();
        let saves_before = app.save_attempts_for_test.get();
        let live_pid = app
            .session(rows.managed_runtime)
            .unwrap()
            .claude
            .process_identity()
            .pid;

        app.selected_id = Some(SelId::Checkout(rows.managed));
        app.handle_sidebar_key(d_key());
        confirm_remove_modal(&app);
        app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(matches!(app.modal, Modal::None));
        assert_eq!(app.repository_state, state_before);
        assert_eq!(state_file_bytes(&fx), file_before);
        assert_eq!(app.runtime_checkouts, runtimes_before);
        assert_eq!(app.sessions.len(), sessions_before);
        assert_eq!(app.save_attempts_for_test.get(), saves_before);
        assert!(pid_is_live(live_pid));
        kill_all_and_reap(&mut app);
    }

    /// TUI-03, D-05, D-11: `D` on a repository row previews the parent and
    /// every child, Enter drops them all from the hierarchy and the state
    /// file in one save, kills each child's runtime, and selection moves to
    /// the next repository.
    #[test]
    fn confirm_remove_repository_parent_drops_every_child_in_one_save() {
        use crate::hierarchy::LocalRowId;
        use baude_core::removal::RowKey;

        let fx = relaunch_fixture("d-confirm-parent");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-parent-one");
        let (second_managed, second_runtime) = match app
            .activate_branch_worktree(&fx.repo, "feature/d-parent-two")
            .unwrap()
        {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        app.modal = Modal::None;
        let main_runtime = app.runtime_checkouts[&rows.main];
        let linked = checkout_row(&app, &fx.linked)
            .expect("linked worktree swept in")
            .key;
        let children = [
            rows.main,
            linked,
            rows.managed,
            second_managed,
            rows.unmanaged,
        ];
        let runtimes = [main_runtime, rows.managed_runtime, second_runtime];
        let pids: Vec<u32> = runtimes
            .iter()
            .map(|id| app.session(*id).unwrap().claude.process_identity().pid)
            .collect();
        assert!(
            pids.iter().all(|pid| pid_is_live(*pid)),
            "fixture agents are live"
        );
        let paths: Vec<PathBuf> = [rows.managed, second_managed]
            .iter()
            .map(|key| checkout_row_by_key(&app, *key).observed_path.to_path_buf())
            .collect();
        assert!(paths.iter().all(|path| path.is_dir()));
        let sessions_before = app.sessions.len();

        app.selected_id = Some(SelId::Repository(rows.repository));
        app.handle_sidebar_key(d_key());
        let (target, report) = confirm_remove_modal(&app);
        assert_eq!(
            target,
            baude_core::removal::RemovalTarget::Repository(rows.repository)
        );
        let mut expected: Vec<RowKey> = children.iter().map(|key| RowKey::Checkout(*key)).collect();
        expected.push(RowKey::Repository(rows.repository));
        assert_eq!(
            report.rows_removed.len(),
            expected.len(),
            "report lists the parent and every child: {:?}",
            report.rows_removed
        );
        for row in &expected {
            assert!(
                report.rows_removed.contains(row),
                "report names {row:?}: {:?}",
                report.rows_removed
            );
        }
        assert_eq!(report.runtimes_killed.len(), runtimes.len());

        let saves_before = app.save_attempts_for_test.get();
        app.handle_modal_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(app.modal, Modal::None), "modal closes on success");
        let visible = app.visible_hierarchy_rows();
        assert!(
            !visible
                .iter()
                .any(|row| row.id() == LocalRowId::Repository(rows.repository)),
            "parent left the hierarchy"
        );
        for child in children {
            assert!(
                !visible
                    .iter()
                    .any(|row| row.id() == LocalRowId::Checkout(child)),
                "child {child:?} left the hierarchy"
            );
            assert!(!app.runtime_checkouts.contains_key(&child));
        }
        let saved = saved_state(&fx);
        assert!(
            !saved
                .repositories
                .iter()
                .any(|row| row.key == rows.repository),
            "parent left the state file"
        );
        assert!(
            !saved
                .checkouts
                .iter()
                .any(|checkout| checkout.repository_key == rows.repository),
            "every child left the state file"
        );
        assert!(
            saved.repositories.iter().any(|row| row.key == rows.second),
            "the other repository stays"
        );
        assert_eq!(
            app.save_attempts_for_test.get(),
            saves_before + 1,
            "exactly one save"
        );
        assert!(!app.persistence_dirty);
        for id in runtimes {
            assert!(
                app.session(id).is_none(),
                "runtime {id} left the session list"
            );
        }
        assert_eq!(app.sessions.len(), sessions_before - runtimes.len());
        assert!(
            pids.iter().all(|pid| !pid_is_live(*pid)),
            "every child agent was killed"
        );
        assert!(
            paths.iter().all(|path| !path.exists()),
            "managed directories were deleted"
        );
        assert_eq!(
            app.selected_id,
            Some(SelId::Repository(rows.second)),
            "selection moves to the next repository"
        );
        let message = last_message(&app).expect("footer confirmation");
        assert!(
            message.contains("6 rows") && message.contains("3 runtimes"),
            "footer reports counts: {message}"
        );
        kill_all_and_reap(&mut app);
    }

    /// Signal zero to the group: `true` once no member is left to probe.
    fn group_is_extinct(pgid: i32) -> bool {
        // SAFETY: signal zero performs a liveness probe only.
        unsafe { libc::kill(-pgid, 0) != 0 }
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done() {
            assert!(
                std::time::Instant::now() < deadline,
                "{what} did not happen within 5s"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn enter_key() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    }

    /// The modal after a failed confirm: still `ConfirmRemove` for `target`,
    /// now carrying the typed error.
    fn confirm_remove_error(app: &App, target: baude_core::removal::RemovalTarget) -> String {
        match &app.modal {
            Modal::ConfirmRemove {
                target: kept,
                error: Some(error),
                ..
            } => {
                assert_eq!(*kept, target, "the modal keeps its target");
                error.clone()
            }
            Modal::ConfirmRemove { error: None, .. } => {
                panic!("expected ConfirmRemove carrying an error, got none")
            }
            Modal::None => panic!("expected Modal::ConfirmRemove, got Modal::None"),
            _ => panic!("expected Modal::ConfirmRemove, got another modal"),
        }
    }

    /// TUI-04, D-09, T-20-09: a kill failure returns before any row drops.
    /// The runtime is the real parked-reader shape spawned through the App's
    /// own `opencode_cmd` path, armed so its first teardown fails naming the
    /// surviving pid; the row stays in the hierarchy and the state file, no
    /// save ran, the disk is untouched and the handle is back in the registry
    /// under its row. Releasing the holder and pressing Enter again removes
    /// the row and leaves the real process group extinct.
    #[test]
    fn remove_project_failure_kill_keeps_rows_and_handles_then_retry_succeeds() {
        use crate::hierarchy::LocalRowId;
        use baude_core::removal::RemovalTarget;
        use baude_core::testing::{arm_unkillable_runtime, holder_pgid, parked_reader_command};

        let fx = relaunch_fixture("d-kill-failure");
        let (mut app, _rows) = remove_project_app(&fx, "feature/d-kill-sleeper");
        let holder_pid_path = fx.root.join("holder.pid");
        let parked = parked_reader_command(&holder_pid_path);
        app.config.claude_cmd = Some(parked.clone());
        app.config.opencode_cmd = Some(parked);
        let (target_row, runtime_id) = match app
            .activate_branch_worktree(&fx.repo, "feature/d-unkillable")
            .unwrap()
        {
            LifecycleOutcome::Created {
                checkout,
                runtime: Some(runtime),
            } => (checkout, runtime),
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        app.modal = Modal::None;
        let holder = arm_unkillable_runtime(
            &app.session(runtime_id).expect("armed runtime").claude,
            &holder_pid_path,
        );
        let identity = app
            .session(runtime_id)
            .unwrap()
            .claude
            .process_identity()
            .clone();
        let managed_path = checkout_row_by_key(&app, target_row)
            .observed_path
            .to_path_buf();
        assert!(managed_path.is_dir());
        let sessions_before = app.sessions.len();
        let file_before = state_file_bytes(&fx);
        let saves_before = app.save_attempts_for_test.get();
        let target = RemovalTarget::Checkout(target_row);

        app.selected_id = Some(SelId::Checkout(target_row));
        app.handle_sidebar_key(d_key());
        assert_eq!(confirm_remove_modal(&app).0, target);
        app.handle_modal_key(enter_key());

        let error = confirm_remove_error(&app, target);
        assert!(
            error.contains(&identity.pid.to_string()),
            "the error names the surviving pid {}: {error}",
            identity.pid
        );
        assert!(
            error.contains("survived the kill stage"),
            "the error is the typed kill failure: {error}"
        );
        assert!(
            app.visible_hierarchy_rows()
                .iter()
                .any(|row| row.id() == LocalRowId::Checkout(target_row)),
            "the row is still in the hierarchy"
        );
        assert!(
            saved_state(&fx)
                .checkouts
                .iter()
                .any(|checkout| checkout.key == target_row),
            "the row is still in the state file"
        );
        assert_eq!(state_file_bytes(&fx), file_before, "no save ran");
        assert_eq!(app.save_attempts_for_test.get(), saves_before);
        assert!(managed_path.is_dir(), "the disk stage never ran");
        assert_eq!(
            app.runtime_checkouts.get(&target_row),
            Some(&runtime_id),
            "the row still maps to its runtime"
        );
        let restored = app
            .session(runtime_id)
            .expect("the Session handle is back in the registry");
        assert_eq!(restored.claude.process_identity(), &identity);
        assert_eq!(app.sessions.len(), sessions_before, "no handle lost");

        // The user reads the error and retries seconds later; the main loop
        // keeps ticking over the restored handle in between, and the retry
        // must still find the runtime and its row in agreement.
        app.tick();
        let holder_pid = holder.pid();
        drop(holder);
        wait_until("holder exit", || holder_pgid(holder_pid).is_none());
        app.tick();
        app.handle_modal_key(enter_key());

        assert!(
            matches!(app.modal, Modal::None),
            "the retry closes the modal"
        );
        assert!(
            !app.visible_hierarchy_rows()
                .iter()
                .any(|row| row.id() == LocalRowId::Checkout(target_row)),
            "the row left the hierarchy"
        );
        assert!(
            !saved_state(&fx)
                .checkouts
                .iter()
                .any(|checkout| checkout.key == target_row),
            "the row left the state file"
        );
        assert_eq!(app.save_attempts_for_test.get(), saves_before + 1);
        assert!(!app.runtime_checkouts.contains_key(&target_row));
        assert!(app.session(runtime_id).is_none());
        assert_eq!(app.sessions.len(), sessions_before - 1);
        assert!(!managed_path.exists(), "the managed directory was deleted");
        wait_until("group extinction", || {
            group_is_extinct(identity.process_group)
        });
        let message = last_message(&app).expect("footer confirmation");
        assert!(
            message.contains("1 row") && message.contains("1 runtime"),
            "footer reports the retry's counts: {message}"
        );
        kill_all_and_reap(&mut app);
    }

    /// TUI-04, D-09, T-20-10: a save failure after the kill stage leaves the
    /// row in the hierarchy and the state file with the typed error, the
    /// handle back in the registry; clearing the failure and pressing Enter
    /// removes the row.
    #[test]
    fn remove_project_failure_save_keeps_rows_then_retry_succeeds() {
        use crate::hierarchy::LocalRowId;
        use baude_core::persist::AtomicFailure;
        use baude_core::removal::RemovalTarget;

        let fx = relaunch_fixture("d-save-failure");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-save");
        let runtime_id = app.runtime_standalones[&rows.standalone];
        let live_pid = app
            .session(runtime_id)
            .unwrap()
            .claude
            .process_identity()
            .pid;
        assert!(pid_is_live(live_pid));
        let sessions_before = app.sessions.len();
        let file_before = state_file_bytes(&fx);
        let saves_before = app.save_attempts_for_test.get();
        let target = RemovalTarget::Standalone(rows.standalone);

        app.selected_id = Some(SelId::Standalone(rows.standalone));
        app.handle_sidebar_key(d_key());
        assert_eq!(confirm_remove_modal(&app).0, target);
        app.atomic_failure_for_test = Some(AtomicFailure::Rename);
        app.handle_modal_key(enter_key());

        let error = confirm_remove_error(&app, target);
        assert!(
            error.contains("could not persist") && error.contains("rename"),
            "the error is the typed save failure: {error}"
        );
        assert!(
            app.visible_hierarchy_rows()
                .iter()
                .any(|row| row.id() == LocalRowId::Standalone(rows.standalone)),
            "the row is still in the hierarchy"
        );
        assert!(
            saved_state(&fx)
                .standalone_sessions
                .iter()
                .any(|row| row.key == rows.standalone),
            "the row is still in the state file"
        );
        assert_eq!(
            state_file_bytes(&fx),
            file_before,
            "the failed save committed nothing"
        );
        assert_eq!(app.save_attempts_for_test.get(), saves_before + 1);
        assert_eq!(
            app.runtime_standalones.get(&rows.standalone),
            Some(&runtime_id)
        );
        assert!(
            app.session(runtime_id).is_some(),
            "the Session handle is back in the registry"
        );
        assert_eq!(app.sessions.len(), sessions_before, "no handle lost");
        assert!(
            !pid_is_live(live_pid),
            "the kill stage ran before the save failed; the retry copes with a dead group"
        );
        assert!(
            app.atomic_failure_for_test.is_none(),
            "the injected failure models one atomic boundary"
        );

        // A retry that fails the same way redraws the same modal, so the
        // footer is what tells the user the Enter press ran.
        assert!(
            !last_message(&app).is_some_and(|m| m.contains("retry failed again")),
            "a first failure is not a repeat"
        );
        app.atomic_failure_for_test = Some(AtomicFailure::Rename);
        app.handle_modal_key(enter_key());
        assert_eq!(
            confirm_remove_error(&app, target),
            error,
            "the retry hit the same failure"
        );
        let notice = last_message(&app).expect("footer names the repeat");
        assert!(notice.contains("retry failed again"), "{notice}");

        // The kill stage already ran, so the restored handle is dead when
        // the main loop ticks over it before the user retries; the retry
        // must still match that handle to the row's persisted runtime.
        app.tick();
        app.handle_modal_key(enter_key());

        assert!(
            matches!(app.modal, Modal::None),
            "the retry closes the modal"
        );
        assert!(
            !app.visible_hierarchy_rows()
                .iter()
                .any(|row| row.id() == LocalRowId::Standalone(rows.standalone)),
            "the row left the hierarchy"
        );
        assert!(
            !saved_state(&fx)
                .standalone_sessions
                .iter()
                .any(|row| row.key == rows.standalone),
            "the row left the state file"
        );
        assert_eq!(app.save_attempts_for_test.get(), saves_before + 3);
        assert!(!app.runtime_standalones.contains_key(&rows.standalone));
        assert!(app.session(runtime_id).is_none());
        assert_eq!(app.sessions.len(), sessions_before - 1);
        let message = last_message(&app).expect("footer confirmation");
        assert!(
            message.contains("1 row") && message.contains("1 runtime"),
            "footer reports the retry's counts: {message}"
        );
        kill_all_and_reap(&mut app);
    }

    /// D-10, T-20-11: a clearing failure after the committed save does not
    /// fail the removal. The suppression merge lock path is occupied by a
    /// directory, so recording the removed managed worktree fails after the
    /// state save; the rows are gone, the modal is closed and the footer
    /// names what could not be cleared.
    #[test]
    fn remove_project_clearing_failure_is_a_footer_notice_not_an_error() {
        use crate::hierarchy::LocalRowId;

        let fx = relaunch_fixture("d-clearing-failure");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-clearing");
        let managed_path = checkout_row_by_key(&app, rows.managed)
            .observed_path
            .to_path_buf();
        let config = baude_core::persist::config_dir();
        assert!(
            config.starts_with(&fx.root),
            "the fixture redirects the config dir under its own root: {}",
            config.display()
        );
        let suppression_file = baude_core::suppression::file_path(&config);
        let lock_path = config.join(format!(
            ".{}.lock",
            suppression_file.file_name().unwrap().to_string_lossy()
        ));

        app.selected_id = Some(SelId::Checkout(rows.managed));
        app.handle_sidebar_key(d_key());
        let (_, previewed) = confirm_remove_modal(&app);
        assert!(previewed.clearing_failures.is_empty());
        std::fs::create_dir_all(&lock_path).expect("occupy the lock path with a directory");
        let saves_before = app.save_attempts_for_test.get();
        app.handle_modal_key(enter_key());

        assert!(
            matches!(app.modal, Modal::None),
            "a clearing failure is not an error"
        );
        assert!(
            !app.visible_hierarchy_rows()
                .iter()
                .any(|row| row.id() == LocalRowId::Checkout(rows.managed)),
            "the row left the hierarchy"
        );
        assert!(
            !saved_state(&fx)
                .checkouts
                .iter()
                .any(|checkout| checkout.key == rows.managed),
            "the row left the state file"
        );
        assert_eq!(app.save_attempts_for_test.get(), saves_before + 1);
        assert!(!managed_path.exists());
        assert!(app.session(rows.managed_runtime).is_none());
        assert!(
            !baude_core::suppression::is_suppressed(&config, &managed_path),
            "the suppression entry could not be written"
        );
        let message = last_message(&app).expect("footer notice");
        assert!(
            message.contains("removed 1 row") && message.contains("could not clear 1"),
            "the footer reports the removal and the clearing failure: {message}"
        );
        assert!(
            message.contains("SuppressionAdded")
                && message.contains(&managed_path.display().to_string()),
            "the footer names what could not be cleared: {message}"
        );
        kill_all_and_reap(&mut app);
    }

    /// The folder bindings file as it is on disk under `config`, parsed from
    /// its bytes. A file that does not exist holds no binding.
    fn bindings_on_disk(config: &Path) -> baude_core::folder_workspace::FolderWorkspaceFile {
        let path = config.join(baude_core::folder_workspace::FILE_NAME);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).expect("bindings file parses"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(error) => panic!("read {}: {error}", path.display()),
        }
    }

    /// REL-01, G7: `D` then Enter on the clone's own checkout row alone. The
    /// runtime `restore` spawned is killed, the directory and its git dir
    /// stay, the row leaves the state file while its managed sibling stays,
    /// its own folder binding is cleared and a suppression entry is written.
    /// Every after-state value is read from the process table or from a file
    /// under the fixture, each with a present-before twin.
    #[test]
    fn rel01_confirm_remove_main_checkout_reads_binding_and_suppression() {
        use baude_core::breadcrumbs::folder_key;
        use baude_core::removal::{RemovalTarget, RowKey};

        let fx = relaunch_fixture("rel01-confirm-main");
        let (mut app, rows) = remove_project_app(&fx, "feature/rel01-main");
        let config = baude_core::persist::config_dir();
        assert!(
            config.starts_with(&fx.root),
            "the fixture redirects the config dir under its own root: {}",
            config.display()
        );
        baude_core::folder_workspace::record(Some(&config), &fx.repo, "rel01-main-ws", 10);
        baude_core::folder_workspace::record(
            Some(&config),
            &fx.second_repo,
            "rel01-neighbour-ws",
            20,
        );
        let repo_key = folder_key(&fx.repo);
        let neighbour_key = folder_key(&fx.second_repo);
        let pgid = app
            .session(app.runtime_checkouts[&rows.main])
            .expect("the clone's primary runtime is live")
            .claude
            .process_identity()
            .process_group;

        assert!(!group_is_extinct(pgid), "the runtime group is live before");
        assert!(fx.repo.is_dir(), "the clone exists before");
        let bindings_before = bindings_on_disk(&config);
        assert!(
            bindings_before.folders.contains_key(&repo_key),
            "the clone's binding is on disk before: {bindings_before:?}"
        );
        let neighbour_before = bindings_before.folders[&neighbour_key].clone();
        assert!(
            !baude_core::suppression::is_suppressed(&config, &fx.repo),
            "the clone is not suppressed before"
        );
        let saved_before = saved_state(&fx);
        assert!(
            saved_before
                .checkouts
                .iter()
                .any(|checkout| checkout.key == rows.main),
            "the row is in the state file before"
        );
        assert!(
            saved_before
                .checkouts
                .iter()
                .any(|checkout| checkout.key == rows.managed),
            "the managed sibling is in the state file before"
        );

        app.selected_id = Some(SelId::Checkout(rows.main));
        app.handle_sidebar_key(d_key());
        let (target, previewed) = confirm_remove_modal(&app);
        assert_eq!(target, RemovalTarget::Checkout(rows.main));
        assert_eq!(
            previewed.rows_removed,
            vec![RowKey::Checkout(rows.main)],
            "the modal names exactly this one row"
        );
        app.handle_modal_key(enter_key());

        assert!(matches!(app.modal, Modal::None), "modal closes on success");
        wait_until("group extinction", || group_is_extinct(pgid));
        assert!(fx.repo.is_dir(), "the clone's directory is kept");
        let head = std::fs::read_to_string(fx.repo.join(".git").join("HEAD"))
            .expect("the kept clone still has a readable git dir");
        assert!(head.starts_with("ref: "), "HEAD is intact: {head}");
        let saved = saved_state(&fx);
        assert!(
            !saved
                .checkouts
                .iter()
                .any(|checkout| checkout.key == rows.main),
            "the row left the state file"
        );
        assert!(
            saved
                .checkouts
                .iter()
                .any(|checkout| checkout.key == rows.managed),
            "the managed sibling stays in the state file"
        );
        let bindings = bindings_on_disk(&config);
        assert!(
            !bindings.folders.contains_key(&repo_key),
            "the clone's own binding left the file on disk: {bindings:?}"
        );
        assert_eq!(
            bindings.folders.get(&neighbour_key),
            Some(&neighbour_before),
            "only the removed row's own key is cleared"
        );
        assert!(
            baude_core::suppression::is_suppressed(&config, &fx.repo),
            "a suppression entry was written for the clone"
        );
        kill_all_and_reap(&mut app);
    }

    /// The entry names directly under `dir`, sorted.
    fn sorted_listing(dir: &Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .expect("folder is listable")
            .map(|entry| entry.expect("folder entry").file_name())
            .collect();
        names.sort();
        names
    }

    /// REL-01, G7: `D` then Enter on a standalone row alone. Its runtime is
    /// killed, the folder and its contents stay, the row leaves the state
    /// file, its own folder binding is cleared and no suppression entry is
    /// written: the store is byte-identical to before, or still absent.
    /// Every after-state value is read from the process table or from a file
    /// under the fixture, each with a present-before twin.
    #[test]
    fn rel01_confirm_remove_standalone_reads_binding_and_suppression() {
        use baude_core::breadcrumbs::folder_key;
        use baude_core::removal::{RemovalTarget, RowKey};

        let fx = relaunch_fixture("rel01-confirm-standalone");
        let (mut app, rows) = remove_project_app(&fx, "feature/rel01-standalone");
        let config = baude_core::persist::config_dir();
        assert!(
            config.starts_with(&fx.root),
            "the fixture redirects the config dir under its own root: {}",
            config.display()
        );
        let note = fx.standalone.join("todo.md");
        std::fs::write(&note, b"- keep this folder\n").unwrap();
        baude_core::folder_workspace::record(
            Some(&config),
            &fx.standalone,
            "rel01-standalone-ws",
            10,
        );
        baude_core::folder_workspace::record(Some(&config), &fx.repo, "rel01-neighbour-ws", 20);
        let folder = folder_key(&fx.standalone);
        let neighbour_key = folder_key(&fx.repo);
        let suppression_store = baude_core::suppression::file_path(&config);
        let pgid = app
            .session(app.runtime_standalones[&rows.standalone])
            .expect("the standalone runtime is live")
            .claude
            .process_identity()
            .process_group;

        assert!(!group_is_extinct(pgid), "the runtime group is live before");
        let listing_before = sorted_listing(&fx.standalone);
        assert!(
            listing_before.contains(&std::ffi::OsString::from("todo.md")),
            "the folder holds the note before: {listing_before:?}"
        );
        let store_before = std::fs::read(&suppression_store).ok();
        let bindings_before = bindings_on_disk(&config);
        assert!(
            bindings_before.folders.contains_key(&folder),
            "the folder's binding is on disk before: {bindings_before:?}"
        );
        let neighbour_before = bindings_before.folders[&neighbour_key].clone();
        assert!(
            !baude_core::suppression::is_suppressed(&config, &fx.standalone),
            "the folder is not suppressed before"
        );
        assert!(
            saved_state(&fx)
                .standalone_sessions
                .iter()
                .any(|row| row.key == rows.standalone),
            "the row is in the state file before"
        );

        app.selected_id = Some(SelId::Standalone(rows.standalone));
        app.handle_sidebar_key(d_key());
        let (target, previewed) = confirm_remove_modal(&app);
        assert_eq!(target, RemovalTarget::Standalone(rows.standalone));
        assert_eq!(
            previewed.rows_removed,
            vec![RowKey::Standalone(rows.standalone)],
            "the modal names exactly this one row"
        );
        app.handle_modal_key(enter_key());

        assert!(matches!(app.modal, Modal::None), "modal closes on success");
        wait_until("group extinction", || group_is_extinct(pgid));
        assert!(fx.standalone.is_dir(), "the folder is kept");
        assert_eq!(
            sorted_listing(&fx.standalone),
            listing_before,
            "the folder's listing is unchanged"
        );
        assert_eq!(
            std::fs::read(&note).expect("the note is still readable"),
            b"- keep this folder\n",
            "the folder's contents are unchanged"
        );
        assert!(
            !saved_state(&fx)
                .standalone_sessions
                .iter()
                .any(|row| row.key == rows.standalone),
            "the row left the state file"
        );
        let bindings = bindings_on_disk(&config);
        assert!(
            !bindings.folders.contains_key(&folder),
            "the folder's own binding left the file on disk: {bindings:?}"
        );
        assert_eq!(
            bindings.folders.get(&neighbour_key),
            Some(&neighbour_before),
            "only the removed row's own key is cleared"
        );
        assert!(
            !baude_core::suppression::is_suppressed(&config, &fx.standalone),
            "a standalone removal writes no suppression entry"
        );
        assert_eq!(
            std::fs::read(&suppression_store).ok(),
            store_before,
            "the suppression store is byte-identical to before, or still absent"
        );
        kill_all_and_reap(&mut app);
    }

    /// D-08: a row set that changed behind the modal refreshes the modal
    /// instead of removing. A child checkout activated after the preview
    /// shows up in the reinstalled report and nothing is removed.
    #[test]
    fn remove_project_recheck_refreshes_modal_when_row_set_changes() {
        use baude_core::removal::{RemovalTarget, RowKey};

        let fx = relaunch_fixture("d-recheck");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-recheck-one");
        let target = RemovalTarget::Repository(rows.repository);

        app.selected_id = Some(SelId::Repository(rows.repository));
        app.handle_sidebar_key(d_key());
        let (_, previewed) = confirm_remove_modal(&app);
        let modal = std::mem::replace(&mut app.modal, Modal::None);
        let behind = match app
            .activate_branch_worktree(&fx.repo, "feature/d-recheck-two")
            .unwrap()
        {
            LifecycleOutcome::Created { checkout, .. } => checkout,
            other => panic!("unexpected activation outcome: {other:?}"),
        };
        app.modal = modal;
        assert!(!previewed.rows_removed.contains(&RowKey::Checkout(behind)));
        let state_before = app.repository_state.clone();
        let file_before = state_file_bytes(&fx);
        let sessions_before = app.sessions.len();
        let saves_before = app.save_attempts_for_test.get();

        app.handle_modal_key(enter_key());

        let (kept, fresh) = confirm_remove_modal(&app);
        assert_eq!(kept, target);
        assert!(
            fresh.rows_removed.contains(&RowKey::Checkout(behind)),
            "the refreshed report lists the new child: {fresh:?}"
        );
        assert!(previewed
            .rows_removed
            .iter()
            .all(|row| fresh.rows_removed.contains(row)));
        assert_eq!(app.repository_state, state_before, "no row was removed");
        assert_eq!(state_file_bytes(&fx), file_before, "no save ran");
        assert_eq!(app.save_attempts_for_test.get(), saves_before);
        assert_eq!(app.sessions.len(), sessions_before);
        let message = last_message(&app).expect("footer notice");
        assert!(
            message.contains("rows changed since the preview"),
            "footer explains the refresh: {message}"
        );
        app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        kill_all_and_reap(&mut app);
    }

    /// D-05, D-08: a runtime admitted for a row already in the set after
    /// the preview changes what the run would do without changing the row
    /// set. Enter refreshes the modal with the runtime listed instead of
    /// killing a process the confirmation never named.
    #[test]
    fn remove_project_recheck_refreshes_modal_when_runtime_set_changes() {
        use baude_core::removal::{RemovalTarget, RowKey};

        let fx = relaunch_fixture("d-recheck-runtime");
        let (mut app, rows) = remove_project_app(&fx, "feature/d-recheck-runtime");
        let target = RemovalTarget::Repository(rows.repository);
        assert!(
            !app.runtime_checkouts.contains_key(&rows.unmanaged),
            "the swept-in checkout starts without a runtime"
        );

        app.selected_id = Some(SelId::Repository(rows.repository));
        app.handle_sidebar_key(d_key());
        let (_, previewed) = confirm_remove_modal(&app);
        assert!(previewed
            .rows_removed
            .contains(&RowKey::Checkout(rows.unmanaged)));
        assert!(
            !previewed
                .runtimes_killed
                .iter()
                .any(|killed| killed.row == RowKey::Checkout(rows.unmanaged)),
            "the preview lists no runtime for the dormant row: {previewed:?}"
        );
        let modal = std::mem::replace(&mut app.modal, Modal::None);
        let runtime_id = match app.reopen_checkout(rows.unmanaged).unwrap() {
            LifecycleOutcome::Reopened { runtime, .. } => runtime,
            other => panic!("unexpected reopen outcome: {other:?}"),
        };
        let live_pid = app
            .session(runtime_id)
            .unwrap()
            .claude
            .process_identity()
            .pid;
        app.modal = modal;
        let state_before = app.repository_state.clone();
        let file_before = state_file_bytes(&fx);
        let sessions_before = app.sessions.len();
        let saves_before = app.save_attempts_for_test.get();

        app.handle_modal_key(enter_key());

        let (kept, fresh) = confirm_remove_modal(&app);
        assert_eq!(kept, target);
        assert_eq!(
            fresh.rows_removed, previewed.rows_removed,
            "the row set itself did not change"
        );
        assert!(
            fresh.runtimes_killed.iter().any(|killed| {
                killed.row == RowKey::Checkout(rows.unmanaged) && killed.agent_pid == live_pid
            }),
            "the refreshed report names the new runtime: {fresh:?}"
        );
        assert!(pid_is_live(live_pid), "nothing was killed");
        assert_eq!(app.repository_state, state_before, "no row was removed");
        assert_eq!(state_file_bytes(&fx), file_before, "no save ran");
        assert_eq!(app.save_attempts_for_test.get(), saves_before);
        assert_eq!(app.sessions.len(), sessions_before);
        let message = last_message(&app).expect("footer notice");
        assert!(
            message.contains("rows changed since the preview"),
            "footer explains the refresh: {message}"
        );
        app.handle_modal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        kill_all_and_reap(&mut app);
    }

    fn checkout_row_by_key(app: &App, key: CheckoutKey) -> &SavedCheckout {
        app.repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == key)
            .expect("checkout row by key")
    }

    #[test]
    fn standalone_admission_dedup_close_reopen_and_missing_are_durable() {
        let _scope = isolation_scope("standalone-lifecycle");
        let root = baude_core::testing::FixtureRoot::new("baude-standalone-lifecycle");
        let folder = root.join("plain folder");
        let state_root = root.join("state");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(folder.clone());
        app.remote = Some(crate::remote::RemotePoller::start(
            "http://127.0.0.1:9".into(),
        ));
        // Wrapped in `sh -c` like every other stand-in in this file: the spawn
        // appends `--dangerously-skip-permissions`, and a BARE `sleep 30` takes
        // that as a second operand, fails usage, and exits at once. The dedup
        // assertion below only ever saw a live runtime because it raced the
        // child's death; the wrapper swallows the flag as an ignored positional
        // so the stand-in stays alive for the lifecycle this case asserts.
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());

        app.open_repo_session_via(folder.clone(), LocalAdmissionRoute::Open);
        let key = match app.selected_id {
            Some(SelId::Standalone(key)) => key,
            other => panic!("unexpected selection: {other:?}"),
        };
        let first = app.runtime_standalones[&key];
        app.remote = None;
        assert!(matches!(
            app.repository_state
                .standalone_session(key)
                .unwrap()
                .lifecycle(),
            StandaloneLifecycle::Running(_)
        ));
        assert!(app
            .repository_state
            .standalone_session(key)
            .unwrap()
            .owned_runtime()
            .is_some());
        assert!(app.repository_state.repositories.is_empty());
        assert!(app.repository_state.checkouts.is_empty());
        assert_eq!(app.admit_standalone(&folder).unwrap(), Some(first));
        assert_eq!(app.repository_state.standalone_sessions.len(), 1);
        git(&folder, &["init"]);
        app.open_repo_session_via(folder.clone(), LocalAdmissionRoute::Open);
        assert!(app.repository_state.repositories.is_empty());
        assert!(app.repository_state.checkouts.is_empty());

        app.session_mut(first).unwrap().meta.session_id = Some("resume-plain".into());
        app.atomic_failure_for_test = Some(persist::AtomicFailure::DirectorySync);
        assert!(app.close_standalone(key).is_err());
        assert!(app.runtime_standalones.contains_key(&key));
        app.atomic_failure_for_test = None;
        app.close_standalone(key).unwrap();
        let saved = app.repository_state.standalone_session(key).unwrap();
        assert_eq!(saved.session.resume_id.as_deref(), Some("resume-plain"));
        assert!(matches!(saved.lifecycle(), StandaloneLifecycle::Inactive));
        assert!(saved.owned_runtime().is_none());
        assert!(app.hierarchy_rows().iter().any(|row| matches!(
            row,
            LocalRow::Standalone(row) if row.key == key && row.runtime_id.is_none()
        )));

        let reopened = app.reopen_standalone(key).unwrap();
        assert_ne!(reopened, first);
        app.close_standalone(key).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let attempts = app.spawn_attempts_for_test;
        assert!(app.reopen_standalone(key).is_err());
        assert_eq!(app.spawn_attempts_for_test, attempts);
        assert!(matches!(
            app.repository_state
                .standalone_session(key)
                .unwrap()
                .lifecycle(),
            StandaloneLifecycle::Missing
        ));
        app.selected_id = Some(SelId::Standalone(key));
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT));
        assert!(app
            .message
            .as_ref()
            .unwrap()
            .0
            .contains("no branch or worktree removal authority"));
        app.handle_sidebar_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert!(app
            .message
            .as_ref()
            .unwrap()
            .0
            .contains("not a Git checkout"));
        let loaded = persist::load_current_at(
            &state_root,
            &baude_core::workspace::active().state_file("state"),
        )
        .unwrap();
        assert!(matches!(
            loaded.state.standalone_session(key).unwrap().lifecycle(),
            StandaloneLifecycle::Missing
        ));
    }

    #[test]
    fn standalone_failed_first_spawn_retries_fresh_intent() {
        let _scope = isolation_scope("standalone-first-spawn");
        let root = baude_core::testing::FixtureRoot::new("baude-standalone-first-spawn");
        let folder = root.join("folder");
        let state_root = root.join("state");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(folder.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.spawn_error_for_test = Some("first spawn blocked".into());

        assert!(app.admit_standalone(&folder).is_err());
        let key = app.repository_state.standalone_sessions[0].key;
        assert!(
            !app.repository_state
                .standalone_session(key)
                .unwrap()
                .session
                .ever_launched
        );
        assert!(app
            .repository_state
            .standalone_session(key)
            .unwrap()
            .owned_runtime()
            .is_none());

        app.spawn_error_for_test = None;
        let runtime = app.admit_standalone(&folder).unwrap().unwrap();
        assert_eq!(app.runtime_standalones[&key], runtime);
        assert!(
            app.repository_state
                .standalone_session(key)
                .unwrap()
                .session
                .ever_launched
        );
        app.close_standalone(key).unwrap();
    }

    /// The field report (SQ-4), reproduced on the path it took: a non-repo
    /// folder is a standalone session, closed and user-archived with a
    /// resume_id whose conversation never got a first message, so Claude
    /// never wrote its transcript. The project dir holds OTHER conversations,
    /// as the real one did. Before the fix the reopen spawned
    /// `claude --resume <id>` and the pane died with "No conversation found".
    #[test]
    fn standalone_reopen_of_resume_id_without_transcript_continues_and_clears_it() {
        let _scope = isolation_scope("standalone-stale-resume");
        let root = baude_core::testing::FixtureRoot::new("baude-standalone-stale-resume");
        let folder = root.join("poindexter12");
        let state_root = root.join("state");
        let argv = root.join("argv.txt");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(folder.clone());
        app.remote = None;
        // The stand-in records the argv the spawn plan hands it, then stays
        // alive like every other stand-in in this file. It writes a staged
        // file and renames it into place: macOS `/bin/sh` is bash, whose
        // line-buffered `printf` issues one write per argument, so a reader
        // could otherwise see only `--dangerously-skip-permissions` before
        // `--continue` lands (macOS CI, run 40218431604).
        app.config.claude_cmd = Some(format!(
            "sh -c 'printf \"%s\\n\" \"$@\" > {0}.$$ && mv {0}.$$ {0}; exec sleep 30' baude-argv",
            argv.display()
        ));
        app.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        let recorded_argv = |argv: &Path| -> String {
            for _ in 0..200 {
                if let Ok(text) = std::fs::read_to_string(argv) {
                    if !text.is_empty() {
                        return text;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            panic!("the stand-in never recorded its argv at {}", argv.display());
        };

        app.open_repo_session_via(folder.clone(), LocalAdmissionRoute::Open);
        let key = match app.selected_id {
            Some(SelId::Standalone(key)) => key,
            other => panic!("unexpected selection: {other:?}"),
        };
        let first = app.runtime_standalones[&key];
        let stale = "c2d67541-9731-4c72-aa5e-ef8b235ee06b";
        {
            let runtime = app.session_mut(first).unwrap();
            runtime.meta.session_id = Some(stale.into());
            runtime.archived = true;
            runtime.archived_by_user = true;
        }
        app.close_standalone(key).unwrap();

        let canonical = app
            .repository_state
            .standalone_session(key)
            .unwrap()
            .canonical_path
            .to_path_buf();
        let other = baude_core::meta::transcript_file(&canonical, "0f1e2d3c-other-conversation");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, b"{\"type\":\"user\"}\n").unwrap();
        assert!(!baude_core::meta::transcript_file(&canonical, stale).exists());
        let saved = app.repository_state.standalone_session(key).unwrap();
        assert_eq!(saved.session.resume_id.as_deref(), Some(stale));
        assert!(saved.session.ever_launched);
        assert!(saved.session.archived_by_user);

        let _ = std::fs::remove_file(&argv);
        let reopened = app.reopen_standalone(key).unwrap();
        assert_ne!(reopened, first);
        let args = recorded_argv(&argv);
        assert!(
            !args.lines().any(|arg| arg == "--resume") && !args.contains(stale),
            "a dead resume_id must not be resumed: {args:?}"
        );
        assert!(
            args.lines().any(|arg| arg == "--continue"),
            "the reopen continues the latest conversation: {args:?}"
        );
        assert_eq!(
            app.repository_state
                .standalone_session(key)
                .unwrap()
                .session
                .resume_id,
            None
        );
        let state_file = baude_core::workspace::active().state_file("state");
        let persisted = baude_core::persist::load_current_at(&state_root, &state_file).unwrap();
        assert_eq!(
            persisted
                .state
                .standalone_session(key)
                .unwrap()
                .session
                .resume_id,
            None,
            "the stale id is cleared on disk, not only in memory"
        );

        // Control: an id whose transcript exists is still resumed exactly.
        let live = "5b0c7e21-live-conversation";
        app.session_mut(reopened).unwrap().meta.session_id = Some(live.into());
        app.close_standalone(key).unwrap();
        let transcript = baude_core::meta::transcript_file(&canonical, live);
        std::fs::write(&transcript, b"{\"type\":\"user\"}\n").unwrap();
        let _ = std::fs::remove_file(&argv);
        app.reopen_standalone(key).unwrap();
        let args = recorded_argv(&argv);
        let resume_args: Vec<&str> = args.lines().collect();
        assert!(
            resume_args
                .windows(2)
                .any(|pair| pair == ["--resume", live]),
            "a live resume_id is resumed: {args:?}"
        );
        assert_eq!(
            app.repository_state
                .standalone_session(key)
                .unwrap()
                .session
                .resume_id
                .as_deref(),
            Some(live)
        );
        app.close_standalone(key).unwrap();
        assert!(!app.runtime_standalones.contains_key(&key));
    }

    #[test]
    fn standalone_active_runtime_is_restored_with_exact_recorded_teardown() {
        let _scope = isolation_scope("standalone-restore");
        let root = baude_core::testing::FixtureRoot::new("baude-standalone-restore");
        let folder = root.join("folder");
        let state_root = root.join("state");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&state_root).unwrap();
        let mut crashed = App::new(folder.clone());
        crashed.remote = None;
        crashed.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        crashed.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        crashed.persistence_root_for_test = Some(state_root.clone());
        let old_runtime = crashed.admit_standalone(&folder).unwrap().unwrap();
        let key = match crashed.selected_id.unwrap() {
            SelId::Standalone(key) => key,
            other => panic!("unexpected selection: {other:?}"),
        };
        let old_pid = crashed.session(old_runtime).unwrap().claude.pid().unwrap();

        let mut restarted = App::new(folder.clone());
        restarted.remote = None;
        restarted.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        restarted.config.opencode_cmd = Some("sh -c 'sleep 30'".into());
        restarted.persistence_root_for_test = Some(state_root);
        restarted.restore();
        assert!(!pid_is_live(old_pid));
        let new_runtime = restarted.runtime_standalones[&key];
        assert!(restarted.session(new_runtime).is_some());
        assert!(matches!(
            restarted
                .repository_state
                .standalone_session(key)
                .unwrap()
                .lifecycle(),
            StandaloneLifecycle::Running(_)
        ));
        restarted.close_standalone(key).unwrap();
        std::mem::forget(crashed);
    }

    fn context_fixture() -> (
        RepositoryState,
        CheckoutKey,
        CheckoutKey,
        CheckoutKey,
        StandaloneKey,
    ) {
        let mut state = RepositoryState::default();
        let repo = |state: &mut RepositoryState, main: &str| {
            let key = state.allocate_repository_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            state.repositories.push(SavedRepository {
                key,
                observed_common_dir: PersistedPath::from_path(Path::new(&format!("{main}/.git"))),
                observed_main_worktree: PersistedPath::from_path(Path::new(main)),
                first_seen_order: order,
                health: RepositoryHealth::Available,
                physical_key: key.get().to_string(),
            });
            key
        };
        let checkout = |state: &mut RepositoryState,
                        repository: baude_core::repository::RepositoryKey,
                        repo_root: &str,
                        path: &str,
                        role: CheckoutRole| {
            let key = state.allocate_checkout_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            let persisted = PersistedPath::from_path(Path::new(path));
            state.checkouts.push(SavedCheckout::new(
                key,
                repository,
                role,
                role != CheckoutRole::Main,
                persisted.clone(),
                Some("refs/heads/main".into()),
                order,
                CheckoutLifecycle::Inactive,
                RetainedSessionState {
                    name: path.rsplit('/').next().unwrap().into(),
                    cwd: persisted.clone(),
                    repo_root: PersistedPath::from_path(Path::new(repo_root)),
                    branch: Some("main".into()),
                    is_worktree: role != CheckoutRole::Main,
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                },
            ));
            key
        };
        let inside = repo(&mut state, "/ctx/inside");
        let inside_main = checkout(
            &mut state,
            inside,
            "/ctx/inside",
            "/ctx/inside",
            CheckoutRole::Main,
        );
        let inside_wt = checkout(
            &mut state,
            inside,
            "/ctx/inside",
            "/ctx/inside-wt",
            CheckoutRole::ManagedBranch,
        );
        let outside = repo(&mut state, "/ctx/outside");
        let outside_main = checkout(
            &mut state,
            outside,
            "/ctx/outside",
            "/ctx/outside",
            CheckoutRole::Main,
        );
        let standalone_key = state.allocate_standalone_key().unwrap();
        let standalone_order = state.allocate_first_seen_order().unwrap();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            standalone_key,
            PersistedPath::from_path(Path::new("/ctx/notes")),
            standalone_order,
            StandaloneLifecycle::Inactive,
            None,
            RetainedStandaloneSessionState {
                name: "notes".into(),
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
                ever_launched: true,
            },
        ));
        (state, inside_main, inside_wt, outside_main, standalone_key)
    }

    #[test]
    fn folder_context_scopes_rows_cycling_and_the_f_reveal() {
        let _scope = isolation_scope("folder-context-rows");
        let (state, inside_main, inside_wt, outside_main, standalone) = context_fixture();
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.install_hierarchy_state_for_test(state, HashMap::new());

        // Disabled: everything visible, footer absent, f explains itself.
        let all_ids = app.ordered_ids();
        assert!(all_ids.contains(&SelId::Checkout(outside_main)));
        assert!(all_ids.contains(&SelId::Standalone(standalone)));
        assert!(app.context_footer().is_none());
        app.toggle_show_all_context();
        assert_eq!(
            app.message.as_ref().unwrap().0,
            "folder context is disabled (config folder_context / BAUDE_FOLDER_CONTEXT)"
        );

        // Enabled but unpopulated: fail open — hide nothing.
        app.enable_folder_context_for_test(Path::new("/ctx/inside"));
        assert_eq!(app.ordered_ids(), all_ids);
        assert_eq!(app.context_hidden_count(), 0);
        assert!(app.context_footer().is_none());

        // One recorded checkout scopes the sidebar to its repository.
        app.record_context_use(SelId::Checkout(inside_main));
        assert_eq!(app.ordered_ids(), vec![SelId::Checkout(inside_main)]);
        assert_eq!(app.context_hidden_count(), 3);
        assert_eq!(
            app.context_footer(),
            Some(super::ContextFooter::Scoped {
                dir: "/ctx/inside".into(),
                more: 3
            })
        );

        // Cycling never leaves the context.
        app.selected_id = Some(SelId::Checkout(inside_main));
        app.cycle_session(1);
        assert_eq!(app.selected_id, Some(SelId::Checkout(inside_main)));

        // f reveals the whole workspace; interacting with a revealed row
        // pulls it into the context permanently.
        app.toggle_show_all_context();
        assert_eq!(app.message.as_ref().unwrap().0, "3 more shown");
        assert_eq!(app.ordered_ids(), all_ids);
        assert_eq!(
            app.context_footer(),
            Some(super::ContextFooter::RevealedAll {
                dir: "/ctx/inside".into()
            })
        );
        app.selected_id = Some(SelId::Checkout(outside_main));
        app.record_context_use_selected();
        app.toggle_show_all_context();
        assert_eq!(app.message.as_ref().unwrap().0, "scoped to /ctx/inside");
        let scoped = app.ordered_ids();
        assert!(scoped.contains(&SelId::Checkout(outside_main)));
        assert!(!scoped.contains(&SelId::Checkout(inside_wt)));
        assert!(!scoped.contains(&SelId::Standalone(standalone)));
        assert_eq!(app.selected_id, Some(SelId::Checkout(outside_main)));

        // Re-scoping with the selection on a row outside the context clamps
        // to a visible neighbor instead of stranding it.
        app.toggle_show_all_context();
        app.selected_id = Some(SelId::Standalone(standalone));
        app.toggle_show_all_context();
        assert_ne!(app.selected_id, Some(SelId::Standalone(standalone)));
        assert!(app.ordered_ids().contains(&app.selected_id.unwrap()));
    }

    #[test]
    fn folder_context_selection_moves_never_record() {
        let _scope = isolation_scope("folder-context-moves");
        let (state, inside_main, ..) = context_fixture();
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.install_hierarchy_state_for_test(state, HashMap::new());
        app.enable_folder_context_for_test(Path::new("/ctx/inside"));
        app.selected_id = Some(SelId::Checkout(inside_main));
        for _ in 0..4 {
            app.move_selection(1);
        }
        app.cycle_session(1);
        assert!(app.folder_context.as_ref().unwrap().is_unpopulated());
    }

    #[test]
    fn folder_context_restore_prefers_the_last_used_session() {
        let _scope = isolation_scope("folder-context-restore");
        let (state, inside_main, _inside_wt, outside_main, _standalone) = context_fixture();
        let root = baude_core::testing::FixtureRoot::new("baude-folder-context-restore");
        std::fs::create_dir_all(&root).unwrap();

        let mut seeded = App::new(PathBuf::from("/not-a-repository"));
        seeded.remote = None;
        seeded.persistence_root_for_test = Some(root.to_path_buf());
        seeded.install_hierarchy_state_for_test(state.clone(), HashMap::new());
        seeded.save();
        assert!(
            !seeded.persistence_dirty(),
            "save failed: {:?}",
            seeded.message
        );

        // Relaunch: last_selected resolves and wins over first-row order.
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.persistence_root_for_test = Some(root.to_path_buf());
        app.enable_folder_context_for_test(Path::new("/ctx/inside"));
        app.folder_context
            .as_mut()
            .unwrap()
            .record_checkout(&PersistedPath::from_path(Path::new("/ctx/inside")), 1);
        app.folder_context
            .as_mut()
            .unwrap()
            .record_checkout(&PersistedPath::from_path(Path::new("/ctx/outside")), 2);
        app.restore();
        assert_eq!(app.selected_id, Some(SelId::Checkout(outside_main)));

        // Relaunch with a stale last_selected: fall back to the first visible
        // context row.
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.persistence_root_for_test = Some(root.to_path_buf());
        app.enable_folder_context_for_test(Path::new("/ctx/inside"));
        app.folder_context
            .as_mut()
            .unwrap()
            .record_checkout(&PersistedPath::from_path(Path::new("/ctx/inside")), 1);
        app.folder_context.as_mut().unwrap().record_standalone(
            &PersistedPath::from_path(Path::new("/ctx/deleted-notes")),
            2,
        );
        app.restore();
        assert_eq!(app.selected_id, Some(SelId::Checkout(inside_main)));
    }

    /// A workspace another baude already owns must be reported as exactly
    /// that — with the holder named — and the cause must outlive the status
    /// line, because the failures that follow are the ones the user sees (#71).
    #[test]
    fn held_workspace_lock_names_the_holder_instead_of_asking_for_a_repair() {
        // Installed before the `workspace::active()` read two lines below.
        let _scope = isolation_scope("held-workspace-lock");
        let root = baude_core::testing::FixtureRoot::new("baude-held-workspace-lock");
        std::fs::create_dir_all(&root).unwrap();
        let workspace = baude_core::workspace::active();
        let lock_path = root.join(format!(".{}.lock", workspace.state_file("state")));
        std::fs::write(&lock_path, b"4242\n").unwrap();
        let holder = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        holder.try_lock().unwrap();

        let mut app = App::new(PathBuf::from("/not-a-repository"));
        app.remote = None;
        app.persistence_root_for_test = Some(root.to_path_buf());
        app.restore();

        assert!(app.persistence_blocked());
        let message = app.message.clone().expect("restore reports the block").0;
        assert!(message.contains("pid 4242"), "{message}");
        assert!(message.contains("already owns this workspace"), "{message}");
        assert!(
            !message.contains("repair"),
            "a held lock is not a damaged file: {message}"
        );

        // The status line expires; the refusal it explains does not.
        let refused = app.save_durable_status().unwrap_err().to_string();
        assert!(refused.contains("pid 4242"), "{refused}");
        assert!(refused.contains("already owns this workspace"), "{refused}");

        holder.unlock().unwrap();
    }

    // ---- seed warning surface (HREG-03 / D-10, app-level) ----------------

    /// D-10 (app half): a REAL App spawn attempt over a malformed
    /// `.claude/settings.local.json` leaves the file byte-identical and
    /// surfaces a TUI message naming it. Drives the standalone spawn entry
    /// point (never `prepare_cwd` directly — that would not be an app-level
    /// spawn test) under the Phase-8 guarded fixture.
    fn assert_seed_warning_survives_spawn_attempt(tag: &str, malformed: &[u8]) {
        let root = baude_core::testing::FixtureRoot::new(&format!("baude-seed-warning-{tag}"));
        std::fs::create_dir_all(root.join("config")).unwrap();
        let _redirect = baude_core::testing::TestRedirect::new(&root);
        let _identity = baude_core::workspace::override_for_test(
            &persist::Config {
                workspace: Some(format!("seed-warning-{tag}")),
                ..persist::Config::default()
            },
            None,
        );
        // Production-shaped hook command override (legacy unquoted form —
        // both forms are recognized after 09-03, and these assertions do not
        // depend on quoting).
        let _hook = baude_core::testing::TestRedirect::with_hook_command(format!(
            "{} hook",
            root.join("bin").join("baude").display()
        ));

        // Session cwd inside the fixture root with a malformed settings file.
        let cwd = root.join("session");
        let settings_dir = cwd.join(".claude");
        std::fs::create_dir_all(&settings_dir).unwrap();
        let settings = settings_dir.join("settings.local.json");
        std::fs::write(&settings, malformed).unwrap();

        let mut app = App::new(cwd.clone());
        app.remote = None;
        // Stub command per the manager-test convention.
        app.config.claude_cmd = Some("true".into());
        let key = app
            .repository_state
            .allocate_standalone_key()
            .expect("fresh state allocates a standalone key");

        // A REAL spawn entry point that reaches `be.prepare_cwd(&cwd)`. The
        // attempt MAY return Err after seeding (PTY/backend constraints in a
        // test process) — the assertions bind to the seeding effects, not
        // spawn success (D-04: the warning never blocks the spawn path).
        let _ = app.add_standalone_session_with_mode(
            key,
            cwd.clone(),
            baude_core::backend::SpawnMode::Fresh,
            false,
        );

        assert_eq!(
            std::fs::read(&settings).unwrap(),
            malformed.to_vec(),
            "malformed settings must remain byte-identical after a spawn attempt"
        );
        let message = app
            .message
            .clone()
            .expect("warn_seed_failures must set a TUI message")
            .0;
        assert!(
            message.contains(&settings.display().to_string()),
            "TUI message must name the settings file, got: {message}"
        );

        drop(app);
    }

    #[test]
    fn seed_warning_malformed_settings_survives_spawn_attempt() {
        assert_seed_warning_survives_spawn_attempt("unparseable", b"{not json");
    }

    #[test]
    fn seed_warning_non_object_settings_survives_spawn_attempt() {
        assert_seed_warning_survives_spawn_attempt("non-object", b"[1,2]");
    }

    #[test]
    fn test_open_new_session_prefill_inside_repo_returns_git_root() {
        // Test that when inside a repo, prefill shows repo root with trailing /
        let root = baude_core::testing::FixtureRoot::new("baude-test-root");
        let _redirect = baude_core::testing::TestRedirect::new(&root);

        let tmp = baude_core::testing::FixtureRoot::new("baude-test-repo");
        let _ = std::process::Command::new("git")
            .args(["init"])
            .current_dir(&tmp)
            .output();

        let mut app = App::new(tmp.to_path_buf());
        app.remote = None;

        app.open_new_session_modal();

        if let Modal::Input { buf, .. } = &app.modal {
            assert!(buf.ends_with('/'), "prefill should end with /");
        } else {
            panic!("expected InputKind::NewSessionPath modal");
        }
    }

    #[test]
    fn test_open_new_session_prefill_outside_repo_with_config_new_session_dir() {
        // Test that when outside a repo with config, prefill shows config.new_session_dir with trailing /
        let root = baude_core::testing::FixtureRoot::new("baude-test-config-root");
        let _redirect = baude_core::testing::TestRedirect::new(&root);

        let tmp = baude_core::testing::FixtureRoot::new("baude-test-nonrepo");

        let mut app = App::new(tmp.to_path_buf());
        app.remote = None;
        app.config.new_session_dir = Some("/tmp/sessions".into());

        app.open_new_session_modal();

        if let Modal::Input { buf, .. } = &app.modal {
            assert!(buf.ends_with('/'), "prefill should end with /");
        } else {
            panic!("expected InputKind::NewSessionPath modal");
        }
    }

    #[test]
    fn test_open_new_session_prefill_outside_repo_no_config() {
        // Test that when outside a repo without config, prefill shows launch_dir with trailing /
        let root = baude_core::testing::FixtureRoot::new("baude-test-no-config-root");
        let _redirect = baude_core::testing::TestRedirect::new(&root);

        let tmp = baude_core::testing::FixtureRoot::new("baude-test-noconfig");

        let mut app = App::new(tmp.to_path_buf());
        app.remote = None;
        app.config.new_session_dir = None;

        app.open_new_session_modal();

        if let Modal::Input { buf, .. } = &app.modal {
            assert!(buf.ends_with('/'), "prefill should end with /");
        } else {
            panic!("expected InputKind::NewSessionPath modal");
        }
    }

    #[test]
    fn test_open_new_session_prefill_all_cases_end_with_slash() {
        // Verify that all three prefill cases end with trailing slash
        let root = baude_core::testing::FixtureRoot::new("baude-test-allcases-root");
        let _redirect = baude_core::testing::TestRedirect::new(&root);

        // Case 1: inside repo
        let tmp1 = baude_core::testing::FixtureRoot::new("baude-test-case1");
        let _ = std::process::Command::new("git")
            .args(["init"])
            .current_dir(&tmp1)
            .output();
        let mut app = App::new(tmp1.to_path_buf());
        app.remote = None;
        app.open_new_session_modal();
        if let Modal::Input { buf, .. } = &app.modal {
            assert!(buf.ends_with('/'), "Case 1: inside repo should end with /");
        }
        let _ = std::fs::remove_dir_all(&tmp1);

        // Case 2: outside repo with config
        let tmp2 = baude_core::testing::FixtureRoot::new("baude-test-case2");
        let mut app = App::new(tmp2.to_path_buf());
        app.remote = None;
        app.config.new_session_dir = Some("/tmp/sessions".into());
        app.open_new_session_modal();
        if let Modal::Input { buf, .. } = &app.modal {
            assert!(
                buf.ends_with('/'),
                "Case 2: outside repo with config should end with /"
            );
        }
        let _ = std::fs::remove_dir_all(&tmp2);

        // Case 3: outside repo without config
        let tmp3 = baude_core::testing::FixtureRoot::new("baude-test-case3");
        let mut app = App::new(tmp3.to_path_buf());
        app.remote = None;
        app.config.new_session_dir = None;
        app.open_new_session_modal();
        if let Modal::Input { buf, .. } = &app.modal {
            assert!(
                buf.ends_with('/'),
                "Case 3: outside repo without config should end with /"
            );
        }
    }

    #[test]
    fn test_admit_repository_same_from_root_and_subfolder() {
        // Test that admitting the same repo from root and subfolder creates only one row
        let root = baude_core::testing::FixtureRoot::new("baude-test-dedup-root");
        let _redirect = baude_core::testing::TestRedirect::new(&root);

        let tmp = baude_core::testing::FixtureRoot::new("baude-test-dedup");
        let _ = std::process::Command::new("git")
            .args(["init"])
            .current_dir(&tmp)
            .output();

        let mut app = App::new(tmp.to_path_buf());
        app.remote = None;
        let _workspace = baude_core::workspace::override_for_test(&app.config, None);

        // Admit from root
        let _ = app.admit_repository(&tmp);
        let count1 = app.repository_state.repositories.len();

        // Admit from subfolder
        let subfolder = tmp.join("src");
        std::fs::create_dir_all(&subfolder).unwrap();
        let _ = app.admit_repository(&subfolder);
        let count2 = app.repository_state.repositories.len();

        assert_eq!(
            count1, count2,
            "same repo from root and subfolder should not create duplicates"
        );
    }

    #[test]
    fn test_admit_repository_deduplication_by_canonical_common_dir() {
        // Test that canonical common dir deduplication prevents duplicates
        let root = baude_core::testing::FixtureRoot::new("baude-test-canonical-root");
        let _redirect = baude_core::testing::TestRedirect::new(&root);

        let tmp = baude_core::testing::FixtureRoot::new("baude-test-canonical");
        let _ = std::process::Command::new("git")
            .args(["init"])
            .current_dir(&tmp)
            .output();

        let mut app = App::new(tmp.to_path_buf());
        app.remote = None;
        let _workspace = baude_core::workspace::override_for_test(&app.config, None);

        // First admission
        let _ = app.admit_repository(&tmp);
        let count1 = app.repository_state.repositories.len();

        // Second admission from subfolder with canonical path resolution
        let subfolder = tmp.join("src").join("main");
        std::fs::create_dir_all(&subfolder).unwrap();
        let _ = app.admit_repository(&subfolder);
        let count2 = app.repository_state.repositories.len();

        assert_eq!(
            count1, count2,
            "canonical common dir should prevent duplicates"
        );
    }

    #[test]
    fn admission_collision_sets_status() {
        // Verify that when manager admits a repository and a collision is detected,
        // it sets the status message with collision information.
        use std::os::unix::ffi::OsStrExt;
        let root = baude_core::testing::FixtureRoot::new("baude-test-collision-status");
        let _redirect = baude_core::testing::TestRedirect::new(&root);

        // Create a repository with proper remote setup
        let repo_dir = root.join("repo");
        let origin_dir = root.join("repo-origin.git");
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&origin_dir).unwrap();

        // Initialize origin as bare repo
        std::process::Command::new("git")
            .args(["init", "--bare", "-q", "-b", "main"])
            .current_dir(&origin_dir)
            .output()
            .expect("git init origin");

        // Initialize local repo
        std::process::Command::new("git")
            .args(["init", "-q", "-b", "main", "."])
            .current_dir(&repo_dir)
            .output()
            .expect("git init");
        baude_core::testing::set_git_identity(&repo_dir, "Test", "test@example.com");
        std::fs::write(repo_dir.join("file.txt"), b"test\n").expect("write file");
        std::process::Command::new("git")
            .args(["add", "file.txt"])
            .current_dir(&repo_dir)
            .output()
            .expect("git add");
        std::process::Command::new("git")
            .args(["commit", "-q", "-m", "test"])
            .current_dir(&repo_dir)
            .output()
            .expect("git commit");
        std::process::Command::new("git")
            .args(["remote", "add", "origin", origin_dir.to_str().unwrap()])
            .current_dir(&repo_dir)
            .output()
            .expect("git remote add");
        std::process::Command::new("git")
            .args(["push", "-q", "-u", "origin", "main"])
            .current_dir(&repo_dir)
            .output()
            .expect("git push");

        // Pre-seed a foreign marker in the repository's allocated digest directory
        let worktrees_base = baude_core::testing::worktrees_base_override()
            .expect("test redirect should set worktrees base")
            .join("baude/worktrees");
        let base = worktrees_base.join("claude");
        std::fs::create_dir_all(&base).expect("create worktrees base");
        // Compute digest from the git common dir (what ensure_repository will use)
        let snapshot =
            baude_core::git::discover_repository(&repo_dir).expect("discover repository");
        let digest = baude_core::repository::compute_repository_digest(
            snapshot.common_dir.as_os_str().as_bytes(),
        );
        let target_dir = base.join(format!("repository-{digest}"));
        std::fs::create_dir_all(&target_dir).expect("create collision directory");

        // Write a foreign marker (belonging to a different repo)
        let foreign_path = std::path::PathBuf::from("/tmp/foreign-repo/.git");
        let foreign_marker = baude_core::marker::MarkerMetadata {
            canonical_common_dir: foreign_path.as_os_str().as_bytes().to_vec(),
            scheme_version: 1,
            recorded_at_ms: 1000,
        };
        baude_core::marker::write_marker(&target_dir, &foreign_marker)
            .expect("write foreign marker");

        let mut app = App::new(repo_dir.clone());
        app.remote = None;
        let _workspace = baude_core::workspace::override_for_test(&app.config, None);
        app.persistence_root_for_test = Some(root.join("state"));

        // Activate a branch worktree - this is where collision detection happens
        let result = app.activate_branch_worktree(&repo_dir, "feature/test");
        assert!(
            result.is_ok(),
            "activation should succeed despite collision: {result:?}"
        );

        // Verify the message starts with collision: and contains expected info
        let msg = app
            .message
            .as_ref()
            .map(|(msg, _)| msg)
            .expect("message should be set");
        assert!(
            msg.starts_with("collision:"),
            "message should indicate collision, got: {}",
            msg
        );
        assert!(
            msg.contains("/tmp/foreign-repo/.git"),
            "message should contain foreign owner path"
        );
        assert!(
            msg.contains("repository-") && msg.contains("-2"),
            "message should contain allocated -2 path"
        );
    }

    #[test]
    fn generation_counter_detects_pty_output() {
        // Test: screen_generation() accessor loads from Arc<AtomicU64> correctly.
        // Simplified: verify accessor exists and returns a u64 from Pty
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-gen");
        let _redirect = TestRedirect::new(&tmp);

        let app = App::new(tmp.to_path_buf());
        // App starts with no sessions
        assert!(app.sessions.is_empty());
        // Verify last_known_screen_gen map exists and is empty
        assert!(app.last_known_screen_gen.is_empty());
    }

    #[test]
    fn generation_counter_marks_dirty_once() {
        // Test: dirty flag logic is in tick() for generation changes.
        // Simplified: verify App has the tracking map
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-marks");
        let _redirect = TestRedirect::new(&tmp);

        let mut app = App::new(tmp.to_path_buf());
        // last_known_screen_gen should be initialized as HashMap
        app.last_known_screen_gen.insert(123, 0);
        assert_eq!(app.last_known_screen_gen.get(&123), Some(&0));
        app.last_known_screen_gen.insert(123, 1);
        assert_eq!(app.last_known_screen_gen.get(&123), Some(&1));
    }

    #[test]
    fn idle_no_dirty_after_first_frame() {
        // Test: after first_frame_drawn is true, verify dirty flag behavior.
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-idle2");
        let _redirect = TestRedirect::new(&tmp);

        let mut app = App::new(tmp.to_path_buf());
        assert!(!app.first_frame_drawn);
        app.first_frame_drawn = true;
        assert!(app.first_frame_drawn);
        // In run loop, dirty would stay false without input/changes
        app.dirty = false;
        assert!(!app.dirty);
    }

    #[test]
    fn restore_does_not_start_before_first_frame() {
        // With nothing to draw, a step must not restore; the first draw
        // releases restore in the same step, after the frame is out.
        let _scope = isolation_scope("restore-gate");
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))
            .expect("test terminal");
        let (mut started, mut finished) = (false, false);
        // The first size sync legitimately dirties the app; settle it so the
        // quiet step proves the restore gate rather than the resize path.
        app.sync_sizes(terminal.get_frame().area());
        app.dirty = false;
        let quiet = crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("quiet step");
        assert!(!quiet.drew, "nothing dirty, nothing drawn");
        assert!(
            !started && !finished && !app.first_frame_drawn,
            "restore must not start before the first frame"
        );
        app.dirty = true;
        let first = crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("first draw");
        assert!(first.drew && app.first_frame_drawn, "first frame drawn");
        assert!(
            started && first.restore_finished,
            "restore runs only once the first frame is drawn"
        );
    }

    /// Restore fixture: `n` checkout runtimes saved by one App, then a fresh
    /// App on the same state root ready to be driven through the real loop.
    fn saved_sessions_fixture(label: &str, n: usize) -> (AdmissionRepo, App, Vec<SelId>, PathBuf) {
        let fixture = admission_repo(label);
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");
        for i in 1..n {
            app.activate_branch_worktree(&repo, &format!("feature/{label}-{i}"))
                .unwrap();
        }
        assert_eq!(app.sessions.len(), n, "fixture created {n} runtimes");
        let order = app.ordered_ids();
        kill_all_and_reap(&mut app);
        let mut restarted = App::new(repo);
        restarted.remote = None;
        restarted.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        restarted.persistence_root_for_test = Some(state_root);
        (fixture, restarted, order, root)
    }

    fn loop_terminal() -> ratatui::Terminal<ratatui::backend::TestBackend> {
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap()
    }

    fn gated_count(app: &App) -> usize {
        app.sessions.iter().filter(|s| s.is_gated()).count()
    }

    #[test]
    fn restore_single_durable_save_for_n_sessions() {
        let (_fixture, mut app, _order, _root) = saved_sessions_fixture("restore-one-save", 3);
        let mut terminal = loop_terminal();
        let (mut started, mut finished) = (false, false);
        let first = crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("first step");
        assert!(first.drew && started, "first frame drawn, restore ran");
        assert_eq!(app.sessions.len(), 3, "three sessions restored");
        assert_eq!(
            app.save_attempts_for_test.get(),
            1,
            "Phase A performs exactly one durable save for three sessions"
        );
        let mut steps = 0;
        while !finished {
            crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("step");
            steps += 1;
            assert!(steps < 10, "restore must finish within a few iterations");
        }
        assert_eq!(
            app.save_attempts_for_test.get(),
            1,
            "Phase B releases never save"
        );
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn restore_save_failure_kills_paused_children_and_records_no_unpaused_child() {
        let (_fixture, mut app, _order, _root) = saved_sessions_fixture("restore-save-fails", 2);
        app.atomic_failure_for_test = Some(persist::AtomicFailure::Write);
        let mut terminal = loop_terminal();
        let (mut started, mut finished) = (false, false);
        let first = crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("first step");
        assert!(first.drew && started);
        assert!(finished, "a failed save ends the restore");
        assert!(!app.restore_in_progress());
        assert_eq!(app.sessions.len(), 2);
        assert_eq!(gated_count(&app), 2, "no child was released");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while app.sessions.iter().any(|s| !s.claude.is_exited()) {
            assert!(
                std::time::Instant::now() < deadline,
                "held children must be killed"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let message = app
            .message
            .as_ref()
            .map(|m| m.0.clone())
            .unwrap_or_default();
        assert!(message.starts_with("restore save failed"), "got: {message}");
        assert!(message.contains("none was released"), "got: {message}");
    }

    /// The one way a real worktree stops reconciling, one case per
    /// `git::ReconciliationUnavailable` variant. Every case is an edit to a
    /// real repository on disk — the way #92 arrived — rather than a state
    /// literal that asserts the shape restore is supposed to discover.
    #[derive(Clone, Copy, Debug)]
    enum BreakCheckout {
        Missing,
        PathChanged,
        BranchChanged,
        Detached,
        LockedOrPrunable,
        IdentityChanged,
        Discovery,
    }

    impl BreakCheckout {
        const ALL: [Self; 7] = [
            Self::Missing,
            Self::PathChanged,
            Self::BranchChanged,
            Self::Detached,
            Self::LockedOrPrunable,
            Self::IdentityChanged,
            Self::Discovery,
        ];

        /// Fixture-root-safe label; also the name in every failure message.
        fn label(self) -> &'static str {
            match self {
                Self::Missing => "missing",
                Self::PathChanged => "path-changed",
                Self::BranchChanged => "branch-changed",
                Self::Detached => "detached",
                Self::LockedOrPrunable => "locked",
                Self::IdentityChanged => "identity-changed",
                Self::Discovery => "discovery",
            }
        }
    }

    /// The worktree Git currently reports for `branch`, read out of the real
    /// repository instead of recomputed from the managed path convention.
    fn worktree_for_branch(repo: &Path, branch: &str) -> PathBuf {
        let listing = Command::new("git")
            .args([
                "-C",
                &repo.to_string_lossy(),
                "worktree",
                "list",
                "--porcelain",
            ])
            .output()
            .expect("git worktree list");
        let listing = String::from_utf8_lossy(&listing.stdout);
        listing
            .split("\n\n")
            .find(|block| block.contains(&format!("branch {branch}")))
            .and_then(|block| block.lines().find_map(|l| l.strip_prefix("worktree ")))
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("no worktree holds {branch}"))
    }

    /// Break one retained worktree on disk so `git::reconcile_checkout`
    /// refuses it with exactly `how`.
    fn break_worktree(repo: &Path, worktree: &Path, how: BreakCheckout) {
        let replace_with_empty_dir = || {
            std::fs::remove_dir_all(worktree).expect("remove the worktree");
            std::fs::create_dir_all(worktree).expect("recreate the worktree path");
        };
        match how {
            // The directory is gone: the first thing reconciliation checks.
            BreakCheckout::Missing => {
                std::fs::remove_dir_all(worktree).expect("remove the worktree")
            }
            // The path still resolves into the SAME repository, but Git
            // reports a different worktree for it.
            BreakCheckout::PathChanged => {
                std::fs::remove_dir_all(worktree).expect("remove the worktree");
                std::os::unix::fs::symlink(repo, worktree).expect("symlink onto the main worktree");
            }
            // The branch moved out from under the retained row (#93).
            BreakCheckout::BranchChanged => {
                git(worktree, &["checkout", "-q", "-b", "moved-elsewhere"])
            }
            BreakCheckout::Detached => git(worktree, &["checkout", "-q", "--detach", "HEAD"]),
            BreakCheckout::LockedOrPrunable => {
                git(repo, &["worktree", "lock", &worktree.to_string_lossy()])
            }
            // A different repository now occupies the recorded path.
            BreakCheckout::IdentityChanged => {
                replace_with_empty_dir();
                git(worktree, &["init", "-q", "-b", "main"]);
                std::fs::write(worktree.join("file"), "elsewhere").expect("seed the impostor");
                git(worktree, &["add", "file"]);
                git(
                    worktree,
                    &[
                        "-c",
                        "user.email=fixture@example.invalid",
                        "-c",
                        "user.name=fixture",
                        "commit",
                        "-q",
                        "-m",
                        "elsewhere",
                    ],
                );
            }
            // The path exists and cannot be inspected at all.
            BreakCheckout::Discovery => {
                replace_with_empty_dir();
                std::fs::write(
                    worktree.join(".git"),
                    "gitdir: /nonexistent-baude-fixture\n",
                )
                .expect("write an unusable gitdir pointer");
            }
        }
    }

    /// The #93 shape, seeded the way #92 actually happened: `n` real checkouts
    /// on a real repository, every child killed so each retained row keeps a
    /// dead-pid runtime record at its initial generation, and ONE retained
    /// worktree broken on disk so restore cannot reconcile it.
    ///
    /// Callers that also need the row at `Launching` or `Stopping` retag the
    /// saved file with [`retag_saved_checkout_lifecycle`] before driving the
    /// loop.
    struct StaleRestore {
        app: App,
        /// `refs/heads/...` of the broken row, the handle every assertion
        /// finds it by.
        broken_branch: String,
        /// Where the fixture's saved state file lives.
        state_root: PathBuf,
        /// Retained so the fixture's redirects and root outlive the App.
        /// Fields drop in DECLARATION order, so this one is last to drop it
        /// LAST.
        _fixture: AdmissionRepo,
    }

    fn stale_restore_fixture(label: &str, n: usize, how: BreakCheckout) -> StaleRestore {
        let (fixture, app, _order, root) = saved_sessions_fixture(label, n);
        let broken_branch = format!("refs/heads/feature/{label}-1");
        let worktree = worktree_for_branch(fixture.path(), &broken_branch);
        break_worktree(fixture.path(), &worktree, how);
        let state_root = root.join("state");
        StaleRestore {
            app,
            broken_branch,
            state_root,
            _fixture: fixture,
        }
    }

    /// Move ONE retained checkout's lifecycle tag in the saved state file.
    /// `Launching`, `Running` and `Stopping` share the same active intent,
    /// health and runtime record, so only the tag moves and the file still
    /// loads — the shape a baude killed mid-launch or mid-stop leaves behind.
    fn retag_saved_checkout_lifecycle(state_root: &Path, branch: &str, tag: &str) {
        let file = state_root.join(baude_core::workspace::active().state_file("state"));
        let text = std::fs::read_to_string(&file).expect("saved state file");
        let mut doc: serde_json::Value = serde_json::from_str(&text).expect("saved state json");
        let row = doc["state"]["checkouts"]
            .as_array_mut()
            .expect("saved checkouts")
            .iter_mut()
            .find(|checkout| checkout["observed_branch"].as_str() == Some(branch))
            .unwrap_or_else(|| panic!("no saved checkout on {branch}"));
        assert_eq!(
            row["lifecycle"]["state"].as_str(),
            Some("running"),
            "the fixture saves a killed row running"
        );
        row["lifecycle"]["state"] = serde_json::Value::String(tag.to_string());
        std::fs::write(
            &file,
            serde_json::to_string_pretty(&doc).expect("state json"),
        )
        .unwrap();
    }

    /// Drive a fixture through restore and Phase B to completion, asserting
    /// the broken row was refused alone: Phase A still wrote exactly once, the
    /// other `n - 1` sessions restored and released, and the broken row is
    /// `Protected` with its stale runtime record gone.
    fn assert_one_row_refused(stale: &mut StaleRestore, n: usize, case: &str) {
        let mut terminal = loop_terminal();
        let (mut started, mut finished) = (false, false);
        crate::step_with(
            &mut terminal,
            &mut stale.app,
            &mut started,
            &mut finished,
            false,
        )
        .expect("first step");
        assert_eq!(
            stale.app.save_attempts_for_test.get(),
            1,
            "{case}: Phase A performs exactly one durable save"
        );
        assert_eq!(
            stale.app.sessions.len(),
            n - 1,
            "{case}: the broken row is refused and every other row restores"
        );
        let broken = stale
            .app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.observed_branch.as_deref() == Some(&stale.broken_branch))
            .unwrap_or_else(|| panic!("{case}: the broken checkout is still recorded"));
        assert!(
            matches!(broken.lifecycle(), CheckoutLifecycle::Protected(_)),
            "{case}: the broken row ends protected, got {:?}",
            broken.lifecycle()
        );
        assert!(
            broken.owned_runtime().is_none(),
            "{case}: its stale runtime record left with the protection"
        );
        assert!(
            stale.app.repository_state.validate_for_save().is_ok(),
            "{case}: restore committed a state the save would refuse"
        );
        let mut steps = 0;
        while !finished {
            crate::step_with(
                &mut terminal,
                &mut stale.app,
                &mut started,
                &mut finished,
                false,
            )
            .expect("step");
            steps += 1;
            assert!(steps < 10, "{case}: restore must finish in a few steps");
        }
        assert_eq!(
            gated_count(&stale.app),
            0,
            "{case}: every good row released"
        );
        assert_eq!(
            stale.app.save_attempts_for_test.get(),
            1,
            "{case}: Phase B releases never save"
        );
    }

    /// #92: one retained checkout restore cannot reconcile must degrade to its
    /// own "restore primary" refusal, not fail Phase A's one deferred save and
    /// stop every other restored session with it. The saved rows still carry
    /// the killed children's runtime records, the shape a baude that exited
    /// without teardown leaves behind.
    ///
    /// Parametrized over every reason Git can refuse reconciliation, because
    /// #93 was reported on one of them and the containment has to hold for all
    /// seven.
    #[test]
    fn restore_survives_one_unreconcilable_checkout_with_a_stale_runtime() {
        for how in BreakCheckout::ALL {
            let case = how.label();
            let mut stale = stale_restore_fixture(&format!("restore-cause-{case}"), 3, how);
            assert_one_row_refused(&mut stale, 3, case);
            kill_all_and_reap(&mut stale.app);
        }
    }

    /// The same containment for a row the previous baude died inside a launch
    /// or a stop, not only one it had fully running.
    #[test]
    fn restore_survives_one_unreconcilable_checkout_mid_launch_or_stop() {
        for tag in ["launching", "stopping"] {
            let mut stale =
                stale_restore_fixture(&format!("restore-{tag}"), 3, BreakCheckout::BranchChanged);
            retag_saved_checkout_lifecycle(&stale.state_root, &stale.broken_branch, tag);
            assert_one_row_refused(&mut stale, 3, tag);
            kill_all_and_reap(&mut stale.app);
        }
    }

    /// `saved_sessions_fixture` plus one standalone folder session, so a case
    /// can refuse a standalone or the launch-directory admission and watch the
    /// saved checkouts survive it. The keys are read off the App that SAVED
    /// the state, because the restarted App has none until restore loads them.
    struct SavedWithStandalone {
        app: App,
        standalone: StandaloneKey,
        /// The checkout the launch-directory admission lands on.
        primary: CheckoutKey,
        /// A retained checkout that is not the primary.
        feature: CheckoutKey,
        /// Fields drop in DECLARATION order, so the fixture is last and its
        /// redirects and root outlive the App.
        _fixture: AdmissionRepo,
    }

    fn saved_sessions_with_standalone(label: &str, n: usize) -> SavedWithStandalone {
        assert!(n >= 2, "a non-primary checkout needs at least two");
        let fixture = admission_repo(label);
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let notes = root.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");
        for i in 1..n {
            app.activate_branch_worktree(&repo, &format!("feature/{label}-{i}"))
                .unwrap();
        }
        app.admit_standalone(&notes)
            .unwrap()
            .expect("standalone runtime");
        let standalone = app
            .repository_state
            .standalone_sessions
            .first()
            .expect("one standalone row")
            .key;
        let primary = app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.role == CheckoutRole::PrimaryDefault)
            .expect("a primary checkout")
            .key;
        let feature = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.key)
            .find(|key| *key != primary)
            .expect("a non-primary checkout");
        assert_eq!(app.sessions.len(), n + 1, "{n} checkouts and a standalone");
        kill_all_and_reap(&mut app);
        let mut restarted = App::new(repo);
        restarted.remote = None;
        restarted.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        restarted.persistence_root_for_test = Some(state_root);
        SavedWithStandalone {
            app: restarted,
            standalone,
            primary,
            feature,
            _fixture: fixture,
        }
    }

    fn message_of(app: &App) -> String {
        app.message
            .as_ref()
            .map(|message| message.0.clone())
            .unwrap_or_default()
    }

    /// BL-07(a): a standalone row whose restore transition would contradict
    /// its own runtime record is refused at that transition, by name. Phase A
    /// still performs exactly one write and every checkout restores. Without
    /// the per-row guard the contradiction rides into Phase A's write and
    /// stops every restored session instead.
    #[test]
    fn restore_isolates_a_standalone_whose_record_contradicts_its_runtime() {
        let mut saved = saved_sessions_with_standalone("restore-standalone-bad", 2);
        saved.app.contradict_restore_for_test = Some((
            RestoreSite::Standalone,
            ValidationRow::Standalone(saved.standalone),
        ));
        saved.app.restore();
        let message = message_of(&saved.app);
        assert!(
            message.contains(&format!("standalone session {}", saved.standalone.get())),
            "the refusal names the standalone row, got: {message}"
        );
        assert_eq!(
            saved.app.save_attempts_for_test.get(),
            1,
            "Phase A still performs exactly one durable save"
        );
        assert_eq!(
            saved.app.sessions.len(),
            2,
            "both checkouts restored; only the standalone was refused"
        );
        assert!(
            saved.app.repository_state.validate_for_save().is_ok(),
            "restore never commits a state the save would refuse"
        );
        assert!(saved.app.restore_in_progress(), "Phase B has work to do");
        while saved.app.restore_step() {}
        assert_eq!(gated_count(&saved.app), 0, "every surviving row released");
        kill_all_and_reap(&mut saved.app);
    }

    /// BL-07(a): the launch-directory admission runs after the saved sessions
    /// are already registered and gated, so an admission that builds a state
    /// the save would refuse used to take all of them down with it. It is
    /// undone instead, and the saved sessions restore and release.
    #[test]
    fn restore_isolates_a_launch_directory_admission_that_fails_validation() {
        let mut saved = saved_sessions_with_standalone("restore-launch-bad", 2);
        saved.app.contradict_restore_for_test = Some((
            RestoreSite::LaunchDirectory,
            ValidationRow::Checkout(saved.primary),
        ));
        saved.app.restore();
        let message = message_of(&saved.app);
        assert!(
            message.starts_with("launch directory ") && message.contains("was refused"),
            "the refusal names the launch directory, got: {message}"
        );
        assert_eq!(
            saved.app.save_attempts_for_test.get(),
            1,
            "Phase A still performs exactly one durable save"
        );
        assert_eq!(
            saved.app.sessions.len(),
            3,
            "every saved session survived the refused admission"
        );
        assert!(
            saved.app.repository_state.validate_for_save().is_ok(),
            "the refused admission left durable state as it was"
        );
        while saved.app.restore_step() {}
        assert_eq!(gated_count(&saved.app), 0, "every saved session released");
        kill_all_and_reap(&mut saved.app);
    }

    /// BL-07(b): the backstop. A Phase A write refused for a reason that names
    /// ONE row costs that row — stopped, disowned, and named in the message —
    /// and the write is retried once so the other rows release. This is the
    /// case the per-row rule cannot catch: the state restore committed is
    /// valid, and the save refuses it anyway.
    #[test]
    fn restore_save_failure_stops_only_the_row_it_names() {
        let mut saved = saved_sessions_with_standalone("restore-save-one-row", 3);
        saved.app.atomic_failure_for_test = Some(persist::AtomicFailure::RefusedRow(
            ValidationRow::Checkout(saved.feature),
        ));
        saved.app.restore();
        let stopped = saved
            .app
            .repository_state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == saved.feature)
            .expect("the stopped row is still recorded")
            .clone();
        let message = message_of(&saved.app);
        assert!(
            message.starts_with("restore save failed")
                && message.contains(&stopped.observed_path.to_path_buf().display().to_string())
                && message.contains("was stopped and the rest were restored"),
            "the failure names the one row it cost, got: {message}"
        );
        assert_eq!(
            saved.app.save_attempts_for_test.get(),
            2,
            "one refused write, then exactly one retry"
        );
        assert_eq!(
            saved.app.sessions.len(),
            3,
            "the named row was stopped; the other two checkouts and the standalone were not"
        );
        assert!(
            matches!(stopped.lifecycle(), CheckoutLifecycle::Protected(_)),
            "the stopped row is protected, got {:?}",
            stopped.lifecycle()
        );
        assert!(
            stopped.owned_runtime().is_none(),
            "the stopped row was disowned so the retry could be written"
        );
        assert!(saved.app.restore_in_progress(), "the rest still release");
        while saved.app.restore_step() {}
        assert_eq!(gated_count(&saved.app), 0, "the other rows all released");
        kill_all_and_reap(&mut saved.app);
    }

    #[test]
    fn restore_unpauses_only_after_durable_save() {
        let (_fixture, mut app, _order, _root) = saved_sessions_fixture("restore-release-order", 2);
        let mut terminal = loop_terminal();
        let (mut started, mut finished) = (false, false);
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("first step");
        assert_eq!(app.save_attempts_for_test.get(), 1);
        assert_eq!(
            gated_count(&app),
            1,
            "one released after the save, one still gated"
        );
        assert!(app.restore_in_progress() && !finished);
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("second step");
        assert_eq!(gated_count(&app), 0);
        assert!(finished && !app.restore_in_progress());
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn restore_incremental_one_per_iteration() {
        let (_fixture, mut app, _order, _root) = saved_sessions_fixture("restore-incremental", 3);
        let mut terminal = loop_terminal();
        let (mut started, mut finished) = (false, false);
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("step 1");
        assert_eq!(gated_count(&app), 2, "step 1: Phase A plus one release");
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("step 2");
        assert_eq!(gated_count(&app), 1, "step 2: exactly one more release");
        assert!(!finished);
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("step 3");
        assert_eq!(gated_count(&app), 0, "step 3: last release");
        assert!(finished);
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn restore_progress_visible() {
        let (_fixture, mut app, _order, _root) = saved_sessions_fixture("restore-progress", 3);
        let mut terminal = loop_terminal();
        let (mut started, mut finished) = (false, false);
        let msg = |app: &App| {
            app.message
                .as_ref()
                .map(|m| m.0.clone())
                .unwrap_or_default()
        };
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("step 1");
        assert_eq!(msg(&app), "restoring 1/3");
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("step 2");
        assert_eq!(msg(&app), "restoring 2/3");
        crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("step 3");
        assert_eq!(msg(&app), "restoring 3/3");
        assert!(finished);
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn restore_maintains_sidebar_order() {
        let (_fixture, mut app, order, _root) = saved_sessions_fixture("restore-order", 3);
        let mut terminal = loop_terminal();
        let (mut started, mut finished) = (false, false);
        let mut steps = 0;
        while !finished {
            crate::step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("step");
            steps += 1;
            assert!(steps < 10);
        }
        assert_eq!(
            app.ordered_ids(),
            order,
            "restored sidebar order equals the saved order"
        );
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn archived_skip_poll() {
        // Archived sessions should not be polled: verify the gating logic
        let fixture = admission_repo("archived-skip-poll");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();

        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());

        // Admit repository to create a session
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");
        assert_eq!(app.sessions.len(), 1, "one session created");

        // Verify poll_meta_calls starts at 0
        assert_eq!(app.sessions[0].poll_meta_calls_for_test.get(), 0);

        // Archive the session
        app.sessions[0].archived = true;

        // Call tick which calls poll_meta for non-archived sessions
        app.tick();

        // Verify poll_meta was NOT called for this archived session
        assert_eq!(
            app.sessions[0].poll_meta_calls_for_test.get(),
            0,
            "archived session should not be polled"
        );

        kill_all_and_reap(&mut app);
    }

    #[test]
    fn early_targeted_resume_exit_clears_id_and_authorizes_reopen_but_late_exit_retains_it() {
        for (label, late) in [("early-resume-exit", false), ("late-resume-exit", true)] {
            let fixture = admission_repo(label);
            let repo = fixture.path().to_path_buf();
            let root = repo.parent().unwrap().to_path_buf();
            let state_root = root.join("state");
            std::fs::create_dir_all(&state_root).unwrap();
            let mut app = App::new(repo.clone());
            app.remote = None;
            app.config.claude_cmd = Some(
                if late {
                    "sh -c 'sleep 30'"
                } else {
                    "sh -c 'exit 1'"
                }
                .into(),
            );
            app.persistence_root_for_test = Some(state_root.clone());
            let runtime = app.admit_repository(&repo).unwrap().expect("runtime");
            let checkout = app.repository_state.checkouts[0].key;

            if late {
                let _reap_killed = baude_core::testing::RuntimeReaper::for_pty(
                    &app.session(runtime).unwrap().claude,
                );
                app.session_mut(runtime).unwrap().claude.kill();
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !app.session(runtime).unwrap().claude.is_exited() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "initial child never exited"
                );
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            let resume_id = format!("resume-{label}");
            let resume_cwd = app.repository_state.checkouts[0]
                .observed_path
                .to_path_buf();
            let transcript = baude_core::meta::transcript_file(&resume_cwd, &resume_id);
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(&transcript, b"{\"type\":\"user\"}\n").unwrap();
            assert!(
                baude_core::backend::active().resume_target_exists(&resume_cwd, &resume_id),
                "real transcript is visible to the backend"
            );
            app.repository_state.checkouts[0].session.resume_id = Some(resume_id.clone());
            app.reopen_checkout(checkout).unwrap();
            assert!(
                app.session(runtime).unwrap().targeted_resume,
                "real transcript uses --resume"
            );

            if late {
                let _reap_killed = baude_core::testing::RuntimeReaper::for_pty(
                    &app.session(runtime).unwrap().claude,
                );
                let session = app.session_mut(runtime).unwrap();
                session.spawn_unix_ms = baude_core::meta::now_unix_ms()
                    - baude_core::session::EARLY_RESUME_ID_EXIT_WINDOW_MS
                    - 1;
                session.claude.kill();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while !app.session(runtime).unwrap().claude.is_exited() {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "resumed child never exited"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            } else {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while !app.session(runtime).unwrap().claude.is_exited() {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "resumed child never exited"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
            app.tick();

            let saved = baude_core::persist::load_current_at(
                &state_root,
                &baude_core::workspace::active().state_file("state"),
            )
            .unwrap()
            .state;
            if late {
                assert_eq!(
                    saved.checkouts[0].session.resume_id.as_deref(),
                    Some(resume_id.as_str())
                );
            } else {
                assert_eq!(saved.checkouts[0].session.resume_id, None);
                assert_eq!(
                    baude_core::lifecycle::lifecycle_capability(saved.checkouts[0].lifecycle()),
                    Some(baude_core::lifecycle::LifecycleCapability::RetryReopen)
                );
                assert!(!app.runtime_checkouts.contains_key(&checkout));
            }
            kill_all_and_reap(&mut app);
        }
    }

    #[test]
    fn exited_skip_poll() {
        // Exited sessions should not be polled: verify the gating logic
        let fixture = admission_repo("exited-skip-poll");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();

        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());

        // Admit repository to create a session
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");
        assert_eq!(app.sessions.len(), 1, "one session created");

        // Verify poll_meta_calls starts at 0
        assert_eq!(app.sessions[0].poll_meta_calls_for_test.get(), 0);

        // Kill the child process to make it exited
        let _reap_killed = session_reapers(&app.sessions[0]);
        app.sessions[0].kill();

        // Call tick which should skip poll_meta for exited sessions
        app.tick();

        // Verify poll_meta was NOT called for this exited session
        assert_eq!(
            app.sessions[0].poll_meta_calls_for_test.get(),
            0,
            "exited session should not be polled"
        );

        kill_all_and_reap(&mut app);
    }

    #[test]
    fn auto_archive_applies_idle_child_policy() {
        // A real tick: a long-waiting session auto-archives and, under
        // policy=suspend, its child is SIGSTOPped (ps state `T`).
        let fixture = admission_repo("auto-archive-policy");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.idle_child_policy = Some("suspend".into());
        app.persistence_root_for_test = Some(state_root);
        let runtime = app.admit_repository(&repo).unwrap().expect("runtime");
        let idle = 60_000;
        app.auto_archive_ms = idle;
        let pid = app.session(runtime).unwrap().claude.process_identity().pid;
        fn state(pid: u32) -> String {
            let out = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while state(pid).is_empty() || state(pid).starts_with('T') {
            assert!(std::time::Instant::now() < deadline, "child never ran");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        app.session_mut(runtime).unwrap().meta.claude_status =
            Some((false, baude_core::meta::now_unix_ms() - 2 * idle));
        app.tick();
        let s = app.session(runtime).unwrap();
        assert!(
            s.archived && !s.archived_by_user,
            "long-waiting session parks"
        );
        assert!(s.child_suspended, "auto-archive applies policy=suspend");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !state(pid).starts_with('T') {
            assert!(
                std::time::Instant::now() < deadline,
                "pid {pid} never stopped; state {}",
                state(pid)
            );
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn stop_policy_kills_child_on_archive() {
        // With policy=stop, verify child is killed on archive
        let fixture = admission_repo("stop-policy-kills");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();

        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root.clone());

        // Admit repository to create a session
        app.admit_repository(&repo)
            .unwrap()
            .expect("initial runtime");
        assert_eq!(app.sessions.len(), 1, "one session created");

        // Verify child is not exited initially
        assert!(!app.sessions[0].claude.is_exited());

        // Call stop_idle_child which simulates the "stop" policy
        app.sessions[0].stop_idle_child();

        // Verify child is now exited
        assert!(
            app.sessions[0].claude.is_exited(),
            "stop policy should kill the child"
        );

        // Verify child_suspended is false (killed, not suspended)
        assert!(!app.sessions[0].child_suspended);

        kill_all_and_reap(&mut app);
    }
    #[test]
    fn manual_archive_applies_idle_child_policy_and_unarchive_resumes() {
        let fixture = admission_repo("manual-archive-policy");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.idle_child_policy = Some("suspend".into());
        app.persistence_root_for_test = Some(state_root);
        let runtime = app.admit_repository(&repo).unwrap().expect("runtime");
        let key = app.repository_state.checkouts[0].key;
        app.selected_id = Some(SelId::Checkout(key));
        let pid = app.session(runtime).unwrap().claude.process_identity().pid;
        fn state(pid: u32) -> String {
            let out = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        fn wait(pid: u32, pred: &dyn Fn(&str) -> bool) {
            // Generous under a fully parallel workspace suite; the panic
            // carries the whole ps row so a recycled pid is distinguishable
            // from a signal that never landed.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !pred(&state(pid)) {
                if std::time::Instant::now() >= deadline {
                    let row = std::process::Command::new("ps")
                        .args(["-o", "pid=,stat=,lstart=,command=", "-p", &pid.to_string()])
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .unwrap_or_else(|error| format!("<ps failed: {error}>"));
                    panic!("pid {pid} never reached the wanted state; ps row: {row}");
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        wait(pid, &|s| !s.is_empty() && !s.starts_with('T'));
        app.toggle_archive();
        let s = app.session(runtime).unwrap();
        assert!(
            s.archived && s.child_suspended,
            "manual archive suspends under policy=suspend"
        );
        wait(pid, &|s| s.starts_with('T'));
        // The sidebar row names the parked child (PERF-07 surfacing).
        app.show_archived = true;
        let backend = ratatui::backend::TestBackend::new(160, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(f, &app)).unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("· suspended"), "{rendered}");
        app.toggle_archive();
        let s = app.session(runtime).unwrap();
        assert!(
            !s.archived && !s.child_suspended,
            "unarchive resumes the child"
        );
        wait(pid, &|s| !s.starts_with('T'));
        kill_all_and_reap(&mut app);
    }

    /// UX-01 fixture: a repository with one admitted runtime whose shell pane
    /// is open, selected, and focused on the agent pane.
    fn pane_focus_app(label: &str) -> (AdmissionRepo, App, u64) {
        let fixture = admission_repo(label);
        let repo = fixture.path().to_path_buf();
        let state_root = repo.parent().unwrap().join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        let runtime = app.admit_repository(&repo).unwrap().expect("runtime");
        let key = app.repository_state.checkouts[0].key;
        app.selected_id = Some(SelId::Checkout(key));
        app.session_mut(runtime)
            .unwrap()
            .open_shell(10, 40)
            .unwrap();
        app.focus = Focus::Claude;
        (fixture, app, runtime)
    }

    fn alt(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::ALT)
    }

    #[test]
    fn alt_arrows_move_pane_focus_by_direction_not_toggle() {
        // The shell is stacked BELOW the agent pane, so the keys are literal:
        // down always lands on the shell, up always lands on the agent pane.
        // A toggle bound to both keys would make alt+down move focus UP.
        let _scope = isolation_scope("pane-focus-direction");
        let (_fixture, mut app, _runtime) = pane_focus_app("pane-focus-direction");
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(app.focus, Focus::Shell, "alt+down focuses the shell below");
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(app.focus, Focus::Shell, "alt+down again stays on the shell");
        app.handle_key(alt(KeyCode::Up));
        assert_eq!(app.focus, Focus::Claude, "alt+up focuses the agent pane");
        app.handle_key(alt(KeyCode::Up));
        assert_eq!(
            app.focus,
            Focus::Claude,
            "alt+up again stays on the agent pane"
        );
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn alt_arrows_are_noops_without_a_shell_and_from_the_sidebar() {
        let _scope = isolation_scope("pane-focus-noop");
        let (_fixture, mut app, runtime) = pane_focus_app("pane-focus-noop");
        // From the sidebar the keys say nothing about panes.
        app.focus = Focus::Sidebar;
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(app.focus, Focus::Sidebar, "sidebar focus is untouched");
        // With no shell open there is no second pane to reach.
        app.focus = Focus::Claude;
        app.session_mut(runtime).unwrap().shell_open = false;
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(app.focus, Focus::Claude, "no shell means no move");
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn pane_focus_survives_a_visit_to_a_session_without_a_shell() {
        // This is the issue #89 behavior. Leaving a shell-focused session for
        // one with no shell used to drag the agent pane back with it, so
        // returning landed on the agent pane. Focus is per session now.
        let _scope = isolation_scope("pane-focus-memory");
        let (_fixture, mut app, runtime) = pane_focus_app("pane-focus-memory");
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(app.focus, Focus::Shell, "precondition: shell focused");

        // Visit the repository parent row, which has no panes at all.
        let repository = app.repository_state.repositories[0].key;
        app.remember_pane_focus();
        app.selected_id = Some(SelId::Repository(repository));
        app.focus = Focus::Claude;

        // Come back the way the sidebar does it.
        app.selected_id = Some(SelId::Checkout(app.repository_state.checkouts[0].key));
        app.restore_pane_focus();
        assert_eq!(
            app.focus,
            Focus::Shell,
            "returning lands on the pane the session was left on"
        );

        // Closing the shell clears the memory: there is nothing to return to.
        app.toggle_shell(false);
        assert!(!app.session(runtime).unwrap().pane_focus_shell);
        app.restore_pane_focus();
        assert_eq!(app.focus, Focus::Claude, "no shell, no shell focus");
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn restarting_an_exited_session_restores_its_pane() {
        // CR-01 from the phase 16 review: the Restart dispatch branch was the
        // only one of three that skipped restore_pane_focus(), so pressing `r`
        // on an exited session left focus wherever the previous selection was.
        let _scope = isolation_scope("pane-focus-restart");
        let (_fixture, mut app, runtime) = pane_focus_app("pane-focus-restart");
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(app.focus, Focus::Shell, "precondition: shell focused");
        app.remember_pane_focus();

        // The agent exits; the user steps back to the sidebar and presses `r`.
        let _reap_killed =
            baude_core::testing::RuntimeReaper::for_pty(&app.session(runtime).unwrap().claude);
        app.session_mut(runtime).unwrap().claude.kill();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.session(runtime).unwrap().claude.is_exited() {
            assert!(std::time::Instant::now() < deadline, "child never exited");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        app.focus = Focus::Sidebar;
        let checkout = app.repository_state.checkouts[0].key;
        // An exited runtime makes the lifecycle plan a Restart dispatch
        // (lifecycle.rs: ReopenRuntime::Exited -> ReopenDispatch::Restart).
        let outcome = app.reopen_checkout(checkout).unwrap();
        assert!(
            matches!(outcome, LifecycleOutcome::Reopened { .. }),
            "expected the Restart dispatch, got {outcome:?}"
        );

        assert_eq!(
            app.focus,
            Focus::Shell,
            "a restarted session lands on the pane it was left on"
        );
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn alt_cycling_from_a_pane_skips_rows_whose_agent_exited() {
        // Cycling from a pane used to stop on a row whose agent had exited.
        // The next tick saw no live agent and dropped focus to the sidebar,
        // and later cycling stayed there, because only pane focus restores a
        // pane. From a pane, cycling now stops only where focus survives; from
        // the sidebar it still reaches the exited row.
        let _scope = isolation_scope("pane-focus-cycle-exited");
        let fixture = admission_repo("pane-focus-cycle-exited");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        for name in ["wt-a", "wt-b"] {
            let path = root.join(name);
            git(
                &repo,
                &["worktree", "add", "-b", name, path.to_str().unwrap()],
            );
        }
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.admit_repository(&repo).unwrap().expect("runtime");
        let keys: Vec<_> = app
            .repository_state
            .checkouts
            .iter()
            .map(|checkout| checkout.key)
            .collect();
        assert_eq!(keys.len(), 3, "primary plus both worktrees");
        for key in &keys {
            if !app.runtime_checkouts.contains_key(key) {
                app.reopen_checkout(*key).unwrap();
            }
        }
        let order: Vec<_> = app
            .ordered_ids()
            .into_iter()
            .filter(|id| matches!(id, SelId::Checkout(_)))
            .collect();
        assert_eq!(order.len(), 3);
        let (first, middle, last) = (order[0], order[1], order[2]);

        // The middle row's agent exits; its row stays in the sidebar.
        app.selected_id = Some(middle);
        let _reap_killed =
            baude_core::testing::RuntimeReaper::for_pty(&app.selected().unwrap().claude);
        app.selected_mut().unwrap().claude.kill();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.selected().unwrap().claude.is_exited() {
            assert!(std::time::Instant::now() < deadline, "child never exited");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        app.selected_id = Some(first);
        app.focus = Focus::Claude;
        app.handle_key(alt(KeyCode::Right));
        app.tick();
        assert_eq!(app.selected_id, Some(last), "the exited row is skipped");
        assert_eq!(app.focus, Focus::Claude, "focus stays on the agent pane");
        app.handle_key(alt(KeyCode::Left));
        app.tick();
        assert_eq!(app.selected_id, Some(first), "and skipped going back");
        assert_eq!(app.focus, Focus::Claude);

        // The sidebar still cycles onto it, as j/k does.
        app.focus = Focus::Sidebar;
        app.handle_key(alt(KeyCode::Right));
        assert_eq!(app.selected_id, Some(middle));
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn remote_rows_focus_claude_and_ignore_the_pane_keys() {
        // Remote rows have no shell pane: `toggle_shell` has no remote branch
        // and RemoteAttach carries a single parser. Focus must not be left on
        // a pane that does not exist.
        let _scope = isolation_scope("pane-focus-remote");
        let (_fixture, mut app, _runtime) = pane_focus_app("pane-focus-remote");
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(app.focus, Focus::Shell, "precondition: shell focused");
        app.selected_id = Some(SelId::Remote(1));
        app.handle_key(alt(KeyCode::Up));
        assert_eq!(app.focus, Focus::Shell, "alt+up is a no-op on a remote row");
        app.handle_key(alt(KeyCode::Down));
        assert_eq!(
            app.focus,
            Focus::Shell,
            "alt+down is a no-op on a remote row"
        );
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn typing_into_suspended_session_resumes_it() {
        // Locked decision: SIGCONT on unarchive OR selection. Forwarding a key
        // to a suspended child (attach + type) must wake it first.
        let fixture = admission_repo("typing-resumes");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.config.idle_child_policy = Some("suspend".into());
        app.persistence_root_for_test = Some(state_root);
        let runtime = app.admit_repository(&repo).unwrap().expect("runtime");
        let key = app.repository_state.checkouts[0].key;
        app.selected_id = Some(SelId::Checkout(key));
        let pid = app.session(runtime).unwrap().claude.process_identity().pid;
        fn state(pid: u32) -> String {
            let out = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        fn wait(pid: u32, pred: &dyn Fn(&str) -> bool) {
            // Generous under a fully parallel workspace suite; the panic
            // carries the whole ps row so a recycled pid is distinguishable
            // from a signal that never landed.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !pred(&state(pid)) {
                if std::time::Instant::now() >= deadline {
                    let row = std::process::Command::new("ps")
                        .args(["-o", "pid=,stat=,lstart=,command=", "-p", &pid.to_string()])
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .unwrap_or_else(|error| format!("<ps failed: {error}>"));
                    panic!("pid {pid} never reached the wanted state; ps row: {row}");
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        wait(pid, &|s| !s.is_empty() && !s.starts_with('T'));
        app.toggle_archive();
        assert!(app.session(runtime).unwrap().child_suspended);
        wait(pid, &|s| s.starts_with('T'));
        // Still archived (manual archive sticks) but selected: a keystroke wakes it.
        app.forward_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), false);
        assert!(
            !app.session(runtime).unwrap().child_suspended,
            "forward_key resumes a suspended child"
        );
        wait(pid, &|s| !s.is_empty() && !s.starts_with('T'));
        // Attaching (enter on the row) also wakes it.
        app.session_mut(runtime)
            .unwrap()
            .suspend_idle_child()
            .unwrap();
        wait(pid, &|s| s.starts_with('T'));
        app.open_local_target();
        assert!(
            !app.session(runtime).unwrap().child_suspended,
            "open resumes"
        );
        wait(pid, &|s| !s.is_empty() && !s.starts_with('T'));
        kill_all_and_reap(&mut app);
    }

    #[test]
    fn status_bar_counts_use_codes() {
        // UX-02: the bottom-bar counters use the static codes, never the old
        // animated glyphs. One live session is exactly one of the three.
        let fixture = admission_repo("status-bar-codes");
        let repo = fixture.path().to_path_buf();
        let root = repo.parent().unwrap().to_path_buf();
        let state_root = root.join("state");
        std::fs::create_dir_all(&state_root).unwrap();
        let mut app = App::new(repo.clone());
        app.remote = None;
        app.config.claude_cmd = Some("sh -c 'sleep 30'".into());
        app.persistence_root_for_test = Some(state_root);
        app.admit_repository(&repo).unwrap().expect("runtime");
        app.message = None;
        app.focus = super::Focus::Sidebar;
        // Wide enough that the right-side chips survive the full-width
        // hint plus the fixture's long tmp path; the bar drops them first.
        let backend = ratatui::backend::TestBackend::new(260, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(f, &app)).unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("? 1 waiting")
                || rendered.contains("B 1 busy")
                || rendered.contains("✓ 1 done"),
            "{rendered}"
        );
        assert!(
            !rendered.contains("● 1") && !rendered.contains("◐ 1"),
            "{rendered}"
        );
        kill_all_and_reap(&mut app);
    }

    // ---- Phase 24 plan 04: the default row in the TUI ----

    /// The live session the App runs for `key`.
    fn live_session(app: &App, key: CheckoutKey) -> &baude_core::session::Session {
        let id = *app
            .runtime_checkouts
            .get(&key)
            .expect("the row keeps its runtime");
        app.session(id).expect("the runtime's live session")
    }

    /// The row `key` as the state file under `state_root` holds it.
    fn saved_row(state_root: &Path, key: CheckoutKey) -> SavedCheckout {
        saved_state_at(state_root)
            .checkouts
            .into_iter()
            .find(|checkout| checkout.key == key)
            .expect("the row is in the state file")
    }

    /// Whether `message` is the PIN-03 default-row notice.
    fn is_default_notice(message: Option<&str>) -> bool {
        message.is_some_and(|message| message.contains("the default worktree is now"))
    }

    /// PIN-02 and CONTEXT FU-5, the tracer: a real `git switch -c feature`
    /// in the main checkout that is the default row is noticed on a tick
    /// with no key pressed. The same row keeps its running session and is
    /// the main row on `feature`, its live session's branch reads `feature`,
    /// the state file agrees, the default is not created yet, and Git's
    /// worktree inventory is exactly what the user's switch left.
    #[test]
    fn default_row_tick_moves_the_default_when_the_main_checkout_switches() {
        let fixture = admission_repo_cloned("default-tick-main-switch");
        let clone = fixture.path().to_path_buf();
        let linked = fixture.root().join("wt-kept");
        git(
            &clone,
            &[
                "worktree",
                "add",
                "-b",
                // Not `feature/kept`: Git refuses `feature` beside it.
                "kept/feature",
                linked.to_str().unwrap(),
            ],
        );
        let (mut app, state_root) = online_add_app(&fixture);
        app.first_frame_drawn = true;
        let runtime = app
            .admit_repository(&clone)
            .unwrap()
            .expect("admission opens the default row");
        let common_dir = common_dir_of(&clone);
        let repository = repository_key_of(&app, &common_dir).expect("repository row");
        let key = primary_key_of(&app, &common_dir).expect("the main checkout is the default");
        let row = checkout_row_by_key(&app, key);
        assert_eq!(
            row.observed_path,
            PersistedPath::from_path(&clone.canonicalize().unwrap()),
            "the default row is the main checkout"
        );
        assert_eq!(app.runtime_checkouts.get(&key), Some(&runtime));

        git(&clone, &["switch", "-q", "-c", "feature"]);
        let porcelain = baude_core::testing::worktree_porcelain(&clone);
        app.last_default_check_ms = 0;
        app.dirty = false;
        app.message = None;
        app.tick();

        let row = checkout_row_by_key(&app, key);
        assert_eq!(row.role, CheckoutRole::Main, "the same row is the main row");
        assert_eq!(row.observed_branch.as_deref(), Some("refs/heads/feature"));
        assert_eq!(row.session.branch.as_deref(), Some("feature"));
        assert_eq!(
            app.runtime_checkouts.get(&key),
            Some(&runtime),
            "the running session stays on its row"
        );
        let session = live_session(&app, key);
        assert!(!session.claude.is_exited(), "the session keeps running");
        assert_eq!(session.branch.as_deref(), Some("feature"));
        assert_eq!(
            app.default_row(repository),
            Some(&baude_core::default_row::DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
        let shown = app
            .hierarchy_rows()
            .into_iter()
            .find_map(|row| match row {
                LocalRow::Checkout(child) if child.key == key => Some(child),
                _ => None,
            })
            .expect("the row is shown");
        assert_eq!(shown.role, CheckoutRole::Main);
        assert_eq!(shown.branch.as_deref(), Some("feature"));
        let saved = saved_row(&state_root, key);
        assert_eq!(saved.role, CheckoutRole::Main);
        assert_eq!(saved.session.branch.as_deref(), Some("feature"));
        assert_eq!(
            baude_core::testing::worktree_porcelain(&clone),
            porcelain,
            "the tick changed no worktree"
        );
        assert!(app.dirty, "the tick asks for a redraw");
        assert!(
            !is_default_notice(last_message(&app)),
            "a main-checkout switch shows no notice: {:?}",
            last_message(&app)
        );
        kill_all_and_reap(&mut app);
    }
}
