//! The one rule that decides a repository's default row (phase 24).
//!
//! The TUI, the daemon and the PWA all show a repository's default row, and
//! before this module each surface derived it on its own, from a role that
//! followed every `git switch`. Here one pure decision reads one Git
//! snapshot and the advisory suppression facts and says which checkout fills
//! the repository's default slot, or why none does: [`DefaultRow`]. Both
//! binaries call it and both project its result through [`describe_default`],
//! so they cannot disagree (PIN-05).
//!
//! Contract:
//!
//! - [`plan_default_transition`] is pure: no Git, no file write, no clock.
//! - [`apply_default_transition`] applies a plan to a clone of the state,
//!   validates the clone with `validate_for_save` and only then commits it,
//!   so a refused transition leaves the state byte-for-byte unchanged (BL-07).
//! - Nothing here runs a Git command that changes a checkout or a worktree:
//!   no switch, checkout, reset, fetch, `worktree add`, `worktree remove` or
//!   branch deletion. [`gather_default_facts`] only reads. The one exception
//!   is [`open_default_worktree`], the only path allowed to create a default
//!   worktree, which runs only on an explicit open: a plain `worktree add`
//!   through `git::ensure_default_worktree`, and a plain `worktree remove`
//!   compensating its own failure. It never forces and never switches the
//!   main checkout.
//! - [`head_fingerprint`] stats files and starts no process, so callers can
//!   poll it every tick to notice a `git switch` without running Git.
//! - A transition writes only existing [`SavedCheckout`] fields: the role,
//!   the observed branch and the retained session branch, plus a newly
//!   adopted row. It never writes a lifecycle or an owned runtime. A re-roled
//!   row keeps every protection, `IdentityChanged`, `BranchChanged` and
//!   `Detached` included, until a later `git::reconcile_checkout`, which
//!   verifies the recorded common directory, the path and the lock state
//!   before it compares branches, lifts it through
//!   `lifecycle::record_checkout_reconciliation`. Inventory facts alone never
//!   prove that a listed folder still points back to this repository.
//! - The not-yet-created default lives in memory only, as
//!   [`DefaultRow::NotCreated`], derived from the resolved default branch and
//!   the absence of a checkout on it. Nothing new is persisted, so no schema
//!   change is needed before Phase 25.
//! - Adoption and promotion never set `managed_by_baude`: an adopted row is
//!   always the user's, and a promoted row keeps its own value, so removal's
//!   disk rule can never delete a directory baude did not make.
//!
//! Tests build [`DefaultFacts`] directly with an explicit
//! [`git::ManagedScope::new`] and explicit suppression facts, or gather them
//! from a real repository under a fixture redirect.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::breadcrumbs::folder_key;
use crate::git::{
    self, DefaultBranch, DefaultBranchUnavailable, DefaultHolder, HeldBranch, ManagedScope,
    ReconciliationUnavailable, RepositoryDiscoveryError, RepositorySnapshot, WorktreeRecord,
};
use crate::repository::{
    AllocationError, CheckoutKey, CheckoutLifecycle, CheckoutRole, PersistedPath, RepositoryKey,
    RepositoryState, RetainedSessionState, SavedCheckout, ValidationError,
};

/// What fills a repository's default slot.
///
/// The slot is the primary noun; a checkout's `CheckoutRole::PrimaryDefault`
/// only marks which checkout fills it when it is a [`DefaultRow::Checkout`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultRow {
    /// This checkout is on the resolved default branch and usable.
    Checkout(CheckoutKey),
    /// Nothing holds the default branch; baude creates its worktree only
    /// when the user opens the row.
    NotCreated { branch: String },
    /// The default branch is held where baude cannot use it. `retained`
    /// names a `PrimaryDefault` row kept at the holder's path, which is
    /// still not a usable default.
    Held {
        branch: String,
        reason: HeldReason,
        retained: Option<CheckoutKey>,
    },
    /// The default branch cannot be resolved; `reason` is
    /// `DefaultBranchUnavailable::public_message()`, never a guessed branch.
    Unresolved { reason: String },
    /// The user removed the repository's default checkout from baude.
    Removed,
}

/// Why the default branch is held where baude cannot use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeldReason {
    /// Another workspace's managed worktree has the branch (#149).
    OtherWorkspace(HeldBranch),
    /// The user removed the worktree at `path` from baude.
    RemovedFromBaude { path: PathBuf },
    /// Git records the worktree at `path` as locked, or as missing and prunable.
    Unusable { path: PathBuf, locked: bool },
    /// Git lists `path` on the default branch, but it does not check out as
    /// this repository's worktree.
    Unverified { path: PathBuf },
}

impl fmt::Display for HeldReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OtherWorkspace(held) => write!(f, "{held}"),
            Self::RemovedFromBaude { path } => write!(
                f,
                "{} was removed from baude; open that folder to bring it back",
                path.display()
            ),
            Self::Unusable { path, locked: true } => write!(
                f,
                "{} is locked; unlock it with git worktree unlock to use it as the default",
                path.display()
            ),
            Self::Unusable {
                path,
                locked: false,
            } => write!(
                f,
                "{} is missing or prunable; restore the folder or run git worktree prune",
                path.display()
            ),
            Self::Unverified { path } => write!(
                f,
                "{} is listed on the default branch but does not check out as this \
                 repository's worktree; repair or remove it with git worktree",
                path.display()
            ),
        }
    }
}

/// Everything one transition reads, gathered once per repository.
#[derive(Clone, Debug)]
pub struct DefaultFacts {
    pub snapshot: RepositorySnapshot,
    pub default: Result<DefaultBranch, DefaultBranchUnavailable>,
    pub scope: ManagedScope,
    /// Every path the shared suppression store records for this repository,
    /// whether or not Git still lists it, as `folder_key` spells it.
    pub suppressed: Vec<PathBuf>,
    /// The removed primary checkout's path, when the store records one.
    pub removed_primary: Option<PathBuf>,
    /// The verified membership of the linked default-branch holder:
    /// its path and `git::reconcile_checkout`'s answer for it.
    pub holder_check: Option<(PathBuf, Result<(), ReconciliationUnavailable>)>,
}

impl DefaultFacts {
    /// Facts for `snapshot` and `default` with the active workspace's scope
    /// and the shared suppression store under `persist::config_dir()`.
    /// Leaves `holder_check` empty; [`gather_default_facts`] fills it.
    ///
    /// Convergence contract (PIN-05): `default` must be the offline
    /// `git::resolve_default_branch` over the refs as recorded at that
    /// moment, never an online proposal's answer. A proposal only records
    /// refs; the transition after it resolves offline, so the TUI and the
    /// daemon decide the default row from the same recorded refs.
    pub fn read(
        snapshot: RepositorySnapshot,
        default: Result<DefaultBranch, DefaultBranchUnavailable>,
    ) -> Self {
        let config = crate::persist::config_dir();
        let suppressed = crate::suppression::paths_for(&config, &snapshot.common_dir);
        let removed_primary = crate::suppression::removed_primary(&config, &snapshot.common_dir);
        Self {
            snapshot,
            default,
            scope: ManagedScope::active(),
            suppressed,
            removed_primary,
            holder_check: None,
        }
    }

    /// Whether the shared store records `path` for this repository, compared
    /// through `folder_key` as `suppression::is_suppressed` compares it.
    pub fn is_suppressed(&self, path: &Path) -> bool {
        let key = folder_key(path);
        self.suppressed.iter().any(|entry| folder_key(entry) == key)
    }

    /// Whether `path` is the removed primary checkout the store records.
    pub fn is_removed_primary(&self, path: &Path) -> bool {
        self.removed_primary
            .as_deref()
            .is_some_and(|removed| folder_key(removed) == folder_key(path))
    }
}

/// Why [`gather_default_facts`] could not produce facts.
#[derive(Debug)]
pub enum GatherDefaultError {
    Discovery(RepositoryDiscoveryError),
    /// The saved main worktree now belongs to another repository, or Git
    /// names another main worktree for it.
    IdentityChanged {
        expected_common_dir: PathBuf,
        observed_common_dir: PathBuf,
        expected_main_worktree: PathBuf,
        observed_main_worktree: PathBuf,
    },
}

impl fmt::Display for GatherDefaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discovery(_) => write!(f, "cannot inspect the saved main worktree with Git"),
            Self::IdentityChanged {
                expected_common_dir,
                observed_common_dir,
                expected_main_worktree,
                observed_main_worktree,
            } => write!(
                f,
                "repository identity changed: expected common directory {} and main worktree \
                 {}, found {} and {}",
                expected_common_dir.display(),
                expected_main_worktree.display(),
                observed_common_dir.display(),
                observed_main_worktree.display()
            ),
        }
    }
}

impl std::error::Error for GatherDefaultError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Discovery(error) => Some(error),
            Self::IdentityChanged { .. } => None,
        }
    }
}

/// Read the facts one transition needs for the repository whose saved row
/// records `main_worktree` (`observed_main_worktree`) and `common_dir`
/// (`observed_common_dir`). Runs no Git command that writes.
///
/// Discovery at `main_worktree` must report exactly those two paths, the
/// same path identity `git::reconcile_checkout` verifies with
/// `IdentityChanged` and `PathChanged`; otherwise this returns
/// [`GatherDefaultError::IdentityChanged`] and no facts, so a transition is
/// never applied from a main folder that now belongs to another repository.
/// Residual: a different clone made at the very same path has the same
/// common-directory path, which baude's saved identity cannot tell apart
/// today, exactly as `reconcile_checkout` cannot.
///
/// The default branch always comes from the offline
/// `git::resolve_default_branch` over the refs as recorded at that moment, so
/// two processes reading the same refs resolve the same default. This is the
/// convergence contract (PIN-05, review 24-03 cycle 2): an online add or
/// refresh records its answer with `git::apply_default_branch_proposal`
/// first, and the transition that follows gathers here, never from the
/// proposal, whose answer is the source of the refresh message only. A
/// refresh that rewrites `refs/remotes/<remote>/HEAD` may change the default,
/// which is intended, and both clients see the change on their next gather.
/// A detached main checkout resolves like any other, so its row is re-observed
/// with no branch and the default row moves (CONTEXT Detached-main).
///
/// When the default branch is held by a linked worktree of this workspace,
/// that worktree is verified with `git::reconcile_checkout` against the
/// repository's common directory, its path, its lock state and the default
/// branch, and the answer is stored in [`DefaultFacts::holder_check`]: the
/// pure planner calls a linked worktree usable only on that verified Ok.
pub fn gather_default_facts(
    main_worktree: &Path,
    common_dir: &Path,
) -> Result<DefaultFacts, GatherDefaultError> {
    let snapshot =
        git::discover_repository(main_worktree).map_err(GatherDefaultError::Discovery)?;
    if snapshot.common_dir != common_dir || snapshot.main_worktree != main_worktree {
        return Err(GatherDefaultError::IdentityChanged {
            expected_common_dir: common_dir.to_path_buf(),
            observed_common_dir: snapshot.common_dir,
            expected_main_worktree: main_worktree.to_path_buf(),
            observed_main_worktree: snapshot.main_worktree,
        });
    }
    let default = git::resolve_default_branch(&snapshot);
    Ok(DefaultFacts::read_verified(snapshot, default))
}

impl DefaultFacts {
    /// [`DefaultFacts::read`] plus the verified holder check that
    /// [`gather_default_facts`] performs: when the default branch is held by
    /// a linked worktree of this workspace, that worktree is verified with
    /// `git::reconcile_checkout` and the answer stored in
    /// [`DefaultFacts::holder_check`].
    ///
    /// For a caller that already holds a snapshot it discovered and
    /// identity-checked itself, such as an admission or a refresh, so it
    /// does not discover a second time (review 23-04). `default` follows the
    /// convergence contract on [`DefaultFacts::read`].
    pub fn read_verified(
        snapshot: RepositorySnapshot,
        default: Result<DefaultBranch, DefaultBranchUnavailable>,
    ) -> Self {
        let mut facts = Self::read(snapshot, default);
        if let Ok(default) = &facts.default {
            if let DefaultHolder::Linked(record) =
                git::find_default_holder(&facts.snapshot, default, &facts.scope)
            {
                let result = git::reconcile_checkout(
                    &facts.snapshot.common_dir,
                    &record.path,
                    Some(default.local_ref.as_str()),
                )
                .map(|_| ());
                facts.holder_check = Some((record.path, result));
            }
        }
        facts
    }
}

/// One role a transition changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleChange {
    pub checkout: CheckoutKey,
    pub from: CheckoutRole,
    pub to: CheckoutRole,
}

/// A row whose observed branch a transition sets: the full ref, `None` when
/// detached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reobservation {
    pub checkout: CheckoutKey,
    pub observed_branch: Option<String>,
}

/// A new row a transition adopts for a worktree that has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adoption {
    pub path: PathBuf,
    pub observed_branch: String,
    pub session_name: String,
}

/// The pure decision: what [`apply_default_transition`] will write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultTransition {
    /// The resulting default row; `None` exactly when `adoption` is `Some`,
    /// because the default is then the adopted row, whose key only the apply
    /// allocates.
    pub default_row: Option<DefaultRow>,
    pub changes: Vec<RoleChange>,
    pub reobserve: Vec<Reobservation>,
    pub adoption: Option<Adoption>,
    /// Demoted baude-made default worktrees whose own HEAD moved, each with
    /// the full ref Git now reports, `None` when detached. The apply turns
    /// each into a [`DefaultNotice`] once the resulting default is known.
    pub notify: Vec<Reobservation>,
}

/// The PIN-03 notice: a baude-made default worktree was switched to another
/// branch or detached, so its row is now an ordinary managed branch row.
///
/// Emitted only for a demoted row whose `managed_by_baude` is true and whose
/// own HEAD moved, that is, the branch Git reports for it differs from the
/// branch its row recorded. A main-checkout switch, a user's own worktree
/// and a demotion caused only by the resolved default changing produce none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultNotice {
    pub repository: RepositoryKey,
    pub checkout: CheckoutKey,
    /// The short branch the worktree is now on, `None` when detached.
    pub branch: Option<String>,
    /// The resolved default branch, short.
    pub default_branch: String,
    /// The state of the default row this transition produced.
    pub resulting: DefaultState,
    /// The default checkout's folder name for `Checkout`, the held reason
    /// for `Held`, the unresolved reason for `Unresolved`, else `None`.
    pub resulting_detail: Option<String>,
}

impl DefaultNotice {
    /// The one wording every surface shows for this notice: the TUI message,
    /// the daemon event and the PWA render this text, so they cannot differ.
    ///
    /// The closing clause follows [`DefaultNotice::resulting`] and never says
    /// the default is back. The text has no parentheses of its own, because
    /// it can reach a commit or release note, where nested parentheses make
    /// release-please skip the commit.
    pub fn message(&self, repository_name: &str) -> String {
        let moved = match &self.branch {
            Some(branch) => format!("is now on {branch}"),
            None => "is now detached".to_owned(),
        };
        let default = &self.default_branch;
        let detail = self.resulting_detail.as_deref();
        let resulting = match self.resulting {
            DefaultState::Checkout => format!(
                "the default row is now {} on {default}",
                detail.unwrap_or("another checkout")
            ),
            DefaultState::NotCreated => {
                format!("the default row on {default} is not created yet")
            }
            DefaultState::Held => match detail {
                Some(detail) => format!("the default branch {default} is held: {detail}"),
                None => format!("the default branch {default} is held"),
            },
            DefaultState::Unresolved => match detail {
                Some(detail) => format!("the default branch cannot be resolved: {detail}"),
                None => "the default branch cannot be resolved".to_owned(),
            },
            DefaultState::Removed => {
                format!("the default checkout on {default} was removed from baude")
            }
        };
        format!(
            "{repository_name}: the default worktree {moved}, so it is an ordinary worktree you \
             can remove with D; {resulting}"
        )
    }
}

/// What an applied transition did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultOutcome {
    pub default_row: DefaultRow,
    pub changes: Vec<RoleChange>,
    pub adopted: Option<CheckoutKey>,
    /// Every row whose branch this apply set, with the short branch name
    /// (`None` when detached), so callers can update a live session.
    pub reobserved: Vec<(CheckoutKey, Option<String>)>,
    pub notices: Vec<DefaultNotice>,
}

/// Why a transition was not applied. The state is unchanged in every case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultTransitionError {
    UnknownRepository(RepositoryKey),
    Allocation(AllocationError),
    Refused(ValidationError),
}

impl fmt::Display for DefaultTransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRepository(key) => {
                write!(f, "repository {} is not in the saved state", key.get())
            }
            Self::Allocation(error) => write!(f, "{error}"),
            Self::Refused(error) => write!(f, "default row transition refused: {error}"),
        }
    }
}

impl std::error::Error for DefaultTransitionError {}

/// What fills the default slot before roles are assigned.
enum Slot {
    /// This row becomes, or stays, the usable default.
    Fill(CheckoutKey),
    /// A worktree with no row is adopted as the default.
    Adopt(WorktreeRecord),
    /// Nothing is usable; this is the default row. `retained` keeps a
    /// `PrimaryDefault` row in its role, with no field written.
    Empty {
        row: DefaultRow,
        retained: Option<CheckoutKey>,
    },
}

/// Rows of `repository` whose observed path is `path`, best first:
/// `PrimaryDefault`, then `Main`, then the lowest `(first_seen_order, key)`.
fn row_at<'a>(rows: &[&'a SavedCheckout], path: &Path) -> Option<&'a SavedCheckout> {
    let path = PersistedPath::from_path(path);
    rows.iter()
        .copied()
        .filter(|row| row.observed_path == path)
        .min_by_key(|row| {
            let rank = match row.role {
                CheckoutRole::PrimaryDefault => 0,
                CheckoutRole::Main => 1,
                CheckoutRole::ManagedBranch => 2,
            };
            (rank, row.first_seen_order, row.key)
        })
}

