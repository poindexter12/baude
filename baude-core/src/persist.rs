use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::repository::{
    CheckoutHealth, CheckoutRole, PersistedPath, RepositoryHealth, RepositoryState,
    RetainedSessionState, SavedCheckout, SavedRepository, UnavailableCause, ValidationError,
    ValidationRow,
};

/// The schema baude 3.0 writes. Every v2.x loader refuses it before writing
/// anything, because each accepts only versions 1 to
/// [`LAST_V2_SCHEMA_VERSION`]. That refusal is how v2.8.1 "stops" on a
/// migrated file: it refuses the load, names the file and the version,
/// restores no session and refuses every save, and the process keeps running
/// (MIGR-04, D-OLDBIN).
pub const SCHEMA_VERSION: u32 = 4;

/// The schema every v2.x release writes and the newest one a v2.x loader
/// reads. A file at this version still has to run the default-row migration.
pub const LAST_V2_SCHEMA_VERSION: u32 = 3;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StateFile {
    pub schema_version: u32,
    pub state: RepositoryState,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SchemaV1StateFile {
    schema_version: u32,
    state: SchemaV1RepositoryState,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SchemaV1RepositoryState {
    next_repository_key: u64,
    next_checkout_key: u64,
    next_first_seen_order: u64,
    repositories: Vec<SavedRepository>,
    checkouts: Vec<SchemaV1SavedCheckout>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SchemaV1SavedCheckout {
    key: crate::repository::CheckoutKey,
    repository_key: crate::repository::RepositoryKey,
    role: CheckoutRole,
    managed_by_baude: bool,
    observed_path: PersistedPath,
    observed_branch: Option<String>,
    first_seen_order: u64,
    active_intent: bool,
    session: RetainedSessionState,
    health: CheckoutHealth,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SchemaV2StateFile {
    schema_version: u32,
    state: SchemaV2RepositoryState,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SchemaV2RepositoryState {
    next_repository_key: u64,
    next_checkout_key: u64,
    next_first_seen_order: u64,
    repositories: Vec<SavedRepository>,
    checkouts: Vec<SavedCheckout>,
}

impl SchemaV1StateFile {
    fn migrate(self) -> std::result::Result<StateFile, String> {
        if self.schema_version != 1 {
            return Err(format!("expected schema 1, got {}", self.schema_version));
        }
        let checkouts = self
            .state
            .checkouts
            .into_iter()
            .map(|checkout| {
                if let CheckoutHealth::Unavailable(UnavailableCause::TeardownPending {
                    agent_identity,
                    shell_identity,
                    agent_stopped,
                    shell_stopped,
                    ..
                }) = &checkout.health
                {
                    if (!agent_stopped && agent_identity.is_none())
                        || (!shell_stopped && shell_identity.is_none())
                    {
                        return Err(format!(
                            "checkout {} claims live teardown ownership without exact identity",
                            checkout.key.get()
                        ));
                    }
                }
                let lifecycle = crate::repository::CheckoutLifecycle::from_legacy(
                    checkout.active_intent,
                    &checkout.health,
                );
                Ok(SavedCheckout::new(
                    checkout.key,
                    checkout.repository_key,
                    checkout.role,
                    checkout.managed_by_baude,
                    checkout.observed_path,
                    checkout.observed_branch,
                    checkout.first_seen_order,
                    lifecycle,
                    checkout.session,
                ))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let state = RepositoryState {
            next_repository_key: self.state.next_repository_key,
            next_checkout_key: self.state.next_checkout_key,
            next_standalone_key: 1,
            next_first_seen_order: self.state.next_first_seen_order,
            repositories: self.state.repositories,
            checkouts,
            standalone_sessions: Vec::new(),
        };
        state.validate().map_err(|error| error.to_string())?;
        state
            .validate_lifecycle_views()
            .map_err(|error| error.to_string())?;
        Ok(StateFile {
            schema_version: LAST_V2_SCHEMA_VERSION,
            state,
        })
    }
}

impl SchemaV2StateFile {
    fn migrate(self) -> std::result::Result<StateFile, String> {
        if self.schema_version != 2 {
            return Err(format!("expected schema 2, got {}", self.schema_version));
        }
        let state = RepositoryState {
            next_repository_key: self.state.next_repository_key,
            next_checkout_key: self.state.next_checkout_key,
            next_standalone_key: 1,
            next_first_seen_order: self.state.next_first_seen_order,
            repositories: self.state.repositories,
            checkouts: self.state.checkouts,
            standalone_sessions: Vec::new(),
        };
        state.validate().map_err(|error| error.to_string())?;
        state
            .validate_lifecycle_views()
            .map_err(|error| error.to_string())?;
        Ok(StateFile {
            schema_version: LAST_V2_SCHEMA_VERSION,
            state,
        })
    }
}

/// What the scanner's non-locking reader, [`load_named_at`], found. It never
/// carries a [`Schema3Source`], so nothing read without the workspace lock
/// can start a migration (review L35@fdd35d1).
#[derive(Debug, Eq, PartialEq)]
pub enum NamedLoad {
    Missing,
    /// A schema 3 file no v3 load has migrated yet. Read-only.
    Unmigrated(StateFile),
    Current(StateFile),
}

#[derive(Debug, Eq, PartialEq)]
pub enum LoadOutcome {
    Missing,
    /// A schema 3 file, the format every v2.x release writes, read and
    /// validated under the workspace lock. The caller runs
    /// [`crate::migration::migrate_default_rows`] on it before anything can
    /// save (D-WHERE).
    NeedsDefaultMigration(Schema3Source),
    Current(StateFile),
}

/// A schema 3 state file as the locked loader read it: the parsed file, its
/// exact bytes, the path they came from and the primary state path the
/// migration writes.
///
/// Holding one proves the workspace lock is held: the fields are private,
/// there is no `Clone`, no `Default` and no constructor outside this module,
/// and the one constructor runs only in [`load_for_workspace_strict_at`]
/// after `hold_state_lock` succeeded for the state path. That is why the
/// scanner's non-locking reader returns a different, read-only type
/// (review L35@fdd35d1).
#[derive(Debug, Eq, PartialEq)]
pub struct Schema3Source {
    file: StateFile,
    bytes: Vec<u8>,
    source_path: PathBuf,
    state_path: PathBuf,
}

impl Schema3Source {
    /// Only [`load_for_workspace_strict_at`] calls this, with the lock held.
    fn locked(file: StateFile, bytes: Vec<u8>, source_path: PathBuf, state_path: PathBuf) -> Self {
        Self {
            file,
            bytes,
            source_path,
            state_path,
        }
    }

    /// The parsed and validated schema 3 file.
    pub fn file(&self) -> &StateFile {
        &self.file
    }

    /// The exact bytes the loader read, which become the backup.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The file the bytes were read from: the primary state file, or the
    /// legacy un-suffixed file when no primary file exists yet.
    pub fn source_path(&self) -> &std::path::Path {
        &self.source_path
    }

    /// The primary state file, the one the schema 4 write replaces.
    pub fn state_path(&self) -> &std::path::Path {
        &self.state_path
    }

    /// `<state file>.schema3.bak` beside the primary state file.
    pub fn backup_path(&self) -> PathBuf {
        backup_path_for(&self.state_path)
    }
}

/// `<file name>.schema3.bak` beside `state_path` (D-BACKUP). The backup is
/// always named after the primary state file, the one the schema 4 save
/// replaces, even when the schema 3 source was the legacy un-suffixed file.
pub fn backup_path_for(state_path: &std::path::Path) -> PathBuf {
    let name = state_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("state"))
        .to_string_lossy();
    state_path.with_file_name(format!("{name}.schema3.bak"))
}

/// What [`write_schema3_backup`] found or made at the backup name.
#[derive(Debug, Eq, PartialEq)]
pub enum BackupOutcome {
    /// This call published a new backup.
    Written(PathBuf),
    /// A usable schema 3 backup was already there and was kept untouched.
    Kept(PathBuf),
}

impl BackupOutcome {
    pub fn path(&self) -> &std::path::Path {
        match self {
            Self::Written(path) | Self::Kept(path) => path,
        }
    }

    pub fn written(&self) -> bool {
        matches!(self, Self::Written(_))
    }
}

/// Why no usable schema 3 backup could be secured. `path` is always the
/// backup path.
#[derive(Debug)]
pub struct BackupError {
    pub path: PathBuf,
    pub kind: BackupErrorKind,
}

#[derive(Debug)]
pub enum BackupErrorKind {
    /// Something other than a usable schema 3 file sits at the backup name.
    Unusable(String),
    /// The filesystem offers neither hard links nor an exclusive rename.
    /// `copy_from` is the file the loader read, never a primary state file
    /// that does not exist yet.
    NoAtomicPublish {
        copy_from: PathBuf,
    },
    Io(std::io::Error),
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = self.path.display();
        match &self.kind {
            BackupErrorKind::Unusable(reason) => write!(
                f,
                "the schema 3 backup {path} is not usable: {reason}; move it aside, then restart"
            ),
            BackupErrorKind::NoAtomicPublish { copy_from } => write!(
                f,
                "cannot create the schema 3 backup {path} safely: this filesystem supports \
                 neither hard links nor an exclusive rename; copy {} to {path} yourself, then \
                 restart",
                copy_from.display()
            ),
            BackupErrorKind::Io(error) => {
                write!(f, "cannot write the schema 3 backup {path}: {error}")
            }
        }
    }
}

impl std::error::Error for BackupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            BackupErrorKind::Io(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum LoadError {
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Another process owns this workspace's state file. Distinct from
    /// [`Self::Read`] because nothing is wrong with the file — the answer is
    /// "quit the other baude", not "repair the state".
    Locked {
        path: PathBuf,
        holder: Option<u32>,
    },
    Malformed {
        path: PathBuf,
        cause: String,
    },
    UnsupportedVersion {
        path: PathBuf,
        version: u64,
    },
    InvalidState {
        path: PathBuf,
        cause: String,
    },
    Persist {
        path: PathBuf,
        cause: String,
    },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, source } => write!(f, "read {}: {source}", path.display()),
            Self::Locked { path, holder } => match holder {
                Some(pid) => write!(
                    f,
                    "another baude (pid {pid}) already owns this workspace; its lock is {}",
                    path.display()
                ),
                None => write!(
                    f,
                    "another baude already owns this workspace; its lock is {}",
                    path.display()
                ),
            },
            Self::Malformed { path, cause } => {
                write!(f, "malformed state {}: {cause}", path.display())
            }
            Self::UnsupportedVersion { path, version } => {
                write!(
                    f,
                    "unsupported state schema version {version} in {}",
                    path.display()
                )
            }
            Self::InvalidState { path, cause } => {
                write!(f, "invalid state {}: {cause}", path.display())
            }
            Self::Persist { path, cause } => {
                write!(f, "persist migrated state {}: {cause}", path.display())
            }
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AtomicFailure {
    Write,
    Sync,
    Rename,
    DirectorySync,
    /// Refuse the write the way validation refuses one contradictory row,
    /// so callers can exercise a save failure that names a single checkout
    /// or standalone rather than the whole file (BL-07).
    RefusedRow(ValidationRow),
}

#[derive(Debug)]
pub struct SaveError {
    replacement_committed: bool,
    source: anyhow::Error,
}

impl SaveError {
    fn not_committed(source: impl Into<anyhow::Error>) -> Self {
        Self {
            replacement_committed: false,
            source: source.into(),
        }
    }

    pub fn before_replacement(source: impl Into<anyhow::Error>) -> Self {
        Self::not_committed(source)
    }

    pub fn after_replacement(source: impl Into<anyhow::Error>) -> Self {
        Self {
            replacement_committed: true,
            source: source.into(),
        }
    }

    pub fn replacement_committed(&self) -> bool {
        self.replacement_committed
    }

    /// The validation this save refused on, when it refused on one at all.
    ///
    /// Restore's Phase A reads it to find the one row a contradiction names,
    /// so a refusal costs that row instead of every restored session (#92,
    /// BL-07). An I/O failure names no validation and yields `None`.
    pub fn validation(&self) -> Option<&ValidationError> {
        self.source.downcast_ref::<ValidationError>()
    }
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.source.fmt(f)
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.source()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LegacyReconciliation {
    Available {
        common_dir: PersistedPath,
        main_worktree: PersistedPath,
        checkout_path: PersistedPath,
        observed_branch: Option<String>,
        checkout_role: CheckoutRole,
        managed_by_baude: bool,
    },
    Unavailable {
        repository_cause: UnavailableCause,
        checkout_cause: UnavailableCause,
    },
}

impl StateFile {
    pub fn new(state: RepositoryState) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            state,
        }
    }
}

/// Isolated-root seam used by persistence tests and explicit state owners.
pub fn save_current_at(root: &std::path::Path, file: &str, state: &StateFile) -> Result<()> {
    save_current_at_status(root, file, state).map_err(anyhow::Error::new)
}

pub fn save_current_at_status(
    root: &std::path::Path,
    file: &str,
    state: &StateFile,
) -> std::result::Result<(), SaveError> {
    atomic_save_current(root, file, state, None, None, "")
}

pub fn load_current_at(root: &std::path::Path, file: &str) -> Result<StateFile> {
    match load_named_at(root, file)? {
        NamedLoad::Current(state) => Ok(state),
        NamedLoad::Missing => {
            anyhow::bail!("state file {} is missing", root.join(file).display())
        }
        NamedLoad::Unmigrated(_) => anyhow::bail!(
            "state file {} is at schema {LAST_V2_SCHEMA_VERSION} and has not been migrated",
            root.join(file).display()
        ),
    }
}

pub fn load_for_workspace_strict_at(
    root: &std::path::Path,
    base: &str,
    ws: &crate::workspace::Workspace,
    mut reconcile: impl FnMut(&SavedSession) -> LegacyReconciliation,
) -> std::result::Result<LoadOutcome, LoadError> {
    let primary_file = ws.state_file(base);
    let primary_path = root.join(&primary_file);
    hold_state_lock(&primary_path).map_err(|error| match error {
        StateLockError::Held { path, holder } => LoadError::Locked { path, holder },
        StateLockError::Io { path, source } => LoadError::Read { path, source },
    })?;
    let (source_path, bytes) = match read_state_source(&primary_path)? {
        Some(bytes) => (primary_path.clone(), bytes),
        None => match ws.legacy_state_file(base) {
            Some(legacy_file) => {
                let legacy_path = root.join(legacy_file);
                match read_state_source(&legacy_path)? {
                    Some(bytes) => (legacy_path, bytes),
                    None => return Ok(LoadOutcome::Missing),
                }
            }
            None => return Ok(LoadOutcome::Missing),
        },
    };

    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| LoadError::Malformed {
            path: source_path.clone(),
            cause: error.to_string(),
        })?;
    if let Some(version) = value.get("schema_version") {
        let version = version.as_u64().ok_or_else(|| LoadError::Malformed {
            path: source_path.clone(),
            cause: "schema_version must be an unsigned integer".into(),
        })?;
        if version == 1 || version == 2 {
            let migrated = if version == 1 {
                serde_json::from_value::<SchemaV1StateFile>(value)
                    .map_err(|error| LoadError::Malformed {
                        path: source_path.clone(),
                        cause: error.to_string(),
                    })?
                    .migrate()
            } else {
                serde_json::from_value::<SchemaV2StateFile>(value)
                    .map_err(|error| LoadError::Malformed {
                        path: source_path.clone(),
                        cause: error.to_string(),
                    })?
                    .migrate()
            }
            .map_err(|cause| LoadError::InvalidState {
                path: source_path.clone(),
                cause,
            })?;
            return save_converted_schema3(root, &primary_file, primary_path, migrated);
        }
        if version == u64::from(LAST_V2_SCHEMA_VERSION) {
            let file = parse_validated(value, &source_path)?;
            return Ok(LoadOutcome::NeedsDefaultMigration(Schema3Source::locked(
                file,
                bytes,
                source_path,
                primary_path,
            )));
        }
        if version != u64::from(SCHEMA_VERSION) {
            return Err(LoadError::UnsupportedVersion {
                path: source_path,
                version,
            });
        }
        let current = parse_validated(value, &source_path)?;
        // The lock taken above is still held (review L122@2c4a1bd).
        sweep_migration_leftovers(&primary_path);
        return Ok(LoadOutcome::Current(current));
    }

    let legacy: State = serde_json::from_value(value).map_err(|error| LoadError::Malformed {
        path: source_path.clone(),
        cause: error.to_string(),
    })?;
    let migrated_state =
        migrate_legacy(legacy, &mut reconcile).map_err(|error| LoadError::InvalidState {
            path: source_path,
            cause: error.to_string(),
        })?;
    let migrated = StateFile {
        schema_version: LAST_V2_SCHEMA_VERSION,
        state: migrated_state,
    };
    save_converted_schema3(root, &primary_file, primary_path, migrated)
}

/// Parse `value` strictly as a [`StateFile`] and run the checks every loaded
/// file gets: `validate()` and `validate_lifecycle_views()`.
fn parse_validated(
    value: serde_json::Value,
    path: &std::path::Path,
) -> std::result::Result<StateFile, LoadError> {
    let file: StateFile = serde_json::from_value(value).map_err(|error| LoadError::Malformed {
        path: path.to_path_buf(),
        cause: error.to_string(),
    })?;
    file.state
        .validate()
        .map_err(|error| LoadError::InvalidState {
            path: path.to_path_buf(),
            cause: error.to_string(),
        })?;
    file.state
        .validate_lifecycle_views()
        .map_err(|error| LoadError::InvalidState {
            path: path.to_path_buf(),
            cause: error.to_string(),
        })?;
    Ok(file)
}

/// Save a v1, v2 or unversioned legacy file, already converted to `file` at
/// [`LAST_V2_SCHEMA_VERSION`], to the primary path, re-read its bytes under
/// the lock the caller holds, and hand it on as a schema 3 source. No load
/// path stamps schema 4 without the default-row migration (RESEARCH
/// Pitfall 2).
fn save_converted_schema3(
    root: &std::path::Path,
    primary_file: &str,
    primary_path: PathBuf,
    file: StateFile,
) -> std::result::Result<LoadOutcome, LoadError> {
    debug_assert_eq!(file.schema_version, LAST_V2_SCHEMA_VERSION);
    save_current_at(root, primary_file, &file).map_err(|error| LoadError::Persist {
        path: primary_path.clone(),
        cause: error.to_string(),
    })?;
    let bytes = read_state_source(&primary_path)?.ok_or_else(|| LoadError::Read {
        path: primary_path.clone(),
        source: std::io::Error::from(std::io::ErrorKind::NotFound),
    })?;
    Ok(LoadOutcome::NeedsDefaultMigration(Schema3Source::locked(
        file,
        bytes,
        primary_path.clone(),
        primary_path,
    )))
}

fn read_state_source(path: &std::path::Path) -> std::result::Result<Option<Vec<u8>>, LoadError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(LoadError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[doc(hidden)]
pub fn save_current_at_test(
    root: &std::path::Path,
    file: &str,
    state: &StateFile,
    failure: Option<AtomicFailure>,
    _first_temp: Option<PathBuf>,
) -> std::result::Result<(), SaveError> {
    atomic_save_current(root, file, state, failure, _first_temp, "")
}

static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);
static HELD_STATE_LOCKS: OnceLock<Mutex<HashMap<PathBuf, File>>> = OnceLock::new();

fn lock_path(destination: &std::path::Path) -> PathBuf {
    let name = destination
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("state"))
        .to_string_lossy();
    destination.with_file_name(format!(".{name}.lock"))
}

/// Why this process could not take a workspace's single-writer lock.
#[derive(Debug)]
pub enum StateLockError {
    /// Another live process holds the lock. `holder` is the pid it recorded,
    /// absent when the lock file predates pid stamping or could not be read.
    Held { path: PathBuf, holder: Option<u32> },
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for StateLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held { path, holder } => match holder {
                Some(pid) => write!(
                    f,
                    "another baude (pid {pid}) already owns this workspace; its lock is {}",
                    path.display()
                ),
                None => write!(
                    f,
                    "another baude already owns this workspace; its lock is {}",
                    path.display()
                ),
            },
            Self::Io { path, source } => write!(f, "state lock {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for StateLockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Held { .. } => None,
        }
    }
}

impl StateLockError {
    /// The pid recorded by the holder, when the lock is held and readable.
    pub fn holder_pid(&self) -> Option<u32> {
        match self {
            Self::Held { holder, .. } => *holder,
            Self::Io { .. } => None,
        }
    }
}

/// Claim a workspace's single-writer state lock for the life of this process.
///
/// Callers that want to refuse a degraded start (the TUI) take the lock up
/// front so the "another baude owns this workspace" case is reported once, in
/// full, instead of surfacing later as a chain of persistence failures.
pub fn claim_workspace_state_lock(
    base: &str,
    ws: &crate::workspace::Workspace,
) -> std::result::Result<(), StateLockError> {
    hold_state_lock(&config_base().join(ws.state_file(base)))
}

/// Read the pid a holder stamped into its lock file, if any.
fn lock_holder_pid(path: &std::path::Path) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse().ok())
}

