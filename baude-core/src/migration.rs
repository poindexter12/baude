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
use crate::repository::{CheckoutRole, RepositoryKey, RepositoryState};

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
    /// The repository was left as it was.
    Left {
        row: Option<DefaultRow>,
        reason: String,
    },
}

impl RepositoryMigration {
    pub fn row(&self) -> Option<&DefaultRow> {
        match self {
            Self::Moved(row) | Self::Unchanged(row) => Some(row),
            Self::Left { row, .. } => row.as_ref(),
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

    /// The one announcement, in one of four forms, with `n` moved and `k`
    /// left:
    ///
    /// - `moved {n} default row{s} to their default branch; backup at {path}`
    ///   when nothing was left;
    /// - `moved {n} default row{s}, left {k} as it was|as they were; backup at
    ///   {path}` when rows were moved and left;
    /// - `state upgraded to schema 4; no default rows moved; backup at {path}`
    ///   when nothing moved and nothing was left;
    /// - `state upgraded to schema 4; no default rows moved, left {k} as it
    ///   was|as they were; backup at {path}` when rows were only left.
    ///
    /// Every form with `k > 0` then names each left repository as `; left
    /// {name}: {reason}`, in the report's `(first_seen_order, key)` order, so
    /// the text is the same on every run (D-ANNOUNCE, D-ZERO, D-LEFT).
    ///
    /// Both binaries show exactly this text: the TUI as its one status
    /// message and the daemon as its one log line. The left clauses are how
    /// a gather failure's reason reaches a status line at all, because the
    /// Phase 24 rule draws no default line for a repository whose facts
    /// could not be gathered. Reasons come only from public Display texts,
    /// never Git's stderr, and the text has no parentheses, because it can
    /// reach a commit or release note, where nested parentheses make
    /// release-please skip the commit.
    pub fn message(&self) -> String {
        let moved = self.moved();
        let left = self.left();
        let rows = if moved == 1 { "row" } else { "rows" };
        let as_they_were = if left == 1 {
            "as it was"
        } else {
            "as they were"
        };
        let head = match (moved, left) {
            (0, 0) => "state upgraded to schema 4; no default rows moved".to_owned(),
            (0, left) => {
                format!(
                    "state upgraded to schema 4; no default rows moved, left {left} {as_they_were}"
                )
            }
            (moved, 0) => format!("moved {moved} default {rows} to their default branch"),
            (moved, left) => format!("moved {moved} default {rows}, left {left} {as_they_were}"),
        };
        let mut message = format!("{head}; backup at {}", self.backup.display());
        for repository in &self.repositories {
            if let RepositoryMigration::Left { reason, .. } = &repository.outcome {
                message.push_str(&format!("; left {}: {reason}", repository.name));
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
}

impl MigrationError {
    /// True only when the file on disk is provably still the schema 3 file:
    /// a backup error, or a save error before replacement.
    pub fn still_schema3(&self) -> bool {
        match self {
            Self::Backup(_) | Self::Save { .. } => true,
            Self::Unconfirmed { .. } => false,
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
        }
    }
}

impl std::error::Error for MigrationError {}

/// Migrate `source`, which only the locked loader can build.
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
    if let Err(error) = default_row::record_reverified_rows(next, &results) {
        *next = snapshot;
        return left(error.to_string());
    }
    let moved = outcome
        .changes
        .iter()
        .any(|change| change.from == CheckoutRole::PrimaryDefault)
        && matches!(
            outcome.default_row,
            DefaultRow::Checkout(_) | DefaultRow::NotCreated { .. }
        );
    if moved {
        RepositoryMigration::Moved(outcome.default_row)
    } else {
        RepositoryMigration::Unchanged(outcome.default_row)
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::{self, LoadOutcome, StateFile};
    use crate::repository::{
        CheckoutKey, CheckoutLifecycle, CheckoutRole, PersistedPath, RepositoryHealth,
        RetainedSessionState, SavedCheckout, SavedRepository,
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
                "moved 1 default row, left 1 as it was; backup at {}; left clone: cannot \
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
}