/// Decide the repository's default row from one snapshot. Pure: no Git, no
/// file, no clock; every fact comes from `facts`.
///
/// Invariant: [`DefaultRow::Checkout`] is produced only for a row this
/// transition re-observes to `default.local_ref` on a usable holder, so a
/// Checkout description's branch is always the resolved default.
pub fn plan_default_transition(
    state: &RepositoryState,
    repository: RepositoryKey,
    facts: &DefaultFacts,
) -> DefaultTransition {
    let default = match &facts.default {
        Ok(default) => default,
        // Never guess a branch, and never show command detail (WR-06).
        Err(error) => {
            return DefaultTransition {
                default_row: Some(DefaultRow::Unresolved {
                    reason: error.public_message(),
                }),
                changes: Vec::new(),
                reobserve: Vec::new(),
                adoption: None,
                notify: Vec::new(),
            };
        }
    };
    let rows: Vec<&SavedCheckout> = state
        .checkouts
        .iter()
        .filter(|checkout| checkout.repository_key == repository)
        .collect();
    let main_path = PersistedPath::from_path(&facts.snapshot.main_worktree);
    let main_branch = facts.snapshot.worktrees.first().and_then(|record| {
        if record.detached {
            None
        } else {
            record.branch.clone()
        }
    });

    let inventory: Vec<PersistedPath> = facts
        .snapshot
        .worktrees
        .iter()
        .map(|record| PersistedPath::from_path(&record.path))
        .collect();
    let held = |reason: HeldReason, retained: Option<CheckoutKey>| Slot::Empty {
        row: DefaultRow::Held {
            branch: default.local_branch.clone(),
            reason,
            retained,
        },
        retained,
    };
    // A holder at a path the shared store records was removed from baude by
    // this client or the other one: never promoted, adopted or retained.
    let removed_from_baude = |path: &Path| Slot::Empty {
        row: if facts.is_removed_primary(path) {
            DefaultRow::Removed
        } else {
            DefaultRow::Held {
                branch: default.local_branch.clone(),
                reason: HeldReason::RemovedFromBaude {
                    path: path.to_path_buf(),
                },
                retained: None,
            }
        },
        retained: None,
    };
    // A holder Git cannot use: a PrimaryDefault row already at its path is
    // retained with no field written, so its own reconcile keeps its
    // recovery state, but it is never a usable Checkout. Any other row there
    // is not promoted and an unrowed holder is not adopted.
    let unusable = |path: &Path, reason: HeldReason| {
        let retained = row_at(&rows, path)
            .filter(|row| row.role == CheckoutRole::PrimaryDefault)
            .map(|row| row.key);
        held(reason, retained)
    };
    // A usable holder: the row at its path fills the slot, else it is adopted.
    let fill = |record: WorktreeRecord| match row_at(&rows, &record.path) {
        Some(row) => Slot::Fill(row.key),
        None => Slot::Adopt(record),
    };

    // Order of the arms (review 24-01 cycle 3): suppression first, then
    // verified usability, then retention. A suppressed path is never
    // retained, and nothing is usable until verified.
    let slot = match git::find_default_holder(&facts.snapshot, default, &facts.scope) {
        DefaultHolder::Main(record) if facts.is_suppressed(&record.path) => {
            removed_from_baude(&record.path)
        }
        // Case A (PIN-01): the main checkout is on the default branch. Gather
        // already proved discovery at the main worktree matches the saved
        // repository row, so it needs no further check.
        DefaultHolder::Main(record) => fill(record),
        DefaultHolder::Linked(record) | DefaultHolder::Unusable { record, .. }
            if facts.is_suppressed(&record.path) =>
        {
            removed_from_baude(&record.path)
        }
        // Case B1 (PIN-02 reuse): a linked worktree of this workspace, usable
        // only on a verified reconcile of that very path.
        DefaultHolder::Linked(record) => {
            let check = facts
                .holder_check
                .as_ref()
                .filter(|(path, _)| path == &record.path)
                .map(|(_, result)| result);
            let path = record.path.clone();
            match check {
                Some(Ok(())) => fill(record),
                Some(Err(ReconciliationUnavailable::LockedOrPrunable)) => {
                    let locked = record.locked;
                    unusable(
                        &path,
                        HeldReason::Unusable {
                            path: path.clone(),
                            locked,
                        },
                    )
                }
                Some(Err(ReconciliationUnavailable::Missing { .. })) => unusable(
                    &path,
                    HeldReason::Unusable {
                        path: path.clone(),
                        locked: false,
                    },
                ),
                // Any other refusal, or facts built without a check.
                Some(Err(_)) | None => {
                    unusable(&path, HeldReason::Unverified { path: path.clone() })
                }
            }
        }
        DefaultHolder::Unusable { record, locked } => unusable(
            &record.path,
            HeldReason::Unusable {
                path: record.path.clone(),
                locked,
            },
        ),
        // Case B2 (PIN-04): another workspace's managed worktree (#149).
        DefaultHolder::Held(held_branch) => held(HeldReason::OtherWorkspace(held_branch), None),
        DefaultHolder::Vacant => {
            // Case G: a PrimaryDefault row whose worktree Git no longer lists
            // is kept, as unusable, only while nothing holds the default,
            // its path is not suppressed and its recorded branch is the
            // resolved default. Otherwise it is demoted below.
            let missing = rows.iter().find(|row| {
                row.role == CheckoutRole::PrimaryDefault
                    && !inventory.contains(&row.observed_path)
                    && !facts.is_suppressed(&row.observed_path.to_path_buf())
                    && row.observed_branch.as_deref() == Some(default.local_ref.as_str())
            });
            match missing {
                Some(row) => held(
                    HeldReason::Unusable {
                        path: row.observed_path.to_path_buf(),
                        locked: false,
                    },
                    Some(row.key),
                ),
                // Case C' : the user removed the default checkout.
                None if facts.removed_primary.is_some() => Slot::Empty {
                    row: DefaultRow::Removed,
                    retained: None,
                },
                // Case C (PIN-02): nothing holds the default; not created.
                None => Slot::Empty {
                    row: DefaultRow::NotCreated {
                        branch: default.local_branch.clone(),
                    },
                    retained: None,
                },
            }
        }
    };
    let (filled, retained) = match &slot {
        Slot::Fill(key) => (Some(*key), None),
        Slot::Adopt(_) => (None, None),
        Slot::Empty { retained, .. } => (None, *retained),
    };

    let mut changes = Vec::new();
    let mut reobserve = Vec::new();
    let mut notify = Vec::new();
    for row in &rows {
        let at_main = row.observed_path == main_path;
        let demoted = row.role == CheckoutRole::PrimaryDefault && Some(row.key) != retained;
        let record = facts
            .snapshot
            .worktrees
            .iter()
            .find(|record| PersistedPath::from_path(&record.path) == row.observed_path);
        // The branch Git reports for the row's own worktree, `None` when
        // detached.
        let record_branch = record.map(|record| {
            if record.detached {
                None
            } else {
                record.branch.clone()
            }
        });
        let role = if Some(row.key) == filled {
            CheckoutRole::PrimaryDefault
        } else if demoted && at_main {
            // The main checkout is not the default: its row stays on its key
            // as the main row and follows Git.
            CheckoutRole::Main
        } else if demoted
            && (facts.is_suppressed(&row.observed_path.to_path_buf())
                || !inventory.contains(&row.observed_path))
        {
            // Removed from baude by either client, or gone from Git's
            // inventory while something else decides the default: an
            // ordinary branch row on its recorded branch, its ownership and
            // lifecycle kept, so its own reconcile protects it.
            CheckoutRole::ManagedBranch
        } else if demoted {
            // Case E (PIN-03): a PrimaryDefault at a linked path Git still
            // lists that does not fill the slot, because its worktree was
            // switched to another branch, detached, or the resolved default
            // moved off its branch. It becomes an ordinary managed branch row
            // on the branch Git reports. Its ownership and lifecycle are
            // kept exactly, protections included: only a later verified
            // reconcile lifts one.
            CheckoutRole::ManagedBranch
        } else {
            row.role
        };
        // Case E re-observes the row from its own worktree record, and a
        // baude-made row whose HEAD moved earns the notice. The recorded
        // branch is still the pre-switch fact here, because reconciliation
        // never re-observes a PrimaryDefault row
        // (`lifecycle::BranchBinding::Transitions`).
        let case_e = demoted
            && !at_main
            && role == CheckoutRole::ManagedBranch
            && !facts.is_suppressed(&row.observed_path.to_path_buf())
            && record.is_some();
        if case_e && row.managed_by_baude {
            if let Some(branch) = &record_branch {
                if *branch != row.observed_branch {
                    notify.push(Reobservation {
                        checkout: row.key,
                        observed_branch: branch.clone(),
                    });
                }
            }
        }
        if role != row.role {
            changes.push(RoleChange {
                checkout: row.key,
                from: row.role,
                to: role,
            });
        }
        let branch = if Some(row.key) == filled {
            Some(Some(default.local_ref.clone()))
        } else if role == CheckoutRole::Main && at_main {
            Some(main_branch.clone())
        } else if case_e {
            record_branch.clone()
        } else {
            None
        };
        if let Some(branch) = branch {
            let session = branch.as_deref().map(|name| short_branch(name).to_owned());
            if row.observed_branch != branch || row.session.branch != session {
                reobserve.push(Reobservation {
                    checkout: row.key,
                    observed_branch: branch,
                });
            }
        }
    }

    let (default_row, adoption) = match slot {
        Slot::Fill(key) => (Some(DefaultRow::Checkout(key)), None),
        Slot::Adopt(record) => {
            let session_name = if record.path == facts.snapshot.main_worktree {
                folder_name(&facts.snapshot.main_worktree)
            } else {
                format!(
                    "{}:{}",
                    folder_name(&facts.snapshot.main_worktree),
                    default.local_branch
                )
            };
            (
                None,
                Some(Adoption {
                    path: record.path,
                    observed_branch: default.local_ref.clone(),
                    session_name,
                }),
            )
        }
        Slot::Empty { row, .. } => (Some(row), None),
    };
    DefaultTransition {
        default_row,
        changes,
        reobserve,
        adoption,
        notify,
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Apply [`plan_default_transition`] for `repository` to `state`.
///
/// Every change and any adoption is made on a clone, keys and orders are
/// allocated on that clone, and the clone replaces `state` only when
/// `validate_for_save` passes. A refused transition returns
/// [`DefaultTransitionError::Refused`] with `state` byte-for-byte unchanged,
/// so it can never block a later save (BL-07, #92).
///
/// Only the role, the observed branch and the retained session branch of
/// existing rows are written; a lifecycle and an owned runtime never are.
///
/// Commit contract every caller follows (reviews 24-02 and 24-06 cycle 3),
/// under one repository reservation: stage the role changes with this
/// function, verify the affected rows with [`reverify_transitioned_rows`],
/// record the results with [`record_reverified_rows`], then commit once.
/// Nothing is published, cached or broadcast until that single final save,
/// the protection lift included, has written. A caller that committed the
/// demotion and the lift separately would need a durable pending-recheck
/// record, because the next scan does not select an already-demoted row
/// again; no caller does that, and plans 24-04, 24-05 and 24-06 each commit
/// once.
///
/// Concurrency (PIN-05): the same facts give the same roles. A second apply
/// over the same facts changes nothing and adopts nothing, so a crash
/// between apply and save recomputes the same result on the next run, and
/// when the TUI and the daemon both see one switch, whichever acts second
/// finds the first one's result already in Git and in its own rows. There
/// is no new locking: callers hold the repository reservation for the
/// apply and skip a busy repository until the next tick or poll.
pub fn apply_default_transition(
    state: &mut RepositoryState,
    repository: RepositoryKey,
    facts: &DefaultFacts,
) -> Result<DefaultOutcome, DefaultTransitionError> {
    let main_worktree = state
        .repositories
        .iter()
        .find(|saved| saved.key == repository)
        .map(|saved| saved.observed_main_worktree.clone())
        .ok_or(DefaultTransitionError::UnknownRepository(repository))?;
    let plan = plan_default_transition(state, repository, facts);
    let mut next = state.clone();
    for change in &plan.changes {
        if let Some(row) = next
            .checkouts
            .iter_mut()
            .find(|row| row.key == change.checkout)
        {
            row.role = change.to;
        }
    }
    let mut reobserved = Vec::new();
    for reobservation in &plan.reobserve {
        if let Some(row) = next
            .checkouts
            .iter_mut()
            .find(|row| row.key == reobservation.checkout)
        {
            let session = reobservation
                .observed_branch
                .as_deref()
                .map(|name| short_branch(name).to_owned());
            row.observed_branch = reobservation.observed_branch.clone();
            row.session.branch = session.clone();
            reobserved.push((row.key, session));
        }
    }
    let adopted = match &plan.adoption {
        Some(adoption) => {
            let key = next
                .allocate_checkout_key()
                .map_err(DefaultTransitionError::Allocation)?;
            let order = next
                .allocate_first_seen_order()
                .map_err(DefaultTransitionError::Allocation)?;
            let path = PersistedPath::from_path(&adoption.path);
            next.checkouts.push(SavedCheckout::new(
                key,
                repository,
                CheckoutRole::PrimaryDefault,
                // Adoption never invents baude ownership: the worktree is the
                // user's, so removal keeps its directory.
                false,
                path.clone(),
                Some(adoption.observed_branch.clone()),
                order,
                CheckoutLifecycle::Inactive,
                RetainedSessionState {
                    name: adoption.session_name.clone(),
                    is_worktree: path != main_worktree,
                    cwd: path,
                    repo_root: main_worktree.clone(),
                    branch: Some(short_branch(&adoption.observed_branch).to_owned()),
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                },
            ));
            Some(key)
        }
        None => None,
    };
    next.validate_for_save()
        .map_err(DefaultTransitionError::Refused)?;
    *state = next;
    let default_row = match (plan.default_row, adopted) {
        (Some(row), _) => row,
        (None, Some(key)) => DefaultRow::Checkout(key),
        (None, None) => unreachable!("a plan without a default row always adopts"),
    };
    let notices = match &facts.default {
        Ok(default) => {
            let resulting = default_row.state();
            let resulting_detail = match &default_row {
                DefaultRow::Checkout(key) => {
                    row_of(state, *key).map(|row| folder_name(&row.observed_path.to_path_buf()))
                }
                DefaultRow::Held { reason, .. } => Some(reason.to_string()),
                DefaultRow::Unresolved { reason } => Some(reason.clone()),
                DefaultRow::NotCreated { .. } | DefaultRow::Removed => None,
            };
            plan.notify
                .iter()
                .map(|moved| DefaultNotice {
                    repository,
                    checkout: moved.checkout,
                    branch: moved
                        .observed_branch
                        .as_deref()
                        .map(|name| short_branch(name).to_owned()),
                    default_branch: default.local_branch.clone(),
                    resulting,
                    resulting_detail: resulting_detail.clone(),
                })
                .collect()
        }
        Err(_) => Vec::new(),
    };
    Ok(DefaultOutcome {
        default_row,
        changes: plan.changes,
        adopted,
        reobserved,
        notices,
    })
}

/// Run the verified reconcile for every row `outcome` re-roled, re-observed
/// or adopted whose stored lifecycle is a protection a fresh reconcile can
/// lift: `Protected` with `IdentityChanged`, `BranchChanged` or `Detached`.
///
/// Each runs `git::reconcile_checkout` with the repository row's common
/// directory and the row's path and branch as the transition left them, so a
/// lift needs the same verified evidence `lifecycle` always requires: the
/// common directory, the path and the lock state checked before branches.
/// Changes no state, and runs no Git at all when no affected row is
/// protected, so an ordinary tick costs nothing.
///
/// Split from [`record_reverified_rows`] so the daemon can run this Git half
/// with its manager lock released (plan 24-06); the TUI calls both in a row
/// (plan 24-04). The commit contract is on [`apply_default_transition`].
pub fn reverify_transitioned_rows(
    state: &RepositoryState,
    repository: RepositoryKey,
    outcome: &DefaultOutcome,
) -> Vec<(CheckoutKey, Result<(), ReconciliationUnavailable>)> {
    let Some(common_dir) = state
        .repositories
        .iter()
        .find(|saved| saved.key == repository)
        .map(|saved| saved.observed_common_dir.to_path_buf())
    else {
        return Vec::new();
    };
    let mut affected: Vec<CheckoutKey> = Vec::new();
    let keys = outcome
        .changes
        .iter()
        .map(|change| change.checkout)
        .chain(outcome.reobserved.iter().map(|(key, _)| *key))
        .chain(outcome.adopted);
    for key in keys {
        if !affected.contains(&key) {
            affected.push(key);
        }
    }
    affected
        .into_iter()
        .filter_map(|key| row_of(state, key))
        .filter(|row| row.repository_key == repository)
        .filter(|row| crate::lifecycle::lifts_on_reconcile(row))
        .map(|row| {
            let result = git::reconcile_checkout(
                &common_dir,
                &row.observed_path.to_path_buf(),
                row.observed_branch.as_deref(),
            )
            .map(|_| ());
            (row.key, result)
        })
        .collect()
}

/// Record each [`reverify_transitioned_rows`] result through
/// `lifecycle::record_checkout_reconciliation`, on a clone committed only
/// after `validate_for_save` passes. Returns how many lifecycles changed; a
/// refusal leaves `state` unchanged.
///
/// A result whose reconcile verified lifts a branch-shaped protection; one
/// that still refuses keeps the row protected with its recovery state, or
/// relabels a stale `IdentityChanged` to the branch cause Git now shows.
pub fn record_reverified_rows(
    state: &mut RepositoryState,
    results: &[(CheckoutKey, Result<(), ReconciliationUnavailable>)],
) -> Result<usize, DefaultTransitionError> {
    if results.is_empty() {
        return Ok(0);
    }
    let mut next = state.clone();
    let mut changed = 0;
    for (key, result) in results {
        let before = row_of(&next, *key).map(|row| row.lifecycle().clone());
        crate::lifecycle::record_checkout_reconciliation(&mut next, *key, result)
            .map_err(DefaultTransitionError::Refused)?;
        let after = row_of(&next, *key).map(|row| row.lifecycle().clone());
        if before != after {
            changed += 1;
        }
    }
    next.validate_for_save()
        .map_err(DefaultTransitionError::Refused)?;
    *state = next;
    Ok(changed)
}

/// Undo what [`record_reverified_rows`] did to row `key`'s lifecycle, its
/// active intent and its health, for a caller whose save of that record
/// failed for good, as the TUI's restore does when its one deferred write
/// fails (review 24 WR-06). `before` and `after` are the row as it was
/// before the transition and right after the record. The row is put back
/// to `before`'s values only while it still holds `after`'s, so a lifecycle
/// something else changed since, a runtime attached for example, is kept.
/// Returns whether the row was put back.
pub fn revert_reverified_lifecycle(
    state: &mut RepositoryState,
    key: CheckoutKey,
    before: &SavedCheckout,
    after: &SavedCheckout,
) -> bool {
    let Some(row) = state.checkouts.iter_mut().find(|row| row.key == key) else {
        return false;
    };
    let unchanged_since = row.lifecycle == after.lifecycle
        && row.active_intent == after.active_intent
        && row.health == after.health;
    if !unchanged_since {
        return false;
    }
    row.lifecycle = before.lifecycle.clone();
    row.active_intent = before.active_intent;
    row.health = before.health.clone();
    true
}

/// The age after which a cached default becomes eligible for a fresh
/// [`gather_default_facts`] even when its [`HeadFingerprint`] is unchanged.
///
/// The fingerprint is a polling hint, not proof. Suppression and folder
/// health live in baude's own stores, outside Git's common directory, and a
/// tracking ref nested below `refs/remotes/<remote>/<dir>/` changes no
/// directory the fingerprint stats, so this bounded recheck is what catches
/// the other client's suppression writes and anything else the fingerprint
/// cannot see.
///
/// It is an eligibility threshold, not a delivery guarantee, and no
/// wall-clock bound is promised. It counts completed checks or passes in
/// which the repository is not busy: the daemon gathers every eligible
/// repository whose reservation is free in each completed pass, so an
/// eligible repository is gathered within one completed pass in which it is
/// not busy; the TUI gathers at most one repository per completed check, so
/// with N eligible repositories one is gathered within N completed checks in
/// which it is not busy. How long a check or a pass takes depends on its Git
/// work, the daemon sleeps after its work rather than on a fixed beat, and a
/// busy repository waits for a later turn (reviews 24-04 cycle 2 and cycle 3).
///
/// Both callers, the TUI (plan 24-04) and the daemon (plan 24-06), also drop
/// a repository's cache entry whenever that process writes or lifts one of
/// the repository's suppression entries, commits a removal in it, or
/// finishes a refresh of it.
pub const DEFAULT_RECHECK_MS: u64 = 30_000;

/// One stat result: device, inode, modification time in nanoseconds since
/// the epoch, and size.
type StatKey = (u64, u64, i128, u64);

/// A stat-only fingerprint of every Git file and directory the default rule
/// and the holder rule read under one common directory: a sorted list of
/// paths relative to the common directory, each with its stat result, `None`
/// when absent. Two equal fingerprints mean nothing the fingerprint covers
/// changed between the two reads, as far as file metadata can tell; see
/// [`DEFAULT_RECHECK_MS`] for what it cannot see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadFingerprint {
    entries: Vec<(PathBuf, Option<StatKey>)>,
}

/// Fingerprint the Git inputs of the default rule under `common_dir`
/// (CONTEXT FU-5, review 24-03 MEDIUM):
///
/// - `HEAD`, `config` and `packed-refs`;
/// - the `worktrees` directory itself, and each `worktrees/<name>/HEAD` and
///   `worktrees/<name>/locked`;
/// - the `refs/remotes` directory itself, each `refs/remotes/<remote>`
///   directory, whose metadata changes when a loose tracking ref is added or
///   removed, and each `refs/remotes/<remote>/HEAD`;
/// - every entry of `reftable`, when that directory exists.
///
/// A missing directory contributes no entries, and an unreadable one reads as
/// empty. Git replaces `HEAD`, `config` and a ref by renaming a lock file over
/// it, so each rewrite gives a new inode as well as a new modification time.
///
/// It only stats files: it starts no process, Git included, so it is safe to
/// call every tick and while holding a lock.
pub fn head_fingerprint(common_dir: &Path) -> HeadFingerprint {
    use std::os::unix::fs::MetadataExt;

    let stat = |relative: &Path| -> Option<StatKey> {
        let metadata = std::fs::symlink_metadata(common_dir.join(relative)).ok()?;
        let mtime =
            i128::from(metadata.mtime()) * 1_000_000_000 + i128::from(metadata.mtime_nsec());
        Some((metadata.dev(), metadata.ino(), mtime, metadata.size()))
    };
    // Entry names of a directory, sorted; none when it is missing or unreadable.
    let names = |relative: &Path| -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(common_dir.join(relative))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    };
    let mut entries: Vec<(PathBuf, Option<StatKey>)> = Vec::new();
    let mut push = |relative: PathBuf| {
        let key = stat(&relative);
        entries.push((relative, key));
    };

    for file in ["HEAD", "config", "packed-refs"] {
        push(PathBuf::from(file));
    }
    let worktrees = Path::new("worktrees");
    if stat(worktrees).is_some() {
        push(worktrees.to_path_buf());
        for name in names(worktrees) {
            let admin = worktrees.join(name);
            push(admin.join("HEAD"));
            push(admin.join("locked"));
        }
    }
    let remotes = Path::new("refs/remotes");
    if stat(remotes).is_some() {
        push(remotes.to_path_buf());
        for name in names(remotes) {
            let remote = remotes.join(name);
            push(remote.clone());
            push(remote.join("HEAD"));
        }
    }
    let reftable = Path::new("reftable");
    if stat(reftable).is_some() {
        push(reftable.to_path_buf());
        for name in names(reftable) {
            push(reftable.join(name));
        }
    }
    entries.sort();
    HeadFingerprint { entries }
}