/// Drop this process's claim on a lock so a fixture root can be reused or
/// removed. Test support only — the real lock is held for the life of the
/// process.
///
/// Gated on the `test-support` feature as well as `cfg(test)` so `baude` and
/// `bauded` fixtures can actually reach it; it was private and `test`-gated,
/// which made it unreachable from the two crates that need it most.
#[cfg(any(test, feature = "test-support"))]
pub fn release_state_lock_for_test(destination: &std::path::Path) {
    let path = lock_path(destination);
    if let Some(locks) = HELD_STATE_LOCKS.get() {
        let mut locks = locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.remove(&path);
    }
}

fn hold_state_lock(destination: &std::path::Path) -> std::result::Result<(), StateLockError> {
    let path = lock_path(destination);
    let io = |source: std::io::Error| StateLockError::Io {
        path: path.clone(),
        source,
    };
    let locks = HELD_STATE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locks = locks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if locks.contains_key(&path) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let mut lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(io)?;
    if let Err(source) = lock.try_lock() {
        return Err(match source {
            std::fs::TryLockError::WouldBlock => StateLockError::Held {
                holder: lock_holder_pid(&path),
                path,
            },
            std::fs::TryLockError::Error(source) => io(source),
        });
    }
    // Stamp the pid so the next process can name us instead of reporting an
    // anonymous lock. Best effort: a failure here must not lose the lock we
    // just won, and a stale or empty stamp only costs the pid in the message.
    let _ = lock
        .set_len(0)
        .and_then(|()| writeln!(lock, "{}", std::process::id()))
        .and_then(|()| lock.flush());
    locks.insert(path, lock);
    Ok(())
}

/// Validate, write a temp, sync it, rename it over `root/file`, then sync the
/// directory.
///
/// Every temp this tries, the first candidate and every retry after
/// `AlreadyExists`, is named `.{file}.{temp_infix}tmp-{pid}-{seq}`, so a
/// writer's temps stay in its own namespace on every attempt (review
/// L125@fdd35d1). Ordinary saves pass `""` and keep `.{file}.tmp-*`; the
/// migration write passes `"schema4."`. `first_temp`, kept for
/// `save_current_at_test`, replaces only the first candidate.
fn atomic_save_current(
    root: &std::path::Path,
    file: &str,
    state: &StateFile,
    failure: Option<AtomicFailure>,
    first_temp: Option<PathBuf>,
    temp_infix: &'static str,
) -> std::result::Result<(), SaveError> {
    let state = state.clone();
    if let Some(AtomicFailure::RefusedRow(row)) = failure {
        return Err(SaveError::not_committed(row.contradiction()));
    }
    state
        .state
        .validate_for_save()
        .map_err(SaveError::not_committed)?;
    let bytes = serde_json::to_vec_pretty(&state).map_err(SaveError::not_committed)?;
    let destination = root.join(file);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(SaveError::not_committed)?;
    }
    hold_state_lock(&destination).map_err(SaveError::not_committed)?;

    let mut first_temp = first_temp;
    #[cfg(any(test, feature = "test-support"))]
    let mut collide = COLLIDE_FIRST_TEMP.with(std::cell::Cell::get);
    let (temporary, output) = loop {
        let candidate = first_temp.take().unwrap_or_else(|| {
            let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            root.join(format!(
                ".{file}.{temp_infix}tmp-{}-{sequence}",
                std::process::id()
            ))
        });
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut collide) {
            // A collision no sweep can prevent: an entry at the first name.
            let _ = std::fs::write(&candidate, b"");
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(output) => {
                #[cfg(any(test, feature = "test-support"))]
                record_created_temp(&candidate);
                break (candidate, output);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(SaveError::not_committed(error)),
        }
    };
    let mut output = Some(output);

    let mut replacement_committed = false;
    let attempt = (|| -> Result<()> {
        if failure == Some(AtomicFailure::Write) {
            anyhow::bail!("injected write failure");
        }
        let file = output.as_mut().expect("owned temporary file");
        file.write_all(&bytes)?;
        file.flush()?;
        if failure == Some(AtomicFailure::Sync) {
            anyhow::bail!("injected sync failure");
        }
        file.sync_all()?;
        drop(output.take());
        #[cfg(any(test, feature = "test-support"))]
        park_save_at(SavePark::AfterTempSync);
        if failure == Some(AtomicFailure::Rename) {
            anyhow::bail!("injected rename failure");
        }
        std::fs::rename(&temporary, &destination)?;
        replacement_committed = true;
        #[cfg(any(test, feature = "test-support"))]
        park_save_at(SavePark::AfterRename);
        if failure == Some(AtomicFailure::DirectorySync) {
            anyhow::bail!("injected directory sync failure");
        }
        // On Unix, rename durability requires syncing the containing directory
        // as well as the temporary file. Other targets retain rename's native
        // guarantees until they gain an equivalent directory-sync primitive.
        #[cfg(unix)]
        {
            let parent = destination
                .parent()
                .ok_or_else(|| anyhow::anyhow!("state destination has no parent"))?;
            std::fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();

    if attempt.is_err() {
        drop(output.take());
        let _ = std::fs::remove_file(&temporary);
    }
    attempt.map_err(|source| SaveError {
        replacement_committed,
        source,
    })
}

/// Write the migration's staged schema 4 file to `state_path` through the
/// atomic writer, with every temp attempt named `.{file}.schema4.tmp-*`, so
/// a crash inside this write leaves only orphans the next migration can
/// recognize as its own.
///
/// The caller's load holds the workspace lock for `state_path` for the life
/// of the process, so the writer's own `hold_state_lock` returns at once.
///
/// Before the write it removes every `.{file}.schema4.tmp-*` entry: only
/// this function creates such names, on every attempt, and only under the
/// workspace lock the caller's load took, so each is a stale temp of an
/// interrupted migration. Ordinary `.{file}.tmp-*` entries are left alone:
/// they come from ordinary saves, the scanner already treats them as
/// uncertainty, and nothing here can tell what they hold.
///
/// Once the writer has replaced the file, on `Ok` and on an error whose
/// `replacement_committed()` is true, [`sweep_migration_leftovers`] runs, so
/// a collision entry a retry stepped over is gone when the migration
/// reports (review L122@2c4a1bd). The writer's result is returned unchanged.
pub(crate) fn save_migrated(
    state_path: &std::path::Path,
    file: &StateFile,
    failure: Option<AtomicFailure>,
) -> std::result::Result<(), SaveError> {
    let (root, name) = state_parts(state_path).map_err(SaveError::not_committed)?;
    let prefixes = migration_prefixes(name);
    sweep_prefixed(state_path, &[prefixes[0].as_str()]);
    let result = atomic_save_current(root, name, file, failure, None, "schema4.");
    let committed = match &result {
        Ok(()) => true,
        Err(error) => error.replacement_committed(),
    };
    if committed {
        sweep_migration_leftovers(state_path);
    }
    result
}

/// The name prefixes of the migration's own temps beside state file `name`:
/// the schema 4 write's, then the schema 3 backup's.
fn migration_prefixes(name: &str) -> [String; 2] {
    [
        format!(".{name}.schema4.tmp-"),
        format!(".{name}.schema3.bak.tmp-"),
    ]
}

/// Remove every `.{file}.schema4.tmp-*` and `.{file}.schema3.bak.tmp-*`
/// entry beside `state_path`, where `{file}` is its file name, and nothing
/// else.
///
/// Runs only under the workspace lock, in two places: in [`save_migrated`]
/// once the writer replaced the file, and in [`load_for_workspace_strict_at`]
/// on the schema 4 arm. The second is the only cleanup a kill after the
/// rename and before the first can get, because a schema 4 relaunch never
/// migrates again. Only the migration creates these names, and only while
/// the loader holds that lock, so every match is a leftover of this file's
/// own migration. A removal that fails leaves the entry and fails nothing;
/// the next locked load retries, and the scanner keeps the entry
/// fail-closed meanwhile. [`load_named_at`] never sweeps.
fn sweep_migration_leftovers(state_path: &std::path::Path) {
    let Some(name) = state_path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let prefixes = migration_prefixes(name);
    sweep_prefixed(state_path, &[prefixes[0].as_str(), prefixes[1].as_str()]);
}

/// The directory and the UTF-8 file name of a state path.
fn state_parts(state_path: &std::path::Path) -> std::io::Result<(&std::path::Path, &str)> {
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is not a state file path", state_path.display()),
        )
    };
    let root = state_path.parent().ok_or_else(invalid)?;
    let name = state_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid)?;
    Ok((root, name))
}

/// Where [`write_schema3_backup`] stops or misbehaves under test.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BackupFault {
    /// Fail before the temp is created.
    Write,
    /// Return an error after the temp is synced and closed, before publication.
    StopAfterTemp,
    /// Write half the bytes to the temp, flush without syncing, and return an
    /// error without removing it, as a kill mid-write would leave it.
    TornTemp,
    /// Return an error after the link, before the temp is removed and the
    /// directory synced.
    StopAfterLink,
    /// Make the hard link fail with `ErrorKind::Unsupported`, so the real
    /// exclusive rename runs.
    LinkUnsupported,
    /// Write a regular file with these bytes at the backup name right before
    /// the hard link.
    RaceBeforePublish(Vec<u8>),
    /// `LinkUnsupported`, plus a regular file with these bytes written at the
    /// backup name right before the exclusive rename.
    RaceBeforeExclusiveRename(Vec<u8>),
    /// `LinkUnsupported`, plus an exclusive rename that reports
    /// `ErrorKind::Unsupported` without a syscall.
    NoExclusiveRename,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static BACKUP_FAULT: std::cell::RefCell<Option<BackupFault>> =
        const { std::cell::RefCell::new(None) };
    static BACKUP_DIRECTORY_SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Restores the previous backup fault when dropped.
#[cfg(any(test, feature = "test-support"))]
#[must_use = "the fault lasts only while the guard is alive"]
pub struct BackupFaultGuard(Option<BackupFault>);

#[cfg(any(test, feature = "test-support"))]
impl Drop for BackupFaultGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        BACKUP_FAULT.with(|fault| *fault.borrow_mut() = previous);
    }
}

/// Make every [`write_schema3_backup`] on this thread hit `fault` until the
/// guard drops. Reachable from baude's and bauded's tests through the
/// `test-support` feature (plans 25-04 and 25-05).
#[cfg(any(test, feature = "test-support"))]
pub fn fault_backups_for_test(fault: BackupFault) -> BackupFaultGuard {
    BackupFaultGuard(BACKUP_FAULT.with(|slot| slot.borrow_mut().replace(fault)))
}

/// How many directory fsyncs [`write_schema3_backup`] performed on this
/// thread, so the kept path's sync is observable.
#[cfg(any(test, feature = "test-support"))]
pub fn backup_directory_syncs_for_test() -> usize {
    BACKUP_DIRECTORY_SYNCS.with(std::cell::Cell::get)
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static COLLIDE_FIRST_TEMP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CREATED_TEMPS: std::cell::RefCell<Vec<PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Ends a forced temp-name collision when dropped, restoring the previous
/// setting.
#[cfg(any(test, feature = "test-support"))]
#[must_use = "the collision lasts only while the guard is alive"]
pub struct TempCollisionGuard(bool);

#[cfg(any(test, feature = "test-support"))]
impl Drop for TempCollisionGuard {
    fn drop(&mut self) {
        let previous = self.0;
        COLLIDE_FIRST_TEMP.with(|collide| collide.set(previous));
    }
}

/// Make `atomic_save_current` on this thread create an empty regular file
/// at its first temp candidate right before opening it, after any sweep, so
/// the `create_new` there reports `AlreadyExists` and the loop retries.
#[cfg(any(test, feature = "test-support"))]
pub fn collide_first_temp_for_test() -> TempCollisionGuard {
    TempCollisionGuard(COLLIDE_FIRST_TEMP.with(|collide| collide.replace(true)))
}

/// Return and clear, in creation order, every temp `atomic_save_current`
/// and [`write_schema3_backup`] created with `create_new` on this thread, so
/// a test sees each attempt's name even after the rename or the cleanup
/// removed it, and plans 25-04 and 25-05 can tell whether an ordinary save's
/// temp was created before the backup's.
#[cfg(any(test, feature = "test-support"))]
pub fn created_temps_for_test() -> Vec<PathBuf> {
    CREATED_TEMPS.with(|temps| std::mem::take(&mut *temps.borrow_mut()))
}

#[cfg(any(test, feature = "test-support"))]
fn record_created_temp(path: &std::path::Path) {
    CREATED_TEMPS.with(|temps| temps.borrow_mut().push(path.to_path_buf()));
}

/// Write `ready`, then sleep until the process is killed. Every test park,
/// the migration's and the writers', signals its parent test this one way.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn park_until_killed(ready: &std::path::Path) -> ! {
    std::fs::write(ready, std::process::id().to_string()).expect("write the park's ready file");
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Where [`park_save_for_test`] parks `atomic_save_current`.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavePark {
    /// After the temp's `sync_all` and the close of its handle, before the
    /// rename: a kill here leaves the synced temp as an orphan.
    AfterTempSync,
    /// After the rename, before the directory sync: a kill here leaves the
    /// replaced file and no temp, and the caller's post-commit work never
    /// runs.
    AfterRename,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static SAVE_PARK: std::cell::RefCell<Option<(SavePark, PathBuf)>> =
        const { std::cell::RefCell::new(None) };
}

/// Ends a save park when dropped, restoring the previous one.
#[cfg(any(test, feature = "test-support"))]
#[must_use = "the park lasts only while the guard is alive"]
pub struct SaveParkGuard(Option<(SavePark, PathBuf)>);

#[cfg(any(test, feature = "test-support"))]
impl Drop for SaveParkGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        SAVE_PARK.with(|park| *park.borrow_mut() = previous);
    }
}

