//! The v3 state migration (phase 25).
//!
//! A schema 3 state file, the format every v2.x release writes, recorded
//! default rows that followed every `git switch`. The first load under baude
//! 3.0 hands it here as a [`Schema3Source`], and [`migrate_default_rows`]
//! moves each drifted default row by the Phase 24 rule and writes the file
//! once at schema 4.
//!
//! Contract:
//!
//! - A usable schema 3 backup, `<state file>.schema3.bak`, is secured before
//!   anything changes (D-BACKUP).
//! - Every transition runs on a clone of the loaded state (D-CRASH).
//! - The core writes the exact staged file itself, once, and reads it back
//!   before it reports; no caller closure decides what is written (D-SHARED).
//! - No Git command that changes a checkout, a worktree or a ref runs, no
//!   default worktree is created and no remote is contacted: the default is
//!   resolved offline from the recorded refs (D-NOCREATE, D-RESOLUTION).

use std::path::PathBuf;

use crate::default_row::{self, DefaultRow, HeadFingerprint};
use crate::persist::{self, BackupError, SaveError, Schema3Source, StateFile};
use crate::repository::{CheckoutKey, CheckoutRole, RepositoryKey, RepositoryState};

/// What one migration did.
#[derive(Clone, Debug)]
pub struct MigrationReport {
    /// The state written at schema 4.
    pub state: RepositoryState,
    /// The schema 3 backup.
    pub backup: PathBuf,
    /// False when an earlier run's backup was kept.
    pub backup_written: bool,
    pub repositories: Vec<MigratedRepository>,
    /// Set when the write replaced the file but a later step, such as the
    /// directory sync, failed.
    pub degraded: Option<String>,
}

/// One repository the migration looked at.
#[derive(Clone, Debug)]
pub struct MigratedRepository {
    pub repository: RepositoryKey,
    /// The main worktree's folder name, the name both binaries show.
    pub name: String,
    /// Taken before the facts were gathered.
    pub fingerprint: HeadFingerprint,
    pub outcome: RepositoryMigration,
}

/// What happened to one repository's default row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepositoryMigration {
    /// A drifted `PrimaryDefault` row moved; the default now sits on the
    /// default branch.
    Moved(DefaultRow),
    /// Nothing needed to move.
    Unchanged(DefaultRow),
    /// A held or removed default the migration demoted: the drifted
    /// `PrimaryDefault` row became `Main`, and the default could not take
    /// the default branch, so the row carries why.
    Demoted { row: DefaultRow, reason: String },
    /// The repository was left as it was, judged at the migration
    /// boundary: the migration changed none of its rows, because its facts
    /// could not be gathered, the apply or the record was refused, or its
    /// default cannot be resolved. The containing file is still rewritten at
    /// schema 4, and a later restore step may refresh a row's health.
    Left {
        row: Option<DefaultRow>,
        reason: String,
    },
}

/// Which note a repository the migration did not move carries: the label
/// the TUI `i` modal draws and the `state` value the daemon serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationNoteKind {
    Left,
    Demoted,
}

impl MigrationNoteKind {
    /// The label drawn beside `migration`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "left as it was",
            Self::Demoted => "demoted",
        }
    }

    /// The wire value of the note's `state`.
    pub fn state(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Demoted => "demoted",
        }
    }
}

impl RepositoryMigration {
    pub fn row(&self) -> Option<&DefaultRow> {
        match self {
            Self::Moved(row) | Self::Unchanged(row) | Self::Demoted { row, .. } => Some(row),
            Self::Left { row, .. } => row.as_ref(),
        }
    }

    /// The note a demoted or left repository carries, its kind and reason;
    /// None for a moved or unchanged one.
    pub fn note(&self) -> Option<(MigrationNoteKind, &str)> {
        match self {
            Self::Demoted { reason, .. } => Some((MigrationNoteKind::Demoted, reason)),
            Self::Left { reason, .. } => Some((MigrationNoteKind::Left, reason)),
            Self::Moved(_) | Self::Unchanged(_) => None,
        }
    }
}

impl MigrationReport {
    /// How many default rows moved.
    pub fn moved(&self) -> usize {
        self.repositories
            .iter()
            .filter(|repository| matches!(repository.outcome, RepositoryMigration::Moved(_)))
            .count()
    }

    /// How many repositories were left as they were.
    pub fn left(&self) -> usize {
        self.repositories
            .iter()
            .filter(|repository| matches!(repository.outcome, RepositoryMigration::Left { .. }))
            .count()
    }

    /// How many repositories had a held or removed default demoted.
    pub fn demoted(&self) -> usize {
        self.repositories
            .iter()
            .filter(|repository| matches!(repository.outcome, RepositoryMigration::Demoted { .. }))
            .count()
    }

    /// The one announcement, with `n` moved, `d` demoted and `k` left.
    ///
    /// The head is a list of parts joined with `; `, a part whose count is
    /// zero omitted:
    ///
    /// - `moved {n} default row{s} to their default branch` when rows moved
    ///   and none was demoted or left, the Phase 25 moved-only form;
    /// - otherwise `moved {n} default row{s}` when rows moved, or
    ///   `state upgraded to schema 4` and `no default rows moved` when none
    ///   did, then `demoted {d}`, then `left {k} as it was|as they were`.
    ///
    /// So three moved, one demoted and one left read `moved 3 default rows;
    /// demoted 1; left 1 as it was`, and nothing moved, demoted or left reads
    /// `state upgraded to schema 4; no default rows moved`. Then comes
    /// `; backup at {path}`, then one clause per demoted or left repository,
    /// `; demoted {name}: {reason}` or `; left {name}: {reason}`, in the
    /// report's `(first_seen_order, key)` order, so the text is the same on
    /// every run (D-ANNOUNCE, D-ZERO, D-LEFT, D-IN01).
    ///
    /// Both binaries show exactly this text: the TUI as its one status
    /// message and the daemon as its one log line. The clauses are how a
    /// gather failure's reason reaches a status line at all, because the
    /// Phase 24 rule draws no default line for a repository whose facts
    /// could not be gathered. Reasons come only from public Display texts,
    /// never Git's stderr.
    ///
    /// The wording this function adds has no parenthesis. Repository names,
    /// the backup path and reasons are copied verbatim and never altered, so
    /// they may carry one; release text that quotes the notice is checked
    /// separately, by plan 26-05's checker and
    /// `scripts/check-commit-message.sh`, because nested parentheses make
    /// release-please skip a commit.
    pub fn message(&self) -> String {
        let moved = self.moved();
        let demoted = self.demoted();
        let left = self.left();
        let rows = if moved == 1 { "row" } else { "rows" };
        let mut parts = Vec::new();
        if moved > 0 && demoted == 0 && left == 0 {
            parts.push(format!(
                "moved {moved} default {rows} to their default branch"
            ));
        } else if moved > 0 {
            parts.push(format!("moved {moved} default {rows}"));
        } else {
            parts.push("state upgraded to schema 4".to_owned());
            parts.push("no default rows moved".to_owned());
        }
        if demoted > 0 {
            parts.push(format!("demoted {demoted}"));
        }
        if left > 0 {
            let as_they_were = if left == 1 {
                "as it was"
            } else {
                "as they were"
            };
            parts.push(format!("left {left} {as_they_were}"));
        }
        let mut message = format!("{}; backup at {}", parts.join("; "), self.backup.display());
        for repository in &self.repositories {
            match &repository.outcome {
                RepositoryMigration::Demoted { reason, .. } => {
                    message.push_str(&format!("; demoted {}: {reason}", repository.name));
                }
                RepositoryMigration::Left { reason, .. } => {
                    message.push_str(&format!("; left {}: {reason}", repository.name));
                }
                RepositoryMigration::Moved(_) | RepositoryMigration::Unchanged(_) => {}
            }
        }
        message
    }
}

/// Why the migration did not complete.
#[derive(Debug)]
pub enum MigrationError {
    /// No usable backup could be secured; nothing was written.
    Backup(BackupError),
    /// The write failed before it replaced the state file.
    Save { path: PathBuf, error: SaveError },
    /// The writer replaced the file, or said it did, and the read-back
    /// failed or found other bytes. Makes no claim about the file's schema.
    Unconfirmed {
        path: PathBuf,
        backup: PathBuf,
        reason: String,
    },
    /// A test stop from [`stop_migration_for_test`] ended the run at `step`,
    /// as a crash there would: nothing after the step ran.
    #[cfg(any(test, feature = "test-support"))]
    Interrupted(MigrationStep),
}

impl MigrationError {
    /// True only when the file on disk is provably still the schema 3 file:
    /// a backup error, or a save error before replacement.
    pub fn still_schema3(&self) -> bool {
        match self {
            Self::Backup(_) | Self::Save { .. } => true,
            Self::Unconfirmed { .. } => false,
            // Both steps come before the one write.
            #[cfg(any(test, feature = "test-support"))]
            Self::Interrupted(_) => true,
        }
    }
}

impl std::fmt::Display for MigrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backup(error) => write!(f, "{error}"),
            Self::Save { path, error } => write!(
                f,
                "cannot write the migrated state file {}: {error}",
                path.display()
            ),
            Self::Unconfirmed {
                path,
                backup,
                reason,
            } => write!(
                f,
                "the migrated state file {} could not be confirmed after it was replaced: \
                 {reason}; the schema 3 backup is at {}",
                path.display(),
                backup.display()
            ),
            #[cfg(any(test, feature = "test-support"))]
            Self::Interrupted(step) => write!(f, "the migration was stopped by a test at {step:?}"),
        }
    }
}

impl std::error::Error for MigrationError {}

/// Migrate `source`, which only the locked loader can build.
///
/// Repositories holding a `PrimaryDefault` row are processed in
/// `(first_seen_order, key)` order, each on the staged clone with its own
/// snapshot. A gather error, a refused apply or a refused record restores
/// that repository's snapshot, so its rows stay exactly as the source held
/// them and the next repository is migrated as if it had not been there
/// (MIGR-03). A refusal can only come from the transition itself: the loader
/// already rejected any file that `validate()` or `validate_lifecycle_views()`
/// refuses, so the source state is always one a transition starts from. The
/// file is saved at schema 4 even when every repository is left (D-SCHEMA).
pub fn migrate_default_rows(source: &Schema3Source) -> Result<MigrationReport, MigrationError> {
    migrate(source, None)
}

/// [`migrate_default_rows`] with `failure` injected into the migration write.
#[cfg(any(test, feature = "test-support"))]
pub fn migrate_default_rows_for_test(
    source: &Schema3Source,
    failure: Option<crate::persist::AtomicFailure>,
) -> Result<MigrationReport, MigrationError> {
    migrate(source, failure)
}

fn migrate(
    source: &Schema3Source,
    failure: Option<crate::persist::AtomicFailure>,
) -> Result<MigrationReport, MigrationError> {
    let backup =
        persist::write_schema3_backup(source.state_path(), source.source_path(), source.bytes())
            .map_err(MigrationError::Backup)?;
    #[cfg(any(test, feature = "test-support"))]
    stop_at(MigrationStep::AfterBackup)?;

    let mut next = source.file().state.clone();
    let mut targets: Vec<(u64, u64, RepositoryKey, PathBuf, PathBuf)> = next
        .repositories
        .iter()
        .filter(|repository| {
            next.checkouts.iter().any(|row| {
                row.repository_key == repository.key && row.role == CheckoutRole::PrimaryDefault
            })
        })
        .map(|repository| {
            (
                repository.first_seen_order,
                repository.key.get(),
                repository.key,
                repository.observed_main_worktree.to_path_buf(),
                repository.observed_common_dir.to_path_buf(),
            )
        })
        .collect();
    targets.sort_by_key(|(order, key, ..)| (*order, *key));

    let mut repositories = Vec::with_capacity(targets.len());
    for (_, _, repository, main_worktree, common_dir) in targets {
        let fingerprint = default_row::head_fingerprint(&common_dir);
        let name = main_worktree
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| main_worktree.display().to_string());
        let outcome = transition(&mut next, repository, &main_worktree, &common_dir);
        repositories.push(MigratedRepository {
            repository,
            name,
            fingerprint,
            outcome,
        });
    }
    #[cfg(any(test, feature = "test-support"))]
    stop_at(MigrationStep::AfterTransitions)?;

    let staged = StateFile {
        schema_version: persist::SCHEMA_VERSION,
        state: next,
    };
    let state_path = source.state_path().to_path_buf();
    let degraded = match persist::save_migrated(&state_path, &staged, failure) {
        Ok(()) => None,
        Err(error) if error.replacement_committed() => Some(error.to_string()),
        Err(error) => {
            return Err(MigrationError::Save {
                path: state_path,
                error,
            })
        }
    };
    let unconfirmed = |reason: String| MigrationError::Unconfirmed {
        path: state_path.clone(),
        backup: backup.path().to_path_buf(),
        reason,
    };
    let expected = serde_json::to_vec_pretty(&staged)
        .map_err(|error| unconfirmed(format!("cannot serialize the staged state: {error}")))?;
    let found = read_back(&state_path)
        .map_err(|error| unconfirmed(format!("cannot read it back: {error}")))?;
    if found != expected {
        return Err(unconfirmed(
            "it does not hold the bytes the migration wrote".into(),
        ));
    }
    Ok(MigrationReport {
        state: staged.state,
        backup: backup.path().to_path_buf(),
        backup_written: backup.written(),
        repositories,
        degraded,
    })
}

/// Apply the Phase 24 rule to one repository on `next`: gather, apply,
/// reverify and record, restoring the snapshot on any refusal so a failing
/// repository is left exactly as it was.
fn transition(
    next: &mut RepositoryState,
    repository: RepositoryKey,
    main_worktree: &std::path::Path,
    common_dir: &std::path::Path,
) -> RepositoryMigration {
    let left = |reason: String| RepositoryMigration::Left { row: None, reason };
    let facts = match default_row::gather_default_facts(main_worktree, common_dir) {
        Ok(facts) => facts,
        Err(error) => return left(error.to_string()),
    };
    let snapshot = next.clone();
    let outcome = match default_row::apply_default_transition(next, repository, &facts) {
        Ok(outcome) => outcome,
        Err(error) => {
            *next = snapshot;
            return left(error.to_string());
        }
    };
    let results = default_row::reverify_transitioned_rows(next, repository, &outcome);
    if let Err(error) = record_stage(next, repository, &outcome, &results) {
        *next = snapshot;
        return left(error.to_string());
    }
    classify(&outcome)
}