/// A default worktree [`open_default_worktree`] created: the main worktree
/// to run `git::compensate_created_default_worktree` from, and the managed
/// path it created. A caller whose own save fails before it replaces its
/// state removes the worktree again with these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedDefault {
    pub main_worktree: PathBuf,
    pub path: PathBuf,
}

/// What [`open_default_worktree`] opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedDefault {
    /// The default row's checkout key.
    pub checkout: CheckoutKey,
    /// `Some` exactly when this call created the worktree.
    pub created: Option<CreatedDefault>,
    /// The outcome of the last transition this call applied, so the caller
    /// can update live session branches from `outcome.reobserved` and run
    /// the verified re-check on it before its one save (review 24-05 cycle 3
    /// HIGH). On creation it is the transition re-run after the row push.
    pub outcome: DefaultOutcome,
}

/// Why [`open_default_worktree`] opened no default. The state is unchanged
/// in every case.
#[derive(Debug)]
pub enum OpenDefaultError {
    /// The default branch cannot be resolved; the public reason.
    Unresolved(String),
    /// The default branch is held where baude cannot use it.
    Held(HeldReason),
    /// The user removed the repository's default checkout from baude.
    Removed,
    /// `git::ensure_default_worktree` refused or failed, and nothing was left
    /// behind.
    Ensure(git::EnsureDefaultWorktreeError),
    /// The saved main worktree could not be read again.
    Discovery(GatherDefaultError),
    /// The created worktree did not verify, and was removed again.
    Verification(String),
    /// The transition or its validation refused, and any created worktree
    /// was removed again.
    Transition(DefaultTransitionError),
    /// A worktree this call created could not be removed after a later step
    /// failed, so it remains at `path`. `cause` is the original failure's
    /// Display, kept for debugging and never shown.
    Uncompensated { path: PathBuf, cause: String },
}

impl fmt::Display for OpenDefaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unresolved(reason) => write!(f, "{reason}"),
            Self::Held(reason) => write!(f, "{reason}"),
            Self::Removed => write!(f, "the default checkout was removed from baude"),
            Self::Ensure(error) => write!(f, "{error}"),
            Self::Discovery(error) => write!(f, "{error}"),
            Self::Verification(detail) => {
                write!(
                    f,
                    "the created default worktree failed verification: {detail}"
                )
            }
            Self::Transition(error) => write!(f, "{error}"),
            // No Git stderr, and no parentheses: the text can reach a notice.
            Self::Uncompensated { path, .. } => write!(
                f,
                "the default worktree baude created at {} could not be removed after the open \
                 failed; remove that folder with git worktree remove",
                path.display()
            ),
        }
    }
}

impl std::error::Error for OpenDefaultError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Ensure(error) => Some(error),
            Self::Discovery(error) => Some(error),
            Self::Transition(error) => Some(error),
            _ => None,
        }
    }
}

/// Open the repository's default row, creating its worktree only when no
/// checkout holds the default branch. The only code path in phase 24 allowed
/// to create a default worktree, and it runs only on an explicit open
/// (CONTEXT Creation, PIN-02, PIN-04).
///
/// - An unresolved default is refused with its public reason.
/// - A usable holder, the main checkout or a verified linked worktree of this
///   workspace, becomes the default row through [`apply_default_transition`],
///   and nothing is created.
/// - A held, unusable, suppressed or removed default is refused with its
///   reason, and nothing is created.
/// - Otherwise the worktree is created at `git::managed_default_worktree_path`
///   with `git::ensure_default_worktree`, verified as admission verifies it,
///   recorded as a baude-made `PrimaryDefault` row with an Inactive
///   lifecycle, and the transition is re-run over freshly gathered facts.
///   The main checkout's HEAD is never touched and no branch is created or
///   moved when the default branch exists locally.
///
/// Concurrency (CONTEXT Concurrency, PIN-05): when the add fails because
/// another actor created a worktree on the default branch after `facts` were
/// gathered, or the main checkout went back to it, this rediscovers once and
/// adopts that holder instead of erroring. It never passes a force flag, so
/// exactly one worktree is on the default branch afterwards.
///
/// Compensation: `git::ensure_default_worktree` removes its own worktree on
/// any failure after the add. Any failure here after it returned a created
/// worktree, the row push, the transition or `validate_for_save`, removes it
/// with `git::compensate_created_default_worktree` and returns the error with
/// `state` untouched. When a removal fails, at either layer, the error is
/// [`OpenDefaultError::Uncompensated`] naming the managed path.
///
/// Every gather here goes through [`gather_default_facts`] with the saved
/// repository row's paths, so an identity change refuses instead of
/// creating. The commit contract on [`apply_default_transition`] applies to
/// the returned outcome.
pub fn open_default_worktree(
    state: &mut RepositoryState,
    repository: RepositoryKey,
    facts: &DefaultFacts,
) -> Result<OpenedDefault, OpenDefaultError> {
    open_default_worktree_with_hooks(state, repository, facts, |_| Ok(()), |_, _| {})
}

/// [`open_default_worktree`] with two test seams: `after_add` runs inside
/// `git::ensure_default_worktree` right after its add, and `before_commit`
/// runs on the staged state just before `validate_for_save`, with the
/// managed path.
pub(crate) fn open_default_worktree_with_hooks(
    state: &mut RepositoryState,
    repository: RepositoryKey,
    facts: &DefaultFacts,
    after_add: impl FnOnce(&Path) -> Result<(), git::EnsureDefaultWorktreeError>,
    before_commit: impl FnOnce(&Path, &mut RepositoryState),
) -> Result<OpenedDefault, OpenDefaultError> {
    let default = facts
        .default
        .as_ref()
        .map_err(|error| OpenDefaultError::Unresolved(error.public_message()))?;
    let saved = state
        .repositories
        .iter()
        .find(|saved| saved.key == repository)
        .ok_or(OpenDefaultError::Transition(
            DefaultTransitionError::UnknownRepository(repository),
        ))?;
    let main_worktree = saved.observed_main_worktree.to_path_buf();
    let common_dir = saved.observed_common_dir.to_path_buf();
    let physical_key = saved.physical_key.clone();

    // The same rule the transition applies decides whether anything may be
    // created: only a default nothing holds, not removed, is created.
    match plan_default_transition(state, repository, facts).default_row {
        Some(DefaultRow::Checkout(_)) | None => return adopt_default(state, repository, facts),
        Some(DefaultRow::Held { reason, .. }) => return Err(OpenDefaultError::Held(reason)),
        Some(DefaultRow::Removed) => return Err(OpenDefaultError::Removed),
        Some(DefaultRow::Unresolved { reason }) => {
            return Err(OpenDefaultError::Unresolved(reason))
        }
        Some(DefaultRow::NotCreated { .. }) => {}
    }

    let mut next = state.clone();
    let allocation =
        |error| OpenDefaultError::Transition(DefaultTransitionError::Allocation(error));
    let key = next.allocate_checkout_key().map_err(allocation)?;
    let order = next.allocate_first_seen_order().map_err(allocation)?;
    let path = git::managed_default_worktree_path(&physical_key, key.get());
    let record = match git::ensure_default_worktree_with_post_add_hook(
        &facts.snapshot,
        default,
        &path,
        &facts.scope,
        after_add,
    ) {
        Ok(git::DefaultWorktreeOutcome::CreatedManaged(record)) => record,
        // The snapshot already had a holder: adopt it from fresh facts.
        Ok(
            git::DefaultWorktreeOutcome::Main(_) | git::DefaultWorktreeOutcome::ExistingLinked(_),
        ) => {
            let fresh = gather_default_facts(&main_worktree, &common_dir)
                .map_err(OpenDefaultError::Discovery)?;
            return adopt_default(state, repository, &fresh);
        }
        // The add failed: another actor may have taken the default branch
        // after `facts` were gathered. Rediscover once and adopt it.
        Err(failure @ git::EnsureDefaultWorktreeError::GitCommand { .. }) => {
            let fresh = gather_default_facts(&main_worktree, &common_dir)
                .map_err(OpenDefaultError::Discovery)?;
            let held = fresh.default.as_ref().is_ok_and(|default| {
                matches!(
                    git::find_default_holder(&fresh.snapshot, default, &fresh.scope),
                    DefaultHolder::Main(_) | DefaultHolder::Linked(_)
                )
            });
            if !held {
                return Err(OpenDefaultError::Ensure(failure));
            }
            return adopt_default(state, repository, &fresh);
        }
        Err(git::EnsureDefaultWorktreeError::Uncompensated { path, detail }) => {
            return Err(OpenDefaultError::Uncompensated {
                path,
                cause: detail,
            });
        }
        Err(error) => return Err(OpenDefaultError::Ensure(error)),
    };

    // Git added and verified the worktree: from here every failure
    // compensates before it returns.
    let staged = (|| {
        let fresh = git::discover_repository(&record.path)
            .map_err(|error| OpenDefaultError::Discovery(GatherDefaultError::Discovery(error)))?;
        if fresh.common_dir != common_dir
            || fresh.selected_worktree.path != record.path
            || fresh.selected_worktree.branch.as_deref() != Some(default.local_ref.as_str())
        {
            return Err(OpenDefaultError::Verification(format!(
                "expected {} at {}",
                default.local_ref,
                record.path.display()
            )));
        }
        let row_path = PersistedPath::from_path(&record.path);
        next.checkouts.push(SavedCheckout::new(
            key,
            repository,
            CheckoutRole::PrimaryDefault,
            true,
            row_path.clone(),
            Some(default.local_ref.clone()),
            order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: folder_name(&main_worktree),
                cwd: row_path,
                repo_root: PersistedPath::from_path(&main_worktree),
                branch: Some(default.local_branch.clone()),
                is_worktree: true,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
        let after = gather_default_facts(&main_worktree, &common_dir)
            .map_err(OpenDefaultError::Discovery)?;
        let outcome = apply_default_transition(&mut next, repository, &after)
            .map_err(OpenDefaultError::Transition)?;
        if outcome.default_row != DefaultRow::Checkout(key) {
            return Err(OpenDefaultError::Verification(format!(
                "the created worktree is not the default row: {:?}",
                outcome.default_row.state()
            )));
        }
        before_commit(&path, &mut next);
        next.validate_for_save().map_err(|error| {
            OpenDefaultError::Transition(DefaultTransitionError::Refused(error))
        })?;
        Ok((next, outcome))
    })();
    match staged {
        Ok((next, outcome)) => {
            *state = next;
            Ok(OpenedDefault {
                checkout: key,
                created: Some(CreatedDefault {
                    main_worktree,
                    path,
                }),
                outcome,
            })
        }
        Err(error) => match git::compensate_created_default_worktree(&main_worktree, &path) {
            Ok(()) => Err(error),
            Err(_) => Err(OpenDefaultError::Uncompensated {
                path,
                cause: error.to_string(),
            }),
        },
    }
}

/// Make the usable holder `facts` describe the default row: apply the
/// transition on a clone and commit it only when it names a checkout, so a
/// refusal leaves `state` untouched.
fn adopt_default(
    state: &mut RepositoryState,
    repository: RepositoryKey,
    facts: &DefaultFacts,
) -> Result<OpenedDefault, OpenDefaultError> {
    let mut next = state.clone();
    let outcome = apply_default_transition(&mut next, repository, facts)
        .map_err(OpenDefaultError::Transition)?;
    let checkout = match &outcome.default_row {
        DefaultRow::Checkout(key) => *key,
        DefaultRow::Held { reason, .. } => return Err(OpenDefaultError::Held(reason.clone())),
        DefaultRow::Removed => return Err(OpenDefaultError::Removed),
        DefaultRow::Unresolved { reason } => {
            return Err(OpenDefaultError::Unresolved(reason.clone()))
        }
        DefaultRow::NotCreated { .. } => {
            return Err(OpenDefaultError::Verification(
                "no checkout holds the default branch after rediscovery".into(),
            ))
        }
    };
    *state = next;
    Ok(OpenedDefault {
        checkout,
        created: None,
        outcome,
    })
}

impl DefaultRow {
    /// The [`DefaultState`] this default row is in.
    pub fn state(&self) -> DefaultState {
        match self {
            Self::Checkout(_) => DefaultState::Checkout,
            Self::NotCreated { .. } => DefaultState::NotCreated,
            Self::Held { .. } => DefaultState::Held,
            Self::Unresolved { .. } => DefaultState::Unresolved,
            Self::Removed => DefaultState::Removed,
        }
    }
}

/// The state of a repository's default slot, as every surface names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultState {
    Checkout,
    NotCreated,
    Held,
    Unresolved,
    Removed,
}

/// The one value every surface projects for a repository's default row
/// (PIN-05): the TUI renders it (plan 24-05), the daemon serializes it for
/// `GET /rows` (plan 24-06) and the PWA reads that (plan 24-07).
///
/// The render rule every surface follows:
///
/// - A pending default line is drawn only when the description names no
///   checkout and its state is `NotCreated`, `Held` or `Unresolved`. A
///   `Checkout` or `Removed` description draws none.
/// - The description is the sole authority for the `default` label: a
///   surface labels exactly the checkout it names, or the pending line when
///   one is drawn, and labels no other row `default` whatever its role, so
///   two default labels can never appear.
/// - The named checkout shows the description's `branch`, nothing when that
///   is `None`, in place of its own saved branch, and the description's
///   `reason` when one is present.
///
/// So every surface shows exactly one default label, with the same branch
/// and reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultDescription {
    pub state: DefaultState,
    pub checkout: Option<CheckoutKey>,
    pub path: Option<PathBuf>,
    pub branch: Option<String>,
    pub reason: Option<String>,
}

/// One leading `refs/heads/` stripped, the rule bauded's `short_branch_name`
/// uses, so every surface prints the same branch text.
fn short_branch(branch: &str) -> &str {
    branch.strip_prefix("refs/heads/").unwrap_or(branch)
}