/// Park here when this thread's save park names `point`.
#[cfg(any(test, feature = "test-support"))]
fn park_save_at(point: SavePark) {
    if let Some((at, ready)) = SAVE_PARK.with(|park| park.borrow().clone()) {
        if at == point {
            park_until_killed(&ready);
        }
    }
}

/// Park every `atomic_save_current` on this thread at `point`: write
/// `ready`, then sleep until the process is killed.
///
/// Only a kill exercises these windows. An injected [`AtomicFailure`]
/// returns through the writer's own cleanup, which removes the temp, and a
/// crash runs no cleanup at all; so the orphan a real kill leaves, and the
/// committed file whose post-commit sweep never ran, exist only under a
/// park and a SIGKILL from the parent test (review L132@82942f6).
#[cfg(any(test, feature = "test-support"))]
pub fn park_save_for_test(point: SavePark, ready: PathBuf) -> SaveParkGuard {
    SaveParkGuard(SAVE_PARK.with(|park| park.replace(Some((point, ready)))))
}

/// Where [`park_backup_for_test`] parks [`write_schema3_backup`].
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackupPark {
    /// After the first half of the bytes is written and flushed to the
    /// temp, before its `sync_all`: the window where writing the backup name
    /// directly would have left a torn backup (review L33@fdd35d1).
    MidTempWrite,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static BACKUP_PARK: std::cell::RefCell<Option<(BackupPark, PathBuf)>> =
        const { std::cell::RefCell::new(None) };
}

/// Ends a backup park when dropped, restoring the previous one.
#[cfg(any(test, feature = "test-support"))]
#[must_use = "the park lasts only while the guard is alive"]
pub struct BackupParkGuard(Option<(BackupPark, PathBuf)>);

#[cfg(any(test, feature = "test-support"))]
impl Drop for BackupParkGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        BACKUP_PARK.with(|park| *park.borrow_mut() = previous);
    }
}

/// Park every [`write_schema3_backup`] on this thread at `point`: write
/// `ready`, then sleep until the process is killed.
#[cfg(any(test, feature = "test-support"))]
pub fn park_backup_for_test(point: BackupPark, ready: PathBuf) -> BackupParkGuard {
    BackupParkGuard(BACKUP_PARK.with(|park| park.replace(Some((point, ready)))))
}

/// The one usable-backup rule: is the entry at `path` a schema 3 backup
/// v2.8.1 could load?
///
/// `Ok(None)` when nothing is there. `Ok(Some(file))` only for a regular
/// file, inspected without following symlinks, that parses strictly as a
/// `StateFile` at [`LAST_V2_SCHEMA_VERSION`] and passes `validate()` and
/// `validate_lifecycle_views()`, the checks v2.8.1's loader runs. A symlink,
/// dangling or not, a directory, any other non-regular entry, or an
/// unreadable, malformed, wrong-schema or invalid file is
/// [`BackupErrorKind::Unusable`] with the reason.
///
/// It takes no lock and writes nothing, so the backup writer and the leak
/// scanner (plan 25-03) share it and cannot disagree on what counts as a
/// backup (review L31@82942f6, L80@82942f6).
pub fn read_schema3_backup(
    path: &std::path::Path,
) -> std::result::Result<Option<StateFile>, BackupError> {
    use std::io::Read as _;

    let unusable = |reason: String| BackupError {
        path: path.to_path_buf(),
        kind: BackupErrorKind::Unusable(reason),
    };
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unusable(format!("cannot inspect it: {error}"))),
    };
    let kind = metadata.file_type();
    if kind.is_symlink() {
        return Err(unusable(
            "it is a symlink, which baude never follows for a backup".into(),
        ));
    }
    if kind.is_dir() {
        return Err(unusable("it is a directory".into()));
    }
    if !kind.is_file() {
        return Err(unusable("it is not a regular file".into()));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    // A symlink swapped in after the check above fails here instead of
    // being followed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut bytes = Vec::new();
    options
        .open(path)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(|error| unusable(format!("cannot read it: {error}")))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| unusable(format!("it is malformed: {error}")))?;
    let Some(version) = value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(unusable(
            "it is malformed: it has no unsigned schema_version".into(),
        ));
    };
    if version != u64::from(LAST_V2_SCHEMA_VERSION) {
        return Err(unusable(format!(
            "it is at schema version {version}, not {LAST_V2_SCHEMA_VERSION}"
        )));
    }
    let file: StateFile = serde_json::from_value(value)
        .map_err(|error| unusable(format!("it is malformed: {error}")))?;
    file.state
        .validate()
        .map_err(|error| unusable(format!("it holds invalid state: {error}")))?;
    file.state
        .validate_lifecycle_views()
        .map_err(|error| unusable(format!("it holds invalid state: {error}")))?;
    Ok(Some(file))
}

/// Rename `from` to `to` only if nothing exists at `to`, in one atomic step.
///
/// - macOS: `renamex_np` with `RENAME_EXCL`.
/// - Linux gnu: `renameat2` with `RENAME_NOREPLACE`.
/// - Any other target: `ErrorKind::Unsupported`, without a syscall.
///
/// Both calls check for an existing entry of any kind, a symlink included,
/// inside the kernel's rename, so no entry can appear between the check and
/// the publication, and none is ever replaced or written through. A
/// non-zero return is `std::io::Error::last_os_error()`: an existing target
/// is `AlreadyExists` (`EEXIST`), and a filesystem or kernel without the
/// flag is `Unsupported` or `InvalidInput` (`ENOTSUP`, `ENOSYS`, `EINVAL`).
#[cfg(target_os = "macos")]
fn rename_no_replace(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both pointers come from CStrings that live across the call.
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// See the macOS variant.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn rename_no_replace(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both pointers come from CStrings that live across the call.
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// See the macOS variant.
#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
fn rename_no_replace(_from: &std::path::Path, _to: &std::path::Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no exclusive rename on this target",
    ))
}

/// fsync the directory holding `path`, so a link or rename in it is durable.
fn sync_parent(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let parent = path.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{} has no parent directory", path.display()),
            )
        })?;
        File::open(parent)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Secure a usable schema 3 backup at `backup_path_for(state_path)` before