/// How an applied and recorded transition counts (D-HELD, D-LEFT, D-IN01).
///
/// - `Moved`: a `PrimaryDefault` row was demoted and the default now sits on
///   the default branch, as `Checkout` or `NotCreated`.
/// - `Demoted`: a `PrimaryDefault` row was demoted and the default could not
///   take the default branch, ending `Held` or `Removed`. The row is
///   carried so `describe_default` shows its reason on the default line.
/// - `Left` with the row: the default cannot be resolved, so no row
///   changed. A gather failure or a refused apply or record is `Left` with
///   no row, decided in `transition`.
/// - `Unchanged`: everything else, a default already on its branch among
///   them.
fn classify(outcome: &default_row::DefaultOutcome) -> RepositoryMigration {
    let demoted = outcome
        .changes
        .iter()
        .any(|change| change.from == CheckoutRole::PrimaryDefault);
    let row = outcome.default_row.clone();
    match row {
        DefaultRow::Checkout(_) | DefaultRow::NotCreated { .. } if demoted => {
            RepositoryMigration::Moved(row)
        }
        DefaultRow::Unresolved { .. } => RepositoryMigration::Left {
            reason: left_reason(&row),
            row: Some(row),
        },
        DefaultRow::Held { .. } | DefaultRow::Removed if demoted => RepositoryMigration::Demoted {
            reason: left_reason(&row),
            row,
        },
        row => RepositoryMigration::Unchanged(row),
    }
}

/// The clause text for a held, removed or unresolved default, worded as
/// `DefaultNotice::message`'s resulting clauses. Every part is a public
/// Display text: `HeldReason`'s, or `DefaultBranchUnavailable::public_message`
/// as the transition stored it, never Git's stderr.
fn left_reason(row: &DefaultRow) -> String {
    match row {
        DefaultRow::Held { branch, reason, .. } => {
            format!("the default branch {branch} is held: {reason}")
        }
        DefaultRow::Unresolved { reason } => {
            format!("the default branch cannot be resolved: {reason}")
        }
        DefaultRow::Removed => "the default checkout was removed from baude".to_owned(),
        DefaultRow::Checkout(_) | DefaultRow::NotCreated { .. } => {
            "the default row was not moved".to_owned()
        }
    }
}

/// Record the verified reconcile results for `repository` on `next`.
fn record_stage(
    next: &mut RepositoryState,
    repository: RepositoryKey,
    outcome: &default_row::DefaultOutcome,
    results: &[(
        CheckoutKey,
        Result<(), crate::git::ReconciliationUnavailable>,
    )],
) -> Result<usize, default_row::DefaultTransitionError> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(error) = injected_record_refusal(repository, outcome, results) {
        return Err(error);
    }
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = (repository, outcome);
    default_row::record_reverified_rows(next, results)
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
struct RecordRefusal {
    repository: RepositoryKey,
    evidence: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static REFUSE_RECORD: std::cell::RefCell<Option<RecordRefusal>> =
        const { std::cell::RefCell::new(None) };
}

/// The refusal [`refuse_record_for_test`] asked for, when it names
/// `repository`: records how many reverified rows the record stage was
/// handed, then refuses with `ContradictoryLifecycle` of the first affected
/// checkout.
#[cfg(any(test, feature = "test-support"))]
fn injected_record_refusal(
    repository: RepositoryKey,
    outcome: &default_row::DefaultOutcome,
    results: &[(
        CheckoutKey,
        Result<(), crate::git::ReconciliationUnavailable>,
    )],
) -> Option<default_row::DefaultTransitionError> {
    let refusal = REFUSE_RECORD.with(|refusal| refusal.borrow().clone())?;
    if refusal.repository != repository {
        return None;
    }
    refusal.evidence.set(results.len());
    let checkout = results
        .first()
        .map(|(key, _)| *key)
        .or_else(|| outcome.changes.first().map(|change| change.checkout))?;
    Some(default_row::DefaultTransitionError::Refused(
        crate::repository::ValidationError::ContradictoryLifecycle(checkout),
    ))
}

/// Ends an injected record refusal when dropped, restoring the previous one.
#[cfg(any(test, feature = "test-support"))]
#[must_use = "the refusal lasts only while the guard is alive"]
pub struct RecordRefusalGuard {
    previous: Option<RecordRefusal>,
    evidence: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(any(test, feature = "test-support"))]
impl RecordRefusalGuard {
    /// How many reverified rows the refused record stage was handed.
    pub fn evidence_seen(&self) -> usize {
        self.evidence.get()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for RecordRefusalGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        REFUSE_RECORD.with(|refusal| *refusal.borrow_mut() = previous);
    }
}

/// Make `repository`'s record stage refuse on this thread.
///
/// The seam sits at the record stage, after a successful apply, because
/// `apply_default_transition` commits its own clone only after validation:
/// a refused apply leaves nothing for the snapshot to undo, while a refused
/// record follows an apply that already changed the staged state, so only
/// here is the restore observable (review L53@82942f6). It sits after
/// `reverify_transitioned_rows` has returned, and the guard's
/// [`RecordRefusalGuard::evidence_seen`] reports how many rows it handed
/// over, so a test can prove the record it interrupts had evidence to
/// write: `record_reverified_rows` returns at once on empty input (review
/// L52@fdd35d1).
#[cfg(any(test, feature = "test-support"))]
pub fn refuse_record_for_test(repository: RepositoryKey) -> RecordRefusalGuard {
    let evidence = std::rc::Rc::new(std::cell::Cell::new(0));
    let previous = REFUSE_RECORD.with(|refusal| {
        refusal.replace(Some(RecordRefusal {
            repository,
            evidence: evidence.clone(),
        }))
    });
    RecordRefusalGuard { previous, evidence }
}

/// Read the migrated file back.
fn read_back(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    #[cfg(any(test, feature = "test-support"))]
    if FAIL_READ_BACK.with(std::cell::Cell::get) {
        return Err(std::io::Error::other("injected read-back failure"));
    }
    std::fs::read(path)
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static FAIL_READ_BACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Ends an injected read-back failure when dropped.
#[cfg(any(test, feature = "test-support"))]
#[must_use = "the fault lasts only while the guard is alive"]
pub struct ReadBackFaultGuard(bool);

#[cfg(any(test, feature = "test-support"))]
impl Drop for ReadBackFaultGuard {
    fn drop(&mut self) {
        let previous = self.0;
        FAIL_READ_BACK.with(|fail| fail.set(previous));
    }
}

/// Make the read-back after a successful or degraded migration write fail
/// on this thread. No `AtomicFailure` can model this: every one of those
/// fails the write itself, and this case needs the write to have replaced
/// the file first (review L34@fdd35d1).
#[cfg(any(test, feature = "test-support"))]
pub fn fail_read_back_for_test() -> ReadBackFaultGuard {
    ReadBackFaultGuard(FAIL_READ_BACK.with(|fail| fail.replace(true)))
}

/// A point inside [`migrate_default_rows`] where [`stop_migration_for_test`]
/// can end the run.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrationStep {
    /// Right after the backup is secured, before any transition.
    AfterBackup,
    /// Right after the last transition is computed, before the write.
    AfterTransitions,
}

/// What a stop does once the migration reaches its step.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StopAction {
    /// Return [`MigrationError::Interrupted`] with nothing else done.
    Interrupt,
    /// Write the `ready` file, then sleep until the process is killed, so a
    /// parent test can SIGKILL a child parked at the step.
    Park { ready: PathBuf },
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static MIGRATION_STOP: std::cell::RefCell<Option<(MigrationStep, StopAction)>> =
        const { std::cell::RefCell::new(None) };
}

/// Ends a test stop when dropped, restoring the previous one.
#[cfg(any(test, feature = "test-support"))]
#[must_use = "the stop lasts only while the guard is alive"]
pub struct MigrationStopGuard(Option<(MigrationStep, StopAction)>);

#[cfg(any(test, feature = "test-support"))]
impl Drop for MigrationStopGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        MIGRATION_STOP.with(|stop| *stop.borrow_mut() = previous);
    }
}

/// Stop every migration on this thread at `step` until the guard drops.
///
/// An interrupt models a crash at that step: nothing after it runs, no
/// cleanup included, and the next load starts from the file on disk, which
/// is still the schema 3 file because both steps come before the one write
/// (D-CRASH). A park models the same crash for a real kill: the parent test
/// waits for `ready` and sends SIGKILL to the parked child.
#[cfg(any(test, feature = "test-support"))]
pub fn stop_migration_for_test(step: MigrationStep, action: StopAction) -> MigrationStopGuard {
    MigrationStopGuard(MIGRATION_STOP.with(|stop| stop.replace(Some((step, action)))))
}