/// Describe `repository`'s default row for every surface.
///
/// `cached` is the [`DefaultRow`] the last transition returned. With none,
/// nothing is described and no row is labelled default until a transition
/// has run: a `PrimaryDefault` role alone cannot tell a usable default from
/// one the transition retains for a locked, prunable or missing holder,
/// which must never read as a usable checkout on its saved branch (review
/// 24-01 cycle 2 HIGH, review 24 WR-02). Callers therefore keep a decided
/// row while they wait for a recheck rather than dropping it.
///
/// - `Checkout`: that row's key, path and short observed branch, which the
///   transition has just re-observed to the resolved default, `None` when
///   detached.
/// - `NotCreated`: the default branch only.
/// - `Held`: the resolved branch and the reason, plus the retained checkout
///   and its path when one is kept. The branch never comes from that row,
///   whose saved branch can be stale.
/// - `Unresolved`: the reason, plus the `PrimaryDefault` row as checkout and
///   path when one exists, and no branch, so none is guessed.
/// - `Removed`: nothing else.
pub fn describe_default(
    state: &RepositoryState,
    repository: RepositoryKey,
    cached: Option<&DefaultRow>,
) -> Option<DefaultDescription> {
    let primary = || {
        state.checkouts.iter().find(|checkout| {
            checkout.repository_key == repository && checkout.role == CheckoutRole::PrimaryDefault
        })
    };
    let description = match cached? {
        DefaultRow::Checkout(key) => checkout_description(
            row_of(state, *key).filter(|row| row.repository_key == repository)?,
        ),
        DefaultRow::NotCreated { branch } => DefaultDescription {
            state: DefaultState::NotCreated,
            checkout: None,
            path: None,
            branch: Some(branch.clone()),
            reason: None,
        },
        DefaultRow::Held {
            branch,
            reason,
            retained,
        } => {
            // A retained row a removal has since dropped is named by no
            // surface: the entry is due, and the next check decides again
            // (review 24 iteration 2 WR-02).
            let retained = retained
                .and_then(|key| row_of(state, key))
                .filter(|row| row.repository_key == repository);
            DefaultDescription {
                state: DefaultState::Held,
                checkout: retained.map(|row| row.key),
                path: retained.map(|row| row.observed_path.to_path_buf()),
                // The resolved default, never the retained row's saved branch.
                branch: Some(branch.clone()),
                reason: Some(reason.to_string()),
            }
        }
        DefaultRow::Unresolved { reason } => {
            let retained = primary();
            DefaultDescription {
                state: DefaultState::Unresolved,
                checkout: retained.map(|row| row.key),
                path: retained.map(|row| row.observed_path.to_path_buf()),
                // No branch is guessed while the default cannot be resolved.
                branch: None,
                reason: Some(reason.clone()),
            }
        }
        DefaultRow::Removed => DefaultDescription {
            state: DefaultState::Removed,
            checkout: None,
            path: None,
            branch: None,
            reason: None,
        },
    };
    Some(description)
}

/// Whether `cached`, the entry last decided for `repository`, names a
/// checkout row `state` no longer holds for it: the default itself, or the
/// row a held default retains. Such an entry describes a row that is gone,
/// so a caller about to act on it decides again first (review 24
/// iteration 2 WR-02).
pub fn names_a_missing_row(
    state: &RepositoryState,
    repository: RepositoryKey,
    cached: &DefaultRow,
) -> bool {
    let named = match cached {
        DefaultRow::Checkout(key) => Some(*key),
        DefaultRow::Held { retained, .. } => *retained,
        DefaultRow::NotCreated { .. } | DefaultRow::Unresolved { .. } | DefaultRow::Removed => None,
    };
    named.is_some_and(|key| row_of(state, key).is_none_or(|row| row.repository_key != repository))
}

/// A usable default checkout: its key, its path and its short branch.
fn checkout_description(row: &SavedCheckout) -> DefaultDescription {
    DefaultDescription {
        state: DefaultState::Checkout,
        checkout: Some(row.key),
        path: Some(row.observed_path.to_path_buf()),
        branch: row
            .observed_branch
            .as_deref()
            .map(|branch| short_branch(branch).to_owned()),
        reason: None,
    }
}