/// the migration changes anything (D-BACKUP).
///
/// `source_path` is the file the bytes were read from. It only feeds the
/// [`BackupErrorKind::NoAtomicPublish`] instruction, so a user whose schema
/// 3 file is the legacy un-suffixed `state.json` is told to copy a file
/// that exists (review L36@2c4a1bd).
///
/// In order, under the workspace lock the loader holds:
///
/// 1. Sweep every `.<state file>.schema3.bak.tmp-*` entry. Only this
///    function makes such names, and only under that lock, so each is its
///    own leftover; sweeping first keeps the Kept and refused paths clean
///    too (review L124@fdd35d1).
/// 2. Inspect with [`read_schema3_backup`]. A usable backup is `Kept`,
///    after a directory fsync, because an earlier run may have stopped after
///    its link and before its sync. Anything else unusable is refused,
///    untouched.
/// 3. Write a fresh `create_new` temp: `write_all`, `flush`, `sync_all`.
/// 4. Publish with `hard_link`, which refuses an existing entry. Where the
///    filesystem has no hard links, publish with [`rename_no_replace`].
///    Where neither exists, remove the temp and refuse with
///    `NoAtomicPublish` before the backup name exists.
/// 5. An entry that appeared since the inspection makes either publication
///    report `AlreadyExists`; it is never replaced and is judged by the same
///    usable-backup rule (review L32@82942f6).
///
/// No code path opens the backup name for writing, and no rename that can
/// replace an entry touches it: the name must only ever appear whole,
/// because the never-overwrite rule would keep a torn backup forever.
/// RESEARCH "Alternatives Considered" rejected writing the final name
/// directly for exactly this reason, which supersedes the cycle 2
/// `create_new` fallback (review L33@fdd35d1).
pub fn write_schema3_backup(
    state_path: &std::path::Path,
    source_path: &std::path::Path,
    bytes: &[u8],
) -> std::result::Result<BackupOutcome, BackupError> {
    let backup = backup_path_for(state_path);
    let io = |error: std::io::Error| BackupError {
        path: backup.clone(),
        kind: BackupErrorKind::Io(error),
    };
    let synced_kept = || -> std::result::Result<BackupOutcome, BackupError> {
        sync_backup_directory(&backup).map_err(io)?;
        Ok(BackupOutcome::Kept(backup.clone()))
    };
    let temp_prefix = match state_path.file_name().and_then(|name| name.to_str()) {
        Some(name) => migration_prefixes(name)[1].clone(),
        None => {
            let name = backup
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!(".{name}.tmp-")
        }
    };
    sweep_prefixed(&backup, &[temp_prefix.as_str()]);

    if read_schema3_backup(&backup)?.is_some() {
        return synced_kept();
    }

    #[cfg(any(test, feature = "test-support"))]
    let fault = BACKUP_FAULT.with(|fault| fault.borrow().clone());
    #[cfg(any(test, feature = "test-support"))]
    if fault == Some(BackupFault::Write) {
        return Err(io(std::io::Error::other("injected backup write failure")));
    }

    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = backup.with_file_name(format!("{temp_prefix}{}-{sequence}", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        #[cfg(any(test, feature = "test-support"))]
        record_created_temp(&temp);
        #[cfg(any(test, feature = "test-support"))]
        if fault == Some(BackupFault::TornTemp) {
            output.write_all(&bytes[..bytes.len() / 2])?;
            output.flush()?;
            return Err(std::io::Error::other("injected kill mid temp write"));
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some((BackupPark::MidTempWrite, ready)) =
            BACKUP_PARK.with(|park| park.borrow().clone())
        {
            output.write_all(&bytes[..bytes.len() / 2])?;
            output.flush()?;
            park_until_killed(&ready);
        }
        output.write_all(bytes)?;
        output.flush()?;
        output.sync_all()
    })();
    if let Err(error) = written {
        #[cfg(any(test, feature = "test-support"))]
        if fault == Some(BackupFault::TornTemp) {
            // A kill leaves the torn temp behind; so does this fault.
            return Err(io(error));
        }
        let _ = std::fs::remove_file(&temp);
        return Err(io(error));
    }
    #[cfg(any(test, feature = "test-support"))]
    if fault == Some(BackupFault::StopAfterTemp) {
        return Err(io(std::io::Error::other("injected stop after the temp")));
    }

    #[cfg(any(test, feature = "test-support"))]
    if let Some(BackupFault::RaceBeforePublish(racer)) = &fault {
        std::fs::write(&backup, racer).map_err(io)?;
    }
    let linked = {
        #[cfg(any(test, feature = "test-support"))]
        let unsupported = matches!(
            fault,
            Some(
                BackupFault::LinkUnsupported
                    | BackupFault::RaceBeforeExclusiveRename(_)
                    | BackupFault::NoExclusiveRename
            )
        );
        #[cfg(not(any(test, feature = "test-support")))]
        let unsupported = false;
        if unsupported {
            Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
        } else {
            std::fs::hard_link(&temp, &backup)
        }
    };
    let published = match linked {
        Ok(()) => {
            #[cfg(any(test, feature = "test-support"))]
            if fault == Some(BackupFault::StopAfterLink) {
                return Err(io(std::io::Error::other("injected stop after the link")));
            }
            let _ = std::fs::remove_file(&temp);
            Ok(())
        }
        // What a filesystem without hard links reports once the temp itself
        // could be created.
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(BackupFault::RaceBeforeExclusiveRename(racer)) = &fault {
                std::fs::write(&backup, racer).map_err(io)?;
            }
            #[cfg(any(test, feature = "test-support"))]
            let renamed = if fault == Some(BackupFault::NoExclusiveRename) {
                Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
            } else {
                rename_no_replace(&temp, &backup)
            };
            #[cfg(not(any(test, feature = "test-support")))]
            let renamed = rename_no_replace(&temp, &backup);
            match renamed {
                Ok(()) => Ok(()),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::Unsupported | std::io::ErrorKind::InvalidInput
                    ) =>
                {
                    let _ = std::fs::remove_file(&temp);
                    return Err(BackupError {
                        path: backup.clone(),
                        kind: BackupErrorKind::NoAtomicPublish {
                            copy_from: source_path.to_path_buf(),
                        },
                    });
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    match published {
        Ok(()) => {
            sync_backup_directory(&backup).map_err(io)?;
            Ok(BackupOutcome::Written(backup.clone()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&temp);
            match read_schema3_backup(&backup)? {
                Some(_) => synced_kept(),
                None => Err(io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "an entry appeared at the backup name and vanished again",
                ))),
            }
        }
        Err(error) => {
            let _ = std::fs::remove_file(&temp);
            Err(io(error))
        }
    }
}

/// [`sync_parent`] for the backup, counted for
/// [`backup_directory_syncs_for_test`].
fn sync_backup_directory(backup: &std::path::Path) -> std::io::Result<()> {
    sync_parent(backup)?;
    #[cfg(any(test, feature = "test-support"))]
    BACKUP_DIRECTORY_SYNCS.with(|count| count.set(count.get() + 1));
    Ok(())
}

/// Remove every entry beside `beside` whose name starts with one of
/// `prefixes`. A removal that fails leaves that entry for the next locked
/// call; nothing here fails its caller.
fn sweep_prefixed(beside: &std::path::Path, prefixes: &[&str]) {
    let Some(dir) = beside.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if prefixes.iter().any(|prefix| name.starts_with(prefix)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Select and migrate exactly one workspace-owned source under an injected root.
pub fn migrate_for_workspace_at(
    root: &std::path::Path,
    base: &str,
    ws: &crate::workspace::Workspace,
    reconcile: impl FnMut(&SavedSession) -> LegacyReconciliation,
) -> std::result::Result<LoadOutcome, LoadError> {
    load_for_workspace_strict_at(root, base, ws, reconcile)
}

#[derive(Hash, Eq, PartialEq)]
enum LegacyRepositoryIdentity {
    Available(PersistedPath),
    Unavailable(usize),
}

fn migrate_legacy(
    legacy: State,
    reconcile: &mut impl FnMut(&SavedSession) -> LegacyReconciliation,
) -> Result<RepositoryState> {
    let mut state = RepositoryState::default();
    let mut repositories = HashMap::new();
    let mut singleton_roles = std::collections::HashSet::new();

    for (source_order, session) in legacy.sessions.into_iter().enumerate() {
        let (
            identity,
            common_dir,
            main_worktree,
            repository_health,
            checkout_path,
            observed_branch,
            mut checkout_role,
            managed_by_baude,
            checkout_health,
        ) = match reconcile(&session) {
            LegacyReconciliation::Available {
                common_dir,
                main_worktree,
                checkout_path,
                observed_branch,
                checkout_role,
                managed_by_baude,
            } => (
                LegacyRepositoryIdentity::Available(common_dir.clone()),
                common_dir,
                main_worktree,
                RepositoryHealth::Available,
                checkout_path,
                observed_branch,
                checkout_role,
                managed_by_baude,
                CheckoutHealth::Available,
            ),
            LegacyReconciliation::Unavailable {
                repository_cause,
                checkout_cause,
            } => (
                LegacyRepositoryIdentity::Unavailable(source_order),
                PersistedPath::from_path(&session.repo_root),
                PersistedPath::from_path(&session.repo_root),
                RepositoryHealth::Unavailable(repository_cause),
                PersistedPath::from_path(&session.cwd),
                session
                    .branch
                    .as_ref()
                    .map(|branch| format!("refs/heads/{branch}")),
                CheckoutRole::Main,
                false,
                CheckoutHealth::Unavailable(checkout_cause),
            ),
        };

        let repository_key = if let Some(key) = repositories.get(&identity) {
            *key
        } else {
            let key = state.allocate_repository_key()?;
            let first_seen_order = state.allocate_first_seen_order()?;
            state.repositories.push(SavedRepository {
                key,
                observed_common_dir: common_dir,
                observed_main_worktree: main_worktree.clone(),
                first_seen_order,
                health: repository_health,
                physical_key: String::new(),
            });
            repositories.insert(identity, key);
            key
        };

        if matches!(
            checkout_role,
            CheckoutRole::Main | CheckoutRole::PrimaryDefault
        ) && !singleton_roles.insert((repository_key, checkout_role))
        {
            // Legacy state permits multiple sessions in one checkout. Keep one
            // structural singleton and retain every additional session as an
            // independently restorable non-singleton child.
            checkout_role = CheckoutRole::ManagedBranch;
        }

        let checkout_key = state.allocate_checkout_key()?;
        let first_seen_order = state.allocate_first_seen_order()?;
        let is_worktree = checkout_path != main_worktree;
        let lifecycle = crate::repository::CheckoutLifecycle::from_legacy(true, &checkout_health);
        state.checkouts.push(SavedCheckout::new(
            checkout_key,
            repository_key,
            checkout_role,
            managed_by_baude,
            checkout_path.clone(),
            observed_branch,
            first_seen_order,
            lifecycle,
            RetainedSessionState {
                name: session.name,
                cwd: checkout_path,
                repo_root: main_worktree,
                branch: session.branch,
                is_worktree,
                shell_open: session.shell_open,
                archived: session.archived,
                archived_by_user: session.archived_by_user,
                resume_id: None,
            },
        ));
    }

    state.validate()?;
    Ok(state)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub sessions: Vec<SavedSession>,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedSession {
    pub name: String,
    pub cwd: PathBuf,
    pub repo_root: PathBuf,
    pub branch: Option<String>,
    pub is_worktree: bool,
    pub shell_open: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub archived_by_user: bool,
}

/// The real config root, with no test redirect and no containment check.
///
/// Kept verbatim from the pre-redirect `config_base`. Note the terminal
/// fallback is `"."` here and `/tmp` in [`crate::git`]'s worktrees resolver —
/// the four real-root resolvers in this crate share a shape but not their
/// tails, so they must not be collapsed into one helper.
///
/// Public — and ungated — for the same reason [`crate::git::real_worktrees_base`]
/// is: the leak scanner is production code whose whole job is the real tree, and
/// it needs a real *config* root to pair with the real worktrees root. Pairing a
/// real root with the guarded [`config_dir`] gives a support build one
/// `ScanRoots` whose halves live in different universes (#72, WR-01). Nothing
/// that allocates, writes, or removes may call this.
pub fn real_config_base() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("baude")
}

fn config_base() -> PathBuf {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(base) = crate::testing::config_dir_override() {
        return base;
    }
    let real = real_config_base();
    #[cfg(any(test, feature = "test-support"))]
    crate::testing::assert_contained(&real, "config dir");
    real
}

/// The config directory (`~/.config/baude`), for sibling stores that live
/// next to config.json and the state files (e.g. breadcrumbs).
pub fn config_dir() -> PathBuf {
    config_base()
}

/// The real home directory, with no test redirect and no containment check.
///
/// Kept verbatim from the private `expand_tilde` helpers this replaced,
/// terminal fallback included: `dirs::home_dir()` yields `None` only when
/// neither `$HOME` nor a passwd entry supplies one, and `/` is what those
/// helpers substituted.
///
/// Private on purpose, and unlike [`real_config_base`] or
/// [`crate::git::real_worktrees_base`] it has no external consumer to justify
/// publishing it. Those two are public because the leak *scanner* genuinely
/// needs the real tree; this one exists only so [`home_dir`] has something to
/// guard. Published, it would be the unguarded resolver CR-01 removed from
/// `baude` and `bauded` — a `persist::real_home_dir().join(".config")` in
/// either binary would compile, pass clippy, and silently re-create #72. The
/// module boundary is what makes "every home resolution goes through
/// `home_dir`" a property the compiler enforces rather than a convention
/// (#72, WR-01).
fn real_home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// The home directory a leading `~` expands to, guarded exactly as
/// [`config_dir`] is.
///
/// This exists because three copies of an unguarded `dirs::home_dir()` survived
/// the fixture migration in `baude` and `bauded` — code `rustc --test` compiles
/// verbatim into the two harnesses that produced the original leak (#72). The
/// reachable touches were a tab-completion `read_dir`, a `POST /sessions`
/// repository path, and the destination a real `git clone` is written into, so
/// an unredirected resolution aborts here rather than reaching the developer's
/// real home.
pub fn home_dir() -> PathBuf {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(home) = crate::testing::home_dir_override() {
        return home;
    }
    let real = real_home_dir();
    #[cfg(any(test, feature = "test-support"))]
    crate::testing::assert_contained(&real, "home directory");
    real
}

/// Expand a leading `~` through the guarded [`home_dir`].
///
/// One copy on purpose. `baude` and `bauded` each carried a byte-identical
/// private version reading `dirs::home_dir()` directly, which is how the same
/// escape survived in two crates at once.
pub fn expand_tilde(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        home_dir().join(rest)
    } else if s == "~" {
        home_dir()
    } else {
        PathBuf::from(s)
    }
}

/// User configuration, ~/.config/baude/config.json. All fields optional.
#[derive(Deserialize, Default)]
pub struct Config {
    /// Command run for each CLAUDE-backend session; BAUDE_CLAUDE_CMD
    /// overrides this. Applies ONLY when the active backend is claude — an
    /// opencode workspace ignores it (a configured `claude
    /// --dangerously-skip-permissions` must never become the opencode spawn
    /// command; claude rejects opencode's flags with "unknown option").
    /// Example: "claude --dangerously-skip-permissions"
    pub claude_cmd: Option<String>,
    /// Command run for each OPENCODE-backend session; BAUDE_OPENCODE_CMD
    /// overrides this. The opencode sibling of `claude_cmd`.
    pub opencode_cmd: Option<String>,
    /// Prefill for the new-session path prompt, e.g. "~/Code/github.com".
    /// Defaults to the directory baude was launched from.
    pub new_session_dir: Option<String>,
    /// Base directory for the `c` clone prompt's default destination,
    /// laid out as `<base>/<host>/<owner>/<repo>`. Defaults to "~/Code".
    pub clone_base_dir: Option<String>,
    /// Command used by the sidebar `e` key to open a session's folder.
    /// The session cwd is appended as an argument. BAUDE_EDITOR_CMD overrides
    /// this. Defaults to "code".
    pub editor_cmd: Option<String>,
    /// Base URL of a remote bauded daemon whose sessions appear in the
    /// sidebar, e.g. "http://bauded:8642". BAUDE_DAEMON_URL overrides.
    pub daemon_url: Option<String>,
    /// Minutes of idle waiting before a session auto-archives; 0 disables
    /// auto-archiving. BAUDED_AUTO_ARCHIVE_MIN overrides. Defaults to 30.
    pub auto_archive_minutes: Option<u64>,
    /// When true, baude auto-starts a local bauded on startup if one is not
    /// already running, and routes new-session creation through it so sessions
    /// survive TUI restarts. BAUDE_AUTO_DAEMON=1 overrides.
    #[serde(default)]
    pub auto_daemon: bool,
    /// Which AI-CLI backend to manage: "claude" (default) or "opencode".
    /// Global — every session in this baude/bauded process uses the same
    /// backend. BAUDE_BACKEND overrides. Unknown values fall back to claude.
    /// With workspaces, this is the fallback for workspaces that carry no
    /// explicit `backend` binding (see [`crate::workspace`]).
    pub backend: Option<String>,
    /// Default workspace to open; BAUDE_WORKSPACE overrides. Defaults to the
    /// backend name, so `claude`/`opencode` separate automatically.
    pub workspace: Option<String>,
    /// Named workspace declarations. Absent entries still resolve — a
    /// workspace is its state namespace first, config second.
    pub workspaces: Option<std::collections::HashMap<String, WorkspaceConfig>>,
    /// macOS desktop banners when a session needs attention (waiting /
    /// permission / finished / exited). Default true (macOS only);
    /// BAUDE_NOTIFY=0 overrides.
    pub desktop_notifications: Option<bool>,
    /// Scope the sidebar to the sessions previously used from the launch
    /// folder (breadcrumbs). Default true; BAUDE_FOLDER_CONTEXT=0 overrides.
    pub folder_context: Option<bool>,
    /// Idle child process policy when auto-archiving: "keep" (default, no-op),
    /// "suspend" (send SIGSTOP to child's process group), or "stop" (kill child).
    /// BAUDE_IDLE_CHILD_POLICY overrides. Applied on auto-archive and manual archive.
    pub idle_child_policy: Option<String>,
    /// Usage poller interval in seconds; 0 disables the poller.
    /// BAUDE_USAGE_POLL_SECS overrides. Defaults to 60.
    pub usage_poll_secs: Option<u64>,
}

/// One `workspaces.<name>` config entry. All fields optional.
#[derive(Deserialize, Clone, Default)]
pub struct WorkspaceConfig {
    /// Backend this workspace is BOUND to ("claude" | "opencode"). A binding
    /// beats BAUDE_BACKEND — the anti-cross-wiring guarantee.
    pub backend: Option<String>,
    /// Remote daemon for this workspace; beats the global `daemon_url`.
    pub daemon_url: Option<String>,
    /// Loopback port auto_daemon uses for this workspace. Implicit
    /// workspaces default (claude 8642, opencode 8643); custom ones need
    /// this set for auto_daemon to work.
    pub daemon_port: Option<u16>,
}

impl Config {
    /// Resolved auto-archive idle window in ms: BAUDED_AUTO_ARCHIVE_MIN env
    /// (minutes, 0 disables), then `auto_archive_minutes`, then 30 minutes.
    pub fn auto_archive_ms(&self) -> u64 {
        std::env::var("BAUDED_AUTO_ARCHIVE_MIN")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .or(self.auto_archive_minutes)
            .map(|min| min * 60_000)
            .unwrap_or(crate::session::AUTO_ARCHIVE_IDLE_MS)
    }

    /// Resolved folder-context switch: BAUDE_FOLDER_CONTEXT env ("0"/"false"
    /// disables), then `folder_context`, then on.
    pub fn folder_context_enabled(&self) -> bool {
        std::env::var("BAUDE_FOLDER_CONTEXT")
            .ok()
            .map(|v| !matches!(v.as_str(), "0" | "false"))
            .or(self.folder_context)
            .unwrap_or(true)
    }

    /// Resolved idle child policy: `BAUDE_IDLE_CHILD_POLICY`, then the config
    /// field, then `Keep`. See [`idle_child_policy_from`].
    pub fn idle_child_policy(&self) -> IdleChildPolicy {
        idle_child_policy_from(
            std::env::var("BAUDE_IDLE_CHILD_POLICY").ok().as_deref(),
            self.idle_child_policy.as_deref(),
        )
    }

    /// Resolved usage poller interval: `BAUDE_USAGE_POLL_SECS`, then the
    /// config field, then `None` (the poller's default). `Some(0)` disables.
    pub fn usage_poll_secs(&self) -> Option<u64> {
        usage_poll_secs_from(
            std::env::var("BAUDE_USAGE_POLL_SECS").ok().as_deref(),
            self.usage_poll_secs,
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// How many times [`load_config`] has executed ON THIS THREAD.
    ///
    /// Thread-local, not a process counter: the harness runs cases in
    /// parallel, so a global count would be moved by unrelated tests and could
    /// not distinguish "the identity path read config" from "some other case
    /// did". Only a DELTA measured around the calls under test is meaningful.
    static CONFIG_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Instrumentation for the "identity resolution reads no config" assertion
/// (D-06, T-08-24). Measure a delta around the calls under test — the absolute
/// value carries no meaning.
#[cfg(any(test, feature = "test-support"))]
pub fn config_read_count_for_test() -> usize {
    CONFIG_READS.with(std::cell::Cell::get)
}

pub fn load_config() -> Config {
    #[cfg(any(test, feature = "test-support"))]
    CONFIG_READS.with(|reads| reads.set(reads.get() + 1));
    std::fs::read_to_string(config_base().join("config.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn load() -> std::result::Result<LoadOutcome, LoadError> {
    load_for_workspace("state", crate::workspace::active(), |_| {
        LegacyReconciliation::Unavailable {
            repository_cause: UnavailableCause::Other(
                "legacy repository has not been reconciled".into(),
            ),
            checkout_cause: UnavailableCause::Other(
                "legacy checkout has not been reconciled".into(),
            ),
        }
    })
}

pub fn save(state: &StateFile) -> Result<()> {
    save_for_workspace("state", crate::workspace::active(), state)
}

/// Load a workspace's session state (`<base>-<ws>.json`), falling back to
/// the legacy un-suffixed file for the default workspace so pre-workspace
/// session lists survive the upgrade. Saves never target the legacy name.
pub fn load_for_workspace(
    base: &str,
    ws: &crate::workspace::Workspace,
    reconcile: impl FnMut(&SavedSession) -> LegacyReconciliation,
) -> std::result::Result<LoadOutcome, LoadError> {
    load_for_workspace_strict_at(&config_base(), base, ws, reconcile)
}

pub fn save_for_workspace(
    base: &str,
    ws: &crate::workspace::Workspace,
    state: &StateFile,
) -> Result<()> {
    save_named(&ws.state_file(base), state)
}

pub fn save_for_workspace_status(
    base: &str,
    ws: &crate::workspace::Workspace,
    state: &StateFile,
) -> std::result::Result<(), SaveError> {
    save_current_at_status(&config_base(), &ws.state_file(base), state)
}

/// Load session state from a specific file under the config dir. The TUI and
/// the daemon keep separate files so they never clobber each other's sessions.
pub fn load_named(file: &str) -> std::result::Result<NamedLoad, LoadError> {
    load_named_at(&config_base(), file)
}

pub fn save_named(file: &str, state: &StateFile) -> Result<()> {
    save_current_at(&config_base(), file, state)
}

/// Strict, **non-locking** read of one named state file under an explicit root.
///
/// Widened from private for the leak scanner
/// ([`crate::worktree_scan`]), whose state cross-reference has to read every
/// workspace's state file without writing anything —
/// [`load_for_workspace_strict_at`] calls `hold_state_lock`, which creates or
/// opens a lock file and would violate the scan's no-write contract (D-16).
/// Kept `pub(crate)`: an internal seam, not crate API.
///
/// A schema 3 file a v3 load has not migrated yet is
/// [`NamedLoad::Unmigrated`], after the same strict parse and validations,
/// and schema 4 is [`NamedLoad::Current`]; every other version is refused.
/// It never returns a [`Schema3Source`], never sweeps a leftover and never
/// writes anything.
pub(crate) fn load_named_at(
    root: &std::path::Path,
    file: &str,
) -> std::result::Result<NamedLoad, LoadError> {
    let path = root.join(file);
    let Some(bytes) = read_state_source(&path)? else {
        return Ok(NamedLoad::Missing);
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| LoadError::Malformed {
            path: path.clone(),
            cause: error.to_string(),
        })?;
    let Some(version) = value.get("schema_version") else {
        return Err(LoadError::Malformed {
            path,
            cause: "legacy state requires workspace-aware migration".into(),
        });
    };
    let version = version.as_u64().ok_or_else(|| LoadError::Malformed {
        path: path.clone(),
        cause: "schema_version must be an unsigned integer".into(),
    })?;
    if version == u64::from(LAST_V2_SCHEMA_VERSION) {
        return Ok(NamedLoad::Unmigrated(parse_validated(value, &path)?));
    }
    if version != u64::from(SCHEMA_VERSION) {
        return Err(LoadError::UnsupportedVersion { path, version });
    }
    Ok(NamedLoad::Current(parse_validated(value, &path)?))
}

/// What happens to a session's Claude child (and its shell) when the row is
/// archived, by the auto-archive timer or by hand. `Keep` is today's behavior.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdleChildPolicy {
    Keep,
    Suspend,
    Stop,
}

impl IdleChildPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            IdleChildPolicy::Keep => "keep",
            IdleChildPolicy::Suspend => "suspend",
            IdleChildPolicy::Stop => "stop",
        }
    }
}

/// Pure resolver behind [`Config::idle_child_policy`]: env value first, then
/// the config field; unknown or empty values fall back to `Keep` so a typo can
/// never stop or suspend children. Tests pass the env value directly.
pub fn idle_child_policy_from(env: Option<&str>, field: Option<&str>) -> IdleChildPolicy {
    let parse = |raw: &str| match raw.trim().to_ascii_lowercase().as_str() {
        "suspend" => Some(IdleChildPolicy::Suspend),
        "stop" => Some(IdleChildPolicy::Stop),
        "keep" => Some(IdleChildPolicy::Keep),
        _ => None,
    };
    env.and_then(parse)
        .or_else(|| field.and_then(parse))
        .unwrap_or(IdleChildPolicy::Keep)
}

/// Pure resolver behind [`Config::usage_poll_secs`]: a parseable env value
/// wins, an unparseable one is ignored, then the config field.
pub fn usage_poll_secs_from(env: Option<&str>, field: Option<u64>) -> Option<u64> {
    env.and_then(|raw| raw.trim().parse::<u64>().ok()).or(field)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{
        CheckoutHealth, CheckoutLifecycle, CheckoutRole, OwnedRuntime, PersistedPath,
        ProcessIdentity, RepositoryHealth, RetainedSessionState, RetainedStandaloneSessionState,
        RuntimeGeneration, SavedCheckout, SavedRepository, SavedStandaloneSession, ShellOwnership,
        StandaloneLifecycle, UnavailableCause,
    };

    /// `config_dir()` follows the thread's redirect, and a nested scope restores
    /// the outer value when it ends. Pure path resolution — no filesystem, no
    /// identity, no consumers that later plans still have to isolate.
    #[test]
    fn config_dir_honours_redirect() {
        let outer = PathBuf::from("/nonexistent/baude-persist-redirect-outer");
        let inner = PathBuf::from("/nonexistent/baude-persist-redirect-inner");
        let _outer = crate::testing::TestRedirect::new(&outer);
        assert_eq!(config_dir(), outer.join("config"));
        {
            let _inner = crate::testing::TestRedirect::new(&inner);
            assert_eq!(config_dir(), inner.join("config"));
        }
        assert_eq!(config_dir(), outer.join("config"));
    }

    fn isolated_root(label: &str) -> crate::testing::FixtureRoot {
        crate::testing::FixtureRoot::new(&format!("baude-persist-{label}"))
    }

    fn current_fixture(prefix: &str) -> StateFile {
        let mut state = RepositoryState::default();
        let repository_key = state.allocate_repository_key().unwrap();
        let checkout_key = state.allocate_checkout_key().unwrap();
        let standalone_key = state.allocate_standalone_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        let checkout_order = state.allocate_first_seen_order().unwrap();
        let standalone_order = state.allocate_first_seen_order().unwrap();
        let main = PathBuf::from(format!("/{prefix}/repo"));
        let checkout_path = PathBuf::from(format!("/{prefix}/repo-default"));
        state.repositories.push(SavedRepository {
            key: repository_key,
            observed_common_dir: PersistedPath::from_path(&main.join(".git")),
            observed_main_worktree: PersistedPath::from_path(&main),
            first_seen_order: repository_order,
            health: RepositoryHealth::Unavailable(UnavailableCause::IdentityChanged),
            physical_key: String::new(),
        });
        state.checkouts.push(SavedCheckout::new(
            checkout_key,
            repository_key,
            CheckoutRole::PrimaryDefault,
            true,
            PersistedPath::from_path(&checkout_path),
            Some("feature/retained".into()),
            checkout_order,
            CheckoutLifecycle::Protected(UnavailableCause::Missing),
            RetainedSessionState {
                name: format!("{prefix}-session"),
                cwd: PersistedPath::from_path(&checkout_path),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("feature/retained".into()),
                is_worktree: true,
                shell_open: true,
                archived: true,
                archived_by_user: true,
                resume_id: Some("opaque-retained-id".into()),
            },
        ));
        let generation = RuntimeGeneration::initial();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            standalone_key,
            PersistedPath::from_path(&PathBuf::from(format!("/{prefix}/standalone"))),
            standalone_order,
            StandaloneLifecycle::Running(generation),
            Some(OwnedRuntime {
                generation,
                agent: ProcessIdentity {
                    pid: 9001,
                    start_time: 1234,
                    process_group: 9001,
                    session: 9001,
                },
                shell: ShellOwnership::Closed,
            }),
            RetainedStandaloneSessionState {
                name: format!("{prefix}-standalone"),
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: Some("opaque-standalone-id".into()),
                ever_launched: true,
            },
        ));
        StateFile::new(state)
    }

    fn schema_v2_fixture() -> SchemaV2StateFile {
        let current = current_fixture("schema-v2");
        SchemaV2StateFile {
            schema_version: 2,
            state: SchemaV2RepositoryState {
                next_repository_key: current.state.next_repository_key,
                next_checkout_key: current.state.next_checkout_key,
                next_first_seen_order: current.state.next_first_seen_order,
                repositories: current.state.repositories,
                checkouts: current.state.checkouts,
            },
        }
    }

    fn schema_v1_protected_fixture() -> SchemaV1StateFile {
        let mut state = RepositoryState::default();
        let repository_key = state.allocate_repository_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        let root = PathBuf::from("/schema-v1/repo");
        let repository = SavedRepository {
            key: repository_key,
            observed_common_dir: PersistedPath::from_path(&root.join(".git")),
            observed_main_worktree: PersistedPath::from_path(&root),
            first_seen_order: repository_order,
            health: RepositoryHealth::Available,
            physical_key: String::new(),
        };
        let identity = ProcessIdentity {
            pid: 4242,
            start_time: 99,
            process_group: 4242,
            session: 4242,
        };
        let causes = vec![
            (
                false,
                UnavailableCause::PendingActivation {
                    branch: "feature/pending".into(),
                    created_branch: None,
                    preexisting_branch_owner: None,
                },
            ),
            (
                false,
                UnavailableCause::ActivationRecovery {
                    branch: "feature/recovery".into(),
                    created_branch: Some(true),
                    preexisting_branch_owner: None,
                    verification: "verify".into(),
                    compensation: "compensate".into(),
                },
            ),
            (
                true,
                UnavailableCause::TeardownPending {
                    agent_pid: Some(identity.pid),
                    shell_pid: None,
                    agent_identity: Some(identity),
                    shell_identity: None,
                    agent_stopped: false,
                    shell_stopped: true,
                    detail: "retry stop".into(),
                },
            ),
            (
                true,
                UnavailableCause::RemovalTombstone("authority revoked".into()),
            ),
            (
                true,
                UnavailableCause::StoppedActiveRecovery {
                    agent_restarted: false,
                    shell_restarted: false,
                    detail: "rollback pending".into(),
                },
            ),
        ];
        let mut checkouts = Vec::new();
        for (index, (active_intent, cause)) in causes.into_iter().enumerate() {
            let key = state.allocate_checkout_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            let path = PathBuf::from(format!("/schema-v1/checkout-{index}"));
            checkouts.push(SchemaV1SavedCheckout {
                key,
                repository_key,
                role: CheckoutRole::ManagedBranch,
                managed_by_baude: true,
                observed_path: PersistedPath::from_path(&path),
                observed_branch: Some(format!("refs/heads/feature/{index}")),
                first_seen_order: order,
                active_intent,
                session: RetainedSessionState {
                    name: format!("protected-{index}"),
                    cwd: PersistedPath::from_path(&path),
                    repo_root: PersistedPath::from_path(&root),
                    branch: Some(format!("feature/{index}")),
                    is_worktree: true,
                    shell_open: false,
                    archived: false,
                    archived_by_user: false,
                    resume_id: None,
                },
                health: CheckoutHealth::Unavailable(cause),
            });
        }
        SchemaV1StateFile {
            schema_version: 1,
            state: SchemaV1RepositoryState {
                next_repository_key: state.next_repository_key,
                next_checkout_key: state.next_checkout_key,
                next_first_seen_order: state.next_first_seen_order,
                repositories: vec![repository],
                checkouts,
            },
        }
    }

    fn malformed_schema_v1_ownership_fixture() -> SchemaV1StateFile {
        let mut fixture = schema_v1_protected_fixture();
        fixture.state.checkouts[2].health =
            CheckoutHealth::Unavailable(UnavailableCause::TeardownPending {
                agent_pid: Some(4242),
                shell_pid: None,
                agent_identity: None,
                shell_identity: None,
                agent_stopped: false,
                shell_stopped: true,
                detail: "missing exact identity".into(),
            });
        fixture
    }

    fn legacy_fixture(prefix: &str) -> State {
        State {
            sessions: vec![
                SavedSession {
                    name: format!("{prefix}-main"),
                    cwd: PathBuf::from(format!("/{prefix}/repo")),
                    repo_root: PathBuf::from(format!("/{prefix}/repo")),
                    branch: Some("develop".into()),
                    is_worktree: false,
                    shell_open: true,
                    archived: false,
                    archived_by_user: false,
                },
                SavedSession {
                    name: format!("{prefix}-child"),
                    cwd: PathBuf::from(format!("/{prefix}/child")),
                    repo_root: PathBuf::from(format!("/{prefix}/repo")),
                    branch: Some("feature/one".into()),
                    is_worktree: true,
                    shell_open: false,
                    archived: true,
                    archived_by_user: true,
                },
                SavedSession {
                    name: format!("{prefix}-missing"),
                    cwd: PathBuf::from(format!("/{prefix}/missing")),
                    repo_root: PathBuf::from(format!("/{prefix}/gone")),
                    branch: None,
                    is_worktree: true,
                    shell_open: true,
                    archived: false,
                    archived_by_user: true,
                },
            ],
        }
    }

    fn test_workspace(name: &str) -> crate::workspace::Workspace {
        crate::workspace::resolve(Some(name), None, &Config::default(), |message| {
            panic!("unexpected workspace warning: {message}")
        })
    }

    fn reconcile_legacy(session: &SavedSession) -> LegacyReconciliation {
        if session.name.ends_with("missing") {
            LegacyReconciliation::Unavailable {
                repository_cause: UnavailableCause::Missing,
                checkout_cause: UnavailableCause::Missing,
            }
        } else {
            LegacyReconciliation::Available {
                common_dir: PersistedPath::from_path(&session.repo_root.join(".git")),
                main_worktree: PersistedPath::from_path(&session.repo_root),
                checkout_path: PersistedPath::from_path(&session.cwd),
                observed_branch: session
                    .branch
                    .as_ref()
                    .map(|branch| format!("refs/heads/{branch}")),
                checkout_role: if session.is_worktree {
                    CheckoutRole::ManagedBranch
                } else {
                    CheckoutRole::Main
                },
                managed_by_baude: false,
            }
        }
    }

    fn assert_legacy_migration(base: &str) {
        let root = isolated_root(base);
        let workspace = test_workspace("claude");
        let selected = legacy_fixture(base);
        let dormant = legacy_fixture("dormant");
        let primary_path = root.join(workspace.state_file(base));
        let fallback_path = root.join(workspace.legacy_state_file(base).unwrap());
        let selected_bytes = serde_json::to_vec_pretty(&selected).unwrap();
        std::fs::write(&fallback_path, &selected_bytes).unwrap();

        let outcome = migrate_for_workspace_at(&root, base, &workspace, reconcile_legacy).unwrap();
        let LoadOutcome::NeedsDefaultMigration(source) = outcome else {
            panic!("expected converted legacy state awaiting the default-row migration");
        };
        let migrated = source.file().clone();
        assert!(primary_path.exists());
        assert_eq!(
            crate::testing::raw_schema_version(&primary_path),
            u64::from(LAST_V2_SCHEMA_VERSION),
            "the conversion saves at schema 3, never at schema 4 without the migration"
        );
        assert_eq!(source.bytes(), std::fs::read(&primary_path).unwrap());
        assert_eq!(source.source_path(), primary_path.as_path());
        assert_eq!(source.state_path(), primary_path.as_path());
        assert_eq!(std::fs::read(&fallback_path).unwrap(), selected_bytes);
        assert_eq!(
            migrated.state.repositories.len(),
            2,
            "shared identity groups sessions"
        );
        assert_eq!(
            migrated.state.checkouts.len(),
            3,
            "unavailable session is retained"
        );
        assert_eq!(
            migrated.state.checkouts[1].session.name,
            format!("{base}-child")
        );
        assert_eq!(
            migrated.state.checkouts[0].observed_branch.as_deref(),
            Some("refs/heads/develop"),
            "reconciliation must persist Git's full ref separately from the legacy display branch"
        );
        assert_eq!(
            migrated.state.checkouts[0].session.branch.as_deref(),
            Some("develop")
        );
        assert!(migrated.state.checkouts[1].session.archived);
        assert!(migrated.state.checkouts[1].session.archived_by_user);
        assert!(
            migrated
                .state
                .checkouts
                .iter()
                .all(|checkout| !checkout.managed_by_baude),
            "legacy is_worktree alone must not prove baude ownership"
        );

        let first_bytes = std::fs::read(&primary_path).unwrap();
        let second = migrate_for_workspace_at(&root, base, &workspace, reconcile_legacy).unwrap();
        let LoadOutcome::NeedsDefaultMigration(second) = second else {
            panic!("an unmigrated schema 3 file loads as NeedsDefaultMigration again");
        };
        assert_eq!(second.file(), &migrated);
        assert_eq!(std::fs::read(&primary_path).unwrap(), first_bytes);

        let dormant_bytes = serde_json::to_vec_pretty(&dormant).unwrap();
        std::fs::write(&fallback_path, &dormant_bytes).unwrap();
        let third = migrate_for_workspace_at(&root, base, &workspace, reconcile_legacy).unwrap();
        assert!(matches!(third, LoadOutcome::NeedsDefaultMigration(_)));
        assert_eq!(std::fs::read(&fallback_path).unwrap(), dormant_bytes);
    }

    #[test]
    fn legacy_migration_local() {
        assert_legacy_migration("state");
    }

    #[test]
    fn legacy_migration_daemon() {
        assert_legacy_migration("daemon-state");
    }

    #[test]
    fn legacy_migration_retains_duplicate_main_and_linked_sessions() {
        let mut legacy = legacy_fixture("duplicates");
        legacy.sessions.push(legacy.sessions[0].clone());
        legacy.sessions.push(legacy.sessions[1].clone());

        let migrated = migrate_legacy(legacy, &mut reconcile_legacy).unwrap();
        assert_eq!(migrated.checkouts.len(), 5);
        let shared_repository = migrated.checkouts[0].repository_key;
        assert_eq!(
            migrated
                .checkouts
                .iter()
                .filter(|checkout| {
                    checkout.repository_key == shared_repository
                        && checkout.role == CheckoutRole::Main
                })
                .count(),
            1
        );
        migrated.validate().unwrap();
        migrated.validate_lifecycle_views().unwrap();
    }

    #[test]
    fn atomic_load_errors_are_not_first_run() {
        let root = isolated_root("atomic-load");
        let workspace = test_workspace("claude");
        let primary = root.join(workspace.state_file("state"));

        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy).unwrap(),
            LoadOutcome::Missing
        ));

        for bytes in [b"{".as_slice(), b"not json".as_slice()] {
            std::fs::write(&primary, bytes).unwrap();
            assert!(matches!(
                load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy),
                Err(LoadError::Malformed { ref path, .. }) if path == &primary
            ));
        }

        std::fs::write(
            &primary,
            br#"{"schema_version":99,"state":{"next_repository_key":1,"next_checkout_key":1,"next_first_seen_order":1,"repositories":[],"checkouts":[]}}"#,
        )
        .unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy),
            Err(LoadError::UnsupportedVersion { ref path, version: 99 }) if path == &primary
        ));

        std::fs::write(&primary, br#"{"schema_version":1,"state":{}}"#).unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy),
            Err(LoadError::Malformed { ref path, .. }) if path == &primary
        ));

        let mut invalid = current_fixture("invalid");
        invalid
            .state
            .repositories
            .push(invalid.state.repositories[0].clone());
        std::fs::write(&primary, serde_json::to_vec_pretty(&invalid).unwrap()).unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy),
            Err(LoadError::InvalidState { ref path, .. }) if path == &primary
        ));

        let mut unknown_current = serde_json::to_value(current_fixture("strict-v3")).unwrap();
        unknown_current["state"]["unexpected"] = serde_json::json!(true);
        std::fs::write(&primary, serde_json::to_vec(&unknown_current).unwrap()).unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy),
            Err(LoadError::Malformed { ref path, .. }) if path == &primary
        ));

        std::fs::remove_file(&primary).unwrap();
        std::fs::create_dir(&primary).unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy),
            Err(LoadError::Read { ref path, .. }) if path == &primary
        ));
    }

    #[test]
    fn second_workspace_owner_cannot_load_while_writer_lock_is_held() {
        let root = isolated_root("writer-lock");
        let workspace = test_workspace("claude");
        let destination = root.join(workspace.state_file("state"));
        let lock_path = lock_path(&destination);
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        lock.try_lock().unwrap();

        // A held lock is NOT a damaged state file: it must arrive as its own
        // variant so callers can say "another baude owns this workspace"
        // instead of sending the user off to repair a healthy file (#71).
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, reconcile_legacy),
            Err(LoadError::Locked { ref path, holder: None }) if path == &lock_path
        ));
        lock.unlock().unwrap();
    }

    /// The holder stamps its pid so the refusal can name the process to quit.
    #[test]
    fn held_state_lock_records_holder_pid() {
        let root = isolated_root("writer-lock-pid");
        let workspace = test_workspace("claude");
        let destination = root.join(workspace.state_file("state"));
        let lock_path = lock_path(&destination);

        hold_state_lock(&destination).expect("first owner takes the lock");
        assert_eq!(
            std::fs::read_to_string(&lock_path).unwrap().trim(),
            std::process::id().to_string()
        );
        assert_eq!(lock_holder_pid(&lock_path), Some(std::process::id()));

        // Same process re-entering is the cached no-op, not a second claim.
        hold_state_lock(&destination).expect("re-entrant claim is a no-op");

        release_state_lock_for_test(&destination);
    }

    /// WLOCK-04: contention is decided by `try_lock`, never by lock-file
    /// existence. A prior owner that exited leaves its lock FILE (and a stale
    /// pid stamp) on disk, but the OS lock died with the process — reopening
    /// must succeed and re-stamp the current pid, without anyone ever having
    /// to delete the leftover file (D-12).
    #[test]
    fn reopen_claims_lock_when_leftover_file_outlives_released_os_lock() {
        let root = isolated_root("leftover-lock");
        let workspace = test_workspace("claude");
        let destination = root.join(workspace.state_file("state"));
        let lock_path = lock_path(&destination);
        std::fs::create_dir_all(destination.parent().unwrap()).unwrap();

        // Simulate the PRIOR owner with a RAW file handle, never via
        // hold_state_lock: the re-entrant cache would return Ok early and the
        // test would exercise the cache, not the leftover-file path.
        let mut lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        lock.try_lock().unwrap();
        writeln!(lock, "999999").unwrap();
        lock.flush().unwrap();

        // The prior owner exits: the OS lock evaporates, the file stays.
        drop(lock);
        assert!(
            lock_path.exists(),
            "lock file must survive the OS lock release"
        );
        assert_eq!(lock_holder_pid(&lock_path), Some(999_999));

        // Reopen succeeds despite the leftover file and re-stamps our pid.
        hold_state_lock(&destination).expect("leftover lock file must not block reopen");
        assert_eq!(
            std::fs::read_to_string(&lock_path).unwrap().trim(),
            std::process::id().to_string()
        );

        release_state_lock_for_test(&destination);
    }

    #[test]
    fn atomic_replacement_preserves_old_bytes_and_owned_temp_only() {
        let root = isolated_root("atomic-replace");
        let destination = root.join("state-claude.json");
        let old = b"old destination bytes";
        let fixture = current_fixture("replacement");

        for failure in [
            AtomicFailure::Write,
            AtomicFailure::Sync,
            AtomicFailure::Rename,
        ] {
            std::fs::write(&destination, old).unwrap();
            assert!(save_current_at_test(
                &root,
                "state-claude.json",
                &fixture,
                Some(failure),
                None,
            )
            .is_err());
            assert_eq!(std::fs::read(&destination).unwrap(), old);
            assert!(
                std::fs::read_dir(&root)
                    .unwrap()
                    .filter_map(|entry| entry.ok())
                    .all(|entry| !entry.file_name().to_string_lossy().contains(".tmp-")),
                "failed attempt must clean only its owned temp"
            );
        }

        std::fs::write(&destination, old).unwrap();
        assert!(save_current_at_test(
            &root,
            "state-claude.json",
            &fixture,
            Some(AtomicFailure::DirectorySync),
            None,
        )
        .is_err());
        assert_eq!(
            load_current_at(&root, "state-claude.json").unwrap(),
            fixture,
            "a post-rename sync error is reported even though the rename is already visible"
        );

        let collision = root.join(".state-claude.json.tmp-collision");
        std::fs::write(&collision, b"other writer").unwrap();
        save_current_at_test(
            &root,
            "state-claude.json",
            &fixture,
            None,
            Some(collision.clone()),
        )
        .unwrap();
        assert_eq!(std::fs::read(&collision).unwrap(), b"other writer");
        assert_eq!(
            load_current_at(&root, "state-claude.json").unwrap(),
            fixture
        );

        std::fs::remove_file(&destination).unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(
                &root,
                "state",
                &test_workspace("claude"),
                reconcile_legacy
            )
            .unwrap(),
            LoadOutcome::Missing
        ));
    }

    #[test]
    fn current_round_trip() {
        let claude_root = isolated_root("current-claude");
        let opencode_root = isolated_root("current-opencode");
        let claude = current_fixture("claude");
        let opencode = current_fixture("opencode");
        save_current_at(&claude_root, "state-claude.json", &claude).unwrap();
        save_current_at(&opencode_root, "state-opencode.json", &opencode).unwrap();
        assert_eq!(
            load_current_at(&claude_root, "state-claude.json").unwrap(),
            claude
        );
        assert_eq!(
            load_current_at(&opencode_root, "state-opencode.json").unwrap(),
            opencode
        );
        assert_ne!(
            claude.state.repositories[0].observed_main_worktree,
            opencode.state.repositories[0].observed_main_worktree
        );
        assert_eq!(
            claude.state.standalone_sessions[0].session.name,
            "claude-standalone"
        );
        assert!(matches!(
            claude.state.standalone_sessions[0].lifecycle(),
            StandaloneLifecycle::Running(_)
        ));
        assert!(claude.state.standalone_sessions[0]
            .owned_runtime()
            .is_some());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_path_round_trip() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let root = isolated_root("non-utf8");
        let original = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/repo-\xff".to_vec()));
        let persisted = PersistedPath::from_path(&original);
        assert_eq!(persisted.as_bytes(), original.as_os_str().as_bytes());
        let mut fixture = current_fixture("bytes");
        fixture.state.repositories[0].observed_common_dir = persisted.clone();
        fixture.state.repositories[0].observed_main_worktree = persisted.clone();
        fixture.state.checkouts[0].observed_path = persisted.clone();
        fixture.state.checkouts[0].session.cwd = persisted.clone();
        fixture.state.checkouts[0].session.repo_root = persisted;
        fixture.state.checkouts[0].session.is_worktree = false;
        save_current_at(&root, "state-claude.json", &fixture).unwrap();
        let loaded = load_current_at(&root, "state-claude.json").unwrap();
        let reconciled = |path: &PersistedPath| path.to_path_buf();
        let reconstructed = reconciled(&loaded.state.checkouts[0].observed_path);
        assert_eq!(
            reconstructed.as_os_str().as_bytes(),
            original.as_os_str().as_bytes()
        );
    }

    #[test]
    fn auto_archive_ms_resolves_env_then_config_then_default() {
        std::env::remove_var("BAUDED_AUTO_ARCHIVE_MIN");
        let mut c = Config::default();
        assert_eq!(c.auto_archive_ms(), crate::session::AUTO_ARCHIVE_IDLE_MS);
        c.auto_archive_minutes = Some(5);
        assert_eq!(c.auto_archive_ms(), 5 * 60_000);
        c.auto_archive_minutes = Some(0);
        assert_eq!(c.auto_archive_ms(), 0, "0 disables auto-archiving");
        std::env::set_var("BAUDED_AUTO_ARCHIVE_MIN", "1");
        assert_eq!(c.auto_archive_ms(), 60_000, "env overrides config");
        std::env::remove_var("BAUDED_AUTO_ARCHIVE_MIN");
    }

    #[test]
    fn lifecycle_schema_v1_migrates_protected_states_to_v3() {
        assert_eq!(LAST_V2_SCHEMA_VERSION, 3);
        assert_eq!(SCHEMA_VERSION, 4);
        let root = isolated_root("lifecycle-schema-v2");
        let workspace = test_workspace("claude");
        let file = workspace.state_file("state");
        let legacy = schema_v1_protected_fixture();
        std::fs::write(
            root.join(&file),
            serde_json::to_vec_pretty(&legacy).unwrap(),
        )
        .unwrap();

        let first = load_for_workspace_strict_at(&root, "state", &workspace, |_| {
            panic!("schema-v1 migration must not use flat legacy reconciliation")
        })
        .unwrap();
        let LoadOutcome::NeedsDefaultMigration(first) = first else {
            panic!("schema-v1 input was not converted")
        };
        assert_eq!(crate::testing::raw_schema_version(&root.join(&file)), 3);
        let first = first.file().clone();
        assert!(first.state.checkouts.iter().all(|checkout| {
            checkout.lifecycle().is_protected() && !checkout.lifecycle().is_launchable()
        }));
        let first_bytes = std::fs::read(root.join(&file)).unwrap();
        let second =
            load_for_workspace_strict_at(&root, "state", &workspace, |_| unreachable!()).unwrap();
        assert!(matches!(second, LoadOutcome::NeedsDefaultMigration(_)));
        assert_eq!(std::fs::read(root.join(&file)).unwrap(), first_bytes);

        let malformed = malformed_schema_v1_ownership_fixture();
        std::fs::write(root.join(&file), serde_json::to_vec(&malformed).unwrap()).unwrap();
        assert!(
            load_for_workspace_strict_at(&root, "state", &workspace, |_| unreachable!()).is_err()
        );
    }

    #[test]
    fn schema_v2_migrates_strictly_to_v3() {
        let root = isolated_root("schema-v2-to-v3");
        let workspace = test_workspace("claude");
        let file = workspace.state_file("state");
        let legacy = schema_v2_fixture();
        std::fs::write(
            root.join(&file),
            serde_json::to_vec_pretty(&legacy).unwrap(),
        )
        .unwrap();

        let outcome = load_for_workspace_strict_at(&root, "state", &workspace, |_| {
            panic!("schema-v2 migration must not use flat legacy reconciliation")
        })
        .unwrap();
        let LoadOutcome::NeedsDefaultMigration(migrated) = outcome else {
            panic!("schema-v2 input was not converted")
        };
        let migrated = migrated.file().clone();
        assert_eq!(migrated.schema_version, 3);
        assert_eq!(crate::testing::raw_schema_version(&root.join(&file)), 3);
        assert_eq!(migrated.state.next_standalone_key, 1);
        assert!(migrated.state.standalone_sessions.is_empty());
        assert_eq!(migrated.state.checkouts, legacy.state.checkouts);

        let second =
            load_for_workspace_strict_at(&root, "state", &workspace, |_| unreachable!()).unwrap();
        let LoadOutcome::NeedsDefaultMigration(second) = second else {
            panic!("the converted schema 3 file still needs the default-row migration");
        };
        assert_eq!(second.file(), &migrated);

        let mut malformed = serde_json::to_value(schema_v2_fixture()).unwrap();
        malformed["state"]["unexpected"] = serde_json::json!(true);
        std::fs::write(root.join(&file), serde_json::to_vec(&malformed).unwrap()).unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, |_| unreachable!()),
            Err(LoadError::Malformed { .. })
        ));

        let mut contradictory = schema_v2_fixture();
        let runtime = current_fixture("invalid-owner").state.standalone_sessions[0]
            .owned_runtime()
            .unwrap()
            .clone();
        contradictory.state.checkouts[0].set_owned_runtime(Some(runtime));
        std::fs::write(
            root.join(&file),
            serde_json::to_vec(&contradictory).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            load_for_workspace_strict_at(&root, "state", &workspace, |_| unreachable!()),
            Err(LoadError::InvalidState { .. })
        ));
    }

    // ---- schema 3 backup (plan 25-01 Task 2) ----

    /// A state file as v2.x wrote it, at schema 3.
    fn schema3_bytes(prefix: &str) -> Vec<u8> {
        serde_json::to_vec_pretty(&StateFile {
            schema_version: LAST_V2_SCHEMA_VERSION,
            state: current_fixture(prefix).state,
        })
        .unwrap()
    }

    /// A root holding `state-claude.json` with schema 3 bytes, as the loader
    /// left it, and the state path and bytes.
    fn backup_case(label: &str) -> (crate::testing::FixtureRoot, PathBuf, Vec<u8>) {
        let root = isolated_root(label);
        let state = root.join("state-claude.json");
        let bytes = schema3_bytes(label);
        std::fs::write(&state, &bytes).unwrap();
        (root, state, bytes)
    }

    fn dir_names(root: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn backup_temps(root: &std::path::Path) -> Vec<String> {
        dir_names(root)
            .into_iter()
            .filter(|name| name.starts_with(".state-claude.json.schema3.bak.tmp-"))
            .collect()
    }

    fn absent(path: &std::path::Path) -> bool {
        matches!(
            std::fs::symlink_metadata(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        )
    }

    #[test]
    fn backup_writes_the_exact_bytes_and_leaves_no_temp() {
        let (root, state, bytes) = backup_case("backup-writes");
        let syncs = backup_directory_syncs_for_test();
        let outcome = write_schema3_backup(&state, &state, &bytes).unwrap();
        let backup = backup_path_for(&state);
        assert_eq!(outcome, BackupOutcome::Written(backup.clone()));
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert_eq!(
            dir_names(&root),
            ["state-claude.json", "state-claude.json.schema3.bak"]
        );
        assert_eq!(backup_directory_syncs_for_test(), syncs + 1);
    }

    /// D-KEEP: a downgrade and a week of v2 use leave a backup whose bytes
    /// differ from the current file; it is kept and the directory synced.
    #[test]
    fn backup_keeps_a_usable_backup_even_when_its_bytes_differ() {
        let (root, state, bytes) = backup_case("backup-keeps");
        let backup = backup_path_for(&state);
        let earlier = schema3_bytes("a-week-earlier");
        assert_ne!(earlier, bytes);
        std::fs::write(&backup, &earlier).unwrap();
        let syncs = backup_directory_syncs_for_test();
        let outcome = write_schema3_backup(&state, &state, &bytes).unwrap();
        assert_eq!(outcome, BackupOutcome::Kept(backup.clone()));
        assert_eq!(std::fs::read(&backup).unwrap(), earlier);
        assert_eq!(backup_directory_syncs_for_test(), syncs + 1);
        assert!(backup_temps(&root).is_empty());
    }

    fn assert_unusable(error: BackupError, backup: &std::path::Path, needle: &str) {
        let text = error.to_string();
        assert!(
            matches!(error.kind, BackupErrorKind::Unusable(_)),
            "{error:?}"
        );
        assert_eq!(error.path, backup);
        assert!(text.contains(&backup.display().to_string()), "{text}");
        assert!(text.contains("move it aside"), "{text}");
        assert!(text.contains(needle), "{text}");
    }

    #[test]
    fn backup_refuses_an_unusable_entry_without_touching_it() {
        // A directory, with a leftover backup temp that the sweep removes
        // even on the refusal path.
        {
            let (root, state, bytes) = backup_case("backup-refuses-dir");
            let backup = backup_path_for(&state);
            std::fs::create_dir(&backup).unwrap();
            let leftover = root.join(".state-claude.json.schema3.bak.tmp-9999-1");
            std::fs::write(&leftover, b"torn").unwrap();
            let error = write_schema3_backup(&state, &state, &bytes).unwrap_err();
            assert_unusable(error, &backup, "directory");
            assert!(backup.is_dir());
            assert!(std::fs::read_dir(&backup).unwrap().next().is_none());
            assert!(absent(&leftover), "the leftover temp is swept");
            assert!(backup_temps(&root).is_empty());
        }
        #[cfg(unix)]
        {
            // A symlink to a valid schema 3 file elsewhere: refused, not followed.
            let (root, state, bytes) = backup_case("backup-refuses-link");
            let outside = isolated_root("backup-refuses-link-target");
            let target = outside.join("state-claude.json");
            let target_bytes = schema3_bytes("outside");
            std::fs::write(&target, &target_bytes).unwrap();
            let backup = backup_path_for(&state);
            std::os::unix::fs::symlink(&target, &backup).unwrap();
            let error = write_schema3_backup(&state, &state, &bytes).unwrap_err();
            assert_unusable(error, &backup, "symlink");
            assert_eq!(std::fs::read_link(&backup).unwrap(), target);
            assert_eq!(std::fs::read(&target).unwrap(), target_bytes);
            assert!(backup_temps(&root).is_empty());

            // A dangling symlink.
            let (root, state, bytes) = backup_case("backup-refuses-dangling");
            let backup = backup_path_for(&state);
            let nowhere = root.join("nowhere");
            std::os::unix::fs::symlink(&nowhere, &backup).unwrap();
            let error = write_schema3_backup(&state, &state, &bytes).unwrap_err();
            assert_unusable(error, &backup, "symlink");
            assert_eq!(std::fs::read_link(&backup).unwrap(), nowhere);
            assert!(backup_temps(&root).is_empty());
        }
        // Malformed, the wrong schema, and a schema 3 file that fails validate().
        let mut invalid = current_fixture("invalid-backup");
        invalid
            .state
            .checkouts
            .push(invalid.state.checkouts[0].clone());
        let cases: [(&str, Vec<u8>, &str); 3] = [
            (
                "backup-refuses-truncated",
                b"{truncated".to_vec(),
                "malformed",
            ),
            (
                "backup-refuses-schema4",
                serde_json::to_vec_pretty(&current_fixture("schema4-backup")).unwrap(),
                "4",
            ),
            (
                "backup-refuses-invalid",
                serde_json::to_vec_pretty(&StateFile {
                    schema_version: LAST_V2_SCHEMA_VERSION,
                    state: invalid.state.clone(),
                })
                .unwrap(),
                "invalid",
            ),
        ];
        for (label, entry, needle) in cases {
            let (root, state, bytes) = backup_case(label);
            let backup = backup_path_for(&state);
            std::fs::write(&backup, &entry).unwrap();
            let error = write_schema3_backup(&state, &state, &bytes).unwrap_err();
            assert_unusable(error, &backup, needle);
            assert_eq!(std::fs::read(&backup).unwrap(), entry, "{label}");
            assert!(backup_temps(&root).is_empty(), "{label}");
        }
    }

    #[test]
    fn backup_reader_reports_absence_and_writes_nothing() {
        let (root, state, bytes) = backup_case("backup-reader");
        let backup = backup_path_for(&state);
        let before = dir_names(&root);
        assert!(read_schema3_backup(&backup).unwrap().is_none());
        assert_eq!(dir_names(&root), before);
        std::fs::write(&backup, &bytes).unwrap();
        let before = dir_names(&root);
        let read = read_schema3_backup(&backup).unwrap();
        assert_eq!(
            read,
            Some(serde_json::from_slice::<StateFile>(&bytes).unwrap())
        );
        assert_eq!(dir_names(&root), before, "no lock, temp or other entry");
    }

    #[test]
    fn backup_after_a_stop_after_temp_is_completed_on_rerun() {
        let (root, state, bytes) = backup_case("backup-stop-after-temp");
        let backup = backup_path_for(&state);
        {
            let _fault = fault_backups_for_test(BackupFault::StopAfterTemp);
            assert!(write_schema3_backup(&state, &state, &bytes).is_err());
        }
        assert_eq!(backup_temps(&root).len(), 1, "the synced temp is left");
        assert!(absent(&backup), "the backup name has no entry");
        let outcome = write_schema3_backup(&state, &state, &bytes).unwrap();
        assert!(outcome.written());
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert!(backup_temps(&root).is_empty());
    }

    /// Review L33@fdd35d1: a kill mid temp write leaves only a hidden torn
    /// temp, never a torn backup, and the next call finishes the job.
    #[test]
    fn backup_after_a_torn_temp_is_completed_on_rerun() {
        let (root, state, bytes) = backup_case("backup-torn-temp");
        let backup = backup_path_for(&state);
        {
            let _fault = fault_backups_for_test(BackupFault::TornTemp);
            assert!(write_schema3_backup(&state, &state, &bytes).is_err());
        }
        let temps = backup_temps(&root);
        assert_eq!(temps.len(), 1);
        assert_eq!(
            std::fs::read(root.join(&temps[0])).unwrap(),
            bytes[..bytes.len() / 2]
        );
        assert!(absent(&backup));
        let outcome = write_schema3_backup(&state, &state, &bytes).unwrap();
        assert!(outcome.written());
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert!(backup_temps(&root).is_empty());
    }

    /// Review L124@fdd35d1: the sweep runs before the inspection, so a rerun
    /// after a kill between the link and the temp's removal is Kept, leaves
    /// no temp and syncs the directory.
    #[test]
    fn backup_after_a_stop_after_link_is_kept_and_synced_on_rerun() {
        let (root, state, bytes) = backup_case("backup-stop-after-link");
        let backup = backup_path_for(&state);
        let syncs = backup_directory_syncs_for_test();
        {
            let _fault = fault_backups_for_test(BackupFault::StopAfterLink);
            assert!(write_schema3_backup(&state, &state, &bytes).is_err());
        }
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert_eq!(backup_temps(&root).len(), 1, "the temp is left");
        assert_eq!(backup_directory_syncs_for_test(), syncs, "no sync yet");
        let outcome = write_schema3_backup(&state, &state, &bytes).unwrap();
        assert_eq!(outcome, BackupOutcome::Kept(backup.clone()));
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert!(backup_temps(&root).is_empty(), "{:?}", dir_names(&root));
        assert_eq!(backup_directory_syncs_for_test(), syncs + 1);
    }

    /// Review L32@82942f6: an entry that appears between the inspection and
    /// the link is never replaced and is judged by the usable-backup rule.
    #[test]
    fn backup_publish_never_replaces_an_entry_that_appears_after_inspection() {
        let racer = schema3_bytes("racing-writer");
        for (label, entry, kept) in [
            ("backup-race-valid", racer.clone(), true),
            ("backup-race-truncated", b"{truncated".to_vec(), false),
        ] {
            let (root, state, bytes) = backup_case(label);
            let backup = backup_path_for(&state);
            let result = {
                let _fault = fault_backups_for_test(BackupFault::RaceBeforePublish(entry.clone()));
                write_schema3_backup(&state, &state, &bytes)
            };
            if kept {
                assert_eq!(result.unwrap(), BackupOutcome::Kept(backup.clone()));
            } else {
                assert_unusable(result.unwrap_err(), &backup, "malformed");
            }
            assert_eq!(std::fs::read(&backup).unwrap(), entry, "{label}");
            assert!(backup_temps(&root).is_empty(), "{label}");
        }
    }

    /// Where hard links are unsupported, the real platform exclusive rename
    /// publishes the synced temp and refuses an entry that raced in.
    #[test]
    fn backup_without_hard_links_publishes_by_exclusive_rename() {
        let (root, state, bytes) = backup_case("backup-exclusive-rename");
        let backup = backup_path_for(&state);
        let syncs = backup_directory_syncs_for_test();
        let outcome = {
            let _fault = fault_backups_for_test(BackupFault::LinkUnsupported);
            write_schema3_backup(&state, &state, &bytes).unwrap()
        };
        assert_eq!(outcome, BackupOutcome::Written(backup.clone()));
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert!(backup_temps(&root).is_empty());
        assert_eq!(backup_directory_syncs_for_test(), syncs + 1);

        let racer = schema3_bytes("racing-rename");
        for (label, entry, kept) in [
            ("backup-rename-race-valid", racer.clone(), true),
            (
                "backup-rename-race-truncated",
                b"{truncated".to_vec(),
                false,
            ),
        ] {
            let (root, state, bytes) = backup_case(label);
            let backup = backup_path_for(&state);
            let result = {
                let _fault =
                    fault_backups_for_test(BackupFault::RaceBeforeExclusiveRename(entry.clone()));
                write_schema3_backup(&state, &state, &bytes)
            };
            if kept {
                assert_eq!(result.unwrap(), BackupOutcome::Kept(backup.clone()));
            } else {
                assert_unusable(result.unwrap_err(), &backup, "malformed");
            }
            assert_eq!(std::fs::read(&backup).unwrap(), entry, "{label}");
            assert!(backup_temps(&root).is_empty(), "{label}");
        }
    }

    #[test]
    fn backup_without_any_atomic_publish_refuses_before_the_name_exists() {
        let (root, state, bytes) = backup_case("backup-no-atomic-publish");
        let backup = backup_path_for(&state);
        let _fault = fault_backups_for_test(BackupFault::NoExclusiveRename);
        let error = write_schema3_backup(&state, &state, &bytes).unwrap_err();
        let text = error.to_string();
        match &error.kind {
            BackupErrorKind::NoAtomicPublish { copy_from } => assert_eq!(copy_from, &state),
            other => panic!("expected NoAtomicPublish, got {other:?}"),
        }
        assert!(
            text.contains(&format!("copy {} to {}", state.display(), backup.display())),
            "{text}"
        );
        assert!(absent(&backup), "the backup name never appears");
        assert!(backup_temps(&root).is_empty());

        // Following the instruction is enough: the copy is kept.
        std::fs::copy(&state, &backup).unwrap();
        let outcome = write_schema3_backup(&state, &state, &bytes).unwrap();
        assert_eq!(outcome, BackupOutcome::Kept(backup.clone()));
    }

    #[test]
    fn backup_write_failure_publishes_nothing() {
        let (root, state, bytes) = backup_case("backup-write-failure");
        let backup = backup_path_for(&state);
        let error = {
            let _fault = fault_backups_for_test(BackupFault::Write);
            write_schema3_backup(&state, &state, &bytes).unwrap_err()
        };
        assert!(
            error.to_string().contains(&backup.display().to_string()),
            "{error}"
        );
        assert!(absent(&backup));
        assert!(backup_temps(&root).is_empty());
    }

    // ---- loader, migration writer and leftovers (plan 25-01 Task 3) ----

    fn claude_state(root: &std::path::Path) -> PathBuf {
        root.join(test_workspace("claude").state_file("state"))
    }

    /// MIGR-04, D-OLDBIN: a newer schema is refused with exactly the message
    /// v2.8.1 gives a schema 4 file, empty or populated, and nothing but the
    /// lock is written.
    #[test]
    fn schema_newer_than_supported_is_refused_unchanged() {
        const { assert!(SCHEMA_VERSION > LAST_V2_SCHEMA_VERSION) };
        let newer = u64::from(SCHEMA_VERSION) + 1;
        let empty = serde_json::json!({
            "schema_version": newer,
            "state": serde_json::to_value(RepositoryState::default()).unwrap(),
        });
        let mut populated = serde_json::to_value(current_fixture("newer")).unwrap();
        populated["schema_version"] = serde_json::json!(newer);
        for (label, value) in [
            ("schema-newer-empty", empty),
            ("schema-newer-populated", populated),
        ] {
            let root = isolated_root(label);
            let path = claude_state(&root);
            let bytes = serde_json::to_vec_pretty(&value).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            let error = load_for_workspace_strict_at(
                &root,
                "state",
                &test_workspace("claude"),
                reconcile_legacy,
            )
            .unwrap_err();
            assert!(
                matches!(&error, LoadError::UnsupportedVersion { path: p, version: 5 } if p == &path),
                "{error:?}"
            );
            assert_eq!(
                error.to_string(),
                format!("unsupported state schema version 5 in {}", path.display())
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{label}");
            assert_eq!(
                dir_names(&root),
                [".state-claude.json.lock", "state-claude.json"],
                "{label}: no backup and no temp"
            );
            release_state_lock_for_test(&path);
        }
    }

    #[test]
    fn schema_version_that_is_not_an_unsigned_integer_is_malformed() {
        for (index, version) in [
            serde_json::json!("4"),
            serde_json::json!(-1),
            serde_json::json!(4.0),
        ]
        .into_iter()
        .enumerate()
        {
            let root = isolated_root(&format!("schema-not-unsigned-{index}"));
            let path = claude_state(&root);
            let mut value = serde_json::to_value(current_fixture("not-unsigned")).unwrap();
            value["schema_version"] = version.clone();
            let bytes = serde_json::to_vec_pretty(&value).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            let result = load_for_workspace_strict_at(
                &root,
                "state",
                &test_workspace("claude"),
                reconcile_legacy,
            );
            assert!(
                matches!(&result, Err(LoadError::Malformed { path: p, .. }) if p == &path),
                "{version}: {result:?}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{version}");
            release_state_lock_for_test(&path);
        }
    }

    /// RESEARCH Pitfall 8, review L35@fdd35d1: the scanner's reader tells a
    /// schema 3 file from a schema 4 one, takes no lock and sweeps nothing.
    #[test]
    fn named_reader_reports_schema3_and_reads_schema4() {
        let root = isolated_root("named-reader");
        let schema3 = schema3_bytes("named-three");
        std::fs::write(root.join("state-claude.json"), &schema3).unwrap();
        let planted = root.join(".state-claude.json.schema4.tmp-9999-1");
        std::fs::write(&planted, b"").unwrap();
        let before = dir_names(&root);
        assert_eq!(
            load_named_at(&root, "state-claude.json").unwrap(),
            NamedLoad::Unmigrated(serde_json::from_slice(&schema3).unwrap())
        );
        assert_eq!(dir_names(&root), before);

        let current = current_fixture("named-four");
        std::fs::write(
            root.join("state-claude.json"),
            serde_json::to_vec_pretty(&current).unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_named_at(&root, "state-claude.json").unwrap(),
            NamedLoad::Current(current)
        );
        assert_eq!(dir_names(&root), before, "no lock file, nothing swept");
        assert!(planted.exists());
    }

    #[test]
    fn load_current_at_refuses_an_unmigrated_schema3_file() {
        let root = isolated_root("current-refuses-schema3");
        let path = root.join("state-claude.json");
        std::fs::write(&path, schema3_bytes("unmigrated")).unwrap();
        let error = load_current_at(&root, "state-claude.json")
            .unwrap_err()
            .to_string();
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(error.contains("has not been migrated"), "{error}");
    }

    /// The staged file a migration writes.
    fn staged_schema4(prefix: &str) -> StateFile {
        let staged = current_fixture(prefix);
        assert_eq!(staged.schema_version, SCHEMA_VERSION);
        staged
    }

    #[test]
    fn migrated_save_sweeps_its_own_stale_temps_and_no_other() {
        let root = isolated_root("migrated-save-sweeps");
        let path = root.join("state-claude.json");
        std::fs::write(&path, schema3_bytes("before-migration")).unwrap();
        hold_state_lock(&path).unwrap();
        let stale = root.join(".state-claude.json.schema4.tmp-9999-1");
        let ordinary = root.join(".state-claude.json.tmp-9999-2");
        std::fs::write(&stale, b"half a migration").unwrap();
        std::fs::write(&ordinary, b"an ordinary save").unwrap();
        let staged = staged_schema4("migrated-save");
        save_migrated(&path, &staged, None).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            serde_json::to_vec_pretty(&staged).unwrap()
        );
        assert!(!stale.exists(), "the migration's stale temp is swept");
        assert_eq!(std::fs::read(&ordinary).unwrap(), b"an ordinary save");
        release_state_lock_for_test(&path);
    }

    /// Reviews L125@fdd35d1 and L122@2c4a1bd: a retry after a temp-name
    /// collision stays in the migration namespace, and the collision entry
    /// is gone when the write returns; an ordinary save keeps its own
    /// namespace and leaves its collision entry alone.
    #[test]
    fn migrated_save_retries_inside_its_namespace() {
        let root = isolated_root("migrated-save-retries");
        let path = root.join("state-claude.json");
        std::fs::write(&path, schema3_bytes("before-retry")).unwrap();
        hold_state_lock(&path).unwrap();
        let staged = staged_schema4("migrated-retry");
        let _ = created_temps_for_test();
        // The first candidate takes the next sequence number and the seam
        // puts an entry there, so the writer's own temp carries a later one.
        let first = NEXT_TEMP.load(Ordering::Relaxed);
        {
            let _collide = collide_first_temp_for_test();
            save_migrated(&path, &staged, None).unwrap();
        }
        let created = created_temps_for_test();
        assert_eq!(created.len(), 1, "{created:?}");
        assert!(
            !created[0].to_string_lossy().ends_with(&format!("-{first}")),
            "the writer retried past the collision at sequence {first}: {created:?}"
        );
        for temp in &created {
            let name = temp.file_name().unwrap().to_string_lossy();
            assert!(
                name.starts_with(".state-claude.json.schema4.tmp-"),
                "{name}"
            );
        }
        assert_eq!(
            std::fs::read(&path).unwrap(),
            serde_json::to_vec_pretty(&staged).unwrap()
        );
        assert!(
            dir_names(&root)
                .iter()
                .all(|name| !name.starts_with(".state-claude.json.schema4.tmp-")),
            "the collision entry is swept once the write committed: {:?}",
            dir_names(&root)
        );

        let first = NEXT_TEMP.load(Ordering::Relaxed);
        {
            let _collide = collide_first_temp_for_test();
            save_current_at_status(&root, "state-claude.json", &staged).unwrap();
        }
        let created = created_temps_for_test();
        assert_eq!(created.len(), 1, "{created:?}");
        assert!(
            !created[0].to_string_lossy().ends_with(&format!("-{first}")),
            "the ordinary writer retried past sequence {first}: {created:?}"
        );
        for temp in &created {
            let name = temp.file_name().unwrap().to_string_lossy();
            assert!(name.starts_with(".state-claude.json.tmp-"), "{name}");
        }
        let ordinary: Vec<_> = dir_names(&root)
            .into_iter()
            .filter(|name| name.starts_with(".state-claude.json.tmp-"))
            .collect();
        assert_eq!(
            ordinary.len(),
            1,
            "the ordinary collision entry stays: {ordinary:?}"
        );
        release_state_lock_for_test(&path);
    }

    /// Review L122@2c4a1bd: a locked load of a schema 4 file removes this
    /// file's migration leftovers and nothing else.
    #[test]
    fn current_load_sweeps_migration_leftovers_and_nothing_else() {
        let root = isolated_root("current-load-sweeps");
        let path = claude_state(&root);
        let current = current_fixture("swept");
        let current_bytes = serde_json::to_vec_pretty(&current).unwrap();
        std::fs::write(&path, &current_bytes).unwrap();
        let backup = backup_path_for(&path);
        let backup_bytes = schema3_bytes("kept-backup");
        std::fs::write(&backup, &backup_bytes).unwrap();
        let swept = [
            root.join(".state-claude.json.schema4.tmp-9999-1"),
            root.join(".state-claude.json.schema3.bak.tmp-9999-2"),
        ];
        let kept = [
            (
                root.join(".state-claude.json.tmp-9999-3"),
                b"ordinary".as_slice(),
            ),
            (
                root.join(".daemon-state-claude.json.schema4.tmp-9999-4"),
                b"the daemon's own".as_slice(),
            ),
        ];
        std::fs::write(&swept[0], b"").unwrap();
        std::fs::write(&swept[1], b"half a backup").unwrap();
        for (entry, bytes) in &kept {
            std::fs::write(entry, bytes).unwrap();
        }
        let loaded = load_for_workspace_strict_at(
            &root,
            "state",
            &test_workspace("claude"),
            reconcile_legacy,
        )
        .unwrap();
        assert_eq!(loaded, LoadOutcome::Current(current));
        assert_eq!(std::fs::read(&path).unwrap(), current_bytes);
        assert_eq!(std::fs::read(&backup).unwrap(), backup_bytes);
        for entry in &swept {
            assert!(!entry.exists(), "{} is swept", entry.display());
        }
        for (entry, bytes) in &kept {
            assert_eq!(std::fs::read(entry).unwrap(), *bytes, "{}", entry.display());
        }
        release_state_lock_for_test(&path);
    }

    #[test]
    fn idle_child_policy_env_override() {
        use super::{idle_child_policy_from, IdleChildPolicy};
        assert_eq!(
            idle_child_policy_from(Some("suspend"), Some("keep")),
            IdleChildPolicy::Suspend,
            "env wins over the config field"
        );
        assert_eq!(
            idle_child_policy_from(None, Some("stop")),
            IdleChildPolicy::Stop
        );
        assert_eq!(
            idle_child_policy_from(Some("STOP"), None),
            IdleChildPolicy::Stop
        );
        assert_eq!(
            idle_child_policy_from(Some("bogus"), Some("suspend")),
            IdleChildPolicy::Suspend,
            "an unknown env value is ignored, not treated as keep"
        );
        assert_eq!(idle_child_policy_from(None, None), IdleChildPolicy::Keep);
        let config = super::Config::default();
        assert_eq!(config.idle_child_policy(), IdleChildPolicy::Keep);
    }

    #[test]
    fn usage_poll_secs_option_parses() {
        use super::usage_poll_secs_from;
        assert_eq!(usage_poll_secs_from(None, Some(30)), Some(30));
        assert_eq!(usage_poll_secs_from(None, None), None);
        let config = super::Config {
            usage_poll_secs: Some(30),
            ..super::Config::default()
        };
        assert_eq!(config.usage_poll_secs(), Some(30));
    }

    #[test]
    fn usage_poll_secs_zero_disables() {
        use super::usage_poll_secs_from;
        assert_eq!(usage_poll_secs_from(Some("0"), Some(60)), Some(0));
        assert_eq!(usage_poll_secs_from(None, Some(0)), Some(0));
    }

    #[test]
    fn usage_poll_secs_env_override() {
        use super::usage_poll_secs_from;
        assert_eq!(
            usage_poll_secs_from(Some("30"), Some(60)),
            Some(30),
            "env wins"
        );
        assert_eq!(
            usage_poll_secs_from(Some("not-a-number"), Some(60)),
            Some(60),
            "an unparseable env value falls back to the field"
        );
        assert_eq!(usage_poll_secs_from(Some(" 15 "), None), Some(15));
    }

    /// The fixed state the schema 3 golden pins: one repository with a main
    /// checkout row that followed a switch, the way v2 recorded it, and a
    /// linked baude-made checkout row, plus one standalone session. Every
    /// path is a fixed fake path, never a machine path.
    ///
    /// The v2.8.1 tag compiled this same builder, character for character,
    /// to produce `testdata/schema3-golden.json`; keep the two in step.
    fn schema3_golden_state() -> crate::repository::RepositoryState {
        use std::path::PathBuf;
        let mut state = crate::repository::RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        let main = PathBuf::from("/w/maxwells-wallet");
        let linked =
            PathBuf::from("/w/.baude-worktrees/claude/maxwells-wallet/gsd-v2.3-milestone-close");
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(&main.join(".git")),
            observed_main_worktree: PersistedPath::from_path(&main),
            first_seen_order: repository_order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        let main_key = state.allocate_checkout_key().unwrap();
        let main_order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            main_key,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            PersistedPath::from_path(&main),
            Some("refs/heads/claude/deps-sweep-in-range".into()),
            main_order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: "maxwells-wallet".into(),
                cwd: PersistedPath::from_path(&main),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("claude/deps-sweep-in-range".into()),
                is_worktree: false,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
        let linked_key = state.allocate_checkout_key().unwrap();
        let linked_order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            linked_key,
            repository,
            CheckoutRole::ManagedBranch,
            true,
            PersistedPath::from_path(&linked),
            Some("refs/heads/gsd/v2.3-milestone-close".into()),
            linked_order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: "maxwells-wallet:gsd/v2.3-milestone-close".into(),
                cwd: PersistedPath::from_path(&linked),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("gsd/v2.3-milestone-close".into()),
                is_worktree: true,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
        let standalone = state.allocate_standalone_key().unwrap();
        let standalone_order = state.allocate_first_seen_order().unwrap();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            standalone,
            PersistedPath::from_path(&PathBuf::from("/w/scratch")),
            standalone_order,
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
        state
    }

    /// The checks every schema 3 golden gets: v3 serializing `state` at
    /// schema 3 writes `golden` byte for byte, `golden` parses back to the
    /// same value, and the loader takes `golden` as a file to migrate.
    fn assert_schema3_golden(state: crate::repository::RepositoryState, golden: &[u8], tag: &str) {
        let fixed = StateFile {
            schema_version: 3,
            state,
        };
        let written = serde_json::to_vec_pretty(&fixed).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&written),
            String::from_utf8_lossy(golden),
            "v3 writes the schema 3 bytes {tag} wrote"
        );
        assert_eq!(written.as_slice(), golden);

        let parsed: StateFile = serde_json::from_slice(golden).unwrap();
        assert_eq!(parsed, fixed);

        let root = isolated_root(&format!("schema3-golden-{tag}"));
        let workspace = test_workspace("claude");
        let path = root.join(workspace.state_file("state"));
        std::fs::write(&path, golden).unwrap();
        let outcome =
            load_for_workspace_strict_at(&root, "state", &workspace, |_| unreachable!()).unwrap();
        let LoadOutcome::NeedsDefaultMigration(source) = outcome else {
            panic!("the {tag} schema 3 bytes load as NeedsDefaultMigration, got {outcome:?}");
        };
        assert_eq!(source.file(), &fixed);
        assert_eq!(source.bytes(), golden);
        release_state_lock_for_test(&path);
    }

    /// Review L54@82942f6, T-25-38: the schema 3 bytes v3 writes are the
    /// bytes released v2.8.1 writes and reads.
    ///
    /// v3 still writes schema 3 in two places: the v1, v2 and unversioned
    /// conversions save their result at schema 3 before the default-row
    /// migration runs, and the `.schema3.bak` backup is what a downgrade
    /// copies back. v2's `deny_unknown_fields` refuses any field v3 might
    /// add, so a change to the persisted types would make those files
    /// unreadable to v2 without any v3 test noticing. The golden was
    /// produced by the v2.8.1 tag itself, commit 0c64963, never by this
    /// tree: this builder and a capture test were appended to that tag's
    /// `persist.rs` in a scratch worktree, which wrote
    /// `serde_json::to_vec_pretty(&StateFile::new(schema3_golden_state()))`,
    /// and `StateFile::new` stamps 3 there. Plan 25-02's SUMMARY holds both,
    /// so the golden can be regenerated. It pins only a friendly state; the
    /// v2.9.0 golden below pins the shapes real files carry.
    #[test]
    fn schema3_golden_bytes_are_what_v2_8_1_wrote() {
        assert_schema3_golden(
            schema3_golden_state(),
            include_bytes!("../testdata/schema3-golden.json"),
            "v2.8.1",
        );
    }

    /// The fixed state the v2.9.0 schema 3 golden pins, in the shapes a
    /// real v2 file carries: a drifted PrimaryDefault main row running with
    /// its owned agent and shell, a resume id and the shell open; an
    /// archived baude-made linked row with a resume id; a user-owned linked
    /// row protected by a branch change; a linked row whose close stopped
    /// part of its runtime; a second repository whose main folder is gone;
    /// and standalones that ran, run and went missing. Every path, pid and
    /// id is a fixed fake value, never a machine value.
    ///
    /// The v2.9.0 tag compiled this same builder, character for character,
    /// to produce `testdata/schema3-golden-v2.9.0.json`; keep the two in
    /// step.
    fn schema3_realistic_golden_state() -> crate::repository::RepositoryState {
        use std::path::PathBuf;
        let identity = |pid: u32| ProcessIdentity {
            pid,
            start_time: 1_764_000_000_000_000 + u64::from(pid),
            process_group: pid as i32,
            session: pid as i32,
        };
        let second = RuntimeGeneration::initial().successor().unwrap();
        let mut state = crate::repository::RepositoryState::default();

        let wallet = state.allocate_repository_key().unwrap();
        let wallet_order = state.allocate_first_seen_order().unwrap();
        let main = PathBuf::from("/w/maxwells-wallet");
        state.repositories.push(SavedRepository {
            key: wallet,
            observed_common_dir: PersistedPath::from_path(&main.join(".git")),
            observed_main_worktree: PersistedPath::from_path(&main),
            first_seen_order: wallet_order,
            health: RepositoryHealth::Available,
            physical_key: wallet.get().to_string(),
        });
        let main_key = state.allocate_checkout_key().unwrap();
        let main_order = state.allocate_first_seen_order().unwrap();
        let mut running = SavedCheckout::new(
            main_key,
            wallet,
            CheckoutRole::PrimaryDefault,
            false,
            PersistedPath::from_path(&main),
            Some("refs/heads/claude/deps-sweep-in-range".into()),
            main_order,
            CheckoutLifecycle::Running(second),
            RetainedSessionState {
                name: "maxwells-wallet".into(),
                cwd: PersistedPath::from_path(&main),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("claude/deps-sweep-in-range".into()),
                is_worktree: false,
                shell_open: true,
                archived: false,
                archived_by_user: false,
                resume_id: Some("0b9d6c1e-5a43-4f2e-9d7a-2c8e41f0a6b3".into()),
            },
        );
        running.set_owned_runtime(Some(OwnedRuntime {
            generation: second,
            agent: identity(41_001),
            shell: ShellOwnership::Owned(identity(41_002)),
        }));
        state.checkouts.push(running);

        let made =
            PathBuf::from("/w/.baude-worktrees/claude/maxwells-wallet/gsd-v2.3-milestone-close");
        let made_key = state.allocate_checkout_key().unwrap();
        let made_order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            made_key,
            wallet,
            CheckoutRole::ManagedBranch,
            true,
            PersistedPath::from_path(&made),
            Some("refs/heads/gsd/v2.3-milestone-close".into()),
            made_order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: "maxwells-wallet:gsd/v2.3-milestone-close".into(),
                cwd: PersistedPath::from_path(&made),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("gsd/v2.3-milestone-close".into()),
                is_worktree: true,
                shell_open: false,
                archived: true,
                archived_by_user: true,
                resume_id: Some("7f3a2e10-c4b8-4d6f-8e21-95b0d3c7a4e8".into()),
            },
        ));

        let owned = PathBuf::from("/w/maxwells-wallet-review");
        let owned_key = state.allocate_checkout_key().unwrap();
        let owned_order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            owned_key,
            wallet,
            CheckoutRole::ManagedBranch,
            false,
            PersistedPath::from_path(&owned),
            Some("refs/heads/review/budget-import".into()),
            owned_order,
            CheckoutLifecycle::Protected(UnavailableCause::BranchChanged {
                expected: Some("refs/heads/review/budget-import".into()),
                observed: Some("refs/heads/review/budget-export".into()),
            }),
            RetainedSessionState {
                name: "maxwells-wallet:review/budget-import".into(),
                cwd: PersistedPath::from_path(&owned),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("review/budget-import".into()),
                is_worktree: true,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));

        let stopping =
            PathBuf::from("/w/.baude-worktrees/claude/maxwells-wallet/fix-ledger-rounding");
        let stopping_key = state.allocate_checkout_key().unwrap();
        let stopping_order = state.allocate_first_seen_order().unwrap();
        let mut teardown = SavedCheckout::new(
            stopping_key,
            wallet,
            CheckoutRole::ManagedBranch,
            true,
            PersistedPath::from_path(&stopping),
            Some("refs/heads/fix/ledger-rounding".into()),
            stopping_order,
            CheckoutLifecycle::Protected(UnavailableCause::TeardownPending {
                agent_pid: Some(41_101),
                shell_pid: None,
                agent_identity: Some(identity(41_101)),
                shell_identity: None,
                agent_stopped: false,
                shell_stopped: true,
                detail: "agent did not exit within the close window".into(),
            }),
            RetainedSessionState {
                name: "maxwells-wallet:fix/ledger-rounding".into(),
                cwd: PersistedPath::from_path(&stopping),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("fix/ledger-rounding".into()),
                is_worktree: true,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: Some("c2e8f4a1-7b30-4e9c-a5d6-18f2b7e0c943".into()),
            },
        );
        teardown.set_owned_runtime(Some(OwnedRuntime {
            generation: RuntimeGeneration::initial(),
            agent: identity(41_101),
            shell: ShellOwnership::Closed,
        }));
        state.checkouts.push(teardown);

        let scorecard = state.allocate_repository_key().unwrap();
        let scorecard_order = state.allocate_first_seen_order().unwrap();
        let gone = PathBuf::from("/w/ai-scorecard");
        state.repositories.push(SavedRepository {
            key: scorecard,
            observed_common_dir: PersistedPath::from_path(&gone.join(".git")),
            observed_main_worktree: PersistedPath::from_path(&gone),
            first_seen_order: scorecard_order,
            health: RepositoryHealth::Unavailable(UnavailableCause::Missing),
            physical_key: scorecard.get().to_string(),
        });
        let gone_key = state.allocate_checkout_key().unwrap();
        let gone_order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            gone_key,
            scorecard,
            CheckoutRole::PrimaryDefault,
            false,
            PersistedPath::from_path(&gone),
            Some("refs/heads/gsd/v2.3-milestone-close".into()),
            gone_order,
            CheckoutLifecycle::Protected(UnavailableCause::Missing),
            RetainedSessionState {
                name: "ai-scorecard".into(),
                cwd: PersistedPath::from_path(&gone),
                repo_root: PersistedPath::from_path(&gone),
                branch: Some("gsd/v2.3-milestone-close".into()),
                is_worktree: false,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: Some("e41d0b7c-2f95-4a38-b6c1-0d7e93a5f218".into()),
            },
        ));

        let launched = state.allocate_standalone_key().unwrap();
        let launched_order = state.allocate_first_seen_order().unwrap();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            launched,
            PersistedPath::from_path(&PathBuf::from("/w/scratch")),
            launched_order,
            StandaloneLifecycle::Inactive,
            None,
            RetainedStandaloneSessionState {
                name: "scratch".into(),
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: Some("5d2c9e47-a1b6-4f03-8c7e-6b0a2f9d4e15".into()),
                ever_launched: true,
            },
        ));
        let live = state.allocate_standalone_key().unwrap();
        let live_order = state.allocate_first_seen_order().unwrap();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            live,
            PersistedPath::from_path(&PathBuf::from("/w/notes")),
            live_order,
            StandaloneLifecycle::Running(RuntimeGeneration::initial()),
            Some(OwnedRuntime {
                generation: RuntimeGeneration::initial(),
                agent: identity(41_201),
                shell: ShellOwnership::Owned(identity(41_202)),
            }),
            RetainedStandaloneSessionState {
                name: "notes".into(),
                shell_open: true,
                archived: false,
                archived_by_user: false,
                resume_id: Some("9a7e1f3b-d058-4c2a-b9e4-3f6c8d1a0b72".into()),
                ever_launched: true,
            },
        ));
        let missing = state.allocate_standalone_key().unwrap();
        let missing_order = state.allocate_first_seen_order().unwrap();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            missing,
            PersistedPath::from_path(&PathBuf::from("/w/old-notes")),
            missing_order,
            StandaloneLifecycle::Missing,
            None,
            RetainedStandaloneSessionState {
                name: "old-notes".into(),
                shell_open: false,
                archived: true,
                archived_by_user: false,
                resume_id: None,
                ever_launched: true,
            },
        ));
        state
    }

    /// Review 25 WR-03: the schema 3 bytes v3 writes are the bytes v2.9.0,
    /// the latest v2 release and so the downgrade target, writes and
    /// reads, for the shapes a real v2 file carries: running rows with
    /// their owned runtimes, resume ids, an open shell, archived rows,
    /// protected rows with their causes, an unavailable repository and
    /// standalones that ran, run and went missing. A serde change to any of
    /// those variants breaks a downgrade, and the v2.8.1 golden's friendly
    /// state would not notice.
    ///
    /// `testdata/schema3-golden-v2.9.0.json` was produced by the v2.9.0 tag
    /// itself, commit b0d65d9, never by this tree: the builder above and an
    /// ignored capture test were appended to that tag's `persist.rs` in a
    /// scratch worktree with its own target directory. The capture asserted
    /// that `StateFile::new` stamps 3, that both validators accept the
    /// state, and that the tag's own `load_current_at` reads the written
    /// bytes back equal, then wrote
    /// `serde_json::to_vec_pretty(&StateFile::new(schema3_realistic_golden_state()))`.
    /// The fix report for review 25 holds the capture test.
    #[test]
    fn schema3_golden_bytes_are_what_v2_9_0_wrote() {
        assert_schema3_golden(
            schema3_realistic_golden_state(),
            include_bytes!("../testdata/schema3-golden-v2.9.0.json"),
            "v2.9.0",
        );
    }
}