/// Act on this thread's test stop when it names `step`.
#[cfg(any(test, feature = "test-support"))]
fn stop_at(step: MigrationStep) -> Result<(), MigrationError> {
    let Some((at, action)) = MIGRATION_STOP.with(|stop| stop.borrow().clone()) else {
        return Ok(());
    };
    if at != step {
        return Ok(());
    }
    match action {
        StopAction::Interrupt => Err(MigrationError::Interrupted(step)),
        StopAction::Park { ready } => persist::park_until_killed(&ready),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_row::{DefaultState, DefaultTransitionError, HeldReason};
    use crate::persist::{self, LoadOutcome, StateFile};
    use crate::repository::{
        CheckoutLifecycle, PersistedPath, RepositoryHealth, RetainedSessionState,
        RetainedStandaloneSessionState, SavedCheckout, SavedRepository, SavedStandaloneSession,
        StandaloneLifecycle, UnavailableCause, ValidationError,
    };
    use crate::testing::{self, DefaultRowRepo};
    use std::path::Path;

    /// One case's root, redirect and workspace identity, as default_row.rs's
    /// test fixture builds them. Fields drop in declaration order.
    struct Fixture {
        _identity: testing::TestRedirect,
        _redirect: testing::TestRedirect,
        root: PathBuf,
        _root: testing::FixtureRoot,
    }

    impl Fixture {
        #[must_use = "the fixture owns the case's root and identity; bind it to a named local"]
        fn new(label: &str) -> Self {
            let fixture_root = testing::FixtureRoot::new(&format!("baude-migration-{label}"));
            let root = std::fs::canonicalize(fixture_root.path()).expect("canonicalize root");
            let redirect = testing::TestRedirect::new(&root);
            let identity = crate::workspace::override_for_test(
                &persist::Config {
                    workspace: Some(label.to_string()),
                    ..persist::Config::default()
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

    /// The state admission writes for `repo`: its repository row and one
    /// Inactive `PrimaryDefault` row at the main checkout on `main`.
    fn admitted_state(repo: &DefaultRowRepo) -> (RepositoryState, CheckoutKey) {
        let mut state = RepositoryState::default();
        let (_, key) = admit(&mut state, repo);
        (state, key)
    }

    /// Admit `repo` into `state` the way admission writes it: the repository
    /// row, then one Inactive `PrimaryDefault` row at the main checkout on
    /// `main`, each with the next key and first-seen order.
    fn admit(state: &mut RepositoryState, repo: &DefaultRowRepo) -> (RepositoryKey, CheckoutKey) {
        let repository = saved_repository(state, repo);
        let key = state.allocate_checkout_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        let path = PersistedPath::from_path(&repo.clone);
        state.checkouts.push(SavedCheckout::new(
            key,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            path.clone(),
            Some("refs/heads/main".into()),
            order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: repo
                    .clone
                    .file_name()
                    .expect("the main checkout has a folder name")
                    .to_string_lossy()
                    .into_owned(),
                cwd: path.clone(),
                repo_root: path,
                branch: Some("main".into()),
                is_worktree: false,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
        (repository, key)
    }

    /// The repository row admission writes for `repo`, with the next key and
    /// first-seen order.
    fn saved_repository(state: &mut RepositoryState, repo: &DefaultRowRepo) -> RepositoryKey {
        let repository = state.allocate_repository_key().unwrap();
        let order = state.allocate_first_seen_order().unwrap();
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(&repo.common_dir),
            observed_main_worktree: PersistedPath::from_path(&repo.clone),
            first_seen_order: order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        repository
    }

    /// Push one Inactive row at `path`, the shape admission writes, as
    /// default_row.rs's test helper of the same name does.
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

    /// `git worktree add -q <flags> <path> [<commitish>]` from `repo`,
    /// returning the path Git's inventory holds for the new worktree.
    fn add_worktree(repo: &Path, path: &Path, flags: &[&str], commitish: Option<&str>) -> PathBuf {
        let mut command = vec!["worktree", "add", "-q"];
        command.extend_from_slice(flags);
        command.push(path.to_str().expect("utf-8 worktree path"));
        command.extend(commitish);
        testing::git_in(repo, &command);
        let snapshot = crate::git::discover_repository(repo).expect("discover after worktree add");
        testing::inventory_path(&snapshot, path)
    }

    fn row(state: &RepositoryState, key: CheckoutKey) -> &SavedCheckout {
        state
            .checkouts
            .iter()
            .find(|checkout| checkout.key == key)
            .expect("checkout row")
    }

    /// Store `cause` as row `key`'s protection, as a pre-SQ-5 baude did.
    fn protect(state: &mut RepositoryState, key: CheckoutKey, cause: UnavailableCause) {
        state
            .checkouts
            .iter_mut()
            .find(|checkout| checkout.key == key)
            .expect("checkout row")
            .set_lifecycle(CheckoutLifecycle::Protected(cause));
    }

    /// The repository row and every checkout row of `repository`, as the
    /// state file serializes them, to compare a repository byte for byte.
    fn repository_bytes(state: &RepositoryState, repository: RepositoryKey) -> Vec<u8> {
        let saved: Vec<&SavedRepository> = state
            .repositories
            .iter()
            .filter(|saved| saved.key == repository)
            .collect();
        let rows: Vec<&SavedCheckout> = state
            .checkouts
            .iter()
            .filter(|row| row.repository_key == repository)
            .collect();
        assert_eq!(saved.len(), 1, "the repository row is kept");
        serde_json::to_vec_pretty(&(saved, rows)).expect("serialize the repository's rows")
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// MIGR-01 tracer: a v2-shaped main checkout that followed a real
    /// `git switch` migrates to Main on its branch, the default not created,
    /// the file written once at raw schema 4 with a byte-equal backup, and
    /// Git left exactly as the switch left it.
    #[test]
    fn tracer_followed_main_checkout_moves_and_saves_at_schema_4() {
        let f = Fixture::new("migration-tracer");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, key) = admitted_state(&repo);
        testing::git_in(
            &repo.clone,
            &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
        );
        testing::drift_like_v2(&mut state);
        assert_eq!(
            state.checkouts[0].observed_branch.as_deref(),
            Some("refs/heads/claude/deps-sweep-in-range"),
            "the fixture row followed the switch the way v2.9.0 recorded it"
        );
        let config = f.subdir("config");
        let workspace = crate::workspace::active();
        let path = config.join(workspace.state_file("state"));
        let original = testing::write_schema3_state(&path, &state);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);

        let loaded =
            persist::load_for_workspace_strict_at(&config, "state", workspace, |_| unreachable!())
                .expect("the schema 3 file loads");
        let LoadOutcome::NeedsDefaultMigration(source) = loaded else {
            panic!("a schema 3 file must load as NeedsDefaultMigration, got {loaded:?}");
        };
        assert_eq!(source.bytes(), original.as_slice());
        let report = migrate_default_rows(&source).expect("the migration completes");

        assert_eq!(report.moved(), 1, "{report:?}");
        assert!(report.backup_written);
        assert_eq!(report.degraded, None);
        assert_eq!(testing::raw_schema_version(&path), 4);
        let staged = StateFile {
            schema_version: 4,
            state: report.state.clone(),
        };
        assert_eq!(
            std::fs::read(&path).unwrap(),
            serde_json::to_vec_pretty(&staged).unwrap(),
            "the file holds exactly the staged schema 4 state"
        );
        assert_eq!(
            std::fs::read(persist::backup_path_for(&path)).unwrap(),
            original
        );
        let row = report
            .state
            .checkouts
            .iter()
            .find(|row| row.key == key)
            .expect("the row is kept");
        assert_eq!(row.role, CheckoutRole::Main);
        assert_eq!(
            row.observed_branch.as_deref(),
            Some("refs/heads/claude/deps-sweep-in-range")
        );
        assert_eq!(report.repositories.len(), 1);
        assert_eq!(
            report.repositories[0].outcome,
            RepositoryMigration::Moved(DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        assert!(
            entries(&config).iter().all(|name| !name.contains(".tmp-")),
            "{:?}",
            entries(&config)
        );
        assert!(matches!(
            persist::load_for_workspace_strict_at(&config, "state", workspace, |_| unreachable!())
                .unwrap(),
            LoadOutcome::Current(_)
        ));
        persist::release_state_lock_for_test(&path);
    }

    /// Criterion 1 on the `git init` shape: a repository pushed with
    /// `push -u`, so no `refs/remotes/origin/HEAD`, whose v2-shaped main
    /// checkout followed a real `git switch`, migrates to Main on its branch
    /// with the default resolved offline through `origin/main` and not
    /// created, the file at raw schema 4 with a byte-equal backup, and Git
    /// left exactly as the switch left it.
    #[test]
    fn shape_init_repository_main_checkout_that_followed_moves() {
        let f = Fixture::new("migration-init");
        let repo = testing::default_row_pushed(&f.subdir("repo"));
        let refs = testing::branch_heads(&repo.clone);
        assert!(
            refs.lines()
                .any(|line| line.starts_with("refs/remotes/origin/main ")),
            "the pushed shape has origin/main to fall back to: {refs}"
        );
        assert!(
            !refs
                .lines()
                .any(|line| line.starts_with("refs/remotes/origin/HEAD ")),
            "the pushed shape records no origin/HEAD: {refs}"
        );
        let (mut state, key) = admitted_state(&repo);
        testing::git_in(
            &repo.clone,
            &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
        );
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        testing::drift_like_v2(&mut state);
        assert_eq!(
            state.checkouts[0].observed_branch.as_deref(),
            Some("refs/heads/claude/deps-sweep-in-range"),
            "the fixture row followed the switch the way v2.9.0 recorded it"
        );
        let config = f.subdir("config");
        let workspace = crate::workspace::active();
        let path = config.join(workspace.state_file("state"));
        let original = testing::write_schema3_state(&path, &state);

        let loaded =
            persist::load_for_workspace_strict_at(&config, "state", workspace, |_| unreachable!())
                .expect("the schema 3 file loads");
        let LoadOutcome::NeedsDefaultMigration(source) = loaded else {
            panic!("a schema 3 file must load as NeedsDefaultMigration, got {loaded:?}");
        };
        assert_eq!(source.bytes(), original.as_slice());
        let report = migrate_default_rows(&source).expect("the migration completes");

        assert_eq!(report.moved(), 1, "{report:?}");
        assert_eq!(report.demoted(), 0, "{report:?}");
        assert_eq!(report.left(), 0, "{report:?}");
        assert_eq!(report.repositories.len(), 1);
        assert_eq!(
            report.repositories[0].outcome,
            RepositoryMigration::Moved(DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
        assert!(report.backup_written);
        assert_eq!(report.degraded, None);
        let row = report
            .state
            .checkouts
            .iter()
            .find(|row| row.key == key)
            .expect("the row is kept");
        assert_eq!(row.role, CheckoutRole::Main);
        assert_eq!(
            row.observed_branch.as_deref(),
            Some("refs/heads/claude/deps-sweep-in-range")
        );
        assert_eq!(testing::raw_schema_version(&path), 4);
        let staged = StateFile {
            schema_version: 4,
            state: report.state.clone(),
        };
        assert_eq!(
            std::fs::read(&path).unwrap(),
            serde_json::to_vec_pretty(&staged).unwrap(),
            "the file holds exactly the staged schema 4 state"
        );
        assert_eq!(
            std::fs::read(persist::backup_path_for(&path)).unwrap(),
            original
        );
        assert!(
            entries(&config).iter().all(|name| !name.contains(".tmp-")),
            "{:?}",
            entries(&config)
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        persist::release_state_lock_for_test(&path);
    }

    /// A schema 3 state file under `<root>/<dir>`, written from `state` the
    /// way v2.x wrote it, and the config dir, the state path and the bytes.
    fn v2_file(f: &Fixture, dir: &str, state: &RepositoryState) -> (PathBuf, PathBuf, Vec<u8>) {
        let config = f.subdir(dir);
        let path = config.join(crate::workspace::active().state_file("state"));
        let bytes = testing::write_schema3_state(&path, state);
        (config, path, bytes)
    }

    fn load_source(config: &Path) -> Schema3Source {
        let loaded = persist::load_for_workspace_strict_at(
            config,
            "state",
            crate::workspace::active(),
            |_| unreachable!(),
        )
        .expect("the schema 3 file loads");
        let LoadOutcome::NeedsDefaultMigration(source) = loaded else {
            panic!("expected NeedsDefaultMigration, got {loaded:?}");
        };
        source
    }

    /// A drifted v2 state over a real clone switched to a feature branch.
    fn drifted(f: &Fixture) -> RepositoryState {
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, _) = admitted_state(&repo);
        testing::git_in(
            &repo.clone,
            &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
        );
        testing::drift_like_v2(&mut state);
        state
    }

    #[test]
    fn a_save_failing_after_rename_is_read_back_and_degraded() {
        let f = Fixture::new("migration-degraded");
        let state = drifted(&f);

        let (config, path, _) = v2_file(&f, "config-directory-sync", &state);
        let report = migrate_default_rows_for_test(
            &load_source(&config),
            Some(crate::persist::AtomicFailure::DirectorySync),
        )
        .expect("a failure after the rename still reports");
        assert!(report.degraded.is_some(), "{report:?}");
        assert_eq!(testing::raw_schema_version(&path), 4);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            serde_json::to_vec_pretty(&StateFile {
                schema_version: 4,
                state: report.state.clone(),
            })
            .unwrap(),
            "the read-back found the staged bytes"
        );
        persist::release_state_lock_for_test(&path);

        let (config, path, bytes) = v2_file(&f, "config-rename", &state);
        let error = migrate_default_rows_for_test(
            &load_source(&config),
            Some(crate::persist::AtomicFailure::Rename),
        )
        .unwrap_err();
        assert!(
            matches!(&error, MigrationError::Save { path: p, .. } if p == &path),
            "{error:?}"
        );
        assert!(error.still_schema3());
        assert!(
            error.to_string().contains(&path.display().to_string()),
            "{error}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "still the v2 bytes");
        persist::release_state_lock_for_test(&path);
    }

    /// Review L34@fdd35d1: once the writer replaced the file, a failed
    /// read-back is Unconfirmed, never a claim that the file is schema 3.
    #[test]
    fn a_read_back_failure_after_replacement_is_unconfirmed() {
        let f = Fixture::new("migration-unconfirmed");
        let state = drifted(&f);
        let (config, path, _) = v2_file(&f, "config", &state);
        let source = load_source(&config);
        let error = {
            let _fault = fail_read_back_for_test();
            migrate_default_rows(&source).unwrap_err()
        };
        let backup = persist::backup_path_for(&path);
        assert!(
            matches!(
                &error,
                MigrationError::Unconfirmed { path: p, backup: b, .. } if p == &path && b == &backup
            ),
            "{error:?}"
        );
        assert!(!error.still_schema3());
        let text = error.to_string();
        assert!(text.contains(&path.display().to_string()), "{text}");
        assert!(text.contains(&backup.display().to_string()), "{text}");
        assert!(!text.contains("still at schema 3"), "{text}");
        assert!(!text.contains("retries"), "{text}");
        assert_eq!(testing::raw_schema_version(&path), 4);
        let on_disk = std::fs::read(&path).unwrap();
        let written: StateFile = serde_json::from_slice(&on_disk).unwrap();
        assert_eq!(serde_json::to_vec_pretty(&written).unwrap(), on_disk);
        assert!(matches!(
            persist::load_for_workspace_strict_at(
                &config,
                "state",
                crate::workspace::active(),
                |_| unreachable!(),
            )
            .unwrap(),
            LoadOutcome::Current(_)
        ));
        persist::release_state_lock_for_test(&path);
    }

    /// Review L36@2c4a1bd: with only the legacy un-suffixed `state.json`, a
    /// refusal for lack of atomic publication names that file to copy, and
    /// following the instruction lets the next launch finish.
    #[test]
    fn no_atomic_publish_names_the_unsuffixed_source_to_copy() {
        let f = Fixture::new("claude");
        let workspace = crate::workspace::active();
        assert_eq!(workspace.name, crate::workspace::DEFAULT);
        let state = drifted(&f);
        let config = f.subdir("config");
        let legacy = config.join(workspace.legacy_state_file("state").unwrap());
        let primary = config.join(workspace.state_file("state"));
        let legacy_bytes = testing::write_schema3_state(&legacy, &state);
        let backup = persist::backup_path_for(&primary);
        let absent = |path: &Path| {
            matches!(std::fs::symlink_metadata(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        };

        let source = load_source(&config);
        assert_eq!(source.source_path(), legacy.as_path());
        assert_eq!(source.state_path(), primary.as_path());
        let _fault = persist::fault_backups_for_test(persist::BackupFault::NoExclusiveRename);
        let error = migrate_default_rows(&source).unwrap_err();
        let text = error.to_string();
        assert!(
            matches!(
                &error,
                MigrationError::Backup(persist::BackupError {
                    kind: persist::BackupErrorKind::NoAtomicPublish { .. },
                    ..
                })
            ),
            "{error:?}"
        );
        assert!(
            text.contains(&format!(
                "copy {} to {}",
                legacy.display(),
                backup.display()
            )),
            "{text}"
        );
        assert!(
            !text.contains(&format!("copy {} to", primary.display())),
            "{text}"
        );
        assert!(error.still_schema3());
        assert!(absent(&primary));
        assert!(absent(&backup));
        assert_eq!(std::fs::read(&legacy).unwrap(), legacy_bytes);
        assert!(
            entries(&config).iter().all(|name| !name.contains(".tmp-")),
            "{:?}",
            entries(&config)
        );

        std::fs::copy(&legacy, &backup).unwrap();
        let report = migrate_default_rows(&load_source(&config)).expect("the rerun migrates");
        assert!(!report.backup_written);
        assert_eq!(testing::raw_schema_version(&primary), 4);
        assert_eq!(std::fs::read(&legacy).unwrap(), legacy_bytes);
        persist::release_state_lock_for_test(&primary);
    }

    /// MIGR-03 tracer: a repository whose main folder moved away is left
    /// byte-equal, the next repository still moves, the file is saved at
    /// schema 4, and the one message names what was left and why.
    #[test]
    fn isolation_a_missing_main_folder_is_left_and_the_next_repository_moves() {
        let f = Fixture::new("migration-isolation-missing");
        let first = testing::default_row_clone(&f.subdir("first"));
        let second = testing::default_row_clone(&f.subdir("second"));
        let mut state = RepositoryState::default();
        let (first_key, _) = admit(&mut state, &first);
        let (second_key, second_row) = admit(&mut state, &second);
        for repo in [&first, &second] {
            testing::git_in(
                &repo.clone,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
        }
        testing::drift_like_v2(&mut state);
        let (config, path, _) = v2_file(&f, "config", &state);
        // The user moves the first repository's folder somewhere else.
        std::fs::rename(&first.clone, first.root.join("clone-moved-aside"))
            .expect("move the first clone aside");
        let porcelain = testing::worktree_porcelain(&second.clone);
        let heads = testing::branch_heads(&second.clone);

        let source = load_source(&config);
        let report = migrate_default_rows(&source).expect("the migration completes");

        assert_eq!(
            repository_bytes(&report.state, first_key),
            repository_bytes(&source.file().state, first_key),
            "the left repository's rows are exactly what the source held"
        );
        let outcome = |key: RepositoryKey| {
            &report
                .repositories
                .iter()
                .find(|migrated| migrated.repository == key)
                .expect("the repository is reported")
                .outcome
        };
        assert!(
            matches!(
                outcome(first_key),
                RepositoryMigration::Left { row: None, .. }
            ),
            "{:?}",
            outcome(first_key)
        );
        assert_eq!(
            outcome(second_key),
            &RepositoryMigration::Moved(DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
        let moved = report
            .state
            .checkouts
            .iter()
            .find(|row| row.key == second_row)
            .expect("the second repository's row is kept");
        assert_eq!(moved.role, CheckoutRole::Main);
        assert_eq!(
            moved.observed_branch.as_deref(),
            Some("refs/heads/claude/deps-sweep-in-range")
        );
        assert_eq!(testing::raw_schema_version(&path), 4);
        let message = report.message();
        assert_eq!(
            message,
            format!(
                "moved 1 default row; left 1 as it was; backup at {}; left clone: cannot \
                 inspect the saved main worktree with Git",
                report.backup.display()
            )
        );
        assert!(!message.contains('('), "{message}");
        assert!(!message.contains("fatal:"), "{message}");
        assert_eq!(testing::worktree_porcelain(&second.clone), porcelain);
        assert_eq!(testing::branch_heads(&second.clone), heads);
        persist::release_state_lock_for_test(&path);
    }

    // ---- plan 25-02 Task 2: every audit shape, counted one way ----

    /// A migration of `state` written as a v2 file under `<root>/<dir>`,
    /// through the ordinary loader. The lock is released once it reports.
    struct Migrated {
        source: Schema3Source,
        report: MigrationReport,
        path: PathBuf,
    }

    fn migrate_v2(f: &Fixture, dir: &str, state: &RepositoryState) -> Migrated {
        let (config, path, _) = v2_file(f, dir, state);
        let source = load_source(&config);
        let report = migrate_default_rows(&source).expect("the migration completes");
        assert_eq!(testing::raw_schema_version(&path), 4);
        assert!(
            persist::backup_path_for(&path).is_file(),
            "the schema 3 backup exists"
        );
        persist::release_state_lock_for_test(&path);
        Migrated {
            source,
            report,
            path,
        }
    }

    fn outcome_of(report: &MigrationReport, repository: RepositoryKey) -> &RepositoryMigration {
        &report
            .repositories
            .iter()
            .find(|migrated| migrated.repository == repository)
            .unwrap_or_else(|| panic!("repository {} is reported: {report:?}", repository.get()))
            .outcome
    }

    fn left_reason_of(report: &MigrationReport, repository: RepositoryKey) -> &str {
        match outcome_of(report, repository) {
            RepositoryMigration::Left { reason, .. } => reason,
            other => panic!("expected a left repository, got {other:?}"),
        }
    }

    fn demoted_reason_of(report: &MigrationReport, repository: RepositoryKey) -> &str {
        match outcome_of(report, repository) {
            RepositoryMigration::Demoted { reason, .. } => reason,
            other => panic!("expected a demoted repository, got {other:?}"),
        }
    }

    /// The source's and the result's bytes for `repository` are equal.
    fn assert_byte_equal(migrated: &Migrated, repository: RepositoryKey) {
        assert_eq!(
            String::from_utf8(repository_bytes(&migrated.report.state, repository)).unwrap(),
            String::from_utf8(repository_bytes(&migrated.source.file().state, repository)).unwrap(),
            "the left repository's rows are exactly what the source held"
        );
    }

    /// A repository built the way `git init` users make one: one commit on
    /// `main`, then `git remote add origin` of a bare repository that was
    /// never fetched, so there is no remote HEAD, main or master.
    fn init_with_unfetched_remote(root: &Path, name: &str) -> DefaultRowRepo {
        let main = root.join(name);
        testing::committed_repo(
            &main,
            &testing::CommittedRepo {
                branch: Some("main"),
                file: "README",
                contents: b"init\n",
                name: "Test",
                email: "test@example.com",
                message: "init",
            },
        );
        let origin = root.join(format!("{name}-origin.git"));
        testing::git_in(
            root,
            &[
                "init",
                "-q",
                "--bare",
                origin.to_str().expect("utf-8 origin"),
            ],
        );
        testing::git_in(
            &main,
            &[
                "remote",
                "add",
                "origin",
                origin.to_str().expect("utf-8 origin"),
            ],
        );
        let snapshot = crate::git::discover_repository(&main).expect("discover the init repo");
        DefaultRowRepo {
            root: root.to_path_buf(),
            origin,
            clone: snapshot.main_worktree,
            common_dir: snapshot.common_dir,
        }
    }

    /// A clone whose main checkout is on `feature` with a `Main` row, and
    /// the default worktree baude creates through its own open path, on
    /// `main` with its `PrimaryDefault` row. Returns the repo, the state,
    /// the repository, the main row and the default row with its path.
    fn baude_made_default(
        f: &Fixture,
    ) -> (
        DefaultRowRepo,
        RepositoryState,
        RepositoryKey,
        CheckoutKey,
        CheckoutKey,
        PathBuf,
    ) {
        let repo = testing::default_row_clone(&f.subdir("repo"));
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let mut state = RepositoryState::default();
        let repository = saved_repository(&mut state, &repo);
        let main_row = push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("feature"),
        );
        let facts = default_row::gather_default_facts(&repo.clone, &repo.common_dir)
            .expect("gather default facts");
        let opened = default_row::open_default_worktree(&mut state, repository, &facts)
            .expect("baude creates the default worktree");
        let created = opened.created.expect("a worktree was created");
        let default_row = row(&state, opened.checkout);
        assert_eq!(default_row.role, CheckoutRole::PrimaryDefault);
        assert!(default_row.managed_by_baude);
        (
            repo,
            state,
            repository,
            main_row,
            opened.checkout,
            created.path,
        )
    }

    /// Case (b): v2 let the baude-made default worktree follow a switch to
    /// a milestone branch while the main checkout went back to `main`.
    #[test]
    fn shape_baude_made_default_that_followed_becomes_a_managed_branch_row() {
        let f = Fixture::new("migration-shape-b");
        let (repo, mut state, repository, main_row, linked_row, linked) = baude_made_default(&f);
        testing::git_in(&linked, &["switch", "-q", "-c", "gsd/v2.3-milestone-close"]);
        testing::git_in(&repo.clone, &["switch", "-q", "main"]);
        testing::drift_like_v2(&mut state);
        assert_eq!(
            row(&state, linked_row).observed_branch.as_deref(),
            Some("refs/heads/gsd/v2.3-milestone-close"),
            "the default row followed the switch the way v2 recorded it"
        );
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);

        let migrated = migrate_v2(&f, "config", &state);

        let linked_after = row(&migrated.report.state, linked_row);
        assert_eq!(linked_after.role, CheckoutRole::ManagedBranch);
        assert!(
            linked_after.managed_by_baude,
            "baude made it, so baude owns it"
        );
        assert_eq!(
            linked_after.observed_branch.as_deref(),
            Some("refs/heads/gsd/v2.3-milestone-close")
        );
        let main_after = row(&migrated.report.state, main_row);
        assert_eq!(main_after.role, CheckoutRole::PrimaryDefault);
        assert_eq!(
            main_after.observed_branch.as_deref(),
            Some("refs/heads/main")
        );
        assert_eq!(
            outcome_of(&migrated.report, repository),
            &RepositoryMigration::Moved(DefaultRow::Checkout(main_row))
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// Case (c): the same, with the main checkout still off the default.
    #[test]
    fn shape_baude_made_default_that_followed_with_main_off_default_is_not_created() {
        let f = Fixture::new("migration-shape-c");
        let (repo, mut state, repository, main_row, linked_row, linked) = baude_made_default(&f);
        testing::git_in(&linked, &["switch", "-q", "-c", "gsd/v2.3-milestone-close"]);
        testing::drift_like_v2(&mut state);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);

        let migrated = migrate_v2(&f, "config", &state);

        let linked_after = row(&migrated.report.state, linked_row);
        assert_eq!(linked_after.role, CheckoutRole::ManagedBranch);
        assert!(linked_after.managed_by_baude);
        assert_eq!(
            linked_after.observed_branch.as_deref(),
            Some("refs/heads/gsd/v2.3-milestone-close")
        );
        let main_after = row(&migrated.report.state, main_row);
        assert_eq!(main_after.role, CheckoutRole::Main);
        assert_eq!(
            main_after.observed_branch.as_deref(),
            Some("refs/heads/feature")
        );
        assert_eq!(
            outcome_of(&migrated.report, repository),
            &RepositoryMigration::Moved(DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// Case (d): a linked default the user made with `git worktree add`
    /// followed a switch; it never becomes baude's to delete.
    #[test]
    fn shape_user_owned_linked_default_that_followed_keeps_its_ownership() {
        let f = Fixture::new("migration-shape-d");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        // Not `feature`: Git refuses `feature/x` beside a `feature` branch.
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "topic"]);
        let user = add_worktree(&repo.clone, &repo.root.join("wt-main"), &[], Some("main"));
        let mut state = RepositoryState::default();
        let repository = saved_repository(&mut state, &repo);
        push_row(
            &mut state,
            repository,
            CheckoutRole::Main,
            false,
            &repo.clone,
            Some("topic"),
        );
        let user_row = push_row(
            &mut state,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            &user,
            Some("main"),
        );
        testing::git_in(&user, &["switch", "-q", "-c", "feature/x"]);
        testing::drift_like_v2(&mut state);
        assert_eq!(
            row(&state, user_row).observed_branch.as_deref(),
            Some("refs/heads/feature/x")
        );
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);

        let migrated = migrate_v2(&f, "config", &state);

        let after = row(&migrated.report.state, user_row);
        assert_eq!(after.role, CheckoutRole::ManagedBranch);
        assert!(!after.managed_by_baude, "ownership is never invented");
        assert_eq!(
            after.observed_branch.as_deref(),
            Some("refs/heads/feature/x")
        );
        assert_eq!(
            outcome_of(&migrated.report, repository),
            &RepositoryMigration::Moved(DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// Case (e): an unresolvable default is left byte-equal, and its clause
    /// tells the user how to record one (D-RESOLUTION).
    #[test]
    fn shape_unresolvable_default_is_left_byte_equal() {
        let f = Fixture::new("migration-shape-e");
        let repo = init_with_unfetched_remote(&f.subdir("work"), "init-repo");
        let mut state = RepositoryState::default();
        let (repository, _) = admit(&mut state, &repo);
        testing::drift_like_v2(&mut state);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);

        let migrated = migrate_v2(&f, "config", &state);

        assert_byte_equal(&migrated, repository);
        assert!(
            matches!(
                outcome_of(&migrated.report, repository),
                RepositoryMigration::Left {
                    row: Some(DefaultRow::Unresolved { .. }),
                    ..
                }
            ),
            "{:?}",
            outcome_of(&migrated.report, repository)
        );
        let reason = left_reason_of(&migrated.report, repository);
        assert!(
            reason.starts_with("the default branch cannot be resolved: "),
            "{reason}"
        );
        assert!(reason.contains("git remote set-head"), "{reason}");
        let message = migrated.report.message();
        assert!(
            message.contains(&format!("; left init-repo: {reason}")),
            "{message}"
        );
        assert!(!message.contains('('), "{message}");
        assert!(!message.contains("fatal:"), "{message}");
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// Case (f), D-HELD, D-IN01: the default branch is checked out in
    /// another workspace's managed worktree. The Phase 24 rule demotes the
    /// drifted row, and the repository counts as demoted with the held
    /// reason, never as left as it was.
    #[test]
    fn shape_default_held_by_another_workspace_is_demoted() {
        let f = Fixture::new("migration-shape-f");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let mut state = RepositoryState::default();
        let (repository, key) = admit(&mut state, &repo);
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        let base = crate::git::worktrees_base();
        std::fs::create_dir_all(base.join("other")).unwrap();
        add_worktree(
            &repo.clone,
            &base.join("other").join("default"),
            &[],
            Some("main"),
        );
        testing::drift_like_v2(&mut state);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);

        let migrated = migrate_v2(&f, "config", &state);

        assert_eq!(row(&migrated.report.state, key).role, CheckoutRole::Main);
        let outcome = outcome_of(&migrated.report, repository);
        let Some(DefaultRow::Held {
            reason: held @ HeldReason::OtherWorkspace(_),
            ..
        }) = (match outcome {
            RepositoryMigration::Demoted { row, .. } => Some(row),
            _ => None,
        })
        else {
            panic!("expected a demoted repository held by another workspace, got {outcome:?}");
        };
        assert_eq!(migrated.report.demoted(), 1, "{:?}", migrated.report);
        assert_eq!(migrated.report.left(), 0, "{:?}", migrated.report);
        let reason = demoted_reason_of(&migrated.report, repository);
        assert!(
            reason.starts_with(
                "the default branch main is held: branch main is checked out in workspace other"
            ),
            "{reason}"
        );
        let message = migrated.report.message();
        assert!(
            message.contains(
                "; demoted clone: the default branch main is held: branch main is checked out \
                 in workspace other"
            ),
            "{message}"
        );
        assert!(
            message.starts_with(
                "state upgraded to schema 4; no default rows moved; demoted 1; backup at"
            ),
            "{message}"
        );
        assert!(!message.contains("fatal:"), "{message}");
        let description =
            default_row::describe_default(&migrated.report.state, repository, outcome.row())
                .expect("a held default is described");
        assert_eq!(description.state, DefaultState::Held);
        assert_eq!(description.reason, Some(held.to_string()));
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// D-IN01: a drifted default whose removed default checkout the
    /// suppression store records. The Phase 24 rule demotes the row that
    /// followed `git switch`, the default ends `Removed`, and the repository
    /// counts as demoted with that reason; Git is untouched.
    #[test]
    fn shape_removed_default_that_followed_is_demoted() {
        let f = Fixture::new("migration-shape-removed");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let mut state = RepositoryState::default();
        let (repository, key) = admit(&mut state, &repo);
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        testing::drift_like_v2(&mut state);
        // The user removed a default checkout from baude earlier; the store
        // records it as the repository's removed primary. The path never
        // existed on disk, as for a folder deleted long ago.
        crate::suppression::suppress_primary(
            &crate::persist::config_dir(),
            &f.root.join("removed-default"),
            &repo.common_dir,
            1,
        )
        .expect("record the removed default checkout");
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);

        let migrated = migrate_v2(&f, "config", &state);

        let saved = row(&migrated.report.state, key);
        assert_eq!(saved.role, CheckoutRole::Main);
        assert_eq!(saved.observed_branch.as_deref(), Some("refs/heads/feature"));
        assert_eq!(
            outcome_of(&migrated.report, repository),
            &RepositoryMigration::Demoted {
                row: DefaultRow::Removed,
                reason: "the default checkout was removed from baude".into(),
            }
        );
        assert_eq!(
            demoted_reason_of(&migrated.report, repository),
            "the default checkout was removed from baude"
        );
        assert_eq!(migrated.report.demoted(), 1);
        assert_eq!(migrated.report.left(), 0);
        assert_eq!(migrated.report.moved(), 0);
        let message = migrated.report.message();
        assert!(
            message.contains("; demoted clone: the default checkout was removed from baude"),
            "{message}"
        );
        assert!(!message.contains("fatal:"), "{message}");
        assert_eq!(testing::raw_schema_version(&migrated.path), 4);
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// Case (g): the clone's folder was deleted. Nothing is gathered, and the
    /// repository is left byte-equal; no folder is created in its place.
    #[test]
    fn shape_missing_main_folder_is_left_byte_equal() {
        let f = Fixture::new("migration-shape-g");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let mut state = RepositoryState::default();
        let (repository, _) = admit(&mut state, &repo);
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        testing::drift_like_v2(&mut state);
        std::fs::remove_dir_all(&repo.clone).expect("the user deletes the clone");
        let upstream_porcelain = testing::worktree_porcelain(&repo.origin);
        let upstream_heads = testing::branch_heads(&repo.origin);

        let migrated = migrate_v2(&f, "config", &state);

        assert_byte_equal(&migrated, repository);
        assert!(
            matches!(
                outcome_of(&migrated.report, repository),
                RepositoryMigration::Left { row: None, .. }
            ),
            "{:?}",
            outcome_of(&migrated.report, repository)
        );
        assert_eq!(
            left_reason_of(&migrated.report, repository),
            "cannot inspect the saved main worktree with Git"
        );
        assert!(!repo.clone.exists(), "no folder is created in its place");
        assert_eq!(
            testing::worktree_porcelain(&repo.origin),
            upstream_porcelain
        );
        assert_eq!(testing::branch_heads(&repo.origin), upstream_heads);
    }

    /// A clone whose main checkout drifted the way v2 recorded it, with its
    /// `PrimaryDefault` row stored `Protected(IdentityChanged)`, the shape a
    /// baude before SQ-5 persisted for a branch switch.
    fn protected_drift(
        state: &mut RepositoryState,
        root: &Path,
    ) -> (DefaultRowRepo, RepositoryKey, CheckoutKey) {
        let repo = testing::default_row_clone(root);
        let (repository, key) = admit(state, &repo);
        protect(state, key, UnavailableCause::IdentityChanged);
        testing::git_in(
            &repo.clone,
            &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
        );
        testing::drift_like_v2(state);
        (repo, repository, key)
    }

    /// Case (h), T-24-35 and T-24-47: the stale protection is lifted only by
    /// the verified reconcile under the one save, and a main folder that is
    /// now another repository is left untouched.
    #[test]
    fn shape_protected_identity_changed_row_is_lifted_only_by_the_verified_reconcile() {
        let f = Fixture::new("migration-shape-h");
        let mut state = RepositoryState::default();
        let (repo, repository, key) = protected_drift(&mut state, &f.subdir("lifted"));
        let (replaced, replaced_repository, _) = protected_drift(&mut state, &f.subdir("replaced"));
        // The second clone was moved aside, and a worktree of another
        // repository now sits at its main folder, the shape
        // default_row.rs's `holder_gather_refuses_a_main_folder_from_another_repository`
        // builds. A fresh clone at the same path keeps the same common
        // directory path and is the accepted T-24-47 residual.
        std::fs::rename(&replaced.clone, replaced.root.join("clone-aside")).unwrap();
        let other = replaced.root.join("other");
        testing::committed_repo(
            &other,
            &testing::CommittedRepo {
                branch: Some("main"),
                file: "other",
                contents: b"other\n",
                name: "Test",
                email: "test@example.com",
                message: "other",
            },
        );
        add_worktree(&other, &replaced.clone, &["-b", "intruder"], None);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let replaced_porcelain = testing::worktree_porcelain(&other);
        let replaced_heads = testing::branch_heads(&other);

        let migrated = migrate_v2(&f, "config", &state);

        let lifted = row(&migrated.report.state, key);
        assert_eq!(lifted.role, CheckoutRole::Main);
        assert!(
            !matches!(lifted.lifecycle(), CheckoutLifecycle::Protected(_)),
            "the verified reconcile lifted the stale protection: {:?}",
            lifted.lifecycle()
        );
        assert!(
            matches!(
                outcome_of(&migrated.report, repository),
                RepositoryMigration::Moved(_)
            ),
            "{:?}",
            outcome_of(&migrated.report, repository)
        );
        assert_byte_equal(&migrated, replaced_repository);
        assert!(
            matches!(
                outcome_of(&migrated.report, replaced_repository),
                RepositoryMigration::Left { row: None, .. }
            ),
            "{:?}",
            outcome_of(&migrated.report, replaced_repository)
        );
        assert!(
            left_reason_of(&migrated.report, replaced_repository)
                .starts_with("repository identity changed"),
            "{}",
            left_reason_of(&migrated.report, replaced_repository)
        );
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
        assert_eq!(testing::worktree_porcelain(&other), replaced_porcelain);
        assert_eq!(testing::branch_heads(&other), replaced_heads);
    }

    /// MIGR-01 adjacency: a default already on its branch is not counted.
    #[test]
    fn count_a_default_already_on_its_branch_is_unchanged_and_not_counted() {
        let f = Fixture::new("migration-count-unchanged");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let mut state = RepositoryState::default();
        let (repository, key) = admit(&mut state, &repo);
        testing::drift_like_v2(&mut state);

        let migrated = migrate_v2(&f, "config", &state);

        assert_eq!(
            outcome_of(&migrated.report, repository),
            &RepositoryMigration::Unchanged(DefaultRow::Checkout(key))
        );
        assert_eq!(migrated.report.moved(), 0);
        assert_eq!(migrated.report.left(), 0);
        assert_eq!(migrated.report.demoted(), 0);
        assert_eq!(
            migrated.report.message(),
            format!(
                "state upgraded to schema 4; no default rows moved; backup at {}",
                persist::backup_path_for(&migrated.path).display()
            )
        );
        assert_byte_equal(&migrated, repository);
    }

    /// D-ZERO: a file with no repository, or only standalone sessions, still
    /// upgrades to schema 4 with a backup, and nothing is gathered.
    #[test]
    fn count_empty_and_standalone_only_states_upgrade_with_no_gather() {
        let f = Fixture::new("migration-count-empty");
        let empty = RepositoryState::default();
        let mut standalone = RepositoryState::default();
        let key = standalone.allocate_standalone_key().unwrap();
        let order = standalone.allocate_first_seen_order().unwrap();
        standalone
            .standalone_sessions
            .push(SavedStandaloneSession::new(
                key,
                PersistedPath::from_path(&f.subdir("scratch")),
                order,
                StandaloneLifecycle::Inactive,
                None,
                RetainedStandaloneSessionState {
                    name: "scratch".into(),
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                    ever_launched: false,
                },
            ));
        for (dir, state) in [("config-empty", &empty), ("config-standalone", &standalone)] {
            let migrated = migrate_v2(&f, dir, state);
            assert!(migrated.report.repositories.is_empty(), "{dir}");
            assert_eq!(&migrated.report.state, state, "{dir}");
            assert_eq!(
                migrated.report.message(),
                format!(
                    "state upgraded to schema 4; no default rows moved; backup at {}",
                    persist::backup_path_for(&migrated.path).display()
                ),
                "{dir}"
            );
        }
    }

    /// D-SCHEMA: every repository left, the file is still saved at schema 4.
    #[test]
    fn count_every_repository_left_still_saves_schema_4() {
        let f = Fixture::new("migration-count-all-left");
        let unresolved = init_with_unfetched_remote(&f.subdir("work"), "init-repo");
        let missing = testing::default_row_clone(&f.subdir("gone"));
        let mut state = RepositoryState::default();
        let (unresolved_key, _) = admit(&mut state, &unresolved);
        let (missing_key, _) = admit(&mut state, &missing);
        testing::git_in(&missing.clone, &["switch", "-q", "-c", "feature"]);
        testing::drift_like_v2(&mut state);
        std::fs::remove_dir_all(&missing.clone).unwrap();

        let migrated = migrate_v2(&f, "config", &state);

        assert_eq!(testing::raw_schema_version(&migrated.path), 4);
        assert_eq!(migrated.report.left(), 2);
        assert_byte_equal(&migrated, unresolved_key);
        assert_byte_equal(&migrated, missing_key);
        let message = migrated.report.message();
        assert!(
            message.starts_with(
                "state upgraded to schema 4; no default rows moved; left 2 as they were; backup at"
            ),
            "{message}"
        );
    }

    /// Review L53@82942f6: an adoption needed while the checkout counter is
    /// at `u64::MAX - 1`, which the loader accepts and the next allocation
    /// refuses, leaves that repository and still moves the next one.
    #[test]
    fn isolation_a_refused_apply_leaves_its_repository_and_moves_the_next() {
        let f = Fixture::new("migration-isolation-apply");
        let first = testing::default_row_clone(&f.subdir("first"));
        let second = testing::default_row_clone(&f.subdir("second"));
        let mut state = RepositoryState::default();
        let (first_key, _) = admit(&mut state, &first);
        let (second_key, second_row) = admit(&mut state, &second);
        testing::git_in(&first.clone, &["switch", "-q", "-c", "feature"]);
        // A worktree the user made holds main and has no row: adopting it
        // needs a new checkout key.
        add_worktree(&first.clone, &first.root.join("wt-main"), &[], Some("main"));
        testing::git_in(
            &second.clone,
            &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
        );
        testing::drift_like_v2(&mut state);
        state.next_checkout_key = u64::MAX - 1;
        let mut probe = state.clone();
        let exhausted = probe
            .allocate_checkout_key()
            .expect_err("the next allocation refuses");
        let porcelain = testing::worktree_porcelain(&first.clone);
        let heads = testing::branch_heads(&first.clone);

        let migrated = migrate_v2(&f, "config", &state);

        assert_byte_equal(&migrated, first_key);
        assert!(
            matches!(
                outcome_of(&migrated.report, first_key),
                RepositoryMigration::Left { row: None, .. }
            ),
            "{:?}",
            outcome_of(&migrated.report, first_key)
        );
        assert_eq!(
            left_reason_of(&migrated.report, first_key),
            DefaultTransitionError::Allocation(exhausted).to_string()
        );
        assert!(
            matches!(
                outcome_of(&migrated.report, second_key),
                RepositoryMigration::Moved(_)
            ),
            "{:?}",
            outcome_of(&migrated.report, second_key)
        );
        assert_eq!(
            row(&migrated.report.state, second_row).role,
            CheckoutRole::Main
        );
        assert_eq!(migrated.report.state.next_checkout_key, u64::MAX - 1);
        assert_eq!(testing::worktree_porcelain(&first.clone), porcelain);
        assert_eq!(testing::branch_heads(&first.clone), heads);
    }

    /// Review L53@82942f6 and L52@fdd35d1: a refusal at the record stage,
    /// after the apply demoted the row and the reverify produced rows to
    /// lift, restores that repository's rows and still moves the next one.
    #[test]
    fn isolation_a_refused_record_rolls_back_the_applied_roles_and_moves_the_next() {
        let f = Fixture::new("migration-isolation-record");
        let mut state = RepositoryState::default();
        let (_, first_key, first_row) = protected_drift(&mut state, &f.subdir("first"));
        let (_, second_key, second_row) = protected_drift(&mut state, &f.subdir("second"));
        let (config, path, _) = v2_file(&f, "config", &state);
        let source = load_source(&config);

        let guard = refuse_record_for_test(first_key);
        let report = migrate_default_rows(&source).expect("the migration completes");
        assert!(
            guard.evidence_seen() >= 1,
            "the refused record had reverified rows to write, saw {}",
            guard.evidence_seen()
        );
        drop(guard);
        persist::release_state_lock_for_test(&path);
        assert_eq!(testing::raw_schema_version(&path), 4);
        let migrated = Migrated {
            source,
            report,
            path,
        };

        assert_byte_equal(&migrated, first_key);
        let first = row(&migrated.report.state, first_row);
        assert_eq!(first.role, CheckoutRole::PrimaryDefault);
        assert_eq!(
            first.lifecycle(),
            &CheckoutLifecycle::Protected(UnavailableCause::IdentityChanged)
        );
        assert_eq!(
            first.observed_branch.as_deref(),
            Some("refs/heads/claude/deps-sweep-in-range")
        );
        assert!(
            matches!(
                outcome_of(&migrated.report, first_key),
                RepositoryMigration::Left { row: None, .. }
            ),
            "{:?}",
            outcome_of(&migrated.report, first_key)
        );
        assert_eq!(
            left_reason_of(&migrated.report, first_key),
            DefaultTransitionError::Refused(ValidationError::ContradictoryLifecycle(first_row))
                .to_string()
        );
        let second = row(&migrated.report.state, second_row);
        assert_eq!(second.role, CheckoutRole::Main);
        assert!(
            !matches!(second.lifecycle(), CheckoutLifecycle::Protected(_)),
            "{:?}",
            second.lifecycle()
        );
        assert!(
            matches!(
                outcome_of(&migrated.report, second_key),
                RepositoryMigration::Moved(_)
            ),
            "{:?}",
            outcome_of(&migrated.report, second_key)
        );
    }

    /// A report built from `outcomes`, named in order, over backup `backup`,
    /// each fingerprint read from a real fixture directory.
    fn synthetic_report(
        f: &Fixture,
        backup: PathBuf,
        outcomes: Vec<(&str, RepositoryMigration)>,
    ) -> MigrationReport {
        let mut state = RepositoryState::default();
        let fingerprint = default_row::head_fingerprint(&f.subdir("fingerprint"));
        let repositories = outcomes
            .into_iter()
            .map(|(name, outcome)| MigratedRepository {
                repository: state.allocate_repository_key().unwrap(),
                name: name.to_owned(),
                fingerprint: fingerprint.clone(),
                outcome,
            })
            .collect();
        MigrationReport {
            state,
            backup,
            backup_written: true,
            repositories,
            degraded: None,
        }
    }

    fn moved_outcome() -> RepositoryMigration {
        RepositoryMigration::Moved(DefaultRow::NotCreated {
            branch: "main".into(),
        })
    }

    fn demoted_outcome(reason: &str) -> RepositoryMigration {
        RepositoryMigration::Demoted {
            row: DefaultRow::Removed,
            reason: reason.to_owned(),
        }
    }

    fn left_outcome(reason: &str) -> RepositoryMigration {
        RepositoryMigration::Left {
            row: None,
            reason: reason.to_owned(),
        }
    }

    /// D-IN01, orchestrator decision 2: the head parts are joined with
    /// semicolons and a zero count is omitted; the moved-only and zero-change
    /// heads keep their Phase 25 wording; the clauses follow the report.
    #[test]
    fn message_heads_join_moved_demoted_and_left_with_semicolons() {
        let f = Fixture::new("migration-message-heads");
        let backup = f.root.join("config").join("state.json.schema3.bak");
        let p = backup.display().to_string();
        let cases: Vec<(Vec<(&str, RepositoryMigration)>, String)> = vec![
            (
                vec![],
                format!("state upgraded to schema 4; no default rows moved; backup at {p}"),
            ),
            (
                vec![("a", moved_outcome())],
                format!("moved 1 default row to their default branch; backup at {p}"),
            ),
            (
                vec![("a", moved_outcome()), ("b", moved_outcome())],
                format!("moved 2 default rows to their default branch; backup at {p}"),
            ),
            (
                vec![("a", demoted_outcome("R"))],
                format!(
                    "state upgraded to schema 4; no default rows moved; demoted 1; backup at {p}; \
                     demoted a: R"
                ),
            ),
            (
                vec![("a", left_outcome("R")), ("b", left_outcome("R"))],
                format!(
                    "state upgraded to schema 4; no default rows moved; left 2 as they were; \
                     backup at {p}; left a: R; left b: R"
                ),
            ),
            (
                vec![("a", moved_outcome()), ("b", demoted_outcome("R"))],
                format!("moved 1 default row; demoted 1; backup at {p}; demoted b: R"),
            ),
            (
                vec![("a", moved_outcome()), ("b", left_outcome("R"))],
                format!("moved 1 default row; left 1 as it was; backup at {p}; left b: R"),
            ),
            (
                vec![("a", demoted_outcome("R")), ("b", left_outcome("R"))],
                format!(
                    "state upgraded to schema 4; no default rows moved; demoted 1; left 1 as it \
                     was; backup at {p}; demoted a: R; left b: R"
                ),
            ),
            (
                vec![
                    ("a", left_outcome("R")),
                    ("b", demoted_outcome("S")),
                    ("c", left_outcome("T")),
                ],
                format!(
                    "state upgraded to schema 4; no default rows moved; demoted 1; left 2 as \
                     they were; backup at {p}; left a: R; demoted b: S; left c: T"
                ),
            ),
        ];
        for (outcomes, expected) in cases {
            let report = synthetic_report(&f, backup.clone(), outcomes);
            assert_eq!(report.message(), expected, "{report:?}");
        }
        let locked = synthetic_report(
            &f,
            backup.clone(),
            vec![
                ("a", moved_outcome()),
                ("b", moved_outcome()),
                ("c", demoted_outcome("R")),
                ("d", moved_outcome()),
                ("e", left_outcome("R")),
            ],
        );
        let message = locked.message();
        assert!(
            message.starts_with(&format!(
                "moved 3 default rows; demoted 1; left 1 as it was; backup at {p}"
            )),
            "{message}"
        );
        assert!(message.ends_with("; demoted c: R; left e: R"), "{message}");
    }

    /// Review 26-01 MEDIUM: the wording `message()` adds has no parenthesis,
    /// and a repository name, the backup path and a reason are copied
    /// verbatim, parentheses and all.
    #[test]
    fn message_keeps_user_names_and_paths_verbatim() {
        let f = Fixture::new("migration-message-verbatim");
        let backup = f.root.join("state (copy)").join("state.json.schema3.bak");
        let reason = "the default checkout was removed from baude";
        let report = synthetic_report(
            &f,
            backup.clone(),
            vec![("a (old)", demoted_outcome(reason))],
        );
        let message = report.message();
        assert_eq!(
            message,
            format!(
                "state upgraded to schema 4; no default rows moved; demoted 1; backup at {}; \
                 demoted a (old): {reason}",
                backup.display()
            )
        );
        let wording = message
            .replace("a (old)", "")
            .replace(&backup.display().to_string(), "")
            .replace(reason, "");
        assert!(
            !wording.contains('(') && !wording.contains(')'),
            "{wording}"
        );
    }

    /// Left repositories are named in `(first_seen_order, key)` order, not by
    /// name or by their place in the file, so two runs give one text.
    #[test]
    fn message_order_follows_first_seen_order() {
        let f = Fixture::new("migration-message-order");
        let work = f.subdir("work");
        let mut state = RepositoryState::default();
        for name in ["charlie", "alpha", "bravo"] {
            admit(&mut state, &init_with_unfetched_remote(&work, name));
        }
        // The file lists them last-admitted first.
        state.repositories.reverse();
        let config = f.subdir("config");
        let path = config.join(crate::workspace::active().state_file("state"));

        let mut messages = Vec::new();
        for _ in 0..2 {
            testing::write_schema3_state(&path, &state);
            let report = migrate_default_rows(&load_source(&config)).expect("migrates");
            persist::release_state_lock_for_test(&path);
            assert_eq!(testing::raw_schema_version(&path), 4);
            messages.push(report.message());
        }
        let message = &messages[0];
        let at = |name: &str| {
            message
                .find(&format!("; left {name}: "))
                .unwrap_or_else(|| panic!("{name} is named: {message}"))
        };
        assert!(at("charlie") < at("alpha"), "{message}");
        assert!(at("alpha") < at("bravo"), "{message}");
        assert_eq!(messages[0], messages[1]);
    }

    /// PIN-05 carried: the TUI and the daemon saved different rows for one
    /// clone; migrated separately they describe the same default.
    #[test]
    fn parity_tui_and_daemon_shaped_files_migrate_to_the_same_default() {
        let f = Fixture::new("migration-parity");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        // Not `feature`: Git refuses `feature/kept` beside a `feature` branch.
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "topic"]);
        let kept = add_worktree(
            &repo.clone,
            &testing::managed_worktree_dir("feature-kept"),
            &["-b", "feature/kept"],
            None,
        );
        let mut daemon = RepositoryState::default();
        let (repository, _) = admit(&mut daemon, &repo);
        let mut tui = daemon.clone();
        push_row(
            &mut tui,
            repository,
            CheckoutRole::ManagedBranch,
            true,
            &kept,
            Some("feature/kept"),
        );
        testing::drift_like_v2(&mut tui);
        testing::drift_like_v2(&mut daemon);

        let describe = |dir: &str, state: &RepositoryState| {
            let migrated = migrate_v2(&f, dir, state);
            let description = default_row::describe_default(
                &migrated.report.state,
                repository,
                outcome_of(&migrated.report, repository).row(),
            )
            .expect("the default is described");
            (description.state, description.path, description.branch)
        };
        let from_tui = describe("config-tui", &tui);
        let from_daemon = describe("config-daemon", &daemon);
        assert_eq!(from_tui, from_daemon);
        assert_eq!(from_tui.0, DefaultState::NotCreated);
    }

    // ---- plan 25-06: a stop or a kill at any step relaunches to the same end ----

    /// One v2 state written to two state roots over the same clone:
    /// `reference`, migrated with no stop, and `crashed`, stopped and rerun.
    struct CrashPair {
        reference_config: PathBuf,
        reference_path: PathBuf,
        config: PathBuf,
        path: PathBuf,
        /// The v2 bytes both roots start from.
        original: Vec<u8>,
    }

    impl CrashPair {
        fn new(f: &Fixture, label: &str, state: &RepositoryState) -> Self {
            let (reference_config, reference_path, reference_bytes) =
                v2_file(f, &format!("reference-{label}"), state);
            let (config, path, original) = v2_file(f, &format!("crashed-{label}"), state);
            assert_eq!(reference_bytes, original);
            Self {
                reference_config,
                reference_path,
                config,
                path,
                original,
            }
        }

        /// Migrate the reference root with no stop and release its lock.
        fn reference(&self) -> MigrationReport {
            let report = migrate_default_rows(&load_source(&self.reference_config))
                .expect("the uninterrupted run migrates");
            persist::release_state_lock_for_test(&self.reference_path);
            report
        }

        fn backup(&self) -> PathBuf {
            persist::backup_path_for(&self.path)
        }

        /// The crashed root after its rerun: byte-equal to the reference,
        /// the backup the v2 bytes, and no temp of any writer left in
        /// either root.
        fn assert_matches_reference(&self) {
            assert_eq!(
                String::from_utf8(std::fs::read(&self.path).unwrap()).unwrap(),
                String::from_utf8(std::fs::read(&self.reference_path).unwrap()).unwrap(),
                "the rerun's file is byte-equal to the uninterrupted run's"
            );
            assert_eq!(testing::raw_schema_version(&self.path), 4);
            assert_eq!(
                std::fs::read(self.backup()).unwrap(),
                self.original,
                "the backup is the v2 bytes"
            );
            assert_no_temps(&self.config);
            assert_no_temps(&self.reference_config);
        }
    }

    /// No `.schema3.bak.tmp-`, `.schema4.tmp-` or ordinary `.tmp-` entry.
    fn assert_no_temps(config: &Path) {
        let names = entries(config);
        assert!(
            names.iter().all(|name| !name.contains(".tmp-")),
            "a temp was left behind: {names:?}"
        );
    }

    /// The case (a) shape over a real clone: the main checkout's
    /// `PrimaryDefault` row followed a switch to a feature branch.
    fn followed_main(f: &Fixture) -> (DefaultRowRepo, RepositoryState) {
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let (mut state, _) = admitted_state(&repo);
        testing::git_in(
            &repo.clone,
            &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
        );
        testing::drift_like_v2(&mut state);
        (repo, state)
    }

    /// MIGR-02 tracer: a stop right after the backup is published, before any
    /// transition, costs nothing. The file is still the v2 bytes, the next
    /// load is still a schema 3 load, and the rerun keeps the backup and ends
    /// byte-equal to an uninterrupted run over the same clone.
    #[test]
    fn crash_after_backup_then_relaunch_matches_an_uninterrupted_run() {
        let f = Fixture::new("migration-crash-after-backup");
        let (repo, state) = followed_main(&f);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let pair = CrashPair::new(&f, "after-backup", &state);
        let reference = pair.reference();

        let stopped = {
            let _stop = stop_migration_for_test(MigrationStep::AfterBackup, StopAction::Interrupt);
            migrate_default_rows(&load_source(&pair.config))
        };
        let error = match stopped {
            Ok(report) => panic!(
                "the stop at AfterBackup did not stop the migration; it completed: {}",
                report.message()
            ),
            Err(error) => error,
        };
        assert!(
            matches!(
                error,
                MigrationError::Interrupted(MigrationStep::AfterBackup)
            ),
            "{error:?}"
        );
        assert!(error.still_schema3());
        assert_eq!(
            std::fs::read(&pair.path).unwrap(),
            pair.original,
            "the stop left the v2 bytes"
        );
        assert_eq!(std::fs::read(pair.backup()).unwrap(), pair.original);

        let report = migrate_default_rows(&load_source(&pair.config))
            .expect("the relaunch's migration completes");
        persist::release_state_lock_for_test(&pair.path);

        assert!(!report.backup_written, "the first backup is kept");
        pair.assert_matches_reference();
        assert_eq!(
            report.state.checkouts.len(),
            reference.state.checkouts.len()
        );
        assert_eq!(report.moved(), reference.moved());
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// The case (b) shape: the baude-made linked default followed a switch
    /// to a milestone branch while the main checkout went back to `main`, so
    /// the migration both demotes and promotes a row.
    fn followed_linked_default(f: &Fixture) -> (DefaultRowRepo, RepositoryState) {
        let (repo, mut state, _, _, _, linked) = baude_made_default(f);
        testing::git_in(&linked, &["switch", "-q", "-c", "gsd/v2.3-milestone-close"]);
        testing::git_in(&repo.clone, &["switch", "-q", "main"]);
        testing::drift_like_v2(&mut state);
        (repo, state)
    }

    /// One in-process stop: a test stop, a backup fault or a write failure.
    enum Stop {
        Step(MigrationStep),
        Backup(persist::BackupFault),
        Write(persist::AtomicFailure),
    }

    /// Every in-process stop, each on a fresh pair of roots over the case
    /// (b) shape, leaves the v2 bytes, and the rerun with no stop ends
    /// byte-equal to the uninterrupted run with the v2 backup and no temp of
    /// any writer left.
    ///
    /// The `StopAfterLink` case first relaunches once with a stop right
    /// after the backup step, which takes the Kept path, and requires that
    /// step alone to leave no backup temp (review L124@fdd35d1). Without that
    /// relaunch the full rerun's post-commit `sweep_migration_leftovers`
    /// would remove the temp too and hide a Kept path that skipped its own
    /// sweep. Every case runs even when one fails, so a regression names
    /// each case it breaks.
    #[test]
    fn crash_at_every_step_then_relaunch_matches_an_uninterrupted_run() {
        use persist::{AtomicFailure, BackupFault};
        let f = Fixture::new("migration-crash-every-step");
        let (repo, state) = followed_linked_default(&f);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        // Each case and whether its stop came after the backup was published.
        let cases = [
            (
                "after-transitions",
                Stop::Step(MigrationStep::AfterTransitions),
                true,
            ),
            (
                "backup-stop-after-temp",
                Stop::Backup(BackupFault::StopAfterTemp),
                false,
            ),
            (
                "backup-torn-temp",
                Stop::Backup(BackupFault::TornTemp),
                false,
            ),
            (
                "backup-stop-after-link",
                Stop::Backup(BackupFault::StopAfterLink),
                true,
            ),
            ("write", Stop::Write(AtomicFailure::Write), true),
            ("sync", Stop::Write(AtomicFailure::Sync), true),
            ("rename", Stop::Write(AtomicFailure::Rename), true),
        ];
        let absent = |path: &Path| {
            matches!(std::fs::symlink_metadata(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        };

        let mut failed = Vec::new();
        for (label, stop, published) in cases {
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let pair = CrashPair::new(&f, label, &state);
                let reference = pair.reference();
                let source = load_source(&pair.config);
                let stopped = match &stop {
                    Stop::Step(step) => {
                        let _stop = stop_migration_for_test(*step, StopAction::Interrupt);
                        migrate_default_rows(&source)
                    }
                    Stop::Backup(fault) => {
                        let _fault = persist::fault_backups_for_test(fault.clone());
                        migrate_default_rows(&source)
                    }
                    Stop::Write(failure) => migrate_default_rows_for_test(&source, Some(*failure)),
                };
                let error = match stopped {
                    Ok(report) => {
                        panic!("{label}: the stop did not stop: {}", report.message())
                    }
                    Err(error) => error,
                };
                assert!(error.still_schema3(), "{label}: {error:?}");
                assert_eq!(
                    std::fs::read(&pair.path).unwrap(),
                    pair.original,
                    "{label}: the stop left the v2 bytes"
                );
                assert_eq!(
                    !absent(&pair.backup()),
                    published,
                    "{label}: the backup name holds an entry only once it is published whole"
                );
                if published {
                    assert_eq!(std::fs::read(pair.backup()).unwrap(), pair.original);
                }

                if matches!(stop, Stop::Backup(BackupFault::StopAfterLink)) {
                    let error = {
                        let _stop = stop_migration_for_test(
                            MigrationStep::AfterBackup,
                            StopAction::Interrupt,
                        );
                        migrate_default_rows(&load_source(&pair.config)).unwrap_err()
                    };
                    assert!(
                        matches!(
                            error,
                            MigrationError::Interrupted(MigrationStep::AfterBackup)
                        ),
                        "{label}: {error:?}"
                    );
                    assert_no_temps(&pair.config);
                }

                let report = migrate_default_rows(&load_source(&pair.config))
                    .unwrap_or_else(|error| panic!("{label}: the rerun migrates: {error}"));
                persist::release_state_lock_for_test(&pair.path);

                pair.assert_matches_reference();
                assert_eq!(
                    report.backup_written, !published,
                    "{label}: a published backup is kept, an unpublished one is written"
                );
                assert_eq!(
                    report.state.checkouts.len(),
                    reference.state.checkouts.len(),
                    "{label}"
                );
                assert_eq!(report.moved(), 1, "{label}: {}", report.message());
                assert_eq!(
                    testing::worktree_porcelain(&repo.clone),
                    porcelain,
                    "{label}"
                );
                assert_eq!(testing::branch_heads(&repo.clone), heads, "{label}");
            }));
            if run.is_err() {
                failed.push(label);
            }
        }
        assert!(
            failed.is_empty(),
            "cases that did not relaunch to the reference: {failed:?}"
        );
    }

    /// Review L133@82942f6: a stop after an adoption was computed, then a
    /// rerun, adopts the same unrowed worktree exactly once, with the same
    /// key and both counters equal to the uninterrupted run's, because each
    /// rerun starts from the schema 3 file and its counters.
    #[test]
    fn crash_after_transitions_with_an_adoption_replays_to_the_same_keys() {
        let f = Fixture::new("migration-crash-adoption");
        let repo = testing::default_row_clone(&f.subdir("repo"));
        let mut state = RepositoryState::default();
        let (repository, _) = admit(&mut state, &repo);
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        // A worktree the user made holds main and has no row.
        let user = add_worktree(&repo.clone, &repo.root.join("wt-main"), &[], Some("main"));
        testing::drift_like_v2(&mut state);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let heads = testing::branch_heads(&repo.clone);
        let at_user = |state: &RepositoryState| -> Vec<CheckoutKey> {
            state
                .checkouts
                .iter()
                .filter(|row| row.observed_path.to_path_buf() == user)
                .map(|row| row.key)
                .collect()
        };
        assert!(at_user(&state).is_empty(), "the user worktree has no row");
        let pair = CrashPair::new(&f, "adoption", &state);
        let reference = pair.reference();
        let adopted = at_user(&reference.state);
        assert_eq!(adopted.len(), 1, "the reference adopts the worktree once");
        assert_eq!(
            outcome_of(&reference, repository),
            &RepositoryMigration::Moved(DefaultRow::Checkout(adopted[0])),
            "the adopted worktree is the default"
        );

        let error = {
            let _stop =
                stop_migration_for_test(MigrationStep::AfterTransitions, StopAction::Interrupt);
            migrate_default_rows(&load_source(&pair.config)).unwrap_err()
        };
        assert!(
            matches!(
                error,
                MigrationError::Interrupted(MigrationStep::AfterTransitions)
            ),
            "{error:?}"
        );
        assert_eq!(std::fs::read(&pair.path).unwrap(), pair.original);
        let report = migrate_default_rows(&load_source(&pair.config)).expect("the rerun migrates");
        persist::release_state_lock_for_test(&pair.path);

        assert_eq!(
            at_user(&report.state),
            adopted,
            "the same key, adopted once"
        );
        assert_eq!(
            report.state.checkouts.len(),
            reference.state.checkouts.len()
        );
        assert_eq!(
            report.state.next_checkout_key,
            reference.state.next_checkout_key
        );
        assert_eq!(
            report.state.next_first_seen_order,
            reference.state.next_first_seen_order
        );
        assert_eq!(
            report.state.next_checkout_key,
            state.next_checkout_key + 1,
            "one key was allocated, for the one adoption"
        );
        pair.assert_matches_reference();
        assert_eq!(
            testing::worktree_porcelain(&repo.clone),
            porcelain,
            "no worktree was created"
        );
        assert_eq!(testing::branch_heads(&repo.clone), heads);
    }

    /// A write that fails after the rename, at the directory sync, is a
    /// degraded success: the file is the full schema 4 result, the next load
    /// is `Current`, and nothing is migrated a second time.
    #[test]
    fn crash_after_rename_is_a_degraded_success_and_is_not_rerun() {
        let f = Fixture::new("migration-crash-after-rename");
        let (_repo, state) = followed_linked_default(&f);
        let pair = CrashPair::new(&f, "directory-sync", &state);
        pair.reference();

        let report = migrate_default_rows_for_test(
            &load_source(&pair.config),
            Some(persist::AtomicFailure::DirectorySync),
        )
        .expect("a failure after the rename is a degraded success");
        assert!(report.degraded.is_some(), "{report:?}");
        assert!(report.backup_written);
        persist::release_state_lock_for_test(&pair.path);

        pair.assert_matches_reference();
        let loaded = persist::load_for_workspace_strict_at(
            &pair.config,
            "state",
            crate::workspace::active(),
            |_| unreachable!(),
        )
        .expect("the relaunch loads");
        assert!(
            matches!(loaded, LoadOutcome::Current(_)),
            "nothing is migrated again: {loaded:?}"
        );
        persist::release_state_lock_for_test(&pair.path);
        pair.assert_matches_reference();
    }

    /// Each entry of `dir` but the workspace lock, with its size and
    /// modified time.
    fn listing(dir: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
        entries(dir)
            .into_iter()
            .filter(|name| !name.ends_with(".lock"))
            .map(|name| {
                let metadata = std::fs::symlink_metadata(dir.join(&name)).unwrap();
                (name, metadata.len(), metadata.modified().unwrap())
            })
            .collect()
    }

    /// A relaunch after a successful migration writes nothing: no backup, no
    /// transition, no write. Only the workspace lock, which every load
    /// stamps with its pid, may change.
    #[test]
    fn relaunch_after_success_writes_nothing() {
        let f = Fixture::new("migration-relaunch-after-success");
        let (_repo, state) = followed_main(&f);
        let (config, path, original) = v2_file(&f, "config", &state);
        migrate_default_rows(&load_source(&config)).expect("the migration completes");
        persist::release_state_lock_for_test(&path);
        let before = listing(&config);
        let backup = persist::backup_path_for(&path);
        assert_eq!(std::fs::read(&backup).unwrap(), original);
        assert!(
            before.iter().any(|(name, ..)| backup.ends_with(name)),
            "{before:?}"
        );

        let loaded = persist::load_for_workspace_strict_at(
            &config,
            "state",
            crate::workspace::active(),
            |_| unreachable!(),
        )
        .expect("the relaunch loads");
        persist::release_state_lock_for_test(&path);

        assert!(matches!(loaded, LoadOutcome::Current(_)), "{loaded:?}");
        assert_eq!(listing(&config), before);
        assert_eq!(std::fs::read(&backup).unwrap(), original);
    }

    /// D-KEEP: after a downgrade, which copies the backup over the state
    /// file, and a v2-style change to that file, a re-upgrade keeps the first
    /// backup byte for byte and migrates the changed file.
    #[test]
    fn downgrade_and_reupgrade_keeps_the_first_backup() {
        let f = Fixture::new("migration-downgrade");
        let (repo, state) = followed_main(&f);
        let (config, path, original) = v2_file(&f, "config", &state);
        let first = migrate_default_rows(&load_source(&config)).expect("the first upgrade");
        persist::release_state_lock_for_test(&path);
        assert!(first.backup_written);
        let backup = persist::backup_path_for(&path);
        let first_backup = std::fs::read(&backup).unwrap();
        assert_eq!(first_backup, original);

        // The downgrade steps: copy the backup over the state file.
        std::fs::copy(&backup, &path).unwrap();
        // v2 runs on and follows a switch.
        testing::git_in(&repo.clone, &["switch", "-q", "-c", "topic"]);
        let mut downgraded: StateFile = serde_json::from_slice(&std::fs::read(&path).unwrap())
            .expect("the downgraded file parses");
        testing::drift_like_v2(&mut downgraded.state);
        let changed = testing::write_schema3_state(&path, &downgraded.state);
        assert_ne!(changed, first_backup, "v2 changed the file");

        let report = migrate_default_rows(&load_source(&config)).expect("the re-upgrade");
        persist::release_state_lock_for_test(&path);

        assert!(!report.backup_written, "the first backup is kept");
        assert_eq!(
            std::fs::read(&backup).unwrap(),
            first_backup,
            "the first backup is byte for byte unchanged"
        );
        assert_eq!(testing::raw_schema_version(&path), 4);
        let main = report
            .state
            .checkouts
            .iter()
            .find(|row| row.observed_path.to_path_buf() == repo.clone)
            .expect("the main row");
        assert_eq!(main.role, CheckoutRole::Main);
        assert_eq!(main.observed_branch.as_deref(), Some("refs/heads/topic"));
        assert_eq!(
            report.repositories[0].outcome,
            RepositoryMigration::Moved(DefaultRow::NotCreated {
                branch: "main".into()
            })
        );
    }

    // ---- the re-executed child for the cross-process tests ----

    /// The child entry's own marker variables. It reads these and nothing
    /// else from its environment.
    const CHILD_MODE: &str = "BAUDE_MIGRATION_CHILD_MODE";
    const CHILD_ROOT: &str = "BAUDE_MIGRATION_CHILD_ROOT";
    const CHILD_CONFIG: &str = "BAUDE_MIGRATION_CHILD_CONFIG";
    const CHILD_WORKSPACE: &str = "BAUDE_MIGRATION_CHILD_WORKSPACE";
    const CHILD_READY: &str = "BAUDE_MIGRATION_CHILD_READY";
    const CHILD_TEST: &str = "migration::tests::crash_child_parks_at_a_step";

    /// This test binary re-executed for [`CHILD_TEST`] in `mode`, over the
    /// parent fixture's root and the state root at `config`, with its output
    /// in files under the fixture root, outside every config directory.
    fn child_command(
        f: &Fixture,
        mode: &str,
        config: &Path,
        ready: &Path,
    ) -> std::process::Command {
        let logs = f.subdir("child-logs");
        let stem = ready
            .file_name()
            .expect("the ready file has a name")
            .to_string_lossy()
            .into_owned();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
            .env(CHILD_MODE, mode)
            .env(CHILD_ROOT, &f.root)
            .env(CHILD_CONFIG, config)
            .env(CHILD_WORKSPACE, &crate::workspace::active().name)
            .env(CHILD_READY, ready)
            .env("BAUDE_TEST_FIXTURE_ROOT", &f.root)
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(logs.join(format!("{stem}.stdout"))).unwrap())
            .stderr(std::fs::File::create(logs.join(format!("{stem}.stderr"))).unwrap());
        command
    }

    /// The child's captured stdout and stderr, for a failure message.
    fn child_output(f: &Fixture, ready: &Path) -> String {
        let logs = f.root.join("child-logs");
        let stem = ready.file_name().unwrap().to_string_lossy().into_owned();
        let read = |suffix: &str| {
            std::fs::read_to_string(logs.join(format!("{stem}.{suffix}"))).unwrap_or_default()
        };
        format!(
            "--- stdout ---\n{}\n--- stderr ---\n{}",
            read("stdout"),
            read("stderr")
        )
    }

    /// The child entry. With [`CHILD_MODE`] absent it returns at once, so
    /// the ordinary suite passes it as a no-op.
    #[test]
    fn crash_child_parks_at_a_step() {
        let Some(mode) = std::env::var_os(CHILD_MODE) else {
            return;
        };
        let marker = |name: &str| {
            PathBuf::from(
                std::env::var_os(name).unwrap_or_else(|| panic!("the parent sets {name}")),
            )
        };
        let root = marker(CHILD_ROOT);
        let config = marker(CHILD_CONFIG);
        let ready = marker(CHILD_READY);
        let workspace = std::env::var(CHILD_WORKSPACE)
            .unwrap_or_else(|_| panic!("the parent sets {CHILD_WORKSPACE}"));
        let _redirect = testing::TestRedirect::new(&root);
        let _identity = crate::workspace::override_for_test(
            &persist::Config {
                workspace: Some(workspace),
                ..persist::Config::default()
            },
            None,
        );
        let load = || {
            persist::load_for_workspace_strict_at(
                &config,
                "state",
                crate::workspace::active(),
                |_| unreachable!(),
            )
        };
        match mode.to_str() {
            Some("load") => {
                let seen = match load() {
                    Err(persist::LoadError::Locked {
                        holder: Some(holder),
                        ..
                    }) => format!("locked by {holder}"),
                    other => format!("not refused: {other:?}"),
                };
                std::fs::write(&ready, seen).expect("write the load result");
            }
            Some(park) => {
                let source = match load() {
                    Ok(LoadOutcome::NeedsDefaultMigration(source)) => source,
                    other => panic!("the child expected a schema 3 load, got {other:?}"),
                };
                let collide = park.starts_with("collision-");
                let _collision = collide.then(persist::collide_first_temp_for_test);
                let ready = ready.clone();
                let _stop;
                let _save;
                let _backup;
                match park.trim_start_matches("collision-") {
                    "after-transitions" if !collide => {
                        _stop = stop_migration_for_test(
                            MigrationStep::AfterTransitions,
                            StopAction::Park { ready },
                        );
                    }
                    "after-temp-sync" => {
                        _save =
                            persist::park_save_for_test(persist::SavePark::AfterTempSync, ready);
                    }
                    "after-rename" => {
                        _save = persist::park_save_for_test(persist::SavePark::AfterRename, ready);
                    }
                    "backup-mid-temp" if !collide => {
                        _backup =
                            persist::park_backup_for_test(persist::BackupPark::MidTempWrite, ready);
                    }
                    _ => panic!("unknown child park {park:?}"),
                }
                let result = migrate_default_rows(&source);
                panic!("the child returned from {park} instead of parking: {result:?}");
            }
            None => panic!("the child mode is not UTF-8"),
        }
    }

    /// Re-execute the child at `park` over the state root at `config`, wait
    /// for it to park, bounded at 30 s, then SIGKILL it. Returns its pid,
    /// which names every temp it created. A killed child prints no test
    /// summary, so this asserts the kill itself: signal 9, never an exit.
    fn kill_child_parked_at(f: &Fixture, park: &str, config: &Path) -> u32 {
        use std::os::unix::process::ExitStatusExt;
        let ready = f.root.join(format!("ready-{park}"));
        let mut child = child_command(f, park, config, &ready)
            .spawn()
            .expect("re-exec the test binary");
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !ready.exists() {
            if let Some(status) = child.try_wait().expect("poll the child") {
                panic!(
                    "the child exited at {park} before it parked: {status:?}\n{}",
                    child_output(f, &ready)
                );
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "the child never parked at {park} within 30 s\n{}",
                    child_output(f, &ready)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child.kill().expect("SIGKILL the parked child");
        let status = child.wait().expect("reap the killed child");
        assert_eq!(
            status.signal(),
            Some(9),
            "the child at {park} must die by SIGKILL, not exit: {status:?}\n{}",
            child_output(f, &ready)
        );
        assert_eq!(status.code(), None, "{status:?}");
        pid
    }

    /// Every entry of `config` whose name starts with `.<state file>.<kind>`.
    fn hidden_entries(config: &Path, path: &Path, kind: &str) -> Vec<String> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let prefix = format!(".{name}.{kind}");
        entries(config)
            .into_iter()
            .filter(|entry| entry.starts_with(&prefix))
            .collect()
    }

    /// The leak scanner over `config` and the managed worktree base.
    fn scan(config: &Path) -> crate::worktree_scan::ScanReport {
        crate::worktree_scan::scan_at(&crate::worktree_scan::ScanRoots {
            worktrees_base: crate::git::worktrees_base(),
            config_dir: config.to_path_buf(),
        })
        .expect("the scan runs")
    }

    /// A scan of a crashed root before its relaunch: the migration's own
    /// leftover keeps the inventory incomplete, so nothing is cleared on its
    /// account.
    fn assert_fail_closed(config: &Path) {
        let report = scan(config);
        assert!(
            !report.state_inventory.complete,
            "a migration leftover keeps the inventory incomplete: {:?}",
            report.state_inventory
        );
        assert!(
            report.candidates.iter().all(|found| !matches!(
                found.verdict,
                crate::worktree_scan::Verdict::Removable { .. }
            )),
            "{:?}",
            report.candidates
        );
    }

    /// After the relaunch the crashed root scans exactly as the reference
    /// root does: complete, over the same file names.
    fn assert_scans_as_reference(pair: &CrashPair) {
        let crashed = scan(&pair.config).state_inventory;
        let reference = scan(&pair.reference_config).state_inventory;
        assert!(reference.complete, "{reference:?}");
        assert_eq!(crashed.complete, reference.complete, "{crashed:?}");
        assert_eq!(crashed.files_checked, reference.files_checked);
    }

    /// A kill after every transition and before the write leaves the v2
    /// bytes and a complete backup; the parent's relaunch, once the kill
    /// released the child's lock, migrates to the uninterrupted result.
    #[test]
    fn crash_killed_between_transitions_and_write_relaunches_to_the_same_result() {
        let f = Fixture::new("migration-kill-after-transitions");
        let (repo, state) = followed_linked_default(&f);
        let porcelain = testing::worktree_porcelain(&repo.clone);
        let pair = CrashPair::new(&f, "kill", &state);
        pair.reference();

        kill_child_parked_at(&f, "after-transitions", &pair.config);

        assert_eq!(std::fs::read(&pair.path).unwrap(), pair.original);
        assert_eq!(std::fs::read(pair.backup()).unwrap(), pair.original);
        assert!(hidden_entries(&pair.config, &pair.path, "schema4.tmp-").is_empty());
        let report = migrate_default_rows(&load_source(&pair.config))
            .expect("the relaunch's migration completes");
        persist::release_state_lock_for_test(&pair.path);
        assert!(!report.backup_written);
        pair.assert_matches_reference();
        assert_scans_as_reference(&pair);
        assert_eq!(testing::worktree_porcelain(&repo.clone), porcelain);
    }

    /// A kill inside the writer after its temp is synced and before the
    /// rename leaves the v2 file and an orphan holding the full result.
    ///
    /// The orphan is the migration's own temp, `.<state file>.schema4.tmp-`:
    /// only `save_migrated` makes such names, under the workspace lock. Until
    /// the next migration the scanner keeps it fail-closed, so nothing is
    /// pruned on its account; the relaunch's `save_migrated` removes it under
    /// the lock before writing, after which the root scans exactly as the
    /// uninterrupted run's does.
    #[test]
    fn crash_killed_inside_the_write_before_rename_relaunches_to_the_same_result() {
        let f = Fixture::new("migration-kill-after-temp-sync");
        let (_repo, state) = followed_linked_default(&f);
        let pair = CrashPair::new(&f, "kill", &state);
        pair.reference();
        let result = std::fs::read(&pair.reference_path).unwrap();

        let pid = kill_child_parked_at(&f, "after-temp-sync", &pair.config);

        assert_eq!(std::fs::read(&pair.path).unwrap(), pair.original);
        assert_eq!(std::fs::read(pair.backup()).unwrap(), pair.original);
        let orphans = hidden_entries(&pair.config, &pair.path, "schema4.tmp-");
        assert_eq!(orphans.len(), 1, "{orphans:?}");
        let name = pair
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            orphans[0].starts_with(&format!(".{name}.schema4.tmp-{pid}-")),
            "the orphan is the child's own temp: {orphans:?}"
        );
        assert_eq!(
            std::fs::read(pair.config.join(&orphans[0])).unwrap(),
            result,
            "the orphan holds the full schema 4 result"
        );
        assert_fail_closed(&pair.config);

        migrate_default_rows(&load_source(&pair.config))
            .expect("the relaunch's migration completes");
        persist::release_state_lock_for_test(&pair.path);
        pair.assert_matches_reference();
        assert_scans_as_reference(&pair);
    }

    /// A kill inside the writer after the rename and before the directory
    /// sync leaves the full result and no temp; the relaunch loads it as
    /// `Current`, migrates nothing and leaves the backup unchanged.
    #[test]
    fn crash_killed_after_rename_before_directory_sync_relaunches_as_current() {
        let f = Fixture::new("migration-kill-after-rename");
        let (_repo, state) = followed_linked_default(&f);
        let pair = CrashPair::new(&f, "kill", &state);
        pair.reference();

        kill_child_parked_at(&f, "after-rename", &pair.config);

        assert_eq!(testing::raw_schema_version(&pair.path), 4);
        pair.assert_matches_reference();
        let loaded = persist::load_for_workspace_strict_at(
            &pair.config,
            "state",
            crate::workspace::active(),
            |_| unreachable!(),
        )
        .expect("the relaunch loads");
        persist::release_state_lock_for_test(&pair.path);
        assert!(
            matches!(loaded, LoadOutcome::Current(_)),
            "nothing is migrated again: {loaded:?}"
        );
        pair.assert_matches_reference();
        assert_scans_as_reference(&pair);
    }

    /// Review L33@fdd35d1, plan 25-01's cycle 2 contract under a real kill:
    /// the backup name only ever appears whole. A kill mid temp write leaves
    /// no entry at the backup name, only the child's torn temp, and the
    /// parent's relaunch, with no fault and no manual step, sweeps it and
    /// writes the complete backup.
    #[test]
    fn crash_killed_mid_backup_temp_write_relaunches_unattended() {
        let f = Fixture::new("migration-kill-backup-mid-temp");
        let (_repo, state) = followed_linked_default(&f);
        let pair = CrashPair::new(&f, "kill", &state);
        pair.reference();

        let pid = kill_child_parked_at(&f, "backup-mid-temp", &pair.config);

        assert_eq!(std::fs::read(&pair.path).unwrap(), pair.original);
        assert!(
            matches!(std::fs::symlink_metadata(pair.backup()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound),
            "a kill mid temp write leaves no entry at the backup name"
        );
        let torn = hidden_entries(&pair.config, &pair.path, "schema3.bak.tmp-");
        assert_eq!(torn.len(), 1, "{torn:?}");
        let name = pair
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            torn[0].starts_with(&format!(".{name}.schema3.bak.tmp-{pid}-")),
            "{torn:?}"
        );
        let bytes = std::fs::read(pair.config.join(&torn[0])).unwrap();
        assert!(bytes.len() < pair.original.len(), "the temp is torn");
        assert_eq!(
            bytes,
            pair.original[..bytes.len()],
            "a prefix of the v2 bytes"
        );
        assert_fail_closed(&pair.config);

        let report = migrate_default_rows(&load_source(&pair.config))
            .expect("the relaunch migrates with no manual step");
        persist::release_state_lock_for_test(&pair.path);
        assert!(
            report.backup_written,
            "the relaunch writes the whole backup"
        );
        pair.assert_matches_reference();
        assert_scans_as_reference(&pair);
    }

    /// Review L125@fdd35d1, plan 25-01's cycle 2 contract under a real kill:
    /// every migration attempt's temp stays in the migration namespace. After
    /// a forced temp-name collision and a kill after the retry's temp sync,
    /// the only leftovers are the collision entry and the retry's orphan,
    /// both `.<state file>.schema4.tmp-`, and the relaunch sweeps both.
    #[test]
    fn crash_killed_after_a_temp_collision_leaves_only_migration_orphans() {
        let f = Fixture::new("migration-kill-collision");
        let (_repo, state) = followed_linked_default(&f);
        let pair = CrashPair::new(&f, "kill", &state);
        pair.reference();
        let result = std::fs::read(&pair.reference_path).unwrap();

        kill_child_parked_at(&f, "collision-after-temp-sync", &pair.config);

        assert_eq!(std::fs::read(&pair.path).unwrap(), pair.original);
        assert_eq!(std::fs::read(pair.backup()).unwrap(), pair.original);
        let orphans = hidden_entries(&pair.config, &pair.path, "schema4.tmp-");
        assert_eq!(orphans.len(), 2, "{orphans:?}");
        let mut contents: Vec<Vec<u8>> = orphans
            .iter()
            .map(|orphan| std::fs::read(pair.config.join(orphan)).unwrap())
            .collect();
        contents.sort();
        assert_eq!(
            contents,
            vec![Vec::new(), result],
            "the empty collision entry and the retry's full orphan"
        );
        assert!(
            hidden_entries(&pair.config, &pair.path, "tmp-").is_empty(),
            "no ordinary-namespace temp"
        );
        assert_fail_closed(&pair.config);

        migrate_default_rows(&load_source(&pair.config))
            .expect("the relaunch's migration completes");
        persist::release_state_lock_for_test(&pair.path);
        pair.assert_matches_reference();
        assert_scans_as_reference(&pair);
    }

    /// Review L122@2c4a1bd, plan 25-01's cycle 3 contract under a real kill:
    /// after a collision, the retry's rename and a kill before the directory
    /// sync, the collision entry survives a committed write, because
    /// `save_migrated`'s post-commit sweep never ran. Nothing migrates again,
    /// so the next locked load of the schema 4 file is its only cleanup: that
    /// load is `Current`, changes neither the state file nor the backup, and
    /// removes the entry, after which the root scans as the reference does.
    #[test]
    fn crash_killed_after_a_temp_collision_and_the_rename_relaunches_as_current_and_clean() {
        let f = Fixture::new("migration-kill-collision-rename");
        let (_repo, state) = followed_linked_default(&f);
        let pair = CrashPair::new(&f, "kill", &state);
        pair.reference();

        kill_child_parked_at(&f, "collision-after-rename", &pair.config);

        assert_eq!(testing::raw_schema_version(&pair.path), 4);
        let state_bytes = std::fs::read(&pair.path).unwrap();
        let backup_bytes = std::fs::read(pair.backup()).unwrap();
        assert_eq!(state_bytes, std::fs::read(&pair.reference_path).unwrap());
        assert_eq!(backup_bytes, pair.original);
        let leftovers = hidden_entries(&pair.config, &pair.path, "schema4.tmp-");
        assert_eq!(
            leftovers.len(),
            1,
            "only the collision entry: {leftovers:?}"
        );
        let collision = pair.config.join(&leftovers[0]);
        assert!(std::fs::read(&collision).unwrap().is_empty());
        assert!(hidden_entries(&pair.config, &pair.path, "tmp-").is_empty());
        assert!(hidden_entries(&pair.config, &pair.path, "schema3.bak.tmp-").is_empty());
        assert_fail_closed(&pair.config);

        let loaded = persist::load_for_workspace_strict_at(
            &pair.config,
            "state",
            crate::workspace::active(),
            |_| unreachable!(),
        )
        .expect("the relaunch loads");
        persist::release_state_lock_for_test(&pair.path);
        assert!(
            matches!(loaded, LoadOutcome::Current(_)),
            "nothing is migrated again: {loaded:?}"
        );
        assert_eq!(std::fs::read(&pair.path).unwrap(), state_bytes);
        assert_eq!(std::fs::read(pair.backup()).unwrap(), backup_bytes);
        assert!(
            matches!(std::fs::symlink_metadata(&collision),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound),
            "the locked load removed the collision entry"
        );
        assert_no_temps(&pair.config);
        assert_scans_as_reference(&pair);
    }

    /// MIGR-02 concurrency: while this process holds the workspace lock from
    /// a load, a second process loading the same file gets `Locked`, naming
    /// this process, so two migrations of one file never run at once.
    #[test]
    fn crash_two_loaders_of_one_workspace_cannot_both_migrate() {
        let f = Fixture::new("migration-two-loaders");
        let (_repo, state) = followed_main(&f);
        let (config, path, original) = v2_file(&f, "config", &state);
        let source = load_source(&config);
        let result = f.root.join("second-loader");

        let output = child_command(&f, "load", &config, &result)
            .status()
            .expect("re-exec the test binary");
        let log = child_output(&f, &result);
        assert!(output.success(), "the child failed\n{log}");
        assert!(log.contains("1 passed"), "the child must have run\n{log}");
        let seen = std::fs::read_to_string(&result)
            .unwrap_or_else(|error| panic!("the child wrote no load result: {error}\n{log}"));
        assert_eq!(
            seen,
            format!("locked by {}", std::process::id()),
            "the second loader is refused and names this process"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            original,
            "the child wrote nothing"
        );
        assert!(
            !persist::backup_path_for(&path).exists(),
            "the child backed up nothing"
        );

        let report = migrate_default_rows(&source).expect("the lock holder migrates");
        persist::release_state_lock_for_test(&path);
        assert!(report.backup_written);
        assert_eq!(testing::raw_schema_version(&path), 4);
    }
}