fn row_of(state: &RepositoryState, key: CheckoutKey) -> Option<&SavedCheckout> {
    state.checkouts.iter().find(|checkout| checkout.key == key)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::git::DefaultBranchSource;
    use crate::repository::{
        CheckoutHealth, CheckoutLifecycle, PersistedPath, RepositoryHealth, RetainedSessionState,
        SavedRepository, UnavailableCause,
    };
    use crate::testing::{self, git_in, CommittedRepo, DefaultRowRepo};

    /// One case's root, redirect and workspace identity. Fields drop in
    /// declaration order, so the identity is restored while the root redirect
    /// it was resolved under is still installed, and the tree goes last.
    struct Fixture {
        _identity: testing::TestRedirect,
        _redirect: testing::TestRedirect,
        root: PathBuf,
        _root: testing::FixtureRoot,
    }

    impl Fixture {
        #[must_use = "the fixture owns the case's root and identity; bind it to a named local"]
        fn new(label: &str) -> Self {
            let fixture_root = testing::FixtureRoot::new(&format!("baude-default-row-{label}"));
            // Canonical, because Git reports resolved paths and macOS
            // temp_dir() sits under the /var symlink.
            let root = std::fs::canonicalize(fixture_root.path()).expect("canonicalize root");
            let redirect = testing::TestRedirect::new(&root);
            let identity = crate::workspace::override_for_test(
                &crate::persist::Config {
                    workspace: Some(label.to_string()),
                    ..crate::persist::Config::default()
                },
                None,
            );
            Self {
                _identity: identity,
                _redirect: redirect,
                root,
                _root: fixture_root,
            }
        }

        fn subdir(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            std::fs::create_dir_all(&path).expect("create fixture subdirectory");
            path
        }
    }

    /// A state holding only the repository row, as admission saves it.
    fn saved_state(repo: &DefaultRowRepo) -> (RepositoryState, RepositoryKey) {
        let mut state = RepositoryState::default();
        let key = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key,
            observed_common_dir: PersistedPath::from_path(&repo.common_dir),
            observed_main_worktree: PersistedPath::from_path(&repo.clone),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: key.get().to_string(),
        });
        (state, key)
    }

    /// Push one Inactive row at `path`, the shape admission writes.
    fn push_row(
        state: &mut RepositoryState,
        repository: RepositoryKey,
        role: CheckoutRole,
        managed_by_baude: bool,
        path: &Path,
        branch: Option<&str>,
    ) -> CheckoutKey {
        let main = state
            .repositories
            .iter()
            .find(|saved| saved.key == repository)
            .expect("repository row")
            .observed_main_worktree
            .to_path_buf();
        let key = state.allocate_checkout_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            key,
            repository,
            role,
            managed_by_baude,
            PersistedPath::from_path(path),
            branch.map(|name| format!("refs/heads/{name}")),
            order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: format!("row-{}", key.get()),
                cwd: PersistedPath::from_path(path),
                repo_root: PersistedPath::from_path(&main),
                branch: branch.map(str::to_owned),
                is_worktree: path != main,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
        key
    }

    fn row(state: &RepositoryState, key: CheckoutKey) -> &SavedCheckout {
        state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == key)
            .expect("checkout row")
    }

    /// Facts gathered from the paths the saved repository row records.
    fn gather(state: &RepositoryState, repository: RepositoryKey) -> DefaultFacts {
        let saved = state
            .repositories
            .iter()
            .find(|saved| saved.key == repository)
            .expect("repository row");
        gather_default_facts(
            &saved.observed_main_worktree.to_path_buf(),
            &saved.observed_common_dir.to_path_buf(),
        )
        .expect("gather default facts")
    }

    /// `git worktree add -q <flags> <path> [<commitish>]` from `repo`,
    /// returning the path Git's inventory holds for the new worktree.
    fn add_worktree(repo: &Path, path: &Path, flags: &[&str], commitish: Option<&str>) -> PathBuf {
        let mut command = vec!["worktree", "add", "-q"];
        command.extend_from_slice(flags);
        command.push(path.to_str().expect("utf-8 worktree path"));
        command.extend(commitish);
        git_in(repo, &command);
        let snapshot = git::discover_repository(repo).expect("discover after worktree add");
        testing::inventory_path(&snapshot, path)
    }

    fn assert_saveable(state: &RepositoryState) {
        state
            .validate_for_save()
            .unwrap_or_else(|error| panic!("state must be valid for save: {error}"));
    }

    #[test]
    fn tracer_main_checkout_switch_moves_the_default_and_back() {
        let f = Fixture::new("tracer-clone");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, repository) = saved_state(&repo);
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        let kept_path = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("kept"),
            &["-b", "topic/kept"],
            None,
        );
        let kept = push_row(
            &mut state,
            repository,
            CheckoutRole::ManagedBranch,
            false,
            &kept_path,
            Some("topic/kept"),
        );
        assert_saveable(&state);
        let kept_before = row(&state, kept).clone();

        // On the default branch the main checkout is the default row.
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply on the default branch");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(primary));
        assert!(outcome.changes.is_empty(), "{:?}", outcome.changes);
        assert_eq!(outcome.adopted, None);
        assert_saveable(&state);

        // A real switch off the default branch: the row stays on its key as
        // the main row, and the default is not created.
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let lifecycle = row(&state, primary).lifecycle().clone();
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply after the switch");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "main".into()
            }
        );
        assert_eq!(
            outcome.changes,
            vec![RoleChange {
                checkout: primary,
                from: CheckoutRole::PrimaryDefault,
                to: CheckoutRole::Main,
            }]
        );
        assert_eq!(outcome.reobserved, vec![(primary, Some("feature".into()))]);
        assert_eq!(outcome.adopted, None);
        let main_row = row(&state, primary);
        assert_eq!(main_row.role, CheckoutRole::Main);
        assert_eq!(
            main_row.observed_branch.as_deref(),
            Some("refs/heads/feature")
        );
        assert_eq!(main_row.session.branch.as_deref(), Some("feature"));
        assert_eq!(main_row.lifecycle(), &lifecycle);
        assert_eq!(main_row.owned_runtime(), None);
        assert_eq!(row(&state, kept), &kept_before);
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        assert_saveable(&state);

        // Back on the default branch: the same key is the default again.
        git_in(&repo.clone, &["switch", "-q", "main"]);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply after switching back");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(primary));
        assert_eq!(
            outcome.changes,
            vec![RoleChange {
                checkout: primary,
                from: CheckoutRole::Main,
                to: CheckoutRole::PrimaryDefault,
            }]
        );
        let default_row = row(&state, primary);
        assert_eq!(default_row.role, CheckoutRole::PrimaryDefault);
        assert_eq!(
            default_row.observed_branch.as_deref(),
            Some("refs/heads/main")
        );
        assert_eq!(default_row.session.branch.as_deref(), Some("main"));
        assert_eq!(default_row.lifecycle(), &lifecycle);
        assert_eq!(row(&state, kept), &kept_before);
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        assert_saveable(&state);
    }

    #[test]
    fn tracer_main_checkout_switch_on_the_pushed_shape_moves_the_default() {
        let f = Fixture::new("tracer-pushed");
        let repo = testing::default_row_pushed(&f.subdir("repo"));
        let (mut state, repository) = saved_state(&repo);
        let main = push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("main"),
        );
        assert_saveable(&state);

        let facts = gather(&state, repository);
        assert!(
            matches!(
                &facts.default,
                Ok(DefaultBranch {
                    source: DefaultBranchSource::NameFallback { .. },
                    ..
                })
            ),
            "the pushed shape has no origin/HEAD: {:?}",
            facts.default
        );
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("first apply promotes the main row");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(main));
        assert_eq!(
            outcome.changes,
            vec![RoleChange {
                checkout: main,
                from: CheckoutRole::Main,
                to: CheckoutRole::PrimaryDefault,
            }]
        );
        assert_eq!(row(&state, main).role, CheckoutRole::PrimaryDefault);
        assert_saveable(&state);

        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply after the switch");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "main".into()
            }
        );
        assert_eq!(
            outcome.changes,
            vec![RoleChange {
                checkout: main,
                from: CheckoutRole::PrimaryDefault,
                to: CheckoutRole::Main,
            }]
        );
        assert_eq!(row(&state, main).role, CheckoutRole::Main);
        assert_eq!(
            row(&state, main).observed_branch.as_deref(),
            Some("refs/heads/feature")
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        assert_saveable(&state);

        git_in(&repo.clone, &["switch", "-q", "main"]);
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply after switching back");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(main));
        assert_eq!(row(&state, main).role, CheckoutRole::PrimaryDefault);
        assert_eq!(
            row(&state, main).observed_branch.as_deref(),
            Some("refs/heads/main")
        );
        assert_saveable(&state);
    }

    /// CONTEXT Detached-main (plan 24-03): a detached main checkout counts
    /// as off the default branch. Its row stays on its key as the main row
    /// with no branch, and the default row moves as for any other switch.
    #[test]
    fn detached_main_moves_the_default_row() {
        let f = Fixture::new("detached-main");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, repository) = saved_state(&repo);
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        let lifecycle = row(&state, primary).lifecycle().clone();
        let facts = gather(&state, repository);
        let outcome =
            apply_default_transition(&mut state, repository, &facts).expect("apply on main");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(primary));

        git_in(&repo.clone, &["switch", "-q", "--detach"]);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let facts = gather(&state, repository);
        let default = facts
            .default
            .as_ref()
            .expect("a detached main checkout resolves the default");
        assert_eq!(
            (default.remote.as_str(), default.local_branch.as_str()),
            ("origin", "main")
        );
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply after detaching");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "main".into()
            }
        );
        assert_eq!(
            outcome.changes,
            vec![RoleChange {
                checkout: primary,
                from: CheckoutRole::PrimaryDefault,
                to: CheckoutRole::Main,
            }]
        );
        assert_eq!(outcome.reobserved, vec![(primary, None)]);
        let main_row = row(&state, primary);
        assert_eq!(main_row.role, CheckoutRole::Main);
        assert_eq!(main_row.observed_branch, None);
        assert_eq!(main_row.session.branch, None);
        assert_eq!(main_row.lifecycle(), &lifecycle);
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        assert_saveable(&state);

        git_in(&repo.clone, &["switch", "-q", "main"]);
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply after switching back");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(primary));
        let default_row = row(&state, primary);
        assert_eq!(default_row.role, CheckoutRole::PrimaryDefault);
        assert_eq!(
            default_row.observed_branch.as_deref(),
            Some("refs/heads/main")
        );
        assert_eq!(default_row.session.branch.as_deref(), Some("main"));
        assert_eq!(default_row.lifecycle(), &lifecycle);
        assert_saveable(&state);
    }

    /// The reviewer's topology (review 24-03 cycle 2 HIGH): origin records
    /// `main`, the local `main` tracks origin, and the local `release` tracks
    /// a second remote `fork`, whose recorded HEAD names `develop`. A
    /// refresh then records origin's new HEAD, `release`.
    ///
    /// Under the authority order this resolves `develop` from fork once
    /// origin names `release`, because `release`'s upstream remote is asked
    /// first. That is the intended effect of a refresh: the remote is
    /// authoritative (Phase 23, orchestrator ruling). What PIN-05 requires is
    /// convergence: two offline gathers over the recorded refs, standing for
    /// the TUI's post-refresh transition and the daemon's next pass, agree,
    /// and a `git switch` between them changes nothing.
    #[test]
    fn remote_authority_converges_after_a_refresh() {
        let f = Fixture::new("converge-refresh");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (state, repository) = saved_state(&repo);

        let fork = repo.root.join("fork.git");
        std::fs::create_dir_all(&fork).expect("create fork directory");
        git_in(&fork, &["init", "--bare", "-q", "-b", "develop"]);
        let fork_url = fork.to_str().expect("utf-8 fork path");
        git_in(
            &repo.clone,
            &["push", "-q", fork_url, "HEAD:refs/heads/develop"],
        );
        git_in(
            &repo.clone,
            &["push", "-q", fork_url, "HEAD:refs/heads/release"],
        );
        git_in(&repo.clone, &["remote", "add", "fork", fork_url]);
        git_in(&repo.clone, &["fetch", "-q", "fork"]);
        git_in(&repo.clone, &["remote", "set-head", "fork", "develop"]);
        git_in(&repo.clone, &["branch", "-q", "release"]);
        git_in(
            &repo.clone,
            &[
                "branch",
                "-q",
                "--set-upstream-to",
                "fork/release",
                "release",
            ],
        );
        git_in(
            &repo.clone,
            &["push", "-q", "origin", "release:refs/heads/release"],
        );

        let before = gather(&state, repository);
        let before = before.default.expect("resolves before the refresh");
        assert_eq!(
            (before.remote.as_str(), before.local_branch.as_str()),
            ("origin", "main")
        );

        // origin's own HEAD moves to release, and a refresh records it.
        git_in(
            &repo.origin,
            &["symbolic-ref", "HEAD", "refs/heads/release"],
        );
        git_in(&repo.clone, &["fetch", "-q", "origin"]);
        let snapshot = git::discover_repository(&repo.clone).expect("discover before refresh");
        let proposal = git::propose_remote_default_branch(
            &snapshot,
            &git::RemoteQuery::within(std::time::Duration::from_secs(8)),
        )
        .expect("origin answers");
        assert_eq!(proposal.default().local_branch, "release");
        git::apply_default_branch_proposal(&snapshot, &proposal).expect("refresh records");
        assert_eq!(
            git_in(&repo.clone, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
            "refs/remotes/origin/release"
        );

        // The TUI's post-refresh transition and the daemon's next pass.
        let tui = gather(&state, repository)
            .default
            .expect("resolves after the refresh");
        git_in(&repo.clone, &["switch", "-q", "-c", "other"]);
        let daemon = gather(&state, repository)
            .default
            .expect("resolves after a switch");
        assert_eq!(tui, daemon);
        let offline = git::resolve_default_branch(
            &git::discover_repository(&repo.clone).expect("discover after refresh"),
        )
        .expect("offline resolve");
        assert_eq!(tui, offline);
    }

    // ---- plan 24-03 Task 2: the stat-only HEAD fingerprint ----

    /// Run `change`, then assert the fingerprint of `common_dir` differs from
    /// the one read just before it.
    fn assert_fingerprint_changes(common_dir: &Path, label: &str, change: impl FnOnce()) {
        let before = head_fingerprint(common_dir);
        change();
        let after = head_fingerprint(common_dir);
        assert_ne!(before, after, "{label} must change the fingerprint");
    }

    #[test]
    fn fingerprint_changes_on_every_switch_and_worktree_change() {
        let f = Fixture::new("fingerprint-switch");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let common = repo.common_dir.clone();
        let linked = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("fp-linked"),
            &["-b", "linked"],
            None,
        );
        git_in(&repo.origin, &["branch", "other"]);
        git_in(&repo.clone, &["fetch", "-q", "origin"]);
        let added = testing::managed_worktree_dir("fp-added");
        let added_text = added.to_str().expect("utf-8 worktree path").to_owned();

        assert_fingerprint_changes(&common, "git switch in the main checkout", || {
            git_in(&repo.clone, &["switch", "-q", "-c", "a"]);
        });
        assert_fingerprint_changes(&common, "git switch in a linked worktree", || {
            git_in(&linked, &["switch", "-q", "-c", "b"]);
        });
        assert_fingerprint_changes(&common, "git switch --detach in main", || {
            git_in(&repo.clone, &["switch", "-q", "--detach"]);
        });
        assert_fingerprint_changes(&common, "git worktree add", || {
            git_in(
                &repo.clone,
                &["worktree", "add", "-q", "--detach", &added_text],
            );
        });
        assert_fingerprint_changes(&common, "git worktree lock", || {
            git_in(&repo.clone, &["worktree", "lock", &added_text]);
        });
        assert_fingerprint_changes(&common, "git worktree unlock", || {
            git_in(&repo.clone, &["worktree", "unlock", &added_text]);
        });
        assert_fingerprint_changes(&common, "git worktree remove", || {
            git_in(&repo.clone, &["worktree", "remove", &added_text]);
        });
        assert_fingerprint_changes(&common, "git remote set-head", || {
            git_in(&repo.clone, &["remote", "set-head", "origin", "other"]);
        });
    }

    #[test]
    fn fingerprint_changes_on_every_ref_and_config_input_of_the_default_rule() {
        let f = Fixture::new("fingerprint-refs");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let common = repo.common_dir.clone();
        let fork = repo.root.join("fork.git");
        std::fs::create_dir_all(&fork).expect("create fork directory");
        git_in(&fork, &["init", "--bare", "-q"]);
        git_in(
            &repo.clone,
            &[
                "remote",
                "add",
                "fork",
                fork.to_str().expect("utf-8 fork path"),
            ],
        );
        // A branch on origin only, so the fetch below adds a tracking ref.
        git_in(&repo.origin, &["branch", "fresh"]);

        assert_fingerprint_changes(&common, "a fetch that adds a tracking ref", || {
            git_in(&repo.clone, &["fetch", "-q", "origin"]);
        });
        assert!(
            common.join("refs/remotes/origin/fresh").is_file(),
            "the fetched tracking ref must be loose for the pack-refs step"
        );
        assert_fingerprint_changes(&common, "git branch -dr of a tracking ref", || {
            git_in(&repo.clone, &["branch", "-q", "-dr", "origin/fresh"]);
        });
        assert_fingerprint_changes(&common, "a change to a branch's upstream remote", || {
            git_in(&repo.clone, &["config", "branch.main.remote", "fork"]);
        });
        git_in(&repo.clone, &["branch", "-q", "loose"]);
        assert!(
            common.join("refs/heads/loose").is_file(),
            "a loose ref must exist before pack-refs"
        );
        assert_fingerprint_changes(&common, "git pack-refs --all", || {
            git_in(&repo.clone, &["pack-refs", "--all"]);
        });
    }

    #[test]
    fn fingerprint_is_stable_without_change() {
        let f = Fixture::new("fingerprint-stable");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("fp-stable"),
            &["-b", "stable"],
            None,
        );
        let first = head_fingerprint(&repo.common_dir);
        let second = head_fingerprint(&repo.common_dir);
        assert_eq!(first, second);
        assert!(
            !first.entries.is_empty(),
            "a clone with a linked worktree has files to fingerprint"
        );
    }

    #[test]
    fn fingerprint_of_a_repository_without_linked_worktrees_or_remotes() {
        let f = Fixture::new("fingerprint-plain");
        let repo = f.root.join("plain");
        testing::committed_repo(
            &repo,
            &CommittedRepo {
                branch: Some("main"),
                file: "tracked.txt",
                contents: b"plain\n",
                name: "Baude Test",
                email: "baude@example.invalid",
                message: "plain",
            },
        );
        let snapshot = git::discover_repository(&repo).expect("discover plain repository");
        let common = snapshot.common_dir;
        assert!(!common.join("worktrees").exists());
        assert!(!common.join("refs/remotes").exists());
        assert_eq!(head_fingerprint(&common), head_fingerprint(&common));
        assert_fingerprint_changes(&common, "git switch in a plain repository", || {
            git_in(&repo, &["switch", "-q", "-c", "other"]);
        });
    }

    // ---- plan 24-03 Task 3: creation only on an explicit open ----

    /// A real clone whose main checkout is on `feature`, recorded as Main,
    /// so the default `main` is not created.
    fn not_created(f: &Fixture) -> (DefaultRowRepo, RepositoryState, RepositoryKey, CheckoutKey) {
        let repo = testing::default_row_clone(&f.subdir("repo"));
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let (mut state, repository) = saved_state(&repo);
        let main = push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        assert_eq!(
            plan_default_transition(&state, repository, &gather(&state, repository)).default_row,
            Some(DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
        (repo, state, repository, main)
    }

    /// Worktrees Git lists on `refs/heads/main`.
    fn on_main(repo: &Path) -> usize {
        testing::worktree_porcelain(repo)
            .lines()
            .filter(|line| *line == "branch refs/heads/main")
            .count()
    }

    #[test]
    fn open_default_creates_a_managed_worktree_on_explicit_open() {
        let f = Fixture::new("open-create");
        let (repo, mut state, repository, main) = not_created(&f);
        let heads = testing::branch_heads(&repo.clone);
        let facts = gather(&state, repository);

        let opened = open_default_worktree(&mut state, repository, &facts).expect("open creates");
        let created = opened.created.clone().expect("a worktree was created");
        let physical = state
            .physical_key(repository)
            .expect("physical key")
            .to_owned();
        assert_eq!(
            created.path,
            git::managed_default_worktree_path(&physical, opened.checkout.get())
        );
        assert_eq!(created.main_worktree, repo.clone);
        assert_eq!(
            git_in(&created.path, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "main"
        );
        assert_eq!(
            opened.outcome.default_row,
            DefaultRow::Checkout(opened.checkout)
        );
        let default_row = row(&state, opened.checkout);
        assert_eq!(default_row.role, CheckoutRole::PrimaryDefault);
        assert!(default_row.managed_by_baude);
        assert_eq!(default_row.lifecycle(), &CheckoutLifecycle::Inactive);
        assert_eq!(
            default_row.observed_branch.as_deref(),
            Some("refs/heads/main")
        );
        assert_eq!(row(&state, main).role, CheckoutRole::Main);
        assert_saveable(&state);

        let facts = gather(&state, repository);
        let outcome =
            apply_default_transition(&mut state, repository, &facts).expect("apply after creation");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(opened.checkout));
        assert_eq!(
            git_in(&repo.clone, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "feature"
        );
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        assert_eq!(on_main(&repo.clone), 1);
    }

    #[test]
    fn open_default_adopts_a_worktree_another_actor_created() {
        let f = Fixture::new("open-adopt");
        let (repo, mut state, repository, _main) = not_created(&f);
        let stale = gather(&state, repository);
        let other = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("other-actor"),
            &[],
            Some("main"),
        );

        let opened = open_default_worktree(&mut state, repository, &stale)
            .expect("open adopts the other actor's worktree");
        assert_eq!(opened.created, None);
        let adopted = row(&state, opened.checkout);
        assert_eq!(adopted.observed_path, PersistedPath::from_path(&other));
        assert_eq!(adopted.role, CheckoutRole::PrimaryDefault);
        assert!(!adopted.managed_by_baude);
        assert_eq!(
            opened.outcome.default_row,
            DefaultRow::Checkout(opened.checkout)
        );
        assert_eq!(on_main(&repo.clone), 1);
        assert_saveable(&state);
    }

    #[test]
    fn open_default_returns_the_main_row_when_main_is_back_on_default() {
        let f = Fixture::new("open-main-back");
        let (repo, mut state, repository, main) = not_created(&f);
        let stale = gather(&state, repository);
        git_in(&repo.clone, &["switch", "-q", "main"]);
        let porcelain = testing::worktree_porcelain(&repo.clone);

        let opened = open_default_worktree(&mut state, repository, &stale)
            .expect("open returns the main row");
        assert_eq!(opened.created, None);
        assert_eq!(opened.checkout, main);
        assert_eq!(row(&state, main).role, CheckoutRole::PrimaryDefault);
        assert_eq!(opened.outcome.default_row, DefaultRow::Checkout(main));
        assert!(
            opened
                .outcome
                .reobserved
                .contains(&(main, Some("main".to_owned()))),
            "{:?}",
            opened.outcome.reobserved
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_saveable(&state);
    }

    #[test]
    fn open_default_refuses_held_removed_and_unresolved() {
        let f = Fixture::new("open-refuse");
        let (repo, state, repository, _main) = not_created(&f);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let facts = gather(&state, repository);
        let refusals: Vec<(&str, DefaultFacts)> = vec![
            ("unresolved", {
                let mut facts = facts.clone();
                facts.default = Err(DefaultBranchUnavailable::NoCandidate {
                    remotes: vec!["origin".into()],
                });
                facts
            }),
            ("removed", {
                let mut facts = facts.clone();
                facts.removed_primary = Some(repo.clone.clone());
                facts
            }),
        ];
        for (label, facts) in refusals {
            let mut attempt = state.clone();
            let error = open_default_worktree(&mut attempt, repository, &facts).unwrap_err();
            match (label, &error) {
                ("unresolved", OpenDefaultError::Unresolved(reason)) => {
                    assert_eq!(error.to_string(), *reason);
                    assert_eq!(
                        *reason,
                        facts.default.as_ref().unwrap_err().public_message()
                    );
                }
                ("removed", OpenDefaultError::Removed) => {
                    assert!(error.to_string().contains("removed from baude"), "{error}");
                }
                _ => panic!("{label}: {error:?}"),
            }
            assert_eq!(attempt, state, "{label}");
            assert_eq!(
                testing::worktree_porcelain(&repo.clone),
                porcelain,
                "{label}"
            );
        }

        // Held: another workspace's managed worktree has the default.
        let held_repo = testing::default_row_clone(&f.subdir("held"));
        git_in(&held_repo.clone, &["switch", "-q", "-c", "feature"]);
        let base = crate::git::worktrees_base();
        std::fs::create_dir_all(base.join("other")).expect("create other workspace");
        add_worktree(
            &held_repo.clone,
            &base.join("other").join("default"),
            &[],
            Some("main"),
        );
        let (mut held_state, held_repository) = saved_state(&held_repo);
        push_row(
            &mut held_state,
            held_repository,
            CheckoutRole::Main,
            false,
            &held_repo.clone,
            Some("feature"),
        );
        let held_porcelain = testing::worktree_porcelain(&held_repo.clone);
        let mut held_facts = gather(&held_state, held_repository);
        held_facts.scope = ManagedScope::new(base, "this");
        let before = held_state.clone();
        let error =
            open_default_worktree(&mut held_state, held_repository, &held_facts).unwrap_err();
        match &error {
            OpenDefaultError::Held(reason @ HeldReason::OtherWorkspace(held)) => {
                assert_eq!(held.workspace, "other");
                assert_eq!(error.to_string(), reason.to_string());
            }
            other => panic!("expected Held OtherWorkspace, got {other:?}"),
        }
        assert_eq!(held_state, before);
        assert_eq!(
            testing::worktree_porcelain(&held_repo.clone),
            held_porcelain
        );
    }

    #[test]
    fn open_default_compensates_when_its_own_commit_fails() {
        let f = Fixture::new("open-compensate");
        let (repo, mut state, repository, _main) = not_created(&f);
        let before = state.clone();
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let facts = gather(&state, repository);

        let error = open_default_worktree_with_hooks(
            &mut state,
            repository,
            &facts,
            |_| Ok(()),
            |_, next| {
                let duplicate = next.checkouts.last().expect("the new row").clone();
                next.checkouts.push(duplicate);
            },
        )
        .unwrap_err();
        assert!(
            matches!(
                error,
                OpenDefaultError::Transition(DefaultTransitionError::Refused(_))
            ),
            "{error:?}"
        );
        assert_eq!(state, before);
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(on_main(&repo.clone), 0);
    }

    #[test]
    fn open_default_reports_an_uncompensated_worktree_when_its_own_cleanup_fails() {
        let f = Fixture::new("open-uncompensated");
        let (repo, mut state, repository, _main) = not_created(&f);
        let before = state.clone();
        let facts = gather(&state, repository);
        let expected = git::managed_default_worktree_path(
            state.physical_key(repository).expect("physical key"),
            state
                .clone()
                .allocate_checkout_key()
                .expect("next checkout key")
                .get(),
        );

        // The outer layer: its own validate_for_save refuses after the
        // untracked file makes the plain removal refuse too.
        let error = open_default_worktree_with_hooks(
            &mut state,
            repository,
            &facts,
            |_| Ok(()),
            |path, next| {
                std::fs::write(path.join("untracked"), b"retain me\n").expect("write untracked");
                let duplicate = next.checkouts.last().expect("the new row").clone();
                next.checkouts.push(duplicate);
            },
        )
        .unwrap_err();
        let OpenDefaultError::Uncompensated { path, .. } = &error else {
            panic!("expected Uncompensated, got {error:?}");
        };
        assert_eq!(path, &expected);
        assert!(path.join("untracked").is_file());
        assert_eq!(state, before);
        assert_eq!(on_main(&repo.clone), 1);
        let message = error.to_string();
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("git worktree remove"), "{message}");
        assert!(!message.contains('('), "{message}");

        // The inner layer: an uncompensated failure inside
        // ensure_default_worktree passes through as the same variant.
        let f = Fixture::new("open-uncompensated-inner");
        let (repo, mut state, repository, _main) = not_created(&f);
        let before = state.clone();
        let facts = gather(&state, repository);
        let expected = git::managed_default_worktree_path(
            state.physical_key(repository).expect("physical key"),
            state
                .clone()
                .allocate_checkout_key()
                .expect("next checkout key")
                .get(),
        );
        let error = open_default_worktree_with_hooks(
            &mut state,
            repository,
            &facts,
            |path| {
                std::fs::write(path.join("untracked"), b"retain me\n").expect("write untracked");
                Err(git::EnsureDefaultWorktreeError::Verification(
                    "injected after add".into(),
                ))
            },
            |_, _| {},
        )
        .unwrap_err();
        assert!(
            matches!(&error, OpenDefaultError::Uncompensated { path, .. } if path == &expected),
            "{error:?}"
        );
        assert_eq!(state, before);
        assert_eq!(on_main(&repo.clone), 1);
    }

    // ---- Task 2: every holder of the default branch ----

    /// A real clone whose main checkout is on `feature`, plus a linked
    /// worktree of this workspace on `main` at `managed_worktree_dir(name)`.
    fn main_off_default_with_linked(f: &Fixture, name: &str) -> (DefaultRowRepo, PathBuf) {
        let repo = testing::default_row_clone(&f.subdir("repo"));
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let linked = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir(name),
            &[],
            Some("main"),
        );
        (repo, linked)
    }

    /// The upstream gains `release`, and the clone fetches it and records it
    /// as origin/HEAD, so the resolved default becomes `release`.
    fn move_remote_default_to_release(repo: &DefaultRowRepo) {
        git_in(&repo.origin, &["branch", "release"]);
        git_in(&repo.clone, &["fetch", "-q", "origin"]);
        git_in(&repo.clone, &["remote", "set-head", "origin", "release"]);
    }

    fn config() -> PathBuf {
        crate::persist::config_dir()
    }

    fn held(outcome: &DefaultOutcome) -> (&str, &HeldReason, Option<CheckoutKey>) {
        match &outcome.default_row {
            DefaultRow::Held {
                branch,
                reason,
                retained,
            } => (branch.as_str(), reason, *retained),
            other => panic!("expected a held default, got {other:?}"),
        }
    }

    fn roles(state: &RepositoryState) -> Vec<(CheckoutKey, CheckoutRole)> {
        state
            .checkouts
            .iter()
            .map(|checkout| (checkout.key, checkout.role))
            .collect()
    }

    #[test]
    fn holder_existing_linked_row_becomes_the_default_row() {
        for managed_by_baude in [false, true] {
            let f = Fixture::new(&format!("holder-existing-{managed_by_baude}"));
            let (repo, linked) = main_off_default_with_linked(&f, "default");
            let (mut state, repository) = saved_state(&repo);
            let primary = push_row(
                &mut state,
                repository,
                CheckoutRole::PrimaryDefault,
                false,
                &repo.clone,
                Some("main"),
            );
            let existing = push_row(
                &mut state,
                repository,
                CheckoutRole::ManagedBranch,
                managed_by_baude,
                &linked,
                Some("main"),
            );
            let facts = gather(&state, repository);
            let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
            assert_eq!(outcome.default_row, DefaultRow::Checkout(existing));
            assert_eq!(outcome.adopted, None);
            assert_eq!(
                outcome.changes,
                vec![
                    RoleChange {
                        checkout: primary,
                        from: CheckoutRole::PrimaryDefault,
                        to: CheckoutRole::Main,
                    },
                    RoleChange {
                        checkout: existing,
                        from: CheckoutRole::ManagedBranch,
                        to: CheckoutRole::PrimaryDefault,
                    },
                ]
            );
            let promoted = row(&state, existing);
            assert_eq!(promoted.role, CheckoutRole::PrimaryDefault);
            assert_eq!(promoted.managed_by_baude, managed_by_baude);
            assert_eq!(promoted.observed_branch.as_deref(), Some("refs/heads/main"));
            assert_eq!(row(&state, primary).role, CheckoutRole::Main);
            assert_eq!(
                row(&state, primary).observed_branch.as_deref(),
                Some("refs/heads/feature")
            );
            assert_saveable(&state);
        }
    }

    #[test]
    fn holder_unrowed_linked_worktree_is_adopted_as_the_default_row() {
        let f = Fixture::new("holder-adopt");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        let adopted = outcome.adopted.expect("the unrowed worktree is adopted");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(adopted));
        let new_row = row(&state, adopted);
        assert_eq!(new_row.role, CheckoutRole::PrimaryDefault);
        assert!(
            !new_row.managed_by_baude,
            "adoption never invents ownership"
        );
        assert_eq!(new_row.lifecycle(), &CheckoutLifecycle::Inactive);
        assert_eq!(new_row.observed_path.to_path_buf(), linked);
        assert_eq!(new_row.observed_branch.as_deref(), Some("refs/heads/main"));
        assert_eq!(new_row.session.branch.as_deref(), Some("main"));
        assert!(new_row.session.is_worktree);
        assert_saveable(&state);

        let before = state.clone();
        let again = apply_default_transition(&mut state, repository, &facts).expect("reapply");
        assert_eq!(again.adopted, None);
        assert!(again.changes.is_empty(), "{:?}", again.changes);
        assert_eq!(again.default_row, DefaultRow::Checkout(adopted));
        assert_eq!(state, before);
    }

    #[test]
    fn holder_default_held_by_another_workspace_is_held_with_its_reason() {
        let f = Fixture::new("holder-other");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let base = crate::git::worktrees_base();
        std::fs::create_dir_all(base.join("other")).unwrap();
        let foreign = add_worktree(
            &repo.clone,
            &base.join("other").join("default"),
            &[],
            Some("main"),
        );
        let (mut state, repository) = saved_state(&repo);
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let mut facts = gather(&state, repository);
        facts.scope = ManagedScope::new(base, "this");
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        let (branch, reason, retained) = held(&outcome);
        assert_eq!(branch, "main");
        assert_eq!(retained, None);
        match reason {
            HeldReason::OtherWorkspace(held) => {
                assert_eq!(held.workspace, "other");
                assert_eq!(held.path, foreign);
            }
            other => panic!("expected OtherWorkspace, got {other:?}"),
        }
        assert!(reason.to_string().contains("workspace other"), "{reason}");
        assert_eq!(outcome.adopted, None);
        assert_eq!(state.checkouts.len(), 1, "no row is created");
        assert_eq!(row(&state, primary).role, CheckoutRole::Main);
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    #[test]
    fn holder_suppressed_worktree_on_default_is_held_not_readopted() {
        let f = Fixture::new("holder-suppressed");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let mut facts = gather(&state, repository);
        facts.suppressed = vec![linked.clone()];
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        let (branch, reason, retained) = held(&outcome);
        assert_eq!(branch, "main");
        assert_eq!(
            reason,
            &HeldReason::RemovedFromBaude {
                path: linked.clone()
            }
        );
        assert_eq!(retained, None);
        assert_eq!(outcome.adopted, None);
        assert_eq!(state.checkouts.len(), 1);
    }

    #[test]
    fn holder_removed_primary_with_nothing_on_default_is_removed() {
        let f = Fixture::new("holder-removed");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let (mut state, repository) = saved_state(&repo);
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        let mut facts = gather(&state, repository);
        facts.removed_primary = Some(f.root.join("gone-primary"));
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(outcome.default_row, DefaultRow::Removed);
        assert_eq!(row(&state, primary).role, CheckoutRole::Main);
        assert_saveable(&state);
    }

    #[test]
    fn holder_unresolved_default_changes_no_roles() {
        let f = Fixture::new("holder-unresolved");
        let root = f.subdir("repo");
        let spec = CommittedRepo {
            branch: Some("trunk"),
            file: "tracked",
            contents: b"one\n",
            name: "Test",
            email: "test@example.com",
            message: "initial",
        };
        testing::pushed_repo(&root.join("origin.git"), &root.join("repo"), &spec);
        let snapshot = git::discover_repository(&root.join("repo")).unwrap();
        let repo = DefaultRowRepo {
            root: root.clone(),
            origin: root.join("origin.git"),
            clone: snapshot.main_worktree.clone(),
            common_dir: snapshot.common_dir.clone(),
        };
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("trunk"),
        );
        let facts = gather(&state, repository);
        let error = facts
            .default
            .clone()
            .expect_err("neither main nor master exists");
        let before = state.clone();
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(
            outcome.default_row,
            DefaultRow::Unresolved {
                reason: error.public_message()
            }
        );
        assert!(outcome.changes.is_empty());
        assert_eq!(outcome.adopted, None);
        assert_eq!(state, before);
    }

    #[test]
    fn holder_missing_default_worktree_is_retained_with_its_reason() {
        let f = Fixture::new("holder-missing");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &linked,
            Some("main"),
        );
        git_in(
            &repo.clone,
            &["worktree", "remove", linked.to_str().unwrap()],
        );
        git_in(&repo.clone, &["worktree", "prune"]);
        let before = state.clone();
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        let expected_reason = HeldReason::Unusable {
            path: linked.clone(),
            locked: false,
        };
        assert_eq!(
            outcome.default_row,
            DefaultRow::Held {
                branch: "main".into(),
                reason: expected_reason.clone(),
                retained: Some(primary),
            }
        );
        assert!(outcome.changes.is_empty());
        assert_eq!(state, before);
        let description = describe_default(&state, repository, Some(&outcome.default_row))
            .expect("a description");
        assert_eq!(description.state, DefaultState::Held);
        assert_eq!(description.checkout, Some(primary));
        assert_eq!(description.path, Some(linked));
        assert_eq!(description.branch.as_deref(), Some("main"));
        assert_eq!(description.reason, Some(expected_reason.to_string()));
    }

    #[test]
    fn holder_missing_former_default_after_the_remote_default_changes() {
        let f = Fixture::new("holder-missing-moved");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            true,
            &linked,
            Some("main"),
        );
        git_in(
            &repo.clone,
            &["worktree", "remove", linked.to_str().unwrap()],
        );
        git_in(&repo.clone, &["worktree", "prune"]);
        move_remote_default_to_release(&repo);
        let lifecycle = row(&state, primary).lifecycle().clone();
        let facts = gather(&state, repository);
        assert_eq!(
            facts.default.as_ref().map(|d| d.local_branch.as_str()),
            Ok("release")
        );
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "release".into()
            }
        );
        let demoted = row(&state, primary);
        assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
        assert_eq!(demoted.observed_branch.as_deref(), Some("refs/heads/main"));
        assert!(demoted.managed_by_baude);
        assert_eq!(demoted.lifecycle(), &lifecycle);
        assert_saveable(&state);
        let description = describe_default(&state, repository, Some(&outcome.default_row))
            .expect("a description");
        assert_eq!(description.state, DefaultState::NotCreated);
        assert_eq!(description.branch.as_deref(), Some("release"));
    }

    #[test]
    fn holder_locked_worktree_on_default_is_held_not_promoted() {
        let f = Fixture::new("holder-locked");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        git_in(&repo.clone, &["worktree", "lock", linked.to_str().unwrap()]);
        let locked_reason = HeldReason::Unusable {
            path: linked.clone(),
            locked: true,
        };

        // No row there: nothing is adopted.
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(
            outcome.default_row,
            DefaultRow::Held {
                branch: "main".into(),
                reason: locked_reason.clone(),
                retained: None,
            }
        );
        assert_eq!(outcome.adopted, None);
        assert_eq!(state.checkouts.len(), 1);
        let default = facts.default.clone().expect("default resolves");
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let refused = git::ensure_default_worktree(
            &facts.snapshot,
            &default,
            &testing::managed_worktree_dir("never-created"),
            &ManagedScope::active(),
        );
        assert!(
            matches!(
                refused,
                Err(git::EnsureDefaultWorktreeError::HolderUnavailable { locked: true, .. })
            ),
            "{refused:?}"
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);

        // A ManagedBranch row there is not promoted.
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let branch_row = push_row(
            &mut state,
            repository,
            CheckoutRole::ManagedBranch,
            false,
            &linked,
            Some("main"),
        );
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(
            outcome.default_row,
            DefaultRow::Held {
                branch: "main".into(),
                reason: locked_reason.clone(),
                retained: None,
            }
        );
        assert_eq!(row(&state, branch_row).role, CheckoutRole::ManagedBranch);

        // A PrimaryDefault row there is retained, unusable and unwritten.
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            true,
            &linked,
            Some("main"),
        );
        let before = state.clone();
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(
            outcome.default_row,
            DefaultRow::Held {
                branch: "main".into(),
                reason: locked_reason,
                retained: Some(primary),
            }
        );
        assert_eq!(state, before);
    }

    #[test]
    fn holder_locked_retained_default_with_a_stale_branch_names_the_resolved_branch() {
        let f = Fixture::new("holder-locked-stale");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            true,
            &linked,
            Some("main"),
        );
        move_remote_default_to_release(&repo);
        git_in(&linked, &["switch", "-q", "release"]);
        git_in(&repo.clone, &["worktree", "lock", linked.to_str().unwrap()]);
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        let reason = HeldReason::Unusable {
            path: linked.clone(),
            locked: true,
        };
        assert_eq!(
            outcome.default_row,
            DefaultRow::Held {
                branch: "release".into(),
                reason: reason.clone(),
                retained: Some(primary),
            }
        );
        assert_eq!(
            row(&state, primary).observed_branch.as_deref(),
            Some("refs/heads/main"),
            "no field of the retained row is written"
        );
        let description = describe_default(&state, repository, Some(&outcome.default_row))
            .expect("a description");
        assert_eq!(description.state, DefaultState::Held);
        assert_eq!(description.checkout, Some(primary));
        assert_eq!(description.branch.as_deref(), Some("release"));
        assert_eq!(description.reason, Some(reason.to_string()));
    }

    #[test]
    fn holder_prunable_worktree_on_default_is_held_not_adopted() {
        let f = Fixture::new("holder-prunable");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        std::fs::remove_dir_all(&linked).unwrap();
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(
            outcome.default_row,
            DefaultRow::Held {
                branch: "main".into(),
                reason: HeldReason::Unusable {
                    path: linked,
                    locked: false,
                },
                retained: None,
            }
        );
        assert_eq!(outcome.adopted, None);
        assert_eq!(state.checkouts.len(), 1);
    }

    #[test]
    fn holder_other_client_suppression_keeps_a_local_row_from_the_default() {
        for (label, role, primary_entry) in [
            ("branch", CheckoutRole::ManagedBranch, false),
            ("primary", CheckoutRole::PrimaryDefault, false),
            ("removed", CheckoutRole::PrimaryDefault, true),
        ] {
            let f = Fixture::new(&format!("holder-other-client-{label}"));
            let (repo, linked) = main_off_default_with_linked(&f, "default");
            let (mut state, repository) = saved_state(&repo);
            push_row(
                &mut state,
                repository,
                CheckoutRole::Main,
                false,
                &repo.clone,
                Some("feature"),
            );
            let kept = push_row(&mut state, repository, role, true, &linked, Some("main"));
            let lifecycle = row(&state, kept).lifecycle().clone();
            // The other client's removal writes the shared store and leaves
            // this client's row in place.
            if primary_entry {
                crate::suppression::suppress_primary(&config(), &linked, &repo.common_dir, 1)
                    .unwrap();
            } else {
                crate::suppression::suppress(&config(), &linked, &repo.common_dir, 1).unwrap();
            }
            let facts = gather(&state, repository);
            let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
            if primary_entry {
                assert_eq!(outcome.default_row, DefaultRow::Removed, "{label}");
            } else {
                assert_eq!(
                    outcome.default_row,
                    DefaultRow::Held {
                        branch: "main".into(),
                        reason: HeldReason::RemovedFromBaude {
                            path: linked.clone()
                        },
                        retained: None,
                    },
                    "{label}"
                );
            }
            let kept_row = row(&state, kept);
            assert_eq!(kept_row.role, CheckoutRole::ManagedBranch, "{label}");
            assert!(kept_row.managed_by_baude, "{label}");
            assert_eq!(kept_row.lifecycle(), &lifecycle, "{label}");
            assert_eq!(outcome.adopted, None, "{label}");
            assert_saveable(&state);
        }
    }

    #[test]
    fn holder_gather_refuses_a_main_folder_from_another_repository() {
        let f = Fixture::new("holder-identity");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (state, repository) = saved_state(&repo);
        let before = state.clone();
        std::fs::rename(&repo.clone, repo.root.join("clone-aside")).unwrap();
        let other = f.root.join("other");
        testing::committed_repo(
            &other,
            &CommittedRepo {
                branch: Some("main"),
                file: "other",
                contents: b"other\n",
                name: "Test",
                email: "test@example.com",
                message: "other",
            },
        );
        git_in(
            &other,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "intruder",
                repo.clone.to_str().unwrap(),
            ],
        );
        let other_common = git::discover_repository(&other).unwrap().common_dir;
        let saved = &state.repositories[0];
        let result = gather_default_facts(
            &saved.observed_main_worktree.to_path_buf(),
            &saved.observed_common_dir.to_path_buf(),
        );
        match result {
            Err(GatherDefaultError::IdentityChanged {
                expected_common_dir,
                observed_common_dir,
                ..
            }) => {
                assert_eq!(expected_common_dir, repo.common_dir);
                assert_eq!(observed_common_dir, other_common);
            }
            other => panic!("expected IdentityChanged, got {other:?}"),
        }
        let _ = repository;
        assert_eq!(state, before);
    }

    #[test]
    fn holder_unverified_linked_worktree_is_held_not_promoted() {
        let replacement = CommittedRepo {
            branch: Some("main"),
            file: "impostor",
            contents: b"impostor\n",
            name: "Test",
            email: "test@example.com",
            message: "impostor",
        };
        for (label, role) in [
            ("none", None),
            ("branch", Some(CheckoutRole::ManagedBranch)),
            ("primary", Some(CheckoutRole::PrimaryDefault)),
        ] {
            let f = Fixture::new(&format!("holder-unverified-{label}"));
            let (repo, linked) = main_off_default_with_linked(&f, "default");
            std::fs::remove_dir_all(&linked).unwrap();
            testing::committed_repo(&linked, &replacement);
            let (mut state, repository) = saved_state(&repo);
            push_row(
                &mut state,
                repository,
                CheckoutRole::Main,
                false,
                &repo.clone,
                Some("feature"),
            );
            let at_linked = role
                .map(|role| push_row(&mut state, repository, role, false, &linked, Some("main")));
            let facts = gather(&state, repository);
            match &facts.holder_check {
                Some((path, Err(_))) => assert_eq!(path, &linked, "{label}"),
                other => panic!("{label}: expected a failed holder check, got {other:?}"),
            }
            let roles_before = roles(&state);
            let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
            let retained = if role == Some(CheckoutRole::PrimaryDefault) {
                at_linked
            } else {
                None
            };
            assert_eq!(
                outcome.default_row,
                DefaultRow::Held {
                    branch: "main".into(),
                    reason: HeldReason::Unverified {
                        path: linked.clone()
                    },
                    retained,
                },
                "{label}"
            );
            assert_eq!(outcome.adopted, None, "{label}");
            assert_eq!(roles(&state), roles_before, "{label}");
        }

        // An intact holder verifies and becomes the default.
        let f = Fixture::new("holder-unverified-intact");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let existing = push_row(
            &mut state,
            repository,
            CheckoutRole::ManagedBranch,
            false,
            &linked,
            Some("main"),
        );
        let facts = gather(&state, repository);
        assert!(
            matches!(&facts.holder_check, Some((path, Ok(()))) if path == &linked),
            "{:?}",
            facts.holder_check
        );
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(existing));
    }

    #[test]
    fn holder_suppressed_locked_retained_row_is_not_retained() {
        let f = Fixture::new("holder-suppressed-locked");
        let (repo, linked) = main_off_default_with_linked(&f, "default");
        git_in(&repo.clone, &["worktree", "lock", linked.to_str().unwrap()]);
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            true,
            &linked,
            Some("main"),
        );
        let lifecycle = row(&state, primary).lifecycle().clone();
        crate::suppression::suppress(&config(), &linked, &repo.common_dir, 1).unwrap();
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(
            outcome.default_row,
            DefaultRow::Held {
                branch: "main".into(),
                reason: HeldReason::RemovedFromBaude {
                    path: linked.clone()
                },
                retained: None,
            }
        );
        let demoted = row(&state, primary);
        assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
        assert!(demoted.managed_by_baude);
        assert_eq!(demoted.lifecycle(), &lifecycle);
        assert_saveable(&state);
    }

    #[test]
    fn holder_owned_default_removed_by_one_client_reads_removed_in_both() {
        let f = Fixture::new("holder-paired-removal");
        let (repo, linked) = main_off_default_with_linked(&f, "repository-1/primary-9");
        let shaped = |main_branch: &str| {
            let (mut state, repository) = saved_state(&repo);
            push_row(
                &mut state,
                repository,
                CheckoutRole::Main,
                false,
                &repo.clone,
                Some(main_branch),
            );
            let primary = push_row(
                &mut state,
                repository,
                CheckoutRole::PrimaryDefault,
                true,
                &linked,
                Some("main"),
            );
            (state, repository, primary)
        };
        let (mut daemon, daemon_repository, daemon_primary) = shaped("feature");
        let (mut tui, tui_repository, tui_primary) = shaped("feature");

        crate::removal::remove(
            &mut daemon,
            crate::removal::RemovalTarget::Checkout(daemon_primary),
            &mut Vec::new(),
            |_: &crate::persist::StateFile| Ok(()),
        )
        .expect("core removal of the owned default");
        assert!(!linked.exists(), "the owned default's folder is deleted");
        assert!(row(&tui, tui_primary).role == CheckoutRole::PrimaryDefault);

        let facts = gather(&daemon, daemon_repository);
        assert!(facts.is_removed_primary(&linked));
        let daemon_outcome =
            apply_default_transition(&mut daemon, daemon_repository, &facts).expect("daemon");
        let tui_outcome = apply_default_transition(&mut tui, tui_repository, &facts).expect("tui");
        assert_eq!(daemon_outcome.default_row, DefaultRow::Removed);
        assert_eq!(tui_outcome.default_row, DefaultRow::Removed);
        assert_eq!(row(&tui, tui_primary).role, CheckoutRole::ManagedBranch);
        for (state, repository, outcome) in [
            (&daemon, daemon_repository, &daemon_outcome),
            (&tui, tui_repository, &tui_outcome),
        ] {
            let description = describe_default(state, repository, Some(&outcome.default_row))
                .expect("a description");
            assert_eq!(description.state, DefaultState::Removed);
            assert_saveable(state);
        }
    }

    #[test]
    fn holder_refused_transition_leaves_state_unchanged() {
        let f = Fixture::new("holder-refused");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let stray_path = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("stray"),
            &["-b", "topic/stray"],
            None,
        );
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &stray_path,
            Some("topic/stray"),
        );
        assert_saveable(&state);
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let facts = gather(&state, repository);
        let before = state.clone();
        let result = apply_default_transition(&mut state, repository, &facts);
        assert!(
            matches!(result, Err(DefaultTransitionError::Refused(_))),
            "{result:?}"
        );
        assert_eq!(state, before);
    }

    // ---- Task 3: one description for every surface ----

    #[test]
    fn parity_tui_and_daemon_state_shapes_describe_the_same_default() {
        let f = Fixture::new("parity-shapes");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let kept = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("kept"),
            &["-b", "topic/kept"],
            None,
        );
        // The TUI writes a PrimaryDefault at the main path plus sweep rows;
        // the daemon stores one Main row.
        let (mut tui, tui_repository) = saved_state(&repo);
        push_row(
            &mut tui,
            tui_repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        push_row(
            &mut tui,
            tui_repository,
            CheckoutRole::ManagedBranch,
            false,
            &kept,
            Some("topic/kept"),
        );
        let (mut daemon, daemon_repository) = saved_state(&repo);
        push_row(
            &mut daemon,
            daemon_repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("main"),
        );

        for (step, switch, expected) in [
            ("unswitched", None, DefaultState::Checkout),
            (
                "switched away",
                Some(&["switch", "-q", "-c", "feature"][..]),
                DefaultState::NotCreated,
            ),
            (
                "switched back",
                Some(&["switch", "-q", "main"][..]),
                DefaultState::Checkout,
            ),
        ] {
            if let Some(args) = switch {
                git_in(&repo.clone, args);
            }
            let facts = gather(&tui, tui_repository);
            let tui_row =
                apply_default_transition(&mut tui, tui_repository, &facts).expect("tui apply");
            let daemon_row = apply_default_transition(&mut daemon, daemon_repository, &facts)
                .expect("daemon apply");
            let tui_view = describe_default(&tui, tui_repository, Some(&tui_row.default_row))
                .expect("tui description");
            let daemon_view =
                describe_default(&daemon, daemon_repository, Some(&daemon_row.default_row))
                    .expect("daemon description");
            assert_eq!(tui_view.state, expected, "{step}");
            assert_eq!(tui_view.state, daemon_view.state, "{step}");
            assert_eq!(tui_view.path, daemon_view.path, "{step}");
            assert_eq!(tui_view.branch, daemon_view.branch, "{step}");
            assert_eq!(tui_view.reason, daemon_view.reason, "{step}");
            assert_saveable(&tui);
            assert_saveable(&daemon);
        }
    }

    /// Every Task 1 and Task 2 Git shape, with the rows each starts from.
    fn idempotence_scenario(f: &Fixture, label: &str) -> (RepositoryState, RepositoryKey) {
        let main_row = |state: &mut RepositoryState, repository, repo: &DefaultRowRepo| {
            push_row(
                state,
                repository,
                CheckoutRole::Main,
                false,
                &repo.clone,
                Some("feature"),
            );
        };
        match label {
            "main-off" | "main-on" | "removed-primary" => {
                let repo = testing::default_row_clone(&f.subdir("repo"));
                let (mut state, repository) = saved_state(&repo);
                let role = if label == "main-on" {
                    CheckoutRole::Main
                } else {
                    CheckoutRole::PrimaryDefault
                };
                push_row(
                    &mut state,
                    repository,
                    role,
                    false,
                    &repo.clone,
                    Some("main"),
                );
                if label != "main-on" {
                    git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
                }
                if label == "removed-primary" {
                    crate::suppression::suppress_primary(
                        &config(),
                        &f.root.join("gone-primary"),
                        &repo.common_dir,
                        1,
                    )
                    .unwrap();
                }
                (state, repository)
            }
            "held-other" => {
                let repo = testing::default_row_clone(&f.subdir("repo"));
                git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
                let base = crate::git::worktrees_base();
                std::fs::create_dir_all(base.join("other")).unwrap();
                add_worktree(
                    &repo.clone,
                    &base.join("other").join("default"),
                    &[],
                    Some("main"),
                );
                let (mut state, repository) = saved_state(&repo);
                push_row(
                    &mut state,
                    repository,
                    CheckoutRole::PrimaryDefault,
                    false,
                    &repo.clone,
                    Some("main"),
                );
                (state, repository)
            }
            _ => {
                let (repo, linked) = main_off_default_with_linked(f, "default");
                let (mut state, repository) = saved_state(&repo);
                main_row(&mut state, repository, &repo);
                let linked_role = match label {
                    "linked-row" | "unverified" => Some(CheckoutRole::ManagedBranch),
                    "adopt" => None,
                    _ => Some(CheckoutRole::PrimaryDefault),
                };
                if let Some(role) = linked_role {
                    push_row(&mut state, repository, role, true, &linked, Some("main"));
                }
                match label {
                    "locked-retained" => {
                        git_in(&repo.clone, &["worktree", "lock", linked.to_str().unwrap()]);
                    }
                    "missing-retained" | "missing-moved" => {
                        git_in(
                            &repo.clone,
                            &["worktree", "remove", linked.to_str().unwrap()],
                        );
                        if label == "missing-moved" {
                            move_remote_default_to_release(&repo);
                        }
                    }
                    "suppressed" => {
                        crate::suppression::suppress(&config(), &linked, &repo.common_dir, 1)
                            .unwrap();
                    }
                    "unverified" => {
                        std::fs::remove_dir_all(&linked).unwrap();
                        testing::committed_repo(
                            &linked,
                            &CommittedRepo {
                                branch: Some("main"),
                                file: "impostor",
                                contents: b"impostor\n",
                                name: "Test",
                                email: "test@example.com",
                                message: "impostor",
                            },
                        );
                    }
                    _ => {}
                }
                (state, repository)
            }
        }
    }

    #[test]
    fn parity_transition_is_idempotent_and_interruption_safe() {
        for label in [
            "main-on",
            "main-off",
            "removed-primary",
            "held-other",
            "linked-row",
            "adopt",
            "locked-retained",
            "missing-retained",
            "missing-moved",
            "suppressed",
            "unverified",
        ] {
            let f = Fixture::new(&format!("parity-idempotent-{label}"));
            let (mut state, repository) = idempotence_scenario(&f, label);
            // What a crash between apply and save leaves on disk.
            let saved_before = state.clone();
            let facts = gather(&state, repository);
            let first = apply_default_transition(&mut state, repository, &facts)
                .unwrap_or_else(|error| panic!("{label}: first apply: {error}"));
            let after_first = state.clone();

            let second = apply_default_transition(&mut state, repository, &facts)
                .unwrap_or_else(|error| panic!("{label}: second apply: {error}"));
            assert!(second.changes.is_empty(), "{label}: {:?}", second.changes);
            assert_eq!(second.adopted, None, "{label}");
            assert!(
                second.reobserved.is_empty(),
                "{label}: {:?}",
                second.reobserved
            );
            assert_eq!(second.default_row, first.default_row, "{label}");
            assert_eq!(state, after_first, "{label}");

            // The crash case: the next run starts from the saved state and
            // recomputes the same result from fresh facts over the same Git.
            let mut recovered = saved_before;
            let fresh = gather(&recovered, repository);
            let replay = apply_default_transition(&mut recovered, repository, &fresh)
                .unwrap_or_else(|error| panic!("{label}: replay: {error}"));
            assert_eq!(replay.default_row, first.default_row, "{label}");
            assert_eq!(recovered, after_first, "{label}");
        }
    }

    /// A state over fixed paths for the pure description tests: no Git runs.
    fn described_state() -> (RepositoryState, RepositoryKey, DefaultRowRepo) {
        let repo = DefaultRowRepo {
            root: PathBuf::from("/fixture"),
            origin: PathBuf::from("/fixture/origin"),
            clone: PathBuf::from("/fixture/repo"),
            common_dir: PathBuf::from("/fixture/repo/.git"),
        };
        let (state, repository) = saved_state(&repo);
        (state, repository, repo)
    }

    /// Review 24 WR-06: a lift is put back only while the row still holds
    /// the lifecycle the record left; a later change is kept.
    #[test]
    fn revert_reverified_lifecycle_puts_back_only_an_unchanged_lift() {
        let (mut state, repository, repo) = described_state();
        let key = push_row(
            &mut state,
            repository,
            CheckoutRole::ManagedBranch,
            true,
            &repo.clone,
            Some("other"),
        );
        let index = state
            .checkouts
            .iter()
            .position(|row| row.key == key)
            .unwrap();
        state.checkouts[index].set_lifecycle(CheckoutLifecycle::Protected(
            UnavailableCause::BranchChanged {
                expected: Some("refs/heads/main".into()),
                observed: Some("refs/heads/other".into()),
            },
        ));
        let before = state.checkouts[index].clone();
        state.checkouts[index].set_lifecycle(CheckoutLifecycle::Inactive);
        let after = state.checkouts[index].clone();
        let mut moved = state.clone();

        assert!(revert_reverified_lifecycle(
            &mut state, key, &before, &after
        ));
        assert_eq!(state.checkouts[index], before);
        moved.checkouts[index].set_lifecycle(CheckoutLifecycle::Active);
        let active = moved.checkouts[index].clone();
        assert!(!revert_reverified_lifecycle(
            &mut moved, key, &before, &after
        ));
        assert_eq!(moved.checkouts[index], active);
    }

    /// Review 24 WR-02, replacing the derive-from-roles rule: with no
    /// transition decided, nothing is described, not even a PrimaryDefault
    /// row, because a role alone cannot tell a usable default from one the
    /// transition retains for a locked, prunable or missing holder.
    #[test]
    fn parity_describe_default_names_nothing_before_first_transition() {
        let (mut state, repository, repo) = described_state();
        let main = push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        assert_eq!(
            describe_default(&state, repository, None),
            None,
            "a Main row is never the default"
        );
        state.checkouts.retain(|checkout| checkout.key != main);
        push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        assert_eq!(
            describe_default(&state, repository, None),
            None,
            "an unverified PrimaryDefault role is not a usable default"
        );
    }

    #[test]
    fn parity_describe_default_names_each_state() {
        let (mut state, repository, repo) = described_state();
        let linked = repo.root.join("linked");
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &linked,
            Some("main"),
        );
        let detached = push_row(
            &mut state,
            repository,
            CheckoutRole::ManagedBranch,
            false,
            &repo.root.join("detached"),
            None,
        );
        let held_reason = HeldReason::RemovedFromBaude {
            path: linked.clone(),
        };

        assert_eq!(
            describe_default(
                &state,
                repository,
                Some(&DefaultRow::NotCreated {
                    branch: "main".into()
                })
            ),
            Some(DefaultDescription {
                state: DefaultState::NotCreated,
                checkout: None,
                path: None,
                branch: Some("main".into()),
                reason: None,
            })
        );
        assert_eq!(
            describe_default(
                &state,
                repository,
                Some(&DefaultRow::Held {
                    branch: "main".into(),
                    reason: held_reason.clone(),
                    retained: None,
                })
            ),
            Some(DefaultDescription {
                state: DefaultState::Held,
                checkout: None,
                path: None,
                branch: Some("main".into()),
                reason: Some(held_reason.to_string()),
            })
        );
        let unusable = HeldReason::Unusable {
            path: linked.clone(),
            locked: true,
        };
        assert_eq!(
            describe_default(
                &state,
                repository,
                Some(&DefaultRow::Held {
                    branch: "main".into(),
                    reason: unusable.clone(),
                    retained: Some(primary),
                })
            ),
            Some(DefaultDescription {
                state: DefaultState::Held,
                checkout: Some(primary),
                path: Some(linked.clone()),
                branch: Some("main".into()),
                reason: Some(unusable.to_string()),
            })
        );
        assert_eq!(
            describe_default(&state, repository, Some(&DefaultRow::Removed)),
            Some(DefaultDescription {
                state: DefaultState::Removed,
                checkout: None,
                path: None,
                branch: None,
                reason: None,
            })
        );
        assert_eq!(
            describe_default(&state, repository, Some(&DefaultRow::Checkout(primary))),
            Some(DefaultDescription {
                state: DefaultState::Checkout,
                checkout: Some(primary),
                path: Some(linked.clone()),
                branch: Some("main".into()),
                reason: None,
            })
        );
        let detached_view =
            describe_default(&state, repository, Some(&DefaultRow::Checkout(detached)))
                .expect("a description");
        assert_eq!(
            detached_view.branch, None,
            "a detached checkout has no branch"
        );

        // Unresolved with no PrimaryDefault row names a reason only.
        state.checkouts.retain(|checkout| checkout.key != primary);
        assert_eq!(
            describe_default(
                &state,
                repository,
                Some(&DefaultRow::Unresolved {
                    reason: "no default".into()
                })
            ),
            Some(DefaultDescription {
                state: DefaultState::Unresolved,
                checkout: None,
                path: None,
                branch: None,
                reason: Some("no default".into()),
            })
        );
    }

    #[test]
    fn parity_unresolved_names_the_retained_default_checkout() {
        let (mut state, repository, repo) = described_state();
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        let description = describe_default(
            &state,
            repository,
            Some(&DefaultRow::Unresolved {
                reason: "no default branch found".into(),
            }),
        )
        .expect("a description");
        assert_eq!(description.state, DefaultState::Unresolved);
        assert_eq!(description.checkout, Some(primary));
        assert_eq!(description.path, Some(repo.clone.clone()));
        assert_eq!(description.branch, None, "no branch is guessed");
        assert_eq!(
            description.reason.as_deref(),
            Some("no default branch found")
        );
        // The shared render rule: a pending line only when no checkout is
        // named, so the one default label is this checkout's.
        let pending_line = description.checkout.is_none()
            && matches!(
                description.state,
                DefaultState::NotCreated | DefaultState::Held | DefaultState::Unresolved
            );
        assert!(!pending_line);
    }

    #[test]
    fn parity_retained_unusable_default_carries_the_resolved_branch_not_the_saved_one() {
        let (mut state, repository, repo) = described_state();
        let linked = repo.root.join("linked");
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            true,
            &linked,
            Some("main"),
        );
        let reason = HeldReason::Unusable {
            path: linked.clone(),
            locked: true,
        };
        let description = describe_default(
            &state,
            repository,
            Some(&DefaultRow::Held {
                branch: "release".into(),
                reason: reason.clone(),
                retained: Some(primary),
            }),
        )
        .expect("a description");
        assert_eq!(description.checkout, Some(primary));
        assert_eq!(description.path, Some(linked));
        assert_eq!(description.branch.as_deref(), Some("release"));
        assert_eq!(description.reason, Some(reason.to_string()));
        assert_ne!(
            description.branch.as_deref(),
            row(&state, primary).session.branch.as_deref(),
            "the retained row's saved branch never appears as the default branch"
        );
    }

    // ---- Plan 24-02, Task 1: a linked default worktree switched away ----

    /// A linked default worktree on `main` at the path baude gives a
    /// repository's default worktree, with the main checkout on `feature`.
    struct LinkedDefault {
        repo: DefaultRowRepo,
        worktree: PathBuf,
        state: RepositoryState,
        repository: RepositoryKey,
        main: CheckoutKey,
        default: CheckoutKey,
    }

    /// Build a [`LinkedDefault`] whose default row has `managed_by_baude`,
    /// and prove it is the default row before any switch.
    fn linked_default(f: &Fixture, managed_by_baude: bool) -> LinkedDefault {
        let (repo, worktree) = main_off_default_with_linked(f, "repository-1/primary-7");
        let (mut state, repository) = saved_state(&repo);
        let main = push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let default = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            managed_by_baude,
            &worktree,
            Some("main"),
        );
        assert_saveable(&state);
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts)
            .expect("apply before any switch");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(default));
        assert!(outcome.changes.is_empty(), "{:?}", outcome.changes);
        assert!(outcome.notices.is_empty(), "{:?}", outcome.notices);
        LinkedDefault {
            repo,
            worktree,
            state,
            repository,
            main,
            default,
        }
    }

    /// `git::reconcile_checkout` for `key` exactly as a caller runs it: the
    /// repository row's common directory, the row's path and branch.
    fn reconcile(
        state: &RepositoryState,
        key: CheckoutKey,
    ) -> Result<(), ReconciliationUnavailable> {
        let checkout = row(state, key);
        let repository = state
            .repositories
            .iter()
            .find(|saved| saved.key == checkout.repository_key)
            .expect("repository row");
        git::reconcile_checkout(
            &repository.observed_common_dir.to_path_buf(),
            &checkout.observed_path.to_path_buf(),
            checkout.observed_branch.as_deref(),
        )
        .map(|_| ())
    }

    #[test]
    fn demote_baude_made_default_switched_away_becomes_a_managed_branch_row() {
        let f = Fixture::new("demote-switch");
        let mut d = linked_default(&f, true);
        let lifecycle = row(&d.state, d.default).lifecycle().clone();

        git_in(&d.worktree, &["switch", "-q", "-c", "other"]);
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("apply after the default worktree switched");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "main".into()
            }
        );
        assert_eq!(
            outcome.changes,
            vec![RoleChange {
                checkout: d.default,
                from: CheckoutRole::PrimaryDefault,
                to: CheckoutRole::ManagedBranch,
            }]
        );
        assert_eq!(outcome.reobserved, vec![(d.default, Some("other".into()))]);
        assert_eq!(outcome.adopted, None);
        let demoted = row(&d.state, d.default);
        assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
        assert!(
            demoted.managed_by_baude,
            "a demotion never changes ownership"
        );
        assert_eq!(demoted.observed_branch.as_deref(), Some("refs/heads/other"));
        assert_eq!(demoted.session.branch.as_deref(), Some("other"));
        assert_eq!(demoted.health(), &CheckoutHealth::Available);
        assert_eq!(demoted.lifecycle(), &lifecycle);
        assert_eq!(
            outcome.notices,
            vec![DefaultNotice {
                repository: d.repository,
                checkout: d.default,
                branch: Some("other".into()),
                default_branch: "main".into(),
                resulting: DefaultState::NotCreated,
                resulting_detail: None,
            }]
        );
        assert_saveable(&d.state);
        assert_eq!(
            reconcile(&d.state, d.default),
            Ok(()),
            "the demoted row reconciles cleanly as an ordinary managed row"
        );
        let demoted = row(&d.state, d.default).clone();

        // The main checkout returns to the default branch: it becomes the
        // default row, and the demoted row is left alone with no notice.
        git_in(&d.repo.clone, &["switch", "-q", "main"]);
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("apply after the main checkout returned");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(d.main));
        assert_eq!(row(&d.state, d.main).role, CheckoutRole::PrimaryDefault);
        assert_eq!(row(&d.state, d.default), &demoted);
        assert!(outcome.notices.is_empty(), "{:?}", outcome.notices);
        assert_saveable(&d.state);
    }

    fn assert_notice_wording(message: &str) {
        assert!(!message.contains("back"), "never says back: {message}");
        assert!(
            !message.contains('(') && !message.contains(')'),
            "no parentheses: {message}"
        );
        assert!(
            !message.contains("safe"),
            "never calls removal safe: {message}"
        );
    }

    #[test]
    fn demote_notice_message_names_what_happened() {
        let mut keys = RepositoryState::default();
        let repository = keys.allocate_repository_key().expect("repository key");
        let checkout = keys.allocate_checkout_key().expect("checkout key");
        let notice = |branch: Option<&str>, resulting, detail: Option<&str>| DefaultNotice {
            repository,
            checkout,
            branch: branch.map(str::to_owned),
            default_branch: "main".into(),
            resulting,
            resulting_detail: detail.map(str::to_owned),
        };

        let not_created = notice(Some("other"), DefaultState::NotCreated, None).message("repo");
        for expected in ["repo", "other", "main", "remove with D", "not created"] {
            assert!(not_created.contains(expected), "{expected}: {not_created}");
        }
        assert_notice_wording(&not_created);

        let held = notice(
            Some("other"),
            DefaultState::Held,
            Some("the worktree is locked"),
        )
        .message("repo");
        for expected in [
            "repo",
            "other",
            "main",
            "remove with D",
            "held",
            "is locked",
        ] {
            assert!(held.contains(expected), "{expected}: {held}");
        }
        assert_notice_wording(&held);

        let removed = notice(Some("other"), DefaultState::Removed, None).message("repo");
        for expected in ["repo", "other", "main", "removed from baude"] {
            assert!(removed.contains(expected), "{expected}: {removed}");
        }
        assert_notice_wording(&removed);

        // A real Checkout result: the default worktree switched away and the
        // main checkout returned to the default branch before one apply, so
        // the demotion and the promotion land together.
        let f = Fixture::new("demote-message");
        let mut d = linked_default(&f, true);
        git_in(&d.worktree, &["switch", "-q", "-c", "other"]);
        git_in(&d.repo.clone, &["switch", "-q", "main"]);
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("demotion and promotion apply together");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(d.main));
        assert_eq!(row(&d.state, d.main).role, CheckoutRole::PrimaryDefault);
        assert_eq!(row(&d.state, d.default).role, CheckoutRole::ManagedBranch);
        assert_saveable(&d.state);
        let [notice] = outcome.notices.as_slice() else {
            panic!("exactly one notice: {:?}", outcome.notices);
        };
        assert_eq!(notice.resulting, DefaultState::Checkout);
        let folder = folder_name(&d.repo.clone);
        assert_eq!(notice.resulting_detail.as_deref(), Some(folder.as_str()));
        let checkout = notice.message("repo");
        for expected in ["repo", "other", "main", "remove with D", folder.as_str()] {
            assert!(checkout.contains(expected), "{expected}: {checkout}");
        }
        assert_notice_wording(&checkout);
    }

    #[test]
    fn demote_default_change_without_a_switch_gives_no_notice() {
        let f = Fixture::new("demote-default-moved");
        let mut d = linked_default(&f, true);
        let before = row(&d.state, d.default).clone();
        move_remote_default_to_release(&d.repo);

        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("apply after the resolved default moved");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "release".into()
            }
        );
        assert_eq!(
            outcome.changes,
            vec![RoleChange {
                checkout: d.default,
                from: CheckoutRole::PrimaryDefault,
                to: CheckoutRole::ManagedBranch,
            }]
        );
        let demoted = row(&d.state, d.default);
        assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
        assert!(demoted.managed_by_baude);
        assert_eq!(demoted.observed_branch.as_deref(), Some("refs/heads/main"));
        assert_eq!(demoted.session.branch, before.session.branch);
        assert_eq!(demoted.lifecycle(), before.lifecycle());
        assert!(outcome.reobserved.is_empty(), "{:?}", outcome.reobserved);
        assert!(
            outcome.notices.is_empty(),
            "the worktree did not move, so no notice: {:?}",
            outcome.notices
        );
        assert_saveable(&d.state);
    }

    // ---- Plan 24-02, Task 2: every demotion shape, and no Git mutation ----

    #[test]
    fn demote_detached_default_worktree_is_a_detached_managed_row() {
        let f = Fixture::new("demote-detached");
        let mut d = linked_default(&f, true);
        let lifecycle = row(&d.state, d.default).lifecycle().clone();
        git_in(&d.worktree, &["switch", "-q", "--detach"]);
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("apply after the default worktree detached");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "main".into()
            }
        );
        let demoted = row(&d.state, d.default);
        assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
        assert!(demoted.managed_by_baude);
        assert_eq!(demoted.observed_branch, None);
        assert_eq!(demoted.session.branch, None);
        assert_eq!(demoted.health(), &CheckoutHealth::Available);
        assert_eq!(demoted.lifecycle(), &lifecycle);
        assert_eq!(outcome.reobserved, vec![(d.default, None)]);
        let [notice] = outcome.notices.as_slice() else {
            panic!("exactly one notice: {:?}", outcome.notices);
        };
        assert_eq!(notice.checkout, d.default);
        assert_eq!(notice.branch, None);
        assert_eq!(notice.default_branch, "main");
        let message = notice.message("repo");
        assert!(message.contains("is now detached"), "{message}");
        assert_notice_wording(&message);
        assert_saveable(&d.state);
    }

    #[test]
    fn demote_user_owned_default_worktree_gives_no_notice() {
        let f = Fixture::new("demote-user-owned");
        let mut d = linked_default(&f, false);
        git_in(&d.worktree, &["switch", "-q", "-c", "other"]);
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("apply after the user's default worktree switched");
        let demoted = row(&d.state, d.default);
        assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
        assert!(
            !demoted.managed_by_baude,
            "a demotion never makes the user's worktree baude's to delete"
        );
        assert_eq!(demoted.observed_branch.as_deref(), Some("refs/heads/other"));
        assert_eq!(demoted.health(), &CheckoutHealth::Available);
        assert!(outcome.notices.is_empty(), "{:?}", outcome.notices);
        assert_saveable(&d.state);
    }

    #[test]
    fn demote_main_switch_gives_no_notice() {
        let f = Fixture::new("demote-main-quiet");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, repository) = saved_state(&repo);
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            true,
            &repo.clone,
            Some("main"),
        );
        let apply = |state: &mut RepositoryState| {
            let facts = gather(state, repository);
            let outcome = apply_default_transition(state, repository, &facts).expect("apply");
            assert!(outcome.notices.is_empty(), "{:?}", outcome.notices);
            outcome
        };
        apply(&mut state);
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let outcome = apply(&mut state);
        assert_eq!(row(&state, primary).role, CheckoutRole::Main);
        assert_eq!(outcome.changes.len(), 1, "{:?}", outcome.changes);
        git_in(&repo.clone, &["switch", "-q", "main"]);
        let outcome = apply(&mut state);
        assert_eq!(outcome.default_row, DefaultRow::Checkout(primary));
        assert_saveable(&state);
    }

    /// A runtime record shaped like the one a live baude writes.
    fn live_runtime() -> crate::repository::OwnedRuntime {
        crate::repository::OwnedRuntime {
            generation: crate::repository::RuntimeGeneration::initial(),
            agent: crate::repository::ProcessIdentity {
                pid: 41,
                start_time: 42,
                process_group: 41,
                session: 41,
            },
            shell: crate::repository::ShellOwnership::Closed,
        }
    }

    fn set_running(state: &mut RepositoryState, key: CheckoutKey) {
        let runtime = live_runtime();
        let checkout = state
            .checkouts
            .iter_mut()
            .find(|checkout| checkout.key == key)
            .expect("checkout row");
        checkout.set_lifecycle(CheckoutLifecycle::Running(runtime.generation));
        checkout.set_owned_runtime(Some(runtime));
        assert_saveable(state);
    }

    #[test]
    fn demote_running_default_keeps_its_runtime() {
        // The demoted linked row.
        let f = Fixture::new("demote-running");
        let mut d = linked_default(&f, true);
        set_running(&mut d.state, d.default);
        let lifecycle = row(&d.state, d.default).lifecycle().clone();
        let runtime = row(&d.state, d.default).owned_runtime().cloned();
        git_in(&d.worktree, &["switch", "-q", "-c", "other"]);
        let facts = gather(&d.state, d.repository);
        apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("a running row is demoted");
        let demoted = row(&d.state, d.default);
        assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
        assert_eq!(demoted.lifecycle(), &lifecycle);
        assert_eq!(demoted.owned_runtime().cloned(), runtime);
        assert_saveable(&d.state);

        // The promoted main-path row: the main checkout returns to main.
        set_running(&mut d.state, d.main);
        let lifecycle = row(&d.state, d.main).lifecycle().clone();
        let runtime = row(&d.state, d.main).owned_runtime().cloned();
        git_in(&d.repo.clone, &["switch", "-q", "main"]);
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("a running row is promoted");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(d.main));
        let promoted = row(&d.state, d.main);
        assert_eq!(promoted.role, CheckoutRole::PrimaryDefault);
        assert_eq!(promoted.lifecycle(), &lifecycle);
        assert_eq!(promoted.owned_runtime().cloned(), runtime);
        assert_saveable(&d.state);
    }

    fn protect(state: &mut RepositoryState, key: CheckoutKey, cause: UnavailableCause) {
        state
            .checkouts
            .iter_mut()
            .find(|checkout| checkout.key == key)
            .expect("checkout row")
            .set_lifecycle(CheckoutLifecycle::Protected(cause));
        assert_saveable(state);
    }

    #[test]
    fn demote_keeps_protection_until_a_verified_reconcile() {
        let causes = [
            (UnavailableCause::IdentityChanged, true),
            (
                UnavailableCause::BranchChanged {
                    expected: Some("refs/heads/main".into()),
                    observed: Some("refs/heads/other".into()),
                },
                true,
            ),
            (UnavailableCause::Missing, false),
        ];
        for (index, (cause, lifts)) in causes.into_iter().enumerate() {
            let f = Fixture::new(&format!("demote-protected-{index}"));
            let mut d = linked_default(&f, true);
            protect(&mut d.state, d.default, cause.clone());
            git_in(&d.worktree, &["switch", "-q", "-c", "other"]);
            let facts = gather(&d.state, d.repository);
            apply_default_transition(&mut d.state, d.repository, &facts)
                .expect("a protected row is demoted");
            let demoted = row(&d.state, d.default);
            assert_eq!(demoted.role, CheckoutRole::ManagedBranch);
            assert_eq!(
                demoted.lifecycle(),
                &CheckoutLifecycle::Protected(cause.clone()),
                "the transition lifts nothing: {cause:?}"
            );
            assert_saveable(&d.state);

            let result = reconcile(&d.state, d.default);
            assert_eq!(result, Ok(()), "the real worktree verifies on {cause:?}");
            crate::lifecycle::record_checkout_reconciliation(&mut d.state, d.default, &result)
                .expect("record the verified reconcile");
            let expected = if lifts {
                CheckoutLifecycle::Inactive
            } else {
                CheckoutLifecycle::Protected(cause.clone())
            };
            assert_eq!(row(&d.state, d.default).lifecycle(), &expected, "{cause:?}");
            assert_saveable(&d.state);
        }
    }

    #[test]
    fn demote_never_lifts_identity_on_inventory_alone() {
        for default_moved in [false, true] {
            let f = Fixture::new(&format!("demote-replaced-{default_moved}"));
            let mut d = linked_default(&f, true);
            protect(&mut d.state, d.default, UnavailableCause::IdentityChanged);
            // Another repository now sits at the default worktree's path.
            std::fs::remove_dir_all(&d.worktree).expect("remove the default worktree folder");
            std::fs::create_dir_all(&d.worktree).expect("recreate the folder");
            git_in(&d.worktree, &["init", "-q", "-b", "main"]);
            testing::set_git_identity(&d.worktree, "Test", "test@example.com");
            std::fs::write(d.worktree.join("unrelated"), b"unrelated\n").unwrap();
            git_in(&d.worktree, &["add", "unrelated"]);
            git_in(&d.worktree, &["commit", "-q", "-m", "unrelated"]);
            if default_moved {
                move_remote_default_to_release(&d.repo);
            }
            let facts = gather(&d.state, d.repository);
            let listed = facts
                .snapshot
                .worktrees
                .iter()
                .find(|record| record.path == d.worktree)
                .expect("Git's inventory still lists the path");
            assert_eq!(listed.branch.as_deref(), Some("refs/heads/main"));
            apply_default_transition(&mut d.state, d.repository, &facts)
                .expect("the transition applies");
            let after = row(&d.state, d.default);
            assert_eq!(
                after.role,
                if default_moved {
                    CheckoutRole::ManagedBranch
                } else {
                    CheckoutRole::PrimaryDefault
                }
            );
            assert_eq!(
                after.lifecycle(),
                &CheckoutLifecycle::Protected(UnavailableCause::IdentityChanged),
                "an inventory record never lifts IdentityChanged"
            );
            let result = reconcile(&d.state, d.default);
            assert!(
                matches!(
                    result,
                    Err(ReconciliationUnavailable::IdentityChanged { .. })
                ),
                "{result:?}"
            );
            let cause =
                crate::lifecycle::record_checkout_reconciliation(&mut d.state, d.default, &result)
                    .expect("record the refused reconcile");
            assert_eq!(cause, Some(UnavailableCause::IdentityChanged));
            assert_eq!(
                row(&d.state, d.default).lifecycle(),
                &CheckoutLifecycle::Protected(UnavailableCause::IdentityChanged)
            );
            assert_saveable(&d.state);
        }
    }

    /// Every Git fact a transition could disturb: each ref and its object,
    /// the worktree inventory, and `HEAD` in every listed worktree.
    fn git_facts(repo: &Path) -> (String, String, Vec<(String, String)>) {
        let porcelain = testing::worktree_porcelain(repo);
        let heads = porcelain
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(|path| {
                (
                    path.to_owned(),
                    git_in(Path::new(path), &["rev-parse", "HEAD"]),
                )
            })
            .collect();
        (testing::branch_heads(repo), porcelain, heads)
    }

    #[test]
    fn invariant_no_transition_moves_any_branch_or_head() {
        let f = Fixture::new("invariant");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, repository) = saved_state(&repo);
        let primary = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        // Each step's Git command has already run; the facts read before the
        // apply must equal the facts read after it.
        let step = |state: &mut RepositoryState, label: &str| {
            let before = git_facts(&repo.clone);
            let facts = gather(state, repository);
            let outcome = apply_default_transition(state, repository, &facts)
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            assert_eq!(git_facts(&repo.clone), before, "{label} touched Git");
            assert_saveable(state);
            outcome
        };
        let outcome = step(&mut state, "initial");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(primary));

        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let outcome = step(&mut state, "main switch");
        assert_eq!(
            outcome.default_row,
            DefaultRow::NotCreated {
                branch: "main".into()
            }
        );

        let linked = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("repository-1/primary-7"),
            &[],
            Some("main"),
        );
        let outcome = step(&mut state, "adoption");
        let adopted = outcome.adopted.expect("the linked worktree is adopted");

        git_in(&linked, &["switch", "-q", "-c", "other"]);
        let outcome = step(&mut state, "linked default switch");
        assert_eq!(row(&state, adopted).role, CheckoutRole::ManagedBranch);
        assert!(matches!(outcome.default_row, DefaultRow::NotCreated { .. }));

        git_in(&linked, &["switch", "-q", "main"]);
        let outcome = step(&mut state, "linked back on main");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(adopted));

        git_in(&linked, &["switch", "-q", "--detach"]);
        step(&mut state, "detach");
        assert_eq!(row(&state, adopted).role, CheckoutRole::ManagedBranch);
        assert_eq!(row(&state, adopted).observed_branch, None);

        let base = crate::git::worktrees_base();
        std::fs::create_dir_all(base.join("other")).unwrap();
        let foreign = add_worktree(
            &repo.clone,
            &base.join("other").join("default"),
            &[],
            Some("main"),
        );
        let outcome = step(&mut state, "held elsewhere");
        assert!(
            matches!(
                held(&outcome).1,
                HeldReason::OtherWorkspace(held) if held.path == foreign
            ),
            "{:?}",
            outcome.default_row
        );

        git_in(&foreign, &["switch", "-q", "--detach"]);
        git_in(&repo.clone, &["switch", "-q", "main"]);
        let outcome = step(&mut state, "switch back");
        assert_eq!(outcome.default_row, DefaultRow::Checkout(primary));
        assert_eq!(row(&state, primary).role, CheckoutRole::PrimaryDefault);
    }

    // ---- Plan 24-02, Task 3: the verified re-check after a transition ----

    #[test]
    fn reverify_lifts_a_stale_protection_on_a_demoted_row() {
        let f = Fixture::new("reverify-lifts");
        let mut d = linked_default(&f, true);
        git_in(&d.worktree, &["switch", "-q", "-c", "other"]);
        protect(
            &mut d.state,
            d.default,
            UnavailableCause::BranchChanged {
                expected: Some("refs/heads/main".into()),
                observed: Some("refs/heads/other".into()),
            },
        );
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("apply after the switch");
        assert_eq!(row(&d.state, d.default).role, CheckoutRole::ManagedBranch);
        assert!(row(&d.state, d.default).lifecycle().is_protected());

        let results = reverify_transitioned_rows(&d.state, d.repository, &outcome);
        assert_eq!(results, vec![(d.default, Ok(()))]);
        assert_eq!(record_reverified_rows(&mut d.state, &results), Ok(1));
        let lifted = row(&d.state, d.default);
        assert_eq!(lifted.lifecycle(), &CheckoutLifecycle::Inactive);
        assert_eq!(lifted.health(), &CheckoutHealth::Available);
        assert_saveable(&d.state);
    }

    #[test]
    fn reverify_keeps_identity_changed_on_a_replaced_folder() {
        let f = Fixture::new("reverify-replaced");
        let mut d = linked_default(&f, true);
        protect(&mut d.state, d.default, UnavailableCause::IdentityChanged);
        std::fs::remove_dir_all(&d.worktree).expect("remove the default worktree folder");
        std::fs::create_dir_all(&d.worktree).expect("recreate the folder");
        git_in(&d.worktree, &["init", "-q", "-b", "main"]);
        testing::set_git_identity(&d.worktree, "Test", "test@example.com");
        std::fs::write(d.worktree.join("unrelated"), b"unrelated\n").unwrap();
        git_in(&d.worktree, &["add", "unrelated"]);
        git_in(&d.worktree, &["commit", "-q", "-m", "unrelated"]);
        // The resolved default moves, so the transition demotes the row and
        // names it in its changes.
        move_remote_default_to_release(&d.repo);
        let facts = gather(&d.state, d.repository);
        let outcome = apply_default_transition(&mut d.state, d.repository, &facts)
            .expect("apply after the folder was replaced");
        assert!(
            outcome
                .changes
                .iter()
                .any(|change| change.checkout == d.default),
            "{:?}",
            outcome.changes
        );

        let results = reverify_transitioned_rows(&d.state, d.repository, &outcome);
        let [(key, result)] = results.as_slice() else {
            panic!("exactly one re-check: {results:?}");
        };
        assert_eq!(*key, d.default);
        assert!(
            matches!(
                result,
                Err(ReconciliationUnavailable::IdentityChanged { .. })
            ),
            "{result:?}"
        );
        assert_eq!(record_reverified_rows(&mut d.state, &results), Ok(0));
        assert_eq!(
            row(&d.state, d.default).lifecycle(),
            &CheckoutLifecycle::Protected(UnavailableCause::IdentityChanged)
        );
        assert_saveable(&d.state);
    }

    #[test]
    fn reverify_skips_rows_that_are_not_protected() {
        let f = Fixture::new("reverify-skips");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, repository) = saved_state(&repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &repo.clone,
            Some("main"),
        );
        git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let facts = gather(&state, repository);
        let outcome = apply_default_transition(&mut state, repository, &facts).expect("apply");
        assert_eq!(outcome.changes.len(), 1, "{:?}", outcome.changes);
        let before = state.clone();
        let results = reverify_transitioned_rows(&state, repository, &outcome);
        assert!(results.is_empty(), "{results:?}");
        assert_eq!(record_reverified_rows(&mut state, &results), Ok(0));
        assert_eq!(state, before);
    }
}
