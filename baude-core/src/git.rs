use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use crate::repository::SavedCheckout;

/// One checkout reported by Git's stable, NUL-delimited worktree inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Canonical Git-owned facts for a repository and the checkout containing the input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositorySnapshot {
    pub canonical_input: PathBuf,
    pub common_dir: PathBuf,
    pub main_worktree: PathBuf,
    pub selected_worktree: WorktreeRecord,
    pub worktrees: Vec<WorktreeRecord>,
}

/// Fail-closed repository discovery failures, kept typed for admission callers.
#[derive(Debug)]
pub enum RepositoryDiscoveryError {
    NotRepository(PathBuf),
    Canonicalize {
        path: PathBuf,
        source: std::io::Error,
    },
    CommandStart {
        operation: &'static str,
        source: std::io::Error,
    },
    GitCommand {
        operation: &'static str,
        status: Option<i32>,
        stderr: String,
    },
    MalformedTopology(String),
    InvalidPathOutput(&'static str),
    SelectedWorktreeMissing(PathBuf),
}

impl fmt::Display for RepositoryDiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRepository(path) => {
                write!(f, "not a Git repository: {}", path.display())
            }
            Self::Canonicalize { path, source } => {
                write!(
                    f,
                    "canonicalize repository input {}: {source}",
                    path.display()
                )
            }
            Self::CommandStart { operation, source } => {
                write!(f, "start Git {operation}: {source}")
            }
            Self::GitCommand {
                operation,
                status,
                stderr,
            } => write!(
                f,
                "Git {operation} failed (status {}): {stderr}",
                status.map_or_else(|| "signal".to_owned(), |code| code.to_string())
            ),
            Self::MalformedTopology(reason) => {
                write!(f, "malformed Git worktree topology: {reason}")
            }
            Self::InvalidPathOutput(operation) => {
                write!(f, "Git {operation} returned an invalid path")
            }
            Self::SelectedWorktreeMissing(path) => write!(
                f,
                "Git selected checkout {} is absent from its worktree inventory",
                path.display()
            ),
        }
    }
}

impl std::error::Error for RepositoryDiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Canonicalize { source, .. } | Self::CommandStart { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A `git -C <repo>` command that addresses exactly `repo`: the C locale, and
/// every inherited repository override removed, so an ambient GIT_DIR or
/// GIT_COMMON_DIR can never send discovery, a lookup, a remote query or the
/// remote HEAD write to a different repository.
fn scoped_git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .env("LC_ALL", "C")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_CEILING_DIRECTORIES")
        .env_remove("GIT_DISCOVERY_ACROSS_FILESYSTEM")
        .env_remove("GIT_NAMESPACE")
        .arg("-C")
        .arg(repo);
    command
}

/// [`scoped_git`] for a local command: discovery, lookups and the remote HEAD
/// write. It can never reach the network, so no local command can lazily
/// fetch a promised object in a partial clone, online or offline. Only
/// `git ls-remote` in [`query_remote_head`] keeps a transport.
fn local_git(repo: &Path) -> Command {
    let mut command = scoped_git(repo);
    command
        // The guarantee: a set GIT_ALLOW_PROTOCOL is the whole allow-list and
        // Git never consults protocol.allow or protocol.<name>.allow
        // (transport.c v2.39.5 ~946-1031); this replaces any inherited value.
        .env("GIT_ALLOW_PROTOCOL", "")
        // Names the intent and stops a promisor fetch on git 2.39.4 and later.
        .env("GIT_NO_LAZY_FETCH", "1")
        // Documents the deny; not relied on, since protocol.<name>.allow and
        // an inherited GIT_ALLOW_PROTOCOL both override it.
        .arg("-c")
        .arg("protocol.allow=never");
    command
}

fn git_bytes(
    repo: &Path,
    args: &[&OsStr],
    operation: &'static str,
) -> std::result::Result<Output, RepositoryDiscoveryError> {
    let output = local_git(repo)
        .args(args)
        .output()
        .map_err(|source| RepositoryDiscoveryError::CommandStart { operation, source })?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(RepositoryDiscoveryError::GitCommand {
            operation,
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

fn os_string_from_git(bytes: Vec<u8>) -> std::result::Result<OsString, ()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes).map(OsString::from).map_err(|_| ())
    }
}

fn path_from_git_stdout(
    mut bytes: Vec<u8>,
    operation: &'static str,
) -> std::result::Result<PathBuf, RepositoryDiscoveryError> {
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(RepositoryDiscoveryError::InvalidPathOutput(operation));
    }
    os_string_from_git(bytes)
        .map(PathBuf::from)
        .map_err(|_| RepositoryDiscoveryError::InvalidPathOutput(operation))
}

#[derive(Default)]
struct WorktreeRecordBuilder {
    path: Option<PathBuf>,
    has_head: bool,
    branch: Option<String>,
    bare: bool,
    detached: bool,
    locked: bool,
    prunable: bool,
}

impl WorktreeRecordBuilder {
    fn finish(self) -> std::result::Result<WorktreeRecord, RepositoryDiscoveryError> {
        let path = self.path.ok_or_else(|| {
            RepositoryDiscoveryError::MalformedTopology("record has no worktree path".into())
        })?;
        if !self.bare && !self.has_head {
            return Err(RepositoryDiscoveryError::MalformedTopology(format!(
                "worktree {} has no HEAD field",
                path.display()
            )));
        }
        if self.bare && (self.has_head || self.branch.is_some() || self.detached) {
            return Err(RepositoryDiscoveryError::MalformedTopology(format!(
                "bare repository {} contains checkout fields",
                path.display()
            )));
        }
        if !self.bare && (self.branch.is_some() == self.detached) {
            return Err(RepositoryDiscoveryError::MalformedTopology(format!(
                "worktree {} must contain exactly one branch or detached marker",
                path.display()
            )));
        }
        Ok(WorktreeRecord {
            path,
            branch: self.branch,
            bare: self.bare,
            detached: self.detached,
            locked: self.locked,
            prunable: self.prunable,
        })
    }
}

fn parse_worktree_porcelain(
    bytes: &[u8],
) -> std::result::Result<Vec<WorktreeRecord>, RepositoryDiscoveryError> {
    if bytes.is_empty() || !bytes.ends_with(b"\0\0") {
        return Err(RepositoryDiscoveryError::MalformedTopology(
            "inventory is not terminated by an empty NUL field".into(),
        ));
    }

    let mut records = Vec::new();
    let mut current: Option<WorktreeRecordBuilder> = None;
    for field in bytes.split(|byte| *byte == 0) {
        if field.is_empty() {
            if let Some(builder) = current.take() {
                records.push(builder.finish()?);
            }
            continue;
        }

        if let Some(path) = field.strip_prefix(b"worktree ") {
            if current.is_some() || path.is_empty() {
                return Err(RepositoryDiscoveryError::MalformedTopology(
                    "unexpected worktree field".into(),
                ));
            }
            let path = os_string_from_git(path.to_vec()).map_err(|_| {
                RepositoryDiscoveryError::MalformedTopology(
                    "worktree path is not representable on this platform".into(),
                )
            })?;
            current = Some(WorktreeRecordBuilder {
                path: Some(PathBuf::from(path)),
                ..WorktreeRecordBuilder::default()
            });
            continue;
        }

        let builder = current.as_mut().ok_or_else(|| {
            RepositoryDiscoveryError::MalformedTopology(
                "field appears before its worktree path".into(),
            )
        })?;
        if let Some(head) = field.strip_prefix(b"HEAD ") {
            if builder.has_head || head.is_empty() {
                return Err(RepositoryDiscoveryError::MalformedTopology(
                    "invalid or duplicate HEAD field".into(),
                ));
            }
            builder.has_head = true;
        } else if let Some(branch) = field.strip_prefix(b"branch ") {
            if builder.branch.is_some() || branch.is_empty() {
                return Err(RepositoryDiscoveryError::MalformedTopology(
                    "invalid or duplicate branch field".into(),
                ));
            }
            builder.branch = Some(String::from_utf8(branch.to_vec()).map_err(|_| {
                RepositoryDiscoveryError::MalformedTopology("branch ref is not UTF-8".into())
            })?);
        } else if field == b"bare" {
            builder.bare = true;
        } else if field == b"detached" {
            builder.detached = true;
        } else if field == b"locked" || field.starts_with(b"locked ") {
            builder.locked = true;
        } else if field == b"prunable" || field.starts_with(b"prunable ") {
            builder.prunable = true;
        } else {
            return Err(RepositoryDiscoveryError::MalformedTopology(format!(
                "unknown field {:?}",
                String::from_utf8_lossy(field)
            )));
        }
    }

    if records.is_empty() {
        return Err(RepositoryDiscoveryError::MalformedTopology(
            "inventory contains no worktrees".into(),
        ));
    }
    Ok(records)
}

/// Git's own worktree inventory for the repository containing `path`, with
/// every record canonicalized. Main worktree first, as Git reports it.
///
/// Split out of [`discover_repository`] for the leak scanner, which has to ask
/// the inventory about a path that may be **absent** from it — that absence is
/// exactly what disownment means, and `discover_repository` rejects it with
/// [`RepositoryDiscoveryError::SelectedWorktreeMissing`] rather than answering.
/// Kept `pub(crate)`: this is an internal seam, not crate API.
pub(crate) fn worktree_inventory(
    path: &Path,
) -> std::result::Result<Vec<WorktreeRecord>, RepositoryDiscoveryError> {
    let inventory_output = git_bytes(
        path,
        &[
            OsStr::new("worktree"),
            OsStr::new("list"),
            OsStr::new("--porcelain"),
            OsStr::new("-z"),
        ],
        "worktree inventory",
    )?;
    let mut worktrees = parse_worktree_porcelain(&inventory_output.stdout)?;
    for record in &mut worktrees {
        if let Ok(canonical) = record.path.canonicalize() {
            record.path = canonical;
        }
    }
    Ok(worktrees)
}

/// Whether git's stderr says the path is not inside any repository.
///
/// A folder whose `.git` file points at a repository that no longer exists,
/// such as a worktree left behind after its repository was deleted, is
/// reported as `not a git repository` by older git and as `gitfile does not
/// point to a valid repository` by newer git. Both mean the same thing here.
pub fn is_not_repository_stderr(stderr: &str) -> bool {
    stderr.starts_with("fatal: not a git repository")
        || stderr.starts_with("fatal: gitfile does not point to a valid repository")
}

#[cfg(test)]
mod not_repository_tests {
    use super::{discover_repository, is_not_repository_stderr, RepositoryDiscoveryError};

    #[test]
    fn both_git_wordings_for_a_stale_gitfile_mean_no_repository() {
        // Older git, and the wording a plain folder gets from every version.
        assert!(is_not_repository_stderr(
            "fatal: not a git repository: /tmp/gone/.git/worktrees/stale\n"
        ));
        // Newer git, seen on the ubuntu-22.04 CI runner on 2026-11-14.
        assert!(is_not_repository_stderr(
            "fatal: gitfile does not point to a valid repository: /tmp/stale/.git\n"
        ));
        assert!(!is_not_repository_stderr(
            "fatal: invalid gitfile format: /tmp/stale/.git\n"
        ));
        assert!(!is_not_repository_stderr(
            "fatal: detected dubious ownership in repository at '/tmp/x'\n"
        ));
    }

    #[test]
    fn a_folder_whose_gitfile_points_nowhere_is_not_a_repository() {
        let root = crate::testing::FixtureRoot::new("baude-git-stale-gitfile");
        let stale = root.join("stale");
        std::fs::create_dir_all(&stale).unwrap();
        let gone = root
            .join("gone")
            .join(".git")
            .join("worktrees")
            .join("stale");
        std::fs::write(stale.join(".git"), format!("gitdir: {}\n", gone.display())).unwrap();

        let outcome = discover_repository(&stale);
        match outcome {
            Err(RepositoryDiscoveryError::NotRepository(path)) => {
                assert!(path.ends_with("stale"), "{}", path.display())
            }
            other => panic!("a stale gitfile must read as no repository, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod paired_rev_parse_tests {
    use super::{discover_repository, split_two_lines, RepositoryDiscoveryError};
    use crate::testing::{git_in, FixtureRoot};
    use std::path::{Path, PathBuf};

    fn rev_parse_one(path: &Path, flag: &str) -> PathBuf {
        PathBuf::from(git_in(path, &["rev-parse", "--path-format=absolute", flag]).trim_end())
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn split_two_lines_takes_exactly_two_newline_terminated_lines() {
        assert_eq!(
            split_two_lines(b"/a/.git\n/a\n".to_vec()),
            Some((b"/a/.git\n".to_vec(), b"/a\n".to_vec()))
        );
        // A path holding a newline makes three lines; the caller falls back.
        assert_eq!(split_two_lines(b"/a\nb/.git\n/a\nb\n".to_vec()), None);
        assert_eq!(split_two_lines(b"/a/.git\n".to_vec()), None);
        assert_eq!(split_two_lines(b"/a/.git\n/a".to_vec()), None);
        assert_eq!(split_two_lines(Vec::new()), None);
    }

    /// The paired call answers what the two single calls answer, from a
    /// subfolder of a linked worktree of a true clone: the shape where the
    /// common directory and the selected worktree differ the most.
    #[test]
    fn paired_discovery_matches_the_single_calls_in_a_linked_worktree_of_a_clone() {
        let root = FixtureRoot::new("baude-git-paired-rev-parse");
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        git_in(&upstream, &["init", "-q", "-b", "main"]);
        crate::testing::set_git_identity(&upstream, "Test", "test@example.com");
        std::fs::write(upstream.join("tracked"), b"one\n").unwrap();
        git_in(&upstream, &["add", "tracked"]);
        git_in(&upstream, &["commit", "-q", "-m", "initial"]);
        let clone = root.join("clone");
        git_in(
            root.path(),
            &[
                "clone",
                "-q",
                upstream.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        let linked = root.join("linked");
        git_in(
            &clone,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                linked.to_str().unwrap(),
            ],
        );
        let inside = linked.join("sub");
        std::fs::create_dir_all(&inside).unwrap();

        let snapshot = discover_repository(&inside).expect("discovery");
        assert_eq!(
            snapshot.common_dir,
            rev_parse_one(&inside, "--git-common-dir")
        );
        assert_eq!(
            snapshot.selected_worktree.path,
            rev_parse_one(&inside, "--show-toplevel")
        );
        assert_eq!(
            snapshot.selected_worktree.path,
            linked.canonicalize().unwrap()
        );
        assert_eq!(snapshot.main_worktree, clone.canonicalize().unwrap());
    }

    /// Inside a `.git` directory `--show-toplevel` refuses, so the paired call
    /// fails and discovery falls back to one call per question: the error is
    /// the one the selected-worktree call has always given.
    #[test]
    fn inside_a_git_directory_the_fallback_keeps_the_selected_worktree_error() {
        let root = FixtureRoot::new("baude-git-paired-gitdir");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);

        match discover_repository(&repo.join(".git")) {
            Err(RepositoryDiscoveryError::GitCommand { operation, .. }) => {
                assert_eq!(operation, "rev-parse selected worktree")
            }
            other => panic!("expected the selected-worktree git error, got {other:?}"),
        }
    }
}

/// Raw stdout of the common-directory and selected-worktree questions.
type StdoutPair = (Vec<u8>, Vec<u8>);

/// The common directory and the selected worktree from one
/// `rev-parse --git-common-dir --show-toplevel`, as the raw stdout each
/// single-question call would have printed.
///
/// `Ok(None)` sends the caller back to one call per question, which keeps the
/// old answers and the old errors wherever the paired call is not a clean
/// answer: git failed for any reason other than "not a repository" (a bare
/// repository or a `.git` directory, where `--show-toplevel` refuses), the
/// call could not start, or the output is not exactly two newline-terminated
/// lines, which is how a path containing a newline would show up. `Err(())`
/// is "not a repository", the same verdict the single common-directory call
/// gives.
fn common_and_selected(path: &Path) -> std::result::Result<Option<StdoutPair>, ()> {
    let output = match git_bytes(
        path,
        &[
            OsStr::new("rev-parse"),
            OsStr::new("--path-format=absolute"),
            OsStr::new("--git-common-dir"),
            OsStr::new("--show-toplevel"),
        ],
        "rev-parse common directory and selected worktree",
    ) {
        Ok(output) => output,
        Err(RepositoryDiscoveryError::GitCommand { stderr, .. })
            if is_not_repository_stderr(&stderr) =>
        {
            return Err(());
        }
        Err(_) => return Ok(None),
    };
    Ok(split_two_lines(output.stdout))
}

/// `first\nsecond\n` as `(first\n, second\n)`, each half shaped like the
/// output of a one-path `rev-parse`; `None` for any other line count.
fn split_two_lines(stdout: Vec<u8>) -> Option<StdoutPair> {
    if stdout.last() != Some(&b'\n') || stdout.iter().filter(|&&b| b == b'\n').count() != 2 {
        return None;
    }
    let split = stdout.iter().position(|&b| b == b'\n')? + 1;
    let mut first = stdout;
    let second = first.split_off(split);
    Some((first, second))
}

/// Discover canonical repository membership without reading Git's on-disk layout.
pub fn discover_repository(
    path: &Path,
) -> std::result::Result<RepositorySnapshot, RepositoryDiscoveryError> {
    let canonical_input =
        path.canonicalize()
            .map_err(|source| RepositoryDiscoveryError::Canonicalize {
                path: path.to_path_buf(),
                source,
            })?;

    // One `rev-parse` usually answers both the common directory and the
    // selected worktree. Discovery runs on every reconcile and process start
    // is slow on macOS, so the pair costs one git start instead of two. When
    // that one call cannot answer unambiguously, `paired` is `None` and each
    // question gets its own call, exactly as before.
    let paired = match common_and_selected(&canonical_input) {
        Ok(paired) => paired,
        Err(()) => return Err(RepositoryDiscoveryError::NotRepository(canonical_input)),
    };
    let common_stdout = match &paired {
        Some((common, _)) => common.clone(),
        None => {
            match git_bytes(
                &canonical_input,
                &[
                    OsStr::new("rev-parse"),
                    OsStr::new("--path-format=absolute"),
                    OsStr::new("--git-common-dir"),
                ],
                "rev-parse common directory",
            ) {
                Err(RepositoryDiscoveryError::GitCommand { stderr, .. })
                    if is_not_repository_stderr(&stderr) =>
                {
                    return Err(RepositoryDiscoveryError::NotRepository(canonical_input));
                }
                result => result?.stdout,
            }
        }
    };
    let common_dir = path_from_git_stdout(common_stdout, "rev-parse common directory")?
        .canonicalize()
        .map_err(|source| RepositoryDiscoveryError::Canonicalize {
            path: path.to_path_buf(),
            source,
        })?;

    let worktrees = worktree_inventory(&canonical_input)?;
    let main_worktree = worktrees
        .first()
        .expect("parser rejects an empty inventory")
        .path
        .clone();

    // This query identifies the selected checkout only; repository identity is the
    // canonical common directory plus Git's main-first worktree inventory above.
    let selected_stdout = match paired {
        Some((_, selected)) => selected,
        None => {
            git_bytes(
                &canonical_input,
                &[
                    OsStr::new("rev-parse"),
                    OsStr::new("--path-format=absolute"),
                    OsStr::new("--show-toplevel"),
                ],
                "rev-parse selected worktree",
            )?
            .stdout
        }
    };
    let selected_path = path_from_git_stdout(selected_stdout, "rev-parse selected worktree")?
        .canonicalize()
        .map_err(|source| RepositoryDiscoveryError::Canonicalize {
            path: path.to_path_buf(),
            source,
        })?;
    let selected_worktree = worktrees
        .iter()
        .find(|record| record.path == selected_path)
        .cloned()
        .ok_or(RepositoryDiscoveryError::SelectedWorktreeMissing(
            selected_path,
        ))?;

    Ok(RepositorySnapshot {
        canonical_input,
        common_dir,
        main_worktree,
        selected_worktree,
        worktrees,
    })
}

/// A persisted checkout observation that no longer authorizes reuse or launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconciliationUnavailable {
    Missing {
        path: PathBuf,
    },
    Discovery {
        path: PathBuf,
        detail: String,
    },
    IdentityChanged {
        expected_common_dir: PathBuf,
        observed_common_dir: PathBuf,
    },
    PathChanged {
        expected: PathBuf,
        observed: PathBuf,
    },
    BranchChanged {
        expected: Option<String>,
        observed: Option<String>,
    },
    Detached,
    LockedOrPrunable,
}

impl fmt::Display for ReconciliationUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { path } => write!(f, "checkout {} is missing", path.display()),
            Self::Discovery { path, detail } => {
                write!(f, "cannot inspect checkout {}: {detail}", path.display())
            }
            Self::IdentityChanged {
                expected_common_dir,
                observed_common_dir,
            } => write!(
                f,
                "repository identity changed from {} to {}",
                expected_common_dir.display(),
                observed_common_dir.display()
            ),
            Self::PathChanged { expected, observed } => write!(
                f,
                "registered checkout path changed from {} to {}",
                expected.display(),
                observed.display()
            ),
            Self::BranchChanged { expected, observed } => {
                write!(
                    f,
                    "checkout branch changed from {expected:?} to {observed:?}"
                )
            }
            Self::Detached => write!(f, "checkout is detached"),
            Self::LockedOrPrunable => write!(f, "checkout is locked or prunable"),
        }
    }
}

impl std::error::Error for ReconciliationUnavailable {}

impl ReconciliationUnavailable {
    /// `Some(observed)` when the ONLY fact that failed is the checkout's
    /// branch, with the full ref Git now reports (`None` when detached).
    ///
    /// Sound because [`reconcile_checkout`] compares branch facts last:
    /// `Detached` and `BranchChanged` are returned only after the path was
    /// found, discovered as the recorded repository's common directory, shown
    /// to be the recorded worktree, and seen neither locked nor prunable. A
    /// reorder of those checks would break this, which
    /// `branch_drift_is_reported_only_after_every_identity_fact_verified`
    /// pins.
    pub fn branch_drift(&self) -> Option<Option<&str>> {
        match self {
            Self::BranchChanged { observed, .. } => Some(observed.as_deref()),
            Self::Detached => Some(None),
            _ => None,
        }
    }
}

/// Rediscover and compare every Git-owned fact that authorizes checkout reuse.
///
/// Branch facts are compared LAST, after identity, path and lock state; see
/// [`ReconciliationUnavailable::branch_drift`], which depends on that order.
pub fn reconcile_checkout(
    expected_common_dir: &Path,
    expected_path: &Path,
    expected_branch: Option<&str>,
) -> std::result::Result<RepositorySnapshot, ReconciliationUnavailable> {
    if !expected_path.exists() {
        return Err(ReconciliationUnavailable::Missing {
            path: expected_path.to_path_buf(),
        });
    }
    let snapshot = discover_repository(expected_path).map_err(|error| {
        ReconciliationUnavailable::Discovery {
            path: expected_path.to_path_buf(),
            detail: error.to_string(),
        }
    })?;
    if snapshot.common_dir != expected_common_dir {
        return Err(ReconciliationUnavailable::IdentityChanged {
            expected_common_dir: expected_common_dir.to_path_buf(),
            observed_common_dir: snapshot.common_dir.clone(),
        });
    }
    if snapshot.selected_worktree.path != expected_path {
        return Err(ReconciliationUnavailable::PathChanged {
            expected: expected_path.to_path_buf(),
            observed: snapshot.selected_worktree.path.clone(),
        });
    }
    if snapshot.selected_worktree.locked || snapshot.selected_worktree.prunable {
        return Err(ReconciliationUnavailable::LockedOrPrunable);
    }
    if snapshot.selected_worktree.detached {
        return Err(ReconciliationUnavailable::Detached);
    }
    if snapshot.selected_worktree.branch.as_deref() != expected_branch {
        return Err(ReconciliationUnavailable::BranchChanged {
            expected: expected_branch.map(str::to_owned),
            observed: snapshot.selected_worktree.branch.clone(),
        });
    }
    Ok(snapshot)
}

/// The single deadline for one online resolve: every remote asked during one
/// resolve shares it, so the whole lookup is bounded, not each query (CONTEXT
/// "How is the time bound enforced?").
///
/// What is bounded: the network query is bounded by this one deadline per
/// resolve and by cancellation. Local commands (discovery, ref lookups and
/// the remote HEAD write) are not deadline-bounded, but they never touch the
/// network: each runs with an empty `GIT_ALLOW_PROTOCOL` and no lazy fetch.
/// A full resolution therefore costs at most this bound in network time plus
/// local command time, and quit waits for each worker's current local command
/// and one 20 ms poll, never for the network.
pub const REMOTE_QUERY_BOUND: Duration = Duration::from_secs(8);

/// Why a remote gave no usable answer for its default branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteSilence {
    /// The name is not a configured remote, so it was never queried.
    NotAsked,
    /// The remote answered without one usable `ref: refs/heads/<branch>\tHEAD` line.
    NoSymref,
    /// The query failed to run or exited non-zero; `detail` is git's stderr and
    /// is never shown to the user, because it can carry a credential-bearing URL.
    Unreachable { detail: String },
    /// The resolve's deadline passed before the remote answered.
    TimedOut,
}

/// Where a resolved default branch came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultBranchSource {
    /// A verified `refs/remotes/<remote>/HEAD`, read offline.
    Recorded,
    /// The remote's own answer, which the recorded HEAD now matches.
    Remote,
    /// The remote's answer replaced a recorded HEAD; `from` is the full old target.
    Corrected { from: String },
    /// The remote gave no answer, so the verified recorded HEAD was kept.
    KeptRecorded { silence: RemoteSilence },
    /// The remote names `branch`, which is not fetched; the recorded HEAD was kept.
    RemoteMovedUnfetched { branch: String },
    /// No remote evidence; a conventional name was used, and recorded when `recorded`.
    NameFallback {
        silence: RemoteSilence,
        recorded: bool,
    },
}

/// A locally verified remote default and its exact local/remote ref names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultBranch {
    pub remote: String,
    pub remote_ref: String,
    pub local_branch: String,
    pub local_ref: String,
    pub source: DefaultBranchSource,
}

impl DefaultBranch {
    /// One user-facing sentence saying where this default came from. Silence
    /// is phrased from its variant only: `Unreachable.detail` is git stderr,
    /// which can carry a credential-bearing URL, and is never shown.
    pub fn summary(&self) -> String {
        let remote = &self.remote;
        let branch = &self.local_branch;
        match &self.source {
            DefaultBranchSource::Recorded => {
                format!("{remote} default branch is {branch}, from the recorded remote HEAD")
            }
            DefaultBranchSource::Remote => format!("{remote} default branch is {branch}"),
            DefaultBranchSource::Corrected { from } => {
                let prefix = format!("refs/remotes/{remote}/");
                let from = from.strip_prefix(&prefix).unwrap_or(from);
                format!("{remote}/HEAD corrected from {from} to {branch}")
            }
            DefaultBranchSource::KeptRecorded { silence } => format!(
                "{}; kept recorded default {branch}",
                silence_phrase(remote, silence)
            ),
            DefaultBranchSource::RemoteMovedUnfetched { branch: moved } => format!(
                "{remote} now names {moved} as its default branch, which is not fetched; kept {branch}. Run `git fetch {remote}`, then refresh"
            ),
            DefaultBranchSource::NameFallback { silence, recorded } => {
                let recorded = if *recorded {
                    format!(", recorded as {remote}/HEAD")
                } else {
                    String::new()
                };
                format!(
                    "{}; using {remote}/{branch}{recorded}",
                    silence_phrase(remote, silence)
                )
            }
        }
    }
}

/// Why `remote` gave no answer, phrased without any git output.
fn silence_phrase(remote: &str, silence: &RemoteSilence) -> String {
    match silence {
        RemoteSilence::NotAsked => format!("{remote} is not a configured remote"),
        RemoteSilence::NoSymref => format!("{remote} did not name a default branch"),
        RemoteSilence::Unreachable { .. } => format!("{remote} could not be reached"),
        RemoteSilence::TimedOut => format!("{remote} did not answer in time"),
    }
}

/// One online resolve's deadline, computed once at construction. Every
/// remote asked during the resolve shares it.
#[derive(Clone, Debug)]
pub struct RemoteQuery {
    deadline: Instant,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Cancels one [`RemoteQuery`] from another thread, quit for example. The
/// running query sees it within one poll interval and ends through the same
/// cleanup as its deadline; the resolve returns
/// [`DefaultBranchUnavailable::QueryCancelled`] and records nothing.
#[derive(Clone, Debug)]
pub struct RemoteQueryCancel(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl RemoteQueryCancel {
    /// Cancel the query this handle came from.
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl RemoteQuery {
    /// A query whose deadline is `bound` from now.
    pub fn within(bound: Duration) -> Self {
        Self {
            deadline: Instant::now() + bound,
            cancel: std::sync::Arc::default(),
        }
    }

    /// A handle that cancels this query from another thread.
    pub fn cancel_handle(&self) -> RemoteQueryCancel {
        RemoteQueryCancel(self.cancel.clone())
    }

    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Time left before the deadline, zero once it has passed.
    fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

/// Which repository a proposal was made for: the canonical common dir plus
/// that directory's device and inode. A path alone cannot tell a repository
/// from a copy restored at the same path; the directory object can. (A
/// directory deleted and recreated reusing the same inode is not told apart.)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositoryIdentity {
    common_dir: PathBuf,
    dev: u64,
    ino: u64,
}

impl RepositoryIdentity {
    /// The canonical common dir this identity was read from, for matching a
    /// saved repository row before the directory object is compared.
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }
}

/// The identity of `snapshot`'s repository, read from its common dir now.
pub fn repository_identity(snapshot: &RepositorySnapshot) -> std::io::Result<RepositoryIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(&snapshot.common_dir)?;
    Ok(RepositoryIdentity {
        common_dir: snapshot.common_dir.clone(),
        dev: metadata.dev(),
        ino: metadata.ino(),
    })
}

/// The immediate state of `refs/remotes/<remote>/HEAD`, never a followed chain:
/// the baseline a write compares against.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ObservedHead {
    Absent,
    Direct { oid: String },
    Symbolic { target: String },
}

/// A read-only answer to "what is this repository's default branch?", made by
/// asking its remote. Nothing is written until [`apply_default_branch_proposal`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultBranchProposal {
    default: DefaultBranch,
    identity: RepositoryIdentity,
    remote: String,
    observed_head: ObservedHead,
    relied_target: Option<String>,
    record_target: Option<String>,
}

impl DefaultBranchProposal {
    /// The default branch this proposal names.
    pub fn default(&self) -> &DefaultBranch {
        &self.default
    }

    /// Whether applying this proposal records `refs/remotes/<remote>/HEAD`.
    pub fn writes(&self) -> bool {
        self.record_target.is_some()
    }

    /// The repository this proposal was made for.
    pub fn identity(&self) -> &RepositoryIdentity {
        &self.identity
    }
}

/// Actionable reasons why local Git metadata cannot authorize a default checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultBranchUnavailable {
    UnbornMainHead {
        head_ref: String,
    },
    NoCandidate {
        remotes: Vec<String>,
    },
    MalformedMainHead {
        detail: String,
    },
    MalformedTarget {
        remote: String,
        target: String,
    },
    DanglingTarget {
        remote: String,
        target: String,
    },
    UnsupportedCommand {
        operation: &'static str,
        detail: String,
    },
    /// The repository or its recorded remote HEAD changed between a proposal
    /// and its apply, so the proposal no longer describes it.
    ProposalStale {
        reason: &'static str,
    },
    /// The remote names a default branch with no exact local tracking ref that
    /// peels to a commit, and no verified HEAD is recorded to keep instead.
    UnfetchedRemoteDefault {
        remote: String,
        branch: String,
    },
    /// `refs/remotes/<remote>/HEAD` is a plain ref, not a symref. Git can only
    /// compare a direct expected value by OID, never by ref type, so baude
    /// never writes over one; the user repairs it with `git remote set-head`.
    DirectRemoteHead {
        remote: String,
        branch: String,
    },
    /// The remote query was cancelled, by quit, before it decided.
    QueryCancelled,
    /// Git refused to write `refs/remotes/<remote>/HEAD` although the HEAD
    /// still held the value the proposal expected, so no race happened. Git
    /// can perform the write; something local stops it: a lock file a crashed
    /// git left (`lock_held`), a permission error or a full disk. `detail` is
    /// Git's stderr, kept for Display and debugging and never shown publicly
    /// (review 23 WR-01).
    RecordFailed {
        remote: String,
        lock_held: bool,
        detail: String,
    },
}

impl fmt::Display for DefaultBranchUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnbornMainHead { head_ref } => write!(
                f,
                "the main worktree branch {head_ref} is unborn; create its first commit before admission"
            ),
            Self::NoCandidate { remotes } => {
                let first = remotes.first().map_or("origin", String::as_str);
                write!(
                    f,
                    "no default branch found for {}: no verified remote HEAD is recorded, the remote did not name one, and neither {first}/main nor {first}/master exists; run `git remote set-head {first} -a`",
                    if remotes.is_empty() {
                        "origin".to_owned()
                    } else {
                        remotes.join(", ")
                    }
                )
            }
            Self::MalformedMainHead { detail } => {
                write!(f, "the main worktree HEAD is malformed: {detail}")
            }
            Self::MalformedTarget { remote, target } => write!(
                f,
                "remote {remote} HEAD points outside its remote-tracking namespace: {target}"
            ),
            Self::DanglingTarget { remote, target } => write!(
                f,
                "remote {remote} HEAD target {target} is missing; refresh local remote metadata"
            ),
            Self::UnsupportedCommand { operation, detail } => write!(
                f,
                "installed Git cannot perform {operation}: {detail}"
            ),
            Self::ProposalStale { reason } => write!(
                f,
                "repository metadata changed while the remote was being asked: {reason}; nothing was recorded"
            ),
            Self::UnfetchedRemoteDefault { remote, branch } => write!(
                f,
                "remote {remote} names {branch} as its default branch, but refs/remotes/{remote}/{branch} is not fetched or does not point at a commit; run `git fetch {remote}`, then refresh"
            ),
            Self::DirectRemoteHead { remote, branch } => write!(
                f,
                "refs/remotes/{remote}/HEAD is a plain ref, not a symbolic ref, so baude will not replace it; run `git remote set-head {remote} {branch}`, then refresh"
            ),
            Self::QueryCancelled => {
                write!(f, "the remote query was cancelled; nothing was recorded")
            }
            Self::RecordFailed {
                remote,
                lock_held,
                detail,
            } => write!(
                f,
                "{}: {detail}",
                Self::record_failed_message(remote, *lock_held)
            ),
        }
    }
}

impl std::error::Error for DefaultBranchUnavailable {}

impl DefaultBranchUnavailable {
    /// The text any front end shows or saves for this refusal: the Display
    /// text without `UnsupportedCommand`'s `detail`, which is Git's stderr
    /// and can carry a credential-bearing URL. The daemon answers clients
    /// with it and the TUI shows and persists it, so both apply one rule to
    /// the same value (review 23 WR-06). The match lists every variant, so a
    /// new one has to be judged here before it can reach a user.
    pub fn public_message(&self) -> String {
        match self {
            Self::UnsupportedCommand { operation, .. } => {
                format!("installed Git cannot perform {operation}")
            }
            Self::RecordFailed {
                remote, lock_held, ..
            } => Self::record_failed_message(remote, *lock_held),
            // These Display texts name only remotes, refs and fixed reasons.
            Self::UnbornMainHead { .. }
            | Self::NoCandidate { .. }
            | Self::MalformedMainHead { .. }
            | Self::MalformedTarget { .. }
            | Self::DanglingTarget { .. }
            | Self::ProposalStale { .. }
            | Self::UnfetchedRemoteDefault { .. }
            | Self::DirectRemoteHead { .. }
            | Self::QueryCancelled => self.to_string(),
        }
    }

    /// The fixed text of a [`Self::RecordFailed`], without Git's stderr. A
    /// held lock is named, since it is local and carries no credential, and
    /// is the cause that otherwise fails every retry the same way.
    fn record_failed_message(remote: &str, lock_held: bool) -> String {
        if lock_held {
            format!(
                "Git could not record refs/remotes/{remote}/HEAD because the lock file refs/remotes/{remote}/HEAD.lock exists in the repository's Git directory; if no git command is running, delete it, then try again"
            )
        } else {
            format!(
                "Git could not record refs/remotes/{remote}/HEAD; check the repository's permissions and free disk space, then try again"
            )
        }
    }
}

fn git_probe(
    repo: &Path,
    args: &[&OsStr],
    operation: &'static str,
) -> std::result::Result<Output, DefaultBranchUnavailable> {
    local_git(repo).args(args).output().map_err(|error| {
        DefaultBranchUnavailable::UnsupportedCommand {
            operation,
            detail: error.to_string(),
        }
    })
}

fn utf8_line(
    stdout: &[u8],
    operation: &'static str,
) -> std::result::Result<String, DefaultBranchUnavailable> {
    let line = std::str::from_utf8(stdout).map_err(|error| {
        DefaultBranchUnavailable::UnsupportedCommand {
            operation,
            detail: format!("non-UTF-8 ref output: {error}"),
        }
    })?;
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.is_empty() || line.contains(['\r', '\n', '\0']) {
        return Err(DefaultBranchUnavailable::UnsupportedCommand {
            operation,
            detail: "empty or multi-line ref output".into(),
        });
    }
    Ok(line.to_owned())
}

fn unsupported_from_output(operation: &'static str, output: &Output) -> DefaultBranchUnavailable {
    DefaultBranchUnavailable::UnsupportedCommand {
        operation,
        detail: format!(
            "status {}: {}",
            output
                .status
                .code()
                .map_or_else(|| "signal".to_owned(), |code| code.to_string()),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

fn verify_commit(
    repo: &Path,
    reference: &str,
    operation: &'static str,
) -> std::result::Result<Output, DefaultBranchUnavailable> {
    let commit = format!("{reference}^{{commit}}");
    git_probe(
        repo,
        &[
            OsStr::new("rev-parse"),
            OsStr::new("--verify"),
            OsStr::new("--quiet"),
            OsStr::new("--end-of-options"),
            OsStr::new(&commit),
        ],
        operation,
    )
}

/// Whether a resolve may ask the remote.
#[derive(Clone, Copy)]
enum Contact<'a> {
    Offline,
    Online(&'a RemoteQuery),
}

/// One resolve's outcome plus what an online proposal needs to recheck it.
/// Offline leaves every field but `default` empty.
struct Resolution {
    default: DefaultBranch,
    remote_observed_head: Option<ObservedHead>,
    relied_target: Option<String>,
    record_target: Option<String>,
}

fn default_branch(
    remote: &str,
    remote_ref: String,
    local_branch: String,
    source: DefaultBranchSource,
) -> DefaultBranch {
    DefaultBranch {
        remote: remote.to_owned(),
        remote_ref,
        local_ref: format!("refs/heads/{local_branch}"),
        local_branch,
        source,
    }
}

/// Resolve the default branch solely from verified local refs in the main worktree.
pub fn resolve_default_branch(
    snapshot: &RepositorySnapshot,
) -> std::result::Result<DefaultBranch, DefaultBranchUnavailable> {
    resolve_with(snapshot, Contact::Offline).map(|resolution| resolution.default)
}

/// Ask the repository's remotes for its default branch, writing nothing.
///
/// Runs the same resolve as [`resolve_default_branch`], but each remote is also
/// asked with `git ls-remote --symref <remote> HEAD`. The answer is checked
/// against the local tracking refs and returned as a proposal; only
/// [`apply_default_branch_proposal`] writes, after rechecking the repository.
/// The remote query is bounded by `query`'s one deadline for the whole resolve.
///
/// Convergence contract (PIN-05, review 24-03 cycle 2): an online proposal
/// only records refs. No default row is ever decided from its answer, which
/// is the source of the refresh message only. Online add and refresh record
/// first, and the transition that follows resolves offline with
/// [`resolve_default_branch`] over the refs as recorded at that moment, so two
/// processes reading the same refs, the TUI and the daemon, are guaranteed to
/// agree on their next check.
pub fn propose_remote_default_branch(
    snapshot: &RepositorySnapshot,
    query: &RemoteQuery,
) -> std::result::Result<DefaultBranchProposal, DefaultBranchUnavailable> {
    let identity =
        repository_identity(snapshot).map_err(|_| DefaultBranchUnavailable::ProposalStale {
            reason: "repository identity unreadable",
        })?;
    let resolution = resolve_with(snapshot, Contact::Online(query))?;
    let Some(observed_head) = resolution.remote_observed_head else {
        return Err(DefaultBranchUnavailable::UnsupportedCommand {
            operation: "propose default branch",
            detail: "the deciding remote's HEAD was not observed".into(),
        });
    };
    Ok(DefaultBranchProposal {
        remote: resolution.default.remote.clone(),
        default: resolution.default,
        identity,
        observed_head,
        relied_target: resolution.relied_target,
        record_target: resolution.record_target,
    })
}

/// Recheck a proposal against the repository and, when it writes, record
/// `refs/remotes/<remote>/HEAD`. The only online write path.
///
/// Every refusal writes nothing. In order: the repository identity must match;
/// the immediate HEAD state (absent, direct oid, or first-link target) must
/// equal the proposal's baseline; the resolved target the decision relied on
/// must be unchanged, which catches a moved downstream alias and an edit made
/// between the proposal's two reads; and the default's tracking ref must still
/// be an exact ref that peels to a commit.
///
/// The write itself, on git 2.46 and later, is one `update-ref --no-deref
/// --stdin` transaction whose expected old value is the baseline, so Git
/// refuses a change made after these rechecks. On older git (2.39.5 in the
/// Linux gate) it is a plain `git symbolic-ref` right after them: best-effort,
/// with a window of milliseconds. A no-write proposal is still a read; the
/// window between the rechecks and the return writes nothing.
pub fn apply_default_branch_proposal(
    snapshot: &RepositorySnapshot,
    proposal: &DefaultBranchProposal,
) -> std::result::Result<DefaultBranch, DefaultBranchUnavailable> {
    let stale = |reason| DefaultBranchUnavailable::ProposalStale { reason };
    match repository_identity(snapshot) {
        Ok(identity) if identity == proposal.identity => {}
        _ => return Err(stale("repository identity changed")),
    }
    let repo = &snapshot.main_worktree;
    if observe_head(repo, &proposal.remote)? != proposal.observed_head {
        return Err(stale("recorded remote HEAD changed"));
    }
    if recorded_head(snapshot, &proposal.remote)?.target() != proposal.relied_target.as_deref() {
        return Err(stale("recorded remote HEAD changed"));
    }
    if !tracking_commit(repo, &proposal.default.remote_ref)? {
        return Err(stale("default branch ref changed"));
    }
    if proposal.record_target.is_some() {
        record_remote_head(
            snapshot,
            &proposal.remote,
            &proposal.default.local_branch,
            &proposal.observed_head,
        )?;
    }
    Ok(proposal.default.clone())
}

/// The shared resolve. Remotes are consulted one at a time in the order
/// [`authority_remotes`] gives, the default local branch's upstream remote
/// before origin, and the first remote that decides ends the loop (the
/// precedence contract in plan 23-01). Only when no remote has evidence, and
/// none remembered a dangling HEAD, does the name fallback try
/// `<remote>/main` then `<remote>/master`, remote by remote.
///
/// No checkout's HEAD picks a remote (review 24-03 HIGH). The main checkout's
/// HEAD is read only to refuse what Phase 23 refuses before any remote is read
/// or asked, online as well as offline: an attached main checkout whose
/// branch has no commit (unborn) or whose symbolic HEAD disagrees with the
/// inventory (malformed). A detached main checkout is not refused: phase 24
/// counts it as off the default branch (CONTEXT Detached-main), so it resolves
/// with the same order, and a `git switch` or `git switch --detach` in it can
/// never change which remote defines the default.
fn resolve_with(
    snapshot: &RepositorySnapshot,
    contact: Contact<'_>,
) -> std::result::Result<Resolution, DefaultBranchUnavailable> {
    let main_record =
        snapshot
            .worktrees
            .first()
            .ok_or_else(|| DefaultBranchUnavailable::MalformedMainHead {
                detail: "worktree inventory is empty".into(),
            })?;
    if main_record.path != snapshot.main_worktree {
        return Err(DefaultBranchUnavailable::MalformedMainHead {
            detail: "the first inventory record is not the recorded main worktree".into(),
        });
    }
    if !main_record.detached {
        check_attached_main(snapshot, main_record)?;
    }

    let remotes = authority_remotes(snapshot)?;

    let mut dangling = None;
    let mut unanswered = Vec::with_capacity(remotes.len());
    for remote in &remotes {
        if let Contact::Online(query) = contact {
            if query.cancelled() {
                return Err(DefaultBranchUnavailable::QueryCancelled);
            }
        }
        let recorded = recorded_head(snapshot, remote)?;
        let outcome = match contact {
            Contact::Offline => match decide_recorded(
                remote,
                recorded,
                DefaultBranchSource::Recorded,
                &mut dangling,
            )? {
                Some(default) => RemoteOutcome::Decided(Resolution {
                    default,
                    remote_observed_head: None,
                    relied_target: None,
                    record_target: None,
                }),
                None => RemoteOutcome::NoEvidence {
                    silence: RemoteSilence::NotAsked,
                    observed: None,
                },
            },
            Contact::Online(query) => {
                decide_online(snapshot, remote, recorded, query, &mut dangling)?
            }
        };
        match outcome {
            RemoteOutcome::Decided(resolution) => return Ok(resolution),
            RemoteOutcome::NoEvidence { silence, observed } => {
                unanswered.push((remote.as_str(), silence, observed));
            }
        }
    }

    if let Some((remote, target)) = dangling {
        return Err(DefaultBranchUnavailable::DanglingTarget { remote, target });
    }
    if let Some(fallback) = name_fallback(&snapshot.main_worktree, contact, unanswered)? {
        return Ok(fallback);
    }
    Err(DefaultBranchUnavailable::NoCandidate { remotes })
}

/// Phase 23's refusals for an attached main checkout: its symbolic HEAD must
/// name a local branch that matches the inventory, else MalformedMainHead, and
/// that branch must have a commit, else UnbornMainHead. A main checkout Git
/// reports as detached here, `symbolic-ref` exit 1, is not refused: it is off
/// the default branch like any other detached checkout.
fn check_attached_main(
    snapshot: &RepositorySnapshot,
    main_record: &WorktreeRecord,
) -> std::result::Result<(), DefaultBranchUnavailable> {
    let symbolic = git_probe(
        &snapshot.main_worktree,
        &[
            OsStr::new("symbolic-ref"),
            OsStr::new("-q"),
            OsStr::new("HEAD"),
        ],
        "main HEAD symbolic-ref",
    )?;
    if !symbolic.status.success() {
        if symbolic.status.code() == Some(1) {
            return Ok(());
        }
        return Err(unsupported_from_output("main HEAD symbolic-ref", &symbolic));
    }
    let main_head = utf8_line(&symbolic.stdout, "main HEAD symbolic-ref")?;
    let branch_name = main_head
        .strip_prefix("refs/heads/")
        .filter(|name| !name.is_empty());
    if branch_name.is_none() || main_record.branch.as_deref() != Some(main_head.as_str()) {
        return Err(DefaultBranchUnavailable::MalformedMainHead {
            detail: format!(
                "symbolic HEAD {main_head} does not match inventory branch {:?}",
                main_record.branch
            ),
        });
    }

    let verified_main = verify_commit(
        &snapshot.main_worktree,
        &main_head,
        "verify main branch commit",
    )?;
    if !verified_main.status.success() {
        if verified_main.status.code() == Some(1) {
            return Err(DefaultBranchUnavailable::UnbornMainHead {
                head_ref: main_head,
            });
        }
        return Err(unsupported_from_output(
            "verify main branch commit",
            &verified_main,
        ));
    }
    Ok(())
}

/// The remotes a resolve consults, in order. A repository-level fact: it reads
/// only local config and refs, never any worktree's HEAD (review 24-03 HIGH).
///
/// This is Phase 23's ratified order, "the main branch's upstream remote,
/// then origin", with "the main branch" read as the repository's default
/// local branch rather than whatever the main checkout has checked out:
///
/// 1. The anchor is `origin` when it is configured, else the only configured
///    remote when exactly one exists, else `origin`, which the evidence loop
///    then reports as not asked, as before.
/// 2. The anchor's candidate branch is the branch its recorded
///    `refs/remotes/<anchor>/HEAD` names when that is a symbolic ref inside
///    the anchor's namespace, else `main`, then `master`, when
///    `refs/remotes/<anchor>/<name>` exists.
/// 3. When a local branch of the candidate's name exists and its configured
///    upstream remote is neither `.` nor the anchor, that remote comes first.
/// 4. The anchor follows, and `origin` is appended last when not yet listed.
///
/// An explicit refresh that rewrites `refs/remotes/<anchor>/HEAD` can change
/// the candidate, and with it which remote is asked first. That is intended:
/// the remote is authoritative (Phase 23, orchestrator ruling on review 24-03
/// cycle 2). A `git switch` alone never changes this list.
fn authority_remotes(
    snapshot: &RepositorySnapshot,
) -> std::result::Result<Vec<String>, DefaultBranchUnavailable> {
    let repo = &snapshot.main_worktree;
    let configured = configured_remotes(repo)?;
    let anchor = if configured.iter().any(|remote| remote == "origin") {
        "origin".to_owned()
    } else if let [only] = configured.as_slice() {
        only.clone()
    } else {
        "origin".to_owned()
    };

    let mut remotes = Vec::with_capacity(3);
    if let Some(candidate) = anchor_candidate(repo, &anchor)? {
        if let Some(upstream) = branch_upstream_remote(repo, &candidate)? {
            if upstream != "." && upstream != anchor {
                remotes.push(upstream);
            }
        }
    }
    remotes.push(anchor);
    if !remotes.iter().any(|remote| remote == "origin") {
        remotes.push("origin".into());
    }
    Ok(remotes)
}

/// Every configured remote's name, as `git remote` lists them.
fn configured_remotes(repo: &Path) -> std::result::Result<Vec<String>, DefaultBranchUnavailable> {
    const OPERATION: &str = "list configured remotes";
    let listed = git_probe(repo, &[OsStr::new("remote")], OPERATION)?;
    if !listed.status.success() {
        return Err(unsupported_from_output(OPERATION, &listed));
    }
    let text = std::str::from_utf8(&listed.stdout).map_err(|error| {
        DefaultBranchUnavailable::UnsupportedCommand {
            operation: OPERATION,
            detail: format!("non-UTF-8 remote name: {error}"),
        }
    })?;
    Ok(text
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The branch `anchor`'s recorded HEAD names, read without verifying it,
/// else `main`, then `master`, when that tracking ref exists. `None` when
/// neither gives a name.
fn anchor_candidate(
    repo: &Path,
    anchor: &str,
) -> std::result::Result<Option<String>, DefaultBranchUnavailable> {
    const OPERATION: &str = "read anchor remote HEAD";
    let remote_head = format!("refs/remotes/{anchor}/HEAD");
    let symbolic = git_probe(
        repo,
        &[
            OsStr::new("symbolic-ref"),
            OsStr::new("-q"),
            OsStr::new(&remote_head),
        ],
        OPERATION,
    )?;
    if symbolic.status.success() {
        let target = utf8_line(&symbolic.stdout, OPERATION)?;
        let prefix = format!("refs/remotes/{anchor}/");
        if let Some(branch) = target.strip_prefix(&prefix).filter(|name| !name.is_empty()) {
            return Ok(Some(branch.to_owned()));
        }
    } else if symbolic.status.code() != Some(1) {
        return Err(unsupported_from_output(OPERATION, &symbolic));
    }
    for name in ["main", "master"] {
        let tracking = format!("refs/remotes/{anchor}/{name}");
        if exact_tracking_ref(repo, &tracking)? == TrackingRef::Present {
            return Ok(Some(name.to_owned()));
        }
    }
    Ok(None)
}

/// The configured upstream remote of local branch `branch`, read from the
/// exact ref `refs/heads/<branch>` only, so a branch whose name extends it is
/// never read. `None` when that branch does not exist or has no upstream.
fn branch_upstream_remote(
    repo: &Path,
    branch: &str,
) -> std::result::Result<Option<String>, DefaultBranchUnavailable> {
    const OPERATION: &str = "resolve default branch upstream remote";
    let local_ref = format!("refs/heads/{branch}");
    let listed = git_probe(
        repo,
        &[
            OsStr::new("for-each-ref"),
            OsStr::new("--format=%(refname)%00%(upstream:remotename)"),
            OsStr::new("--"),
            OsStr::new(&local_ref),
        ],
        OPERATION,
    )?;
    if !listed.status.success() {
        return Err(unsupported_from_output(OPERATION, &listed));
    }
    let Some(field) = exact_ref_field(&listed.stdout, &local_ref) else {
        return Ok(None);
    };
    let remote = std::str::from_utf8(field)
        .map_err(|error| DefaultBranchUnavailable::UnsupportedCommand {
            operation: OPERATION,
            detail: error.to_string(),
        })?
        .trim_end_matches('\r');
    if remote.contains('\0') {
        return Err(DefaultBranchUnavailable::UnsupportedCommand {
            operation: OPERATION,
            detail: "malformed upstream output".into(),
        });
    }
    Ok((!remote.is_empty()).then(|| remote.to_owned()))
}

/// Step 2 of the precedence contract: decide on a remote's recorded HEAD alone.
/// Verified decides, malformed fails closed, the first dangling one is
/// remembered and the loop continues, and a missing one continues.
fn decide_recorded(
    remote: &str,
    recorded: RecordedHead,
    source: DefaultBranchSource,
    dangling: &mut Option<(String, String)>,
) -> std::result::Result<Option<DefaultBranch>, DefaultBranchUnavailable> {
    match recorded {
        RecordedHead::Verified {
            target,
            local_branch,
        } => Ok(Some(default_branch(remote, target, local_branch, source))),
        RecordedHead::Malformed { target } => Err(DefaultBranchUnavailable::MalformedTarget {
            remote: remote.to_owned(),
            target,
        }),
        RecordedHead::Dangling { target } => {
            dangling.get_or_insert_with(|| (remote.to_owned(), target));
            Ok(None)
        }
        RecordedHead::Missing => Ok(None),
    }
}

/// What one remote contributed to a resolve.
enum RemoteOutcome {
    /// The remote's answer or its verified recorded HEAD decided the default.
    Decided(Resolution),
    /// No evidence: why the remote was silent (`NotAsked` offline) and, online,
    /// the immediate HEAD state observed before asking, which a name-fallback
    /// write must compare against.
    NoEvidence {
        silence: RemoteSilence,
        observed: Option<ObservedHead>,
    },
}

/// The last tier of the precedence contract, reached only when no remote had
/// evidence: `<remote>/main`, then `<remote>/master`, remote by remote in list
/// order. Each must be an exact, non-symbolic tracking ref that peels to a
/// commit. Offline it is returned and nothing is recorded. Online it is
/// proposed for recording as that remote's HEAD, against the HEAD state the
/// loop observed for that remote; a direct HEAD is never written over.
fn name_fallback(
    repo: &Path,
    contact: Contact<'_>,
    unanswered: Vec<(&str, RemoteSilence, Option<ObservedHead>)>,
) -> std::result::Result<Option<Resolution>, DefaultBranchUnavailable> {
    for (remote, silence, observed) in unanswered {
        for name in ["main", "master"] {
            let remote_ref = format!("refs/remotes/{remote}/{name}");
            if !tracking_commit(repo, &remote_ref)? {
                continue;
            }
            let Contact::Online(_) = contact else {
                return Ok(Some(Resolution {
                    default: default_branch(
                        remote,
                        remote_ref,
                        name.to_owned(),
                        DefaultBranchSource::NameFallback {
                            silence: RemoteSilence::NotAsked,
                            recorded: false,
                        },
                    ),
                    remote_observed_head: None,
                    relied_target: None,
                    record_target: None,
                }));
            };
            let Some(observed) = observed else {
                return Err(DefaultBranchUnavailable::UnsupportedCommand {
                    operation: "propose default branch",
                    detail: "the fallback remote's HEAD was not observed".into(),
                });
            };
            refuse_direct_head(&observed, remote, name)?;
            return Ok(Some(Resolution {
                default: default_branch(
                    remote,
                    remote_ref.clone(),
                    name.to_owned(),
                    DefaultBranchSource::NameFallback {
                        silence,
                        recorded: true,
                    },
                ),
                remote_observed_head: Some(observed),
                // Its recorded HEAD was missing or direct: apply rechecks that
                // it still resolves to nothing.
                relied_target: None,
                record_target: Some(remote_ref),
            }));
        }
    }
    Ok(None)
}

/// Steps 1 and 2 of the precedence contract for one remote, online: the
/// remote's own answer first, then its recorded HEAD when it gave none.
fn decide_online(
    snapshot: &RepositorySnapshot,
    remote: &str,
    recorded: RecordedHead,
    query: &RemoteQuery,
    dangling: &mut Option<(String, String)>,
) -> std::result::Result<RemoteOutcome, DefaultBranchUnavailable> {
    let repo = &snapshot.main_worktree;
    between_head_reads();
    let observed = observe_head(repo, remote)?;
    let relied_target = recorded.target().map(str::to_owned);
    let answer = if configured_remote(repo, remote)? {
        query_remote_head(repo, remote, query)
    } else {
        RemoteAnswer::Silent(RemoteSilence::NotAsked)
    };
    let answer = match answer {
        RemoteAnswer::Branch(branch) if !valid_remote_branch(repo, remote, &branch)? => {
            RemoteAnswer::Silent(RemoteSilence::NoSymref)
        }
        answer => answer,
    };
    let silence = match answer {
        RemoteAnswer::Branch(branch) => {
            let remote_ref = format!("refs/remotes/{remote}/{branch}");
            if !tracking_commit(repo, &remote_ref)? {
                // The remote decided, on a branch this repository has not
                // fetched (or whose ref is no commit). Never fetch, never
                // record, never fall through to the next remote.
                let RecordedHead::Verified {
                    target,
                    local_branch,
                } = recorded
                else {
                    return Err(DefaultBranchUnavailable::UnfetchedRemoteDefault {
                        remote: remote.to_owned(),
                        branch,
                    });
                };
                return Ok(RemoteOutcome::Decided(Resolution {
                    default: default_branch(
                        remote,
                        target,
                        local_branch,
                        DefaultBranchSource::RemoteMovedUnfetched { branch },
                    ),
                    remote_observed_head: Some(observed),
                    relied_target,
                    record_target: None,
                }));
            }
            let (source, record_target) = match &recorded {
                RecordedHead::Verified { target, .. } if *target == remote_ref => {
                    (DefaultBranchSource::Remote, None)
                }
                RecordedHead::Missing => (DefaultBranchSource::Remote, Some(remote_ref.clone())),
                other => (
                    DefaultBranchSource::Corrected {
                        from: other.target().unwrap_or_default().to_owned(),
                    },
                    Some(remote_ref.clone()),
                ),
            };
            if record_target.is_some() {
                refuse_direct_head(&observed, remote, &branch)?;
            }
            return Ok(RemoteOutcome::Decided(Resolution {
                default: default_branch(remote, remote_ref, branch, source),
                remote_observed_head: Some(observed),
                relied_target,
                record_target,
            }));
        }
        RemoteAnswer::Silent(silence) => silence,
        RemoteAnswer::Cancelled => return Err(DefaultBranchUnavailable::QueryCancelled),
    };
    let source = DefaultBranchSource::KeptRecorded {
        silence: silence.clone(),
    };
    Ok(match decide_recorded(remote, recorded, source, dangling)? {
        Some(default) => RemoteOutcome::Decided(Resolution {
            default,
            remote_observed_head: Some(observed),
            relied_target,
            record_target: None,
        }),
        None => RemoteOutcome::NoEvidence {
            silence,
            observed: Some(observed),
        },
    })
}

/// What `refs/remotes/<remote>/HEAD` resolves to, read the way decisions have
/// always read it: `symbolic-ref -q`, which follows a chain to its end.
enum RecordedHead {
    /// Absent, or a direct (non-symbolic) ref.
    Missing,
    Verified {
        target: String,
        local_branch: String,
    },
    Dangling {
        target: String,
    },
    Malformed {
        target: String,
    },
}

impl RecordedHead {
    /// The resolved symref target the decision used, when there is one.
    fn target(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::Verified { target, .. }
            | Self::Dangling { target }
            | Self::Malformed { target } => Some(target),
        }
    }
}

fn recorded_head(
    snapshot: &RepositorySnapshot,
    remote: &str,
) -> std::result::Result<RecordedHead, DefaultBranchUnavailable> {
    let remote_head = format!("refs/remotes/{remote}/HEAD");
    let symbolic = git_probe(
        &snapshot.main_worktree,
        &[
            OsStr::new("symbolic-ref"),
            OsStr::new("-q"),
            OsStr::new(&remote_head),
        ],
        "remote HEAD symbolic-ref",
    )?;
    if !symbolic.status.success() {
        if symbolic.status.code() == Some(1) {
            return Ok(RecordedHead::Missing);
        }
        return Err(unsupported_from_output(
            "remote HEAD symbolic-ref",
            &symbolic,
        ));
    }
    let target = utf8_line(&symbolic.stdout, "remote HEAD symbolic-ref")?;
    let prefix = format!("refs/remotes/{remote}/");
    let Some(local_branch) = target
        .strip_prefix(&prefix)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
    else {
        return Ok(RecordedHead::Malformed { target });
    };
    let verified = verify_commit(
        &snapshot.main_worktree,
        &target,
        "verify remote HEAD target",
    )?;
    if verified.status.success() {
        return Ok(RecordedHead::Verified {
            target,
            local_branch,
        });
    }
    if verified.status.code() != Some(1) {
        return Err(unsupported_from_output(
            "verify remote HEAD target",
            &verified,
        ));
    }
    Ok(RecordedHead::Dangling { target })
}

/// The immediate state of `refs/remotes/<remote>/HEAD`, used only as the
/// staleness baseline a write compares against. `symbolic-ref --no-recurse`
/// prints the first link even when it dangles; when the ref is not symbolic,
/// an exact `for-each-ref` line tells a direct ref from an absent one.
fn observe_head(
    repo: &Path,
    remote: &str,
) -> std::result::Result<ObservedHead, DefaultBranchUnavailable> {
    const OPERATION: &str = "observe remote HEAD";
    let remote_head = format!("refs/remotes/{remote}/HEAD");
    let symbolic = git_probe(
        repo,
        &[
            OsStr::new("symbolic-ref"),
            OsStr::new("-q"),
            OsStr::new("--no-recurse"),
            OsStr::new("--"),
            OsStr::new(&remote_head),
        ],
        OPERATION,
    )?;
    if symbolic.status.success() {
        return Ok(ObservedHead::Symbolic {
            target: utf8_line(&symbolic.stdout, OPERATION)?,
        });
    }
    if symbolic.status.code() != Some(1) {
        return Err(unsupported_from_output(OPERATION, &symbolic));
    }
    let listed = git_probe(
        repo,
        &[
            OsStr::new("for-each-ref"),
            OsStr::new("--format=%(refname)%00%(objectname)"),
            OsStr::new("--"),
            OsStr::new(&remote_head),
        ],
        OPERATION,
    )?;
    if !listed.status.success() {
        return Err(unsupported_from_output(OPERATION, &listed));
    }
    match exact_ref_field(&listed.stdout, &remote_head) {
        Some(oid) => Ok(ObservedHead::Direct {
            oid: String::from_utf8_lossy(oid).into_owned(),
        }),
        None => Ok(ObservedHead::Absent),
    }
}

/// The second field of the `for-each-ref` line whose refname is exactly
/// `full_ref`; refs beneath that name are ignored.
fn exact_ref_field<'a>(stdout: &'a [u8], full_ref: &str) -> Option<&'a [u8]> {
    stdout.split(|byte| *byte == b'\n').find_map(|line| {
        let split = line.iter().position(|byte| *byte == 0)?;
        (&line[..split] == full_ref.as_bytes()).then(|| &line[split + 1..])
    })
}

/// How an exact remote-tracking ref name exists locally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrackingRef {
    Missing,
    Symbolic,
    Present,
}

/// Whether `full_ref` exists as exactly that ref, and whether it is symbolic.
/// A valid ref name is not necessarily a valid write target (review 23-01).
/// Any full ref name works, not only tracking refs: activation uses it to tell
/// a missing local default branch from one that exists but is unreadable.
fn exact_tracking_ref(
    repo: &Path,
    full_ref: &str,
) -> std::result::Result<TrackingRef, DefaultBranchUnavailable> {
    const OPERATION: &str = "read remote tracking ref";
    let listed = git_probe(
        repo,
        &[
            OsStr::new("for-each-ref"),
            OsStr::new("--format=%(refname)%00%(symref)"),
            OsStr::new("--"),
            OsStr::new(full_ref),
        ],
        OPERATION,
    )?;
    if !listed.status.success() {
        return Err(unsupported_from_output(OPERATION, &listed));
    }
    Ok(match exact_ref_field(&listed.stdout, full_ref) {
        None => TrackingRef::Missing,
        Some([]) => TrackingRef::Present,
        Some(_) => TrackingRef::Symbolic,
    })
}

/// Whether `remote_ref` is an exact, non-symbolic ref that peels to a commit.
fn tracking_commit(
    repo: &Path,
    remote_ref: &str,
) -> std::result::Result<bool, DefaultBranchUnavailable> {
    if exact_tracking_ref(repo, remote_ref)? != TrackingRef::Present {
        return Ok(false);
    }
    let verified = verify_commit(repo, remote_ref, "verify remote default commit")?;
    if verified.status.success() {
        return Ok(true);
    }
    if verified.status.code() == Some(1) {
        return Ok(false);
    }
    Err(unsupported_from_output(
        "verify remote default commit",
        &verified,
    ))
}

/// The most of git's stdout one query keeps. More than this is no answer: a
/// `ls-remote --symref <remote> HEAD` reply is two short lines.
const STDOUT_CAP: usize = 64 * 1024;
/// The most of git's stderr one query keeps; the rest is read and discarded.
const STDERR_CAP: usize = 8 * 1024;
/// The longest one loop iteration waits on the pipes before it checks
/// cancellation, the deadline and the leader again.
const QUERY_POLL: Duration = Duration::from_millis(20);
/// The most one pipe read takes per loop iteration, so a pipe that never
/// stops being readable cannot hold off the deadline or a cancel.
const READ_CHUNK: usize = 4 * 1024;
/// The most the drain after the leader's exit reads in total, so a
/// descendant that keeps a pipe readable cannot stretch it.
const FINAL_DRAIN_BUDGET: usize = STDOUT_CAP + STDERR_CAP + 2 * READ_CHUNK;

/// Append `chunk` to `buffer`, keeping at most `cap` bytes in it. Returns
/// true when any of `chunk` was dropped.
fn bounded_append(buffer: &mut Vec<u8>, chunk: &[u8], cap: usize) -> bool {
    let kept = cap.saturating_sub(buffer.len()).min(chunk.len());
    buffer.extend_from_slice(&chunk[..kept]);
    kept < chunk.len()
}

/// What one pipe read found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChunkRead {
    /// This many bytes were read; [`bounded_append`] decided how many were kept.
    Data(usize),
    /// Nothing to read now.
    WouldBlock,
    /// End of file: every writer has closed the pipe.
    Closed,
}

/// Exactly one `read` of at most [`READ_CHUNK`] bytes from a non-blocking
/// pipe into `buffer`, capped at `cap`. It never loops until the pipe is
/// empty: draining until empty would let a pipe that is always readable hold
/// off every other check of the loop (review cycle 2, 23-03 HIGH).
fn read_chunk(
    pipe: &mut impl std::io::Read,
    buffer: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<ChunkRead> {
    let mut chunk = [0u8; READ_CHUNK];
    let mut interrupted = false;
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => return Ok(ChunkRead::Closed),
            Ok(read) => {
                bounded_append(buffer, &chunk[..read], cap);
                return Ok(ChunkRead::Data(read));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Ok(ChunkRead::WouldBlock)
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                if interrupted {
                    return Ok(ChunkRead::WouldBlock);
                }
                interrupted = true;
            }
            Err(error) => return Err(error),
        }
    }
}

/// One of git's output pipes, read non-blocking into a capped buffer.
struct QueryPipe<R> {
    pipe: Option<R>,
    buffer: Vec<u8>,
    cap: usize,
    overflowed: bool,
}

impl<R: std::io::Read + std::os::unix::io::AsRawFd> QueryPipe<R> {
    fn new(pipe: Option<R>, cap: usize) -> Self {
        Self {
            pipe,
            buffer: Vec::new(),
            cap,
            overflowed: false,
        }
    }

    fn fd(&self) -> Option<std::os::unix::io::RawFd> {
        self.pipe.as_ref().map(|pipe| pipe.as_raw_fd())
    }

    /// One [`read_chunk`]. Closes the pipe at end of file or on an error.
    /// Returns the bytes read, 0 when there was nothing or the pipe closed.
    fn read_once(&mut self) -> usize {
        let Some(pipe) = self.pipe.as_mut() else {
            return 0;
        };
        let before = self.buffer.len();
        match read_chunk(pipe, &mut self.buffer, self.cap) {
            Ok(ChunkRead::Data(read)) => {
                if self.buffer.len() - before < read {
                    self.overflowed = true;
                }
                read
            }
            Ok(ChunkRead::WouldBlock) => 0,
            Ok(ChunkRead::Closed) | Err(_) => {
                self.pipe = None;
                0
            }
        }
    }

    /// The drain after the leader's exit: read until the pipe would block or
    /// closes, or until `budget` is spent. Never waits for end of file.
    fn drain(&mut self, budget: &mut usize) {
        while *budget > 0 {
            let read = self.read_once();
            if read == 0 {
                return;
            }
            *budget = budget.saturating_sub(read);
        }
    }
}

/// Set `O_NONBLOCK` on a pipe end this query owns.
fn set_nonblocking(fd: std::os::unix::io::RawFd) -> std::io::Result<()> {
    // SAFETY: fd is an open pipe end owned by this query; F_GETFL only reads
    // its status flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: as above; F_SETFL only changes the status flags of this fd.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Which of the two pipes are readable within `wait`. Sleeps when both are
/// closed, so the loop still paces itself.
fn poll_pipes(
    stdout: Option<std::os::unix::io::RawFd>,
    stderr: Option<std::os::unix::io::RawFd>,
    wait: Duration,
) -> (bool, bool) {
    let mut fds: Vec<libc::pollfd> = [stdout, stderr]
        .into_iter()
        .flatten()
        .map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    if fds.is_empty() {
        std::thread::sleep(wait);
        return (false, false);
    }
    let timeout = wait
        .as_micros()
        .div_ceil(1000)
        .min(libc::c_int::MAX as u128) as libc::c_int;
    // SAFETY: fds is a live array of fds.len() pollfd values owned here, and
    // every fd in it is an open pipe end this query owns.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
    if ready <= 0 {
        return (false, false);
    }
    let readable = |fd: Option<std::os::unix::io::RawFd>| {
        fd.is_some_and(|fd| {
            fds.iter().any(|polled| {
                polled.fd == fd
                    && polled.revents
                        & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)
                        != 0
            })
        })
    };
    (readable(stdout), readable(stderr))
}

/// The git leader's state, observed without reaping it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaderState {
    /// Still running.
    Running,
    /// Exited and still unreaped, so its pid and group id stay pinned.
    Exited,
    /// Its state could not be read, so its group id cannot be trusted.
    Unobservable,
}

/// Observe the leader with `waitid(WEXITED | WNOHANG | WNOWAIT)`, which reports
/// an exit without reaping it: the zombie keeps its pid, and with it the
/// process group id setsid gave it, from being reused, so the group sweep that
/// follows can only ever reach this query's group.
fn observe_leader(pid: libc::pid_t) -> LeaderState {
    loop {
        // SAFETY: siginfo_t is plain data, for which all-zero is a valid value.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: info is a valid, writable siginfo_t, and WNOWAIT leaves the
        // child unreaped whatever waitid reports.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == -1 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return LeaderState::Unobservable;
        }
        // SAFETY: waitid succeeded, so info is still zeroed (no exit to
        // report) or describes this child's exit.
        let observed = unsafe { info.si_pid() };
        return if observed == pid {
            LeaderState::Exited
        } else if observed == 0 {
            LeaderState::Running
        } else {
            LeaderState::Unobservable
        };
    }
}

/// End a query: the group is signalled while its leader is still unreaped,
/// and the leader is reaped last. When the leader's state could not be
/// observed its group id cannot be trusted, so no group signal is sent at all
/// (review 23-03 HIGH: never signal a group after reaping its leader).
fn cleanup_query_group(leader: LeaderState, signal_group: impl FnOnce(), reap: impl FnOnce()) {
    match leader {
        LeaderState::Running | LeaderState::Exited => {
            signal_group();
            reap();
        }
        LeaderState::Unobservable => reap(),
    }
}

/// What one loop iteration does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueryStep {
    Accept,
    Cancel,
    Expire,
    Abandon,
    Wait,
}

/// Cancellation first, then the deadline, then the leader's state: an exit is
/// accepted only while the query is neither cancelled nor expired, so an
/// answer first seen after the deadline never wins (review cycle 2, 23-03 HIGH).
fn settle_query(leader: &LeaderState, cancelled: bool, expired: bool) -> QueryStep {
    if cancelled {
        return QueryStep::Cancel;
    }
    if expired {
        return QueryStep::Expire;
    }
    match leader {
        LeaderState::Exited => QueryStep::Accept,
        LeaderState::Unobservable => QueryStep::Abandon,
        LeaderState::Running => QueryStep::Wait,
    }
}

#[cfg(test)]
thread_local! {
    /// Test seam: slept once after spawn, before the loop first observes the
    /// leader, so a test can make an exit first observable after the deadline.
    static QUERY_FIRST_OBSERVE_DELAY: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// A no-op outside tests; under test, sleeps the installed [`QUERY_FIRST_OBSERVE_DELAY`] once.
fn first_observe_delay() {
    #[cfg(test)]
    if let Some(delay) = QUERY_FIRST_OBSERVE_DELAY.with(std::cell::Cell::take) {
        std::thread::sleep(delay);
    }
}

#[cfg(test)]
thread_local! {
    /// Test seam: runs once after the query's process group is set up, before
    /// the loop first observes the leader, so a test can unwind from there.
    static AFTER_QUERY_SPAWN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A no-op outside tests; under test, runs the installed [`AFTER_QUERY_SPAWN`] hook once.
fn after_query_spawn() {
    #[cfg(test)]
    {
        let hook = AFTER_QUERY_SPAWN.with(|hook| hook.borrow_mut().take());
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// A remote's answer to "what is your HEAD?".
#[derive(Debug, PartialEq, Eq)]
enum RemoteAnswer {
    Branch(String),
    Silent(RemoteSilence),
    /// The query was cancelled before it decided.
    Cancelled,
}

/// Ask `remote` for its HEAD with `git ls-remote --symref`, bounded by the
/// resolve's deadline. Git runs in its own session, so it has no controlling
/// terminal and leads its own process group; stdin is null and
/// `GIT_TERMINAL_PROMPT=0`. Its pipes are read here, non-blocking, one chunk
/// per pipe per iteration, in the same loop that observes the leader: no
/// reader thread exists and nothing waits for end of file. Every path after
/// spawn, an accepted exit, cancellation, the deadline, an overflow or an
/// unobservable leader, ends through [`cleanup_query_group`].
fn query_remote_head(repo: &Path, remote: &str, query: &RemoteQuery) -> RemoteAnswer {
    use std::os::unix::process::CommandExt;

    /// The spawned query's process group. Every path ends it through
    /// [`QueryGroup::end`]; dropping one that was never ended, when this
    /// thread unwinds from a panic between spawn and an end, ends it the
    /// same way, so the group never outlives its query on this thread
    /// (review 23 WR-02).
    struct QueryGroup {
        child: std::process::Child,
        pgid: libc::pid_t,
        ended: bool,
    }

    impl QueryGroup {
        /// [`cleanup_query_group`] for a spawned query: SIGKILL to the whole
        /// group, then the leader's exit status.
        fn end(&mut self, leader: LeaderState) -> Option<std::process::ExitStatus> {
            self.ended = true;
            let (child, pgid) = (&mut self.child, self.pgid);
            let mut status = None;
            cleanup_query_group(
                leader,
                || {
                    // SAFETY: the leader is unreaped, so -pgid can only name the group
                    // setsid created for this query. ESRCH, an empty group, is ignored.
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                },
                || {
                    status = match leader {
                        LeaderState::Unobservable => child.try_wait().ok().flatten(),
                        LeaderState::Running | LeaderState::Exited => child.wait().ok(),
                    };
                },
            );
            status
        }
    }

    impl Drop for QueryGroup {
        fn drop(&mut self) {
            if !self.ended {
                let leader = observe_leader(self.pgid);
                self.end(leader);
            }
        }
    }

    if query.cancelled() {
        return RemoteAnswer::Cancelled;
    }
    if query.expired() {
        return RemoteAnswer::Silent(RemoteSilence::TimedOut);
    }
    // The user's ssh command, ssh options and credential helpers are left
    // alone: their agent, keys, ProxyJump and keychain must keep working.
    let mut command = scoped_git(repo);
    command
        // No GUI or terminal credential prompt from a helper (git 2.47 and
        // later; older git ignores the unknown key).
        .args(["-c", "credential.interactive=false"])
        .args(["ls-remote", "--symref", "--end-of-options"])
        .arg(remote)
        .arg("HEAD")
        // Git never prompts on the terminal for a username or password.
        .env("GIT_TERMINAL_PROMPT", "0")
        // Set but empty, so git skips core.askPass and SSH_ASKPASS.
        .env("GIT_ASKPASS", "")
        // ssh never runs an askpass program for a passphrase or host key.
        .env("SSH_ASKPASS_REQUIRE", "never")
        // Git Credential Manager never opens its interactive UI.
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: setsid is async-signal-safe, and it is the only call made
    // between fork and exec. It drops the controlling terminal and makes git
    // lead its own process group, so ssh can never prompt on baude's terminal
    // and one kill of the group reaches every descendant that stayed in it.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut group = match command.spawn() {
        Ok(child) => QueryGroup {
            pgid: child.id() as libc::pid_t,
            child,
            ended: false,
        },
        Err(error) => {
            return RemoteAnswer::Silent(RemoteSilence::Unreachable {
                detail: error.to_string(),
            })
        }
    };
    let pgid = group.pgid;
    let mut stdout = QueryPipe::new(group.child.stdout.take(), STDOUT_CAP);
    let mut stderr = QueryPipe::new(group.child.stderr.take(), STDERR_CAP);
    for fd in [stdout.fd(), stderr.fd()].into_iter().flatten() {
        if let Err(error) = set_nonblocking(fd) {
            group.end(observe_leader(pgid));
            return RemoteAnswer::Silent(RemoteSilence::Unreachable {
                detail: format!("could not read git ls-remote: {error}"),
            });
        }
    }
    first_observe_delay();
    after_query_spawn();

    let status = loop {
        let leader = observe_leader(pgid);
        match settle_query(&leader, query.cancelled(), query.expired()) {
            QueryStep::Cancel => {
                group.end(leader);
                return RemoteAnswer::Cancelled;
            }
            QueryStep::Expire => {
                group.end(leader);
                return RemoteAnswer::Silent(RemoteSilence::TimedOut);
            }
            QueryStep::Abandon => {
                group.end(LeaderState::Unobservable);
                return RemoteAnswer::Silent(RemoteSilence::Unreachable {
                    detail: "could not observe git ls-remote".into(),
                });
            }
            QueryStep::Accept => {
                let mut budget = FINAL_DRAIN_BUDGET;
                stdout.drain(&mut budget);
                stderr.drain(&mut budget);
                break group.end(leader);
            }
            QueryStep::Wait => {
                let (stdout_ready, stderr_ready) =
                    poll_pipes(stdout.fd(), stderr.fd(), QUERY_POLL.min(query.remaining()));
                if stdout_ready {
                    stdout.read_once();
                }
                if stderr_ready {
                    stderr.read_once();
                }
                if stdout.overflowed {
                    group.end(leader);
                    return RemoteAnswer::Silent(RemoteSilence::NoSymref);
                }
            }
        }
    };

    let Some(status) = status else {
        return RemoteAnswer::Silent(RemoteSilence::Unreachable {
            detail: "could not observe git ls-remote".into(),
        });
    };
    if !status.success() {
        return RemoteAnswer::Silent(RemoteSilence::Unreachable {
            detail: String::from_utf8_lossy(&stderr.buffer).trim().to_owned(),
        });
    }
    if stdout.overflowed {
        return RemoteAnswer::Silent(RemoteSilence::NoSymref);
    }
    let Ok(text) = std::str::from_utf8(&stdout.buffer) else {
        return RemoteAnswer::Silent(RemoteSilence::NoSymref);
    };
    match parse_symref_head(text) {
        Some(branch) => RemoteAnswer::Branch(branch.to_owned()),
        None => RemoteAnswer::Silent(RemoteSilence::NoSymref),
    }
}

/// Whether `branch`, named by a remote, is safe to name a local tracking ref:
/// never `HEAD` (which would make `refs/remotes/<remote>/HEAD` point at
/// itself), and `refs/remotes/<remote>/<branch>` must pass `check-ref-format`.
/// The value comes from the network.
fn valid_remote_branch(
    repo: &Path,
    remote: &str,
    branch: &str,
) -> std::result::Result<bool, DefaultBranchUnavailable> {
    const OPERATION: &str = "check remote branch name";
    let full_ref = format!("refs/remotes/{remote}/{branch}");
    if branch.is_empty() || branch == "HEAD" || full_ref == format!("refs/remotes/{remote}/HEAD") {
        return Ok(false);
    }
    let checked = git_probe(
        repo,
        &[OsStr::new("check-ref-format"), OsStr::new(&full_ref)],
        OPERATION,
    )?;
    match checked.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(unsupported_from_output(OPERATION, &checked)),
    }
}

/// Whether `name` is a configured remote. An unconfigured name given to
/// `git ls-remote` is read as a path, so `./origin` inside the checkout would
/// answer for a remote that does not exist (RESEARCH Pitfall 3).
fn configured_remote(
    repo: &Path,
    name: &str,
) -> std::result::Result<bool, DefaultBranchUnavailable> {
    const OPERATION: &str = "check configured remote";
    let probed = git_probe(
        repo,
        &[
            OsStr::new("remote"),
            OsStr::new("get-url"),
            OsStr::new("--"),
            OsStr::new(name),
        ],
        OPERATION,
    )?;
    match probed.status.code() {
        Some(0) => Ok(true),
        Some(2) => Ok(false),
        _ => Err(unsupported_from_output(OPERATION, &probed)),
    }
}

/// The major and minor version from `git version` output; vendor suffixes and
/// rc tags are ignored.
fn parse_git_version(output: &str) -> Option<(u32, u32)> {
    let rest = output.trim().strip_prefix("git version ")?;
    let mut parts = rest.splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor: String = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Some((major, minor.parse().ok()?))
}

/// Whether `update-ref --stdin` understands symref-create and symref-update
/// (git 2.46 and later).
fn supports_symref_update(version: Option<(u32, u32)>) -> bool {
    matches!(version, Some(version) if version >= (2, 46))
}

/// The installed git's version, read once per process.
fn installed_git_version() -> Option<(u32, u32)> {
    static VERSION: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *VERSION.get_or_init(|| {
        let output = Command::new("git")
            .env("LC_ALL", "C")
            .arg("version")
            .output()
            .ok()?;
        parse_git_version(&String::from_utf8_lossy(&output.stdout))
    })
}

#[cfg(test)]
thread_local! {
    /// Test seam: runs once between the online arm's two HEAD reads, so a test
    /// can change the recorded HEAD after the decision read and before the
    /// baseline read.
    static BETWEEN_HEAD_READS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A no-op outside tests; under test, runs the installed [`BETWEEN_HEAD_READS`] hook.
fn between_head_reads() {
    #[cfg(test)]
    {
        let hook = BETWEEN_HEAD_READS.with(|hook| hook.borrow_mut().take());
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// Refuse any write over a direct (non-symbolic) remote HEAD. Git's
/// transaction can enforce an absent or symbolic expected value, but for a
/// direct one it only compares the OID it resolves to, never the ref type: a
/// direct HEAD swapped for a symref to the same commit would be overwritten
/// (probed on git 2.54.0; refs/files-backend.c v2.54.0 ~2724-2747). The user
/// repairs it with `git remote set-head`.
fn refuse_direct_head(
    observed: &ObservedHead,
    remote: &str,
    branch: &str,
) -> std::result::Result<(), DefaultBranchUnavailable> {
    match observed {
        ObservedHead::Direct { .. } => Err(DefaultBranchUnavailable::DirectRemoteHead {
            remote: remote.to_owned(),
            branch: branch.to_owned(),
        }),
        ObservedHead::Absent | ObservedHead::Symbolic { .. } => Ok(()),
    }
}

/// The branch named by the exact `ref: refs/heads/<branch>\tHEAD` line of
/// `git ls-remote --symref` output. Every other `ref:` line (a non-bare
/// remote's own `refs/remotes/*/HEAD`) is ignored; a HEAD line outside
/// `refs/heads/`, an empty branch, or two HEAD lines that disagree mean no answer.
fn parse_symref_head(stdout: &str) -> Option<&str> {
    let mut found: Option<&str> = None;
    for line in stdout.lines() {
        let Some((target, name)) = line
            .strip_prefix("ref: ")
            .and_then(|rest| rest.split_once('\t'))
        else {
            continue;
        };
        if name != "HEAD" {
            continue;
        }
        let branch = target
            .strip_prefix("refs/heads/")
            .filter(|branch| !branch.is_empty() && !branch.contains(char::is_control))?;
        match found {
            Some(previous) if previous != branch => return None,
            _ => found = Some(branch),
        }
    }
    found
}

/// Write `refs/remotes/<remote>/HEAD` -> `refs/remotes/<remote>/<local_branch>`.
///
/// Called only by [`apply_default_branch_proposal`], after the target has been
/// verified. `expected` is the immediate HEAD state
/// the caller observed. A direct expected value is refused before any git
/// command runs (see [`refuse_direct_head`]). On git 2.46 and later the write
/// is one `update-ref --no-deref --stdin` transaction that sends only
/// `symref-create` (expected absent) or `symref-update ... ref <old target>`
/// (expected symbolic), both of which Git checks against the immediate state,
/// type included. On older git it is `git symbolic-ref`, best-effort after the
/// caller's reread.
fn record_remote_head(
    snapshot: &RepositorySnapshot,
    remote: &str,
    local_branch: &str,
    expected: &ObservedHead,
) -> std::result::Result<(), DefaultBranchUnavailable> {
    const OPERATION: &str = "record remote HEAD";
    let old_target = match expected {
        ObservedHead::Direct { .. } => {
            return refuse_direct_head(expected, remote, local_branch);
        }
        ObservedHead::Absent => None,
        ObservedHead::Symbolic { target } => Some(target),
    };
    let remote_head = format!("refs/remotes/{remote}/HEAD");
    let target = format!("refs/remotes/{remote}/{local_branch}");

    if supports_symref_update(installed_git_version()) {
        let line = match old_target {
            None => format!("symref-create {remote_head} {target}\n"),
            Some(old) => format!("symref-update {remote_head} {target} ref {old}\n"),
        };
        let unsupported = |error: std::io::Error| DefaultBranchUnavailable::UnsupportedCommand {
            operation: OPERATION,
            detail: error.to_string(),
        };
        let mut child = local_git(&snapshot.main_worktree)
            .args(["update-ref", "--no-deref", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(unsupported)?;
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().expect("piped stdin");
            if let Err(error) = stdin.write_all(line.as_bytes()) {
                // Git exited before reading the line (EPIPE): reap it, so the
                // long-lived daemon gathers no zombies (review 23 WR-03).
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                return Err(unsupported(error));
            }
        }
        let output = child.wait_with_output().map_err(unsupported)?;
        if !output.status.success() {
            // Only a HEAD that no longer holds the expected value is a race.
            // A stale `HEAD.lock` from a crashed git, a permission error or a
            // full disk leaves it as it was, and calling those "changed while
            // recording" would point the user at a race that never happened,
            // on every refresh for as long as the lock stays (review 23 WR-03).
            return Err(match observe_head(&snapshot.main_worktree, remote) {
                Ok(now) if now != *expected => DefaultBranchUnavailable::ProposalStale {
                    reason: "recorded remote HEAD changed while recording",
                },
                _ => record_failed(snapshot, remote, &output),
            });
        }
        return Ok(());
    }

    let written = git_probe(
        &snapshot.main_worktree,
        &[
            OsStr::new("symbolic-ref"),
            OsStr::new("--"),
            OsStr::new(&remote_head),
            OsStr::new(&target),
        ],
        OPERATION,
    )?;
    if !written.status.success() {
        return Err(record_failed(snapshot, remote, &written));
    }
    Ok(())
}

/// A failed write of `refs/remotes/<remote>/HEAD` that was not a race. The
/// installed Git can perform it, so this is never `UnsupportedCommand`; the
/// public text names a held lock, the one cause that fails every retry the
/// same way until a person removes it (review 23 WR-01).
fn record_failed(
    snapshot: &RepositorySnapshot,
    remote: &str,
    output: &Output,
) -> DefaultBranchUnavailable {
    let lock = snapshot
        .common_dir
        .join("refs/remotes")
        .join(remote)
        .join("HEAD.lock");
    DefaultBranchUnavailable::RecordFailed {
        remote: remote.to_owned(),
        lock_held: lock.exists(),
        detail: format!(
            "status {}: {}",
            output
                .status
                .code()
                .map_or_else(|| "signal".to_owned(), |code| code.to_string()),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

/// Where an ensured default checkout came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultWorktreeOutcome {
    Main(WorktreeRecord),
    ExistingLinked(WorktreeRecord),
    CreatedManaged(WorktreeRecord),
}

#[derive(Debug)]
pub enum EnsureDefaultWorktreeError {
    PathCollision(PathBuf),
    /// The default branch is checked out in a worktree another workspace
    /// manages. See [`ManagedScope`].
    HeldByOtherWorkspace(HeldBranch),
    /// A worktree of this workspace has the default branch, but Git records
    /// it as locked, or as missing and prunable, so it cannot be reused.
    HolderUnavailable {
        path: PathBuf,
        locked: bool,
    },
    CreateParent {
        path: PathBuf,
        source: std::io::Error,
    },
    CommandStart(std::io::Error),
    GitCommand {
        status: Option<i32>,
        stderr: String,
    },
    Discovery(RepositoryDiscoveryError),
    Verification(String),
    /// A step after a successful `git worktree add` failed, and the plain
    /// `git worktree remove` that compensates it failed too, so a worktree
    /// remains at `path`. `detail` is the original failure's Display.
    Uncompensated {
        path: PathBuf,
        detail: String,
    },
}

impl fmt::Display for EnsureDefaultWorktreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PathCollision(path) => write!(
                f,
                "managed worktree path collision at {}; the path is not registered by Git",
                path.display()
            ),
            Self::HeldByOtherWorkspace(held) => write!(f, "{held}"),
            Self::HolderUnavailable { path, locked: true } => write!(
                f,
                "the default branch is checked out in {}, which is locked; unlock it with git \
                 worktree unlock to use it",
                path.display()
            ),
            Self::HolderUnavailable {
                path,
                locked: false,
            } => write!(
                f,
                "the default branch is checked out in {}, which is missing and prunable; \
                 restore the folder or run git worktree prune",
                path.display()
            ),
            Self::CreateParent { path, source } => {
                write!(
                    f,
                    "create managed worktree parent {}: {source}",
                    path.display()
                )
            }
            Self::CommandStart(source) => write!(f, "start Git worktree add: {source}"),
            Self::GitCommand { status, stderr } => write!(
                f,
                "Git worktree add failed (status {}): {stderr}",
                status.map_or_else(|| "signal".to_owned(), |code| code.to_string())
            ),
            Self::Discovery(error) => write!(f, "verify created worktree: {error}"),
            Self::Verification(detail) => {
                write!(f, "created worktree failed verification: {detail}")
            }
            Self::Uncompensated { path, detail } => write!(
                f,
                "the default worktree created at {} could not be removed after {detail}; \
                 remove that folder with git worktree remove",
                path.display()
            ),
        }
    }
}

impl std::error::Error for EnsureDefaultWorktreeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CreateParent { source, .. } | Self::CommandStart(source) => Some(source),
            Self::Discovery(error) => Some(error),
            _ => None,
        }
    }
}

/// Who has a repository's default branch checked out, read from one snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultHolder {
    /// The main worktree is on the default branch.
    Main(WorktreeRecord),
    /// A linked worktree of this workspace is on the default branch and Git
    /// records it neither locked nor prunable.
    Linked(WorktreeRecord),
    /// A linked worktree of this workspace is on the default branch, but Git
    /// records it as locked (`locked` true) or as missing and prunable.
    Unusable {
        record: WorktreeRecord,
        locked: bool,
    },
    /// Another workspace's managed worktree has the default branch.
    Held(HeldBranch),
    /// No worktree has the default branch.
    Vacant,
}

/// Find who holds `default` in `snapshot`, without running Git.
///
/// The main worktree is asked first, then the first linked record on the
/// branch; bare records are ignored. Another workspace's record is `Held`,
/// checked before usability, so a foreign worktree is never described as
/// ours. A linked record Git reports locked or prunable is `Unusable`, never
/// `Linked`, because reconciliation would refuse to open it. This is the one
/// reuse check: [`ensure_default_worktree`] and the default-row transition
/// both call it, so creation and the transition never disagree on who holds
/// the default branch.
pub fn find_default_holder(
    snapshot: &RepositorySnapshot,
    default: &DefaultBranch,
    scope: &ManagedScope,
) -> DefaultHolder {
    let on_default = |record: &&WorktreeRecord| {
        !record.bare && record.branch.as_deref() == Some(default.local_ref.as_str())
    };
    if let Some(main) = snapshot.worktrees.first().filter(on_default) {
        return DefaultHolder::Main(main.clone());
    }
    let Some(linked) = snapshot.worktrees.iter().skip(1).find(on_default) else {
        return DefaultHolder::Vacant;
    };
    if let Some(held) = scope.held_elsewhere(&default.local_branch, &linked.path) {
        return DefaultHolder::Held(held);
    }
    if linked.locked || linked.prunable {
        return DefaultHolder::Unusable {
            record: linked.clone(),
            locked: linked.locked,
        };
    }
    DefaultHolder::Linked(linked.clone())
}

/// Reuse or create the exact verified default checkout without changing the main checkout.
///
/// Once `git worktree add` has succeeded, any later failure removes that
/// worktree again with plain `git worktree remove` before the error returns;
/// when that removal fails too, the error is
/// [`EnsureDefaultWorktreeError::Uncompensated`] naming the path, so no error
/// path leaves an unreported worktree behind.
///
/// A linked worktree on the default branch that another workspace manages is
/// refused, never reused: `scope` says which managed directories are not ours.
/// One of ours that Git records as locked or prunable is refused too, as
/// [`EnsureDefaultWorktreeError::HolderUnavailable`].
pub fn ensure_default_worktree(
    snapshot: &RepositorySnapshot,
    default: &DefaultBranch,
    managed_path: &Path,
    scope: &ManagedScope,
) -> std::result::Result<DefaultWorktreeOutcome, EnsureDefaultWorktreeError> {
    ensure_default_worktree_with_post_add_hook(snapshot, default, managed_path, scope, |_| Ok(()))
}

/// [`ensure_default_worktree`] with `after_add` run right after a successful
/// `git worktree add`, with the managed path. Its error is treated like a
/// verification failure. The test seam for compensation at the add boundary.
pub(crate) fn ensure_default_worktree_with_post_add_hook(
    snapshot: &RepositorySnapshot,
    default: &DefaultBranch,
    managed_path: &Path,
    scope: &ManagedScope,
    after_add: impl FnOnce(&Path) -> std::result::Result<(), EnsureDefaultWorktreeError>,
) -> std::result::Result<DefaultWorktreeOutcome, EnsureDefaultWorktreeError> {
    match find_default_holder(snapshot, default, scope) {
        DefaultHolder::Main(record) => return Ok(DefaultWorktreeOutcome::Main(record)),
        DefaultHolder::Linked(record) => {
            return Ok(DefaultWorktreeOutcome::ExistingLinked(record));
        }
        DefaultHolder::Unusable { record, locked } => {
            return Err(EnsureDefaultWorktreeError::HolderUnavailable {
                path: record.path,
                locked,
            });
        }
        DefaultHolder::Held(held) => {
            return Err(EnsureDefaultWorktreeError::HeldByOtherWorkspace(held));
        }
        DefaultHolder::Vacant => {}
    }
    if managed_path.exists() {
        return Err(EnsureDefaultWorktreeError::PathCollision(
            managed_path.to_path_buf(),
        ));
    }
    if let Some(parent) = managed_path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| {
            EnsureDefaultWorktreeError::CreateParent {
                path: parent.to_path_buf(),
                source,
            }
        })?;
    }

    let local_commit = format!("{}^{{commit}}", default.local_ref);
    let local = Command::new("git")
        .arg("-C")
        .arg(&snapshot.main_worktree)
        .args([
            OsStr::new("rev-parse"),
            OsStr::new("--verify"),
            OsStr::new("--quiet"),
            OsStr::new("--end-of-options"),
            OsStr::new(&local_commit),
        ])
        .output()
        .map_err(EnsureDefaultWorktreeError::CommandStart)?;
    let mut command = Command::new("git");
    command.arg("-C").arg(&snapshot.main_worktree);
    if local.status.success() {
        command
            .args([OsStr::new("worktree"), OsStr::new("add"), OsStr::new("--")])
            .arg(managed_path)
            .arg(&default.local_branch);
    } else if local.status.code() == Some(1) {
        // The remote target was already commit-verified by resolve_default_branch.
        let source = format!("{}/{}", default.remote, default.local_branch);
        command
            .args([
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("--track"),
                OsStr::new("-b"),
                OsStr::new(&default.local_branch),
                OsStr::new("--"),
            ])
            .arg(managed_path)
            .arg(source);
    } else {
        return Err(EnsureDefaultWorktreeError::GitCommand {
            status: local.status.code(),
            stderr: String::from_utf8_lossy(&local.stderr).trim().to_owned(),
        });
    }
    let output = command
        .output()
        .map_err(EnsureDefaultWorktreeError::CommandStart)?;
    if !output.status.success() {
        return Err(EnsureDefaultWorktreeError::GitCommand {
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    // Git add is the commit boundary (review 24-03 HIGH), as in
    // activate_branch_worktree: every later failure, discovery,
    // canonicalization or verification, removes the worktree just added with
    // plain `git worktree remove`, never forced and never deleting a branch,
    // before the error returns.
    let verified = (|| {
        after_add(managed_path)?;
        let fresh =
            discover_repository(managed_path).map_err(EnsureDefaultWorktreeError::Discovery)?;
        let canonical_managed = managed_path.canonicalize().map_err(|source| {
            EnsureDefaultWorktreeError::CreateParent {
                path: managed_path.to_path_buf(),
                source,
            }
        })?;
        if fresh.common_dir != snapshot.common_dir {
            return Err(EnsureDefaultWorktreeError::Verification(
                "repository common directory changed".into(),
            ));
        }
        if fresh.selected_worktree.path != canonical_managed {
            return Err(EnsureDefaultWorktreeError::Verification(
                "selected path does not match the managed allocation".into(),
            ));
        }
        if fresh.selected_worktree.branch.as_deref() != Some(default.local_ref.as_str()) {
            return Err(EnsureDefaultWorktreeError::Verification(format!(
                "expected branch {}, observed {:?}",
                default.local_ref, fresh.selected_worktree.branch
            )));
        }
        Ok(fresh)
    })();
    match verified {
        Ok(fresh) => Ok(DefaultWorktreeOutcome::CreatedManaged(
            fresh.selected_worktree,
        )),
        Err(error) => {
            if remove_added_worktree(&snapshot.main_worktree, managed_path).is_err() {
                return Err(EnsureDefaultWorktreeError::Uncompensated {
                    path: managed_path.to_path_buf(),
                    detail: error.to_string(),
                });
            }
            Err(error)
        }
    }
}

/// Git-verified classification of one literal local branch request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchActivation {
    New {
        name: String,
        full_ref: String,
    },
    ExistingLocal {
        name: String,
        full_ref: String,
        oid: String,
    },
    Occupied {
        name: String,
        full_ref: String,
        record: WorktreeRecord,
    },
}

/// Observable result of a verified non-force worktree activation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchActivationOutcome {
    CreatedManaged(WorktreeRecord),
    ActivatedManaged(WorktreeRecord),
    Reused(WorktreeRecord),
}

#[derive(Debug)]
pub enum BranchActivationError {
    InvalidLiteral {
        name: String,
        detail: String,
    },
    RemoteOnly {
        name: String,
        refs: Vec<String>,
    },
    DefaultUnavailable(DefaultBranchUnavailable),
    /// The verified default has no local branch, for example after an online
    /// correction names a branch this repository never checked out.
    DefaultLocalRefMissing {
        local_ref: String,
        remote_ref: String,
        local_branch: String,
    },
    /// The local default branch exists but does not point at a readable
    /// commit (a missing object or a non-commit), so creating it is refused by
    /// Git and only a forced reset repairs it.
    DefaultLocalRefUnverifiable {
        local_ref: String,
        remote_ref: String,
        local_branch: String,
    },
    PathCollision(PathBuf),
    /// The branch is checked out in a worktree another workspace manages. See
    /// [`ManagedScope`].
    HeldByOtherWorkspace(HeldBranch),
    PathInspection {
        path: PathBuf,
        source: std::io::Error,
    },
    CreateParent {
        path: PathBuf,
        source: std::io::Error,
    },
    CommandStart {
        operation: &'static str,
        source: std::io::Error,
    },
    GitCommand {
        operation: &'static str,
        status: Option<i32>,
        stderr: String,
    },
    Discovery(RepositoryDiscoveryError),
    Verification(String),
    PostAddCompensationFailed {
        repository: PathBuf,
        path: PathBuf,
        branch: String,
        created_branch: bool,
        verification: Box<BranchActivationError>,
        compensation: String,
    },
}

impl fmt::Display for BranchActivationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLiteral { name, detail } => {
                write!(f, "invalid literal branch {name:?}: {detail}")
            }
            Self::RemoteOnly { name, refs } => write!(
                f,
                "branch {name:?} exists only as remote refs ({}); create an explicit local branch first",
                refs.join(", ")
            ),
            Self::DefaultUnavailable(error) => write!(f, "resolve repository default: {error}"),
            Self::HeldByOtherWorkspace(held) => write!(f, "{held}"),
            Self::DefaultLocalRefMissing {
                remote_ref,
                local_branch,
                ..
            } => write!(
                f,
                "verified default local branch {local_branch} is missing; create it with `git branch --track {local_branch} {remote_ref}`, or with `git branch --no-track {local_branch} {remote_ref}` if Git cannot set up tracking for that ref, then retry"
            ),
            Self::DefaultLocalRefUnverifiable {
                remote_ref,
                local_branch,
                ..
            } => write!(
                f,
                "default local branch {local_branch} exists but does not point at a readable commit; when no worktree has it checked out, reset it to the remote default with `git branch -f --track {local_branch} {remote_ref}`, or with `git branch -f --no-track {local_branch} {remote_ref}` if Git cannot set up tracking for that ref, then retry"
            ),
            Self::PathCollision(path) => {
                write!(f, "managed branch path collision at {}", path.display())
            }
            Self::PathInspection { path, source } => {
                write!(f, "inspect managed branch path {}: {source}", path.display())
            }
            Self::CreateParent { path, source } => {
                write!(f, "create managed branch parent {}: {source}", path.display())
            }
            Self::CommandStart { operation, source } => {
                write!(f, "start Git {operation}: {source}")
            }
            Self::GitCommand {
                operation,
                status,
                stderr,
            } => write!(
                f,
                "Git {operation} failed (status {}): {stderr}",
                status.map_or_else(|| "signal".to_owned(), |code| code.to_string())
            ),
            Self::Discovery(error) => write!(f, "discover branch worktree: {error}"),
            Self::Verification(detail) => write!(f, "verify branch activation: {detail}"),
            Self::PostAddCompensationFailed {
                repository,
                path,
                branch,
                created_branch,
                verification,
                compensation,
            } => write!(
                f,
                "post-add activation verification failed for {branch} at {} in {} (created branch: {created_branch}): {verification}; compensation failed: {compensation}",
                path.display(),
                repository.display()
            ),
        }
    }
}

impl std::error::Error for BranchActivationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DefaultUnavailable(error) => Some(error),
            Self::PathInspection { source, .. }
            | Self::CreateParent { source, .. }
            | Self::CommandStart { source, .. } => Some(source),
            Self::Discovery(error) => Some(error),
            Self::PostAddCompensationFailed { verification, .. } => Some(verification),
            _ => None,
        }
    }
}

fn activation_command(
    repo: &Path,
    operation: &'static str,
    args: &[&OsStr],
) -> std::result::Result<Output, BranchActivationError> {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|source| BranchActivationError::CommandStart { operation, source })
}

fn new_branch_add_arguments(name: &str, path: &Path, start_ref: &str) -> Vec<OsString> {
    vec![
        OsString::from("worktree"),
        OsString::from("add"),
        OsString::from("-b"),
        OsString::from(name),
        OsString::from("--"),
        path.as_os_str().to_owned(),
        OsString::from(start_ref),
    ]
}

fn existing_branch_add_arguments(name: &str, path: &Path) -> Vec<OsString> {
    vec![
        OsString::from("worktree"),
        OsString::from("add"),
        OsString::from("--"),
        path.as_os_str().to_owned(),
        OsString::from(name),
    ]
}

fn candidate_inventory_path(path: &Path) -> std::result::Result<PathBuf, BranchActivationError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Err(BranchActivationError::PathCollision(path.to_path_buf())),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(BranchActivationError::PathInspection {
                path: path.to_path_buf(),
                source,
            });
        }
    }
    let parent = path.parent().ok_or_else(|| {
        BranchActivationError::Verification("managed branch path has no parent".into())
    })?;
    let name = path.file_name().ok_or_else(|| {
        BranchActivationError::Verification("managed branch path has no final component".into())
    })?;
    match parent.canonicalize() {
        Ok(parent) => Ok(parent.join(name)),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(source) => Err(BranchActivationError::PathInspection {
            path: parent.to_path_buf(),
            source,
        }),
    }
}

fn require_unoccupied_candidate(
    snapshot: &RepositorySnapshot,
    path: &Path,
) -> std::result::Result<(), BranchActivationError> {
    let candidate = candidate_inventory_path(path)?;
    if snapshot
        .worktrees
        .iter()
        .any(|record| record.path == candidate || record.path == path)
    {
        return Err(BranchActivationError::PathCollision(path.to_path_buf()));
    }
    Ok(())
}

fn activation_add_command(
    repo: &Path,
    operation: &'static str,
    args: &[OsString],
) -> std::result::Result<Output, BranchActivationError> {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|source| BranchActivationError::CommandStart { operation, source })
}

fn activation_oid(
    repo: &Path,
    reference: &str,
    operation: &'static str,
) -> std::result::Result<String, BranchActivationError> {
    let commit = format!("{reference}^{{commit}}");
    let output = activation_command(
        repo,
        operation,
        &[
            OsStr::new("rev-parse"),
            OsStr::new("--verify"),
            OsStr::new("--quiet"),
            OsStr::new("--end-of-options"),
            OsStr::new(&commit),
        ],
    )?;
    if !output.status.success() {
        return Err(BranchActivationError::GitCommand {
            operation,
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let oid = std::str::from_utf8(&output.stdout)
        .map_err(|error| BranchActivationError::Verification(error.to_string()))?
        .trim_end_matches(['\r', '\n']);
    if oid.is_empty() || oid.contains(['\r', '\n', '\0']) {
        return Err(BranchActivationError::Verification(format!(
            "Git {operation} returned malformed object id"
        )));
    }
    Ok(oid.to_owned())
}

/// Validate a branch as literal text and classify only its exact local ref.
pub fn classify_branch(
    snapshot: &RepositorySnapshot,
    literal: &str,
) -> std::result::Result<BranchActivation, BranchActivationError> {
    // `check-ref-format --branch` accepts lone `@` even though Git forbids it as
    // a ref name. Lifecycle state stores an exact refs/heads identity, so refuse
    // the one porcelain-only spelling before invoking any allocating behavior.
    if literal == "@" {
        return Err(BranchActivationError::InvalidLiteral {
            name: literal.to_owned(),
            detail: "lone @ is not a durable Git ref name".into(),
        });
    }
    let checked = activation_command(
        &snapshot.main_worktree,
        "check branch literal",
        &[
            OsStr::new("check-ref-format"),
            OsStr::new("--branch"),
            OsStr::new(literal),
        ],
    )?;
    if !checked.status.success() {
        return Err(BranchActivationError::InvalidLiteral {
            name: literal.to_owned(),
            detail: String::from_utf8_lossy(&checked.stderr).trim().to_owned(),
        });
    }
    let validated = std::str::from_utf8(&checked.stdout)
        .map_err(|error| BranchActivationError::InvalidLiteral {
            name: literal.to_owned(),
            detail: format!("non-UTF-8 validation output: {error}"),
        })?
        .trim_end_matches(['\r', '\n']);
    if validated != literal || validated.contains(['\r', '\n', '\0']) {
        return Err(BranchActivationError::InvalidLiteral {
            name: literal.to_owned(),
            detail: "Git expanded or altered the requested branch".into(),
        });
    }

    let full_ref = format!("refs/heads/{literal}");
    let local = activation_command(
        &snapshot.main_worktree,
        "find exact local branch",
        &[
            OsStr::new("show-ref"),
            OsStr::new("--verify"),
            OsStr::new("--quiet"),
            OsStr::new("--"),
            OsStr::new(&full_ref),
        ],
    )?;
    if local.status.success() {
        if let Some(record) = snapshot
            .worktrees
            .iter()
            .find(|record| record.branch.as_deref() == Some(full_ref.as_str()))
        {
            return Ok(BranchActivation::Occupied {
                name: literal.to_owned(),
                full_ref,
                record: record.clone(),
            });
        }
        let oid = activation_oid(
            &snapshot.main_worktree,
            &full_ref,
            "verify exact local branch commit",
        )?;
        return Ok(BranchActivation::ExistingLocal {
            name: literal.to_owned(),
            full_ref,
            oid,
        });
    }
    if local.status.code() != Some(1) {
        return Err(BranchActivationError::GitCommand {
            operation: "find exact local branch",
            status: local.status.code(),
            stderr: String::from_utf8_lossy(&local.stderr).trim().to_owned(),
        });
    }

    let remotes = activation_command(
        &snapshot.main_worktree,
        "find matching remote branches",
        &[
            OsStr::new("for-each-ref"),
            OsStr::new("--format=%(refname)"),
            OsStr::new("refs/remotes"),
        ],
    )?;
    if !remotes.status.success() {
        return Err(BranchActivationError::GitCommand {
            operation: "find matching remote branches",
            status: remotes.status.code(),
            stderr: String::from_utf8_lossy(&remotes.stderr).trim().to_owned(),
        });
    }
    let suffix = format!("/{literal}");
    let matching: Vec<String> = std::str::from_utf8(&remotes.stdout)
        .map_err(|error| BranchActivationError::Verification(error.to_string()))?
        .lines()
        .filter(|reference| {
            reference.starts_with("refs/remotes/")
                && reference.ends_with(&suffix)
                && !reference.ends_with("/HEAD")
        })
        .map(str::to_owned)
        .collect();
    if !matching.is_empty() {
        return Err(BranchActivationError::RemoteOnly {
            name: literal.to_owned(),
            refs: matching,
        });
    }
    Ok(BranchActivation::New {
        name: literal.to_owned(),
        full_ref,
    })
}

/// Why the default's local branch failed the commit check: absent, or
/// present (as for-each-ref lists it) without naming a readable commit. The
/// two need different repairs, and Git refuses to create a branch that exists.
fn unusable_default_local_ref(repo: &Path, default: &DefaultBranch) -> BranchActivationError {
    let local_ref = default.local_ref.clone();
    let remote_ref = default.remote_ref.clone();
    let local_branch = default.local_branch.clone();
    match exact_tracking_ref(repo, &default.local_ref) {
        Ok(TrackingRef::Missing) => BranchActivationError::DefaultLocalRefMissing {
            local_ref,
            remote_ref,
            local_branch,
        },
        Ok(TrackingRef::Present | TrackingRef::Symbolic) => {
            BranchActivationError::DefaultLocalRefUnverifiable {
                local_ref,
                remote_ref,
                local_branch,
            }
        }
        Err(error) => BranchActivationError::DefaultUnavailable(error),
    }
}

/// Rediscover, classify, and add or reuse one branch worktree without force or guessing.
pub fn activate_branch(
    repository_child: &Path,
    literal: &str,
    managed_path: &Path,
    scope: &ManagedScope,
) -> std::result::Result<BranchActivationOutcome, BranchActivationError> {
    activate_branch_with_post_add_hook(repository_child, literal, managed_path, scope, || {})
}

fn activate_branch_with_post_add_hook(
    repository_child: &Path,
    literal: &str,
    managed_path: &Path,
    scope: &ManagedScope,
    after_add: impl FnOnce(),
) -> std::result::Result<BranchActivationOutcome, BranchActivationError> {
    let snapshot =
        discover_repository(repository_child).map_err(BranchActivationError::Discovery)?;
    let activation = classify_branch(&snapshot, literal)?;
    if let BranchActivation::Occupied { name, record, .. } = activation {
        return reuse_occupied(scope, &name, record);
    }
    require_unoccupied_candidate(&snapshot, managed_path)?;
    if let Some(parent) = managed_path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| BranchActivationError::CreateParent {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    // Parent creation can expose a different canonical spelling, and another
    // process may have changed worktree topology since the request began. Use a
    // complete fresh inventory and exact branch classification at the last
    // decision point before Git's own non-force add safeguard.
    let fresh =
        discover_repository(&snapshot.main_worktree).map_err(BranchActivationError::Discovery)?;
    if fresh.common_dir != snapshot.common_dir {
        return Err(BranchActivationError::Verification(
            "repository identity changed before branch activation".into(),
        ));
    }
    let activation = classify_branch(&fresh, literal)?;
    if let BranchActivation::Occupied { name, record, .. } = activation {
        return reuse_occupied(scope, &name, record);
    }
    require_unoccupied_candidate(&fresh, managed_path)?;

    let (name, full_ref, expected_oid, created) = match activation {
        BranchActivation::New { name, full_ref } => {
            let default = resolve_default_branch(&fresh)
                .map_err(BranchActivationError::DefaultUnavailable)?;
            let expected_oid = activation_oid(
                &fresh.main_worktree,
                &default.local_ref,
                "verify default local branch commit",
            )
            .map_err(|error| match error {
                BranchActivationError::GitCommand {
                    status: Some(1), ..
                } => unusable_default_local_ref(&fresh.main_worktree, &default),
                other => other,
            })?;
            // Use the already captured commit, not the mutable default ref, so
            // a concurrent default-branch update cannot change the add base.
            let arguments = new_branch_add_arguments(&name, managed_path, &expected_oid);
            let output =
                activation_add_command(&fresh.main_worktree, "create branch worktree", &arguments)?;
            if !output.status.success() {
                return Err(BranchActivationError::GitCommand {
                    operation: "create branch worktree",
                    status: output.status.code(),
                    stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                });
            }
            (name, full_ref, expected_oid, true)
        }
        BranchActivation::ExistingLocal {
            name,
            full_ref,
            oid,
        } => {
            // Git 2.50 detaches when given refs/heads/<name> here. The exact full
            // ref was classified and commit-verified above; pass its literal short
            // branch spelling so the resulting worktree remains attached.
            let arguments = existing_branch_add_arguments(&name, managed_path);
            let output = activation_add_command(
                &fresh.main_worktree,
                "activate local branch worktree",
                &arguments,
            )?;
            if !output.status.success() {
                return Err(BranchActivationError::GitCommand {
                    operation: "activate local branch worktree",
                    status: output.status.code(),
                    stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                });
            }
            (name, full_ref, oid, false)
        }
        BranchActivation::Occupied { .. } => unreachable!("occupied returned above"),
    };
    after_add();

    // Git add is the commit boundary. Every subsequent failure compensates
    // through plain Git removal before the error escapes durable ownership.
    let verified = (|| {
        let fresh = discover_repository(managed_path).map_err(BranchActivationError::Discovery)?;
        let canonical =
            managed_path
                .canonicalize()
                .map_err(|source| BranchActivationError::CreateParent {
                    path: managed_path.to_path_buf(),
                    source,
                })?;
        if fresh.common_dir != snapshot.common_dir
            || fresh.selected_worktree.path != canonical
            || fresh.selected_worktree.branch.as_deref() != Some(full_ref.as_str())
        {
            return Err(BranchActivationError::Verification(format!(
                "expected {full_ref} at {}, observed {:?}",
                canonical.display(),
                fresh.selected_worktree
            )));
        }
        let observed_oid = activation_oid(&canonical, "HEAD", "verify activated branch commit")?;
        if observed_oid != expected_oid {
            return Err(BranchActivationError::Verification(format!(
                "branch {name} changed from {expected_oid} to {observed_oid}"
            )));
        }
        Ok((fresh, canonical))
    })();
    let (fresh, _) = match verified {
        Ok(verified) => verified,
        Err(error) => {
            if let Err(compensation) = remove_added_worktree(&snapshot.main_worktree, managed_path)
            {
                return Err(BranchActivationError::PostAddCompensationFailed {
                    repository: snapshot.main_worktree.clone(),
                    path: managed_path.to_path_buf(),
                    branch: name,
                    created_branch: created,
                    verification: Box::new(error),
                    compensation: compensation.to_string(),
                });
            }
            return Err(error);
        }
    };
    if created {
        Ok(BranchActivationOutcome::CreatedManaged(
            fresh.selected_worktree,
        ))
    } else {
        Ok(BranchActivationOutcome::ActivatedManaged(
            fresh.selected_worktree,
        ))
    }
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(anyhow!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

pub fn repo_root(path: &Path) -> Option<PathBuf> {
    git(path, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(PathBuf::from)
}

/// The real managed-worktree root, with no test redirect and no containment
/// check.
///
/// Ungated and public on purpose: the leak scanner is production code whose
/// entire job is to target the real root. Note the terminal fallback is `/tmp`
/// here and `"."` in [`crate::persist`]'s config resolver — the real-root
/// resolvers share a shape but not their tails, so they must not be collapsed
/// into one helper.
pub fn real_worktrees_base() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("baude")
        .join("worktrees")
}

/// The managed-worktree root a caller should allocate under: the thread's
/// redirect when a fixture holds one, otherwise the real root — which, inside a
/// test binary, must be contained by the fixture root or the test aborts.
///
/// There is deliberately no arming flag. Containment is a property of the
/// compiled binary rather than of execution history, so there is no window
/// before arming in which a test runs unguarded — the defect that left
/// `baude-core`'s own tests entirely unprotected.
pub(crate) fn worktrees_base() -> PathBuf {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(base) = crate::testing::worktrees_base_override() {
        return base.join("baude").join("worktrees");
    }
    let real = real_worktrees_base();
    #[cfg(any(test, feature = "test-support"))]
    crate::testing::assert_contained(&real, "managed worktree root");
    real
}

/// Deterministic workspace-local allocation for a durable primary checkout.
/// The opaque keys are scoped by the active workspace state file, so include
/// the workspace name to keep independent backends from sharing a path.
pub fn managed_default_worktree_path(repository_key: &str, checkout_key: u64) -> PathBuf {
    worktrees_base()
        .join(&crate::workspace::active().name)
        .join(format!("repository-{repository_key}"))
        .join(format!("primary-{checkout_key}"))
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '.' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// Stable workspace-local path for a durable managed branch checkout.
pub fn managed_branch_worktree_path(
    repository_key: &str,
    checkout_key: u64,
    branch: &str,
) -> PathBuf {
    let sanitized = sanitize(branch);
    let mut label = String::new();
    for character in sanitized.chars() {
        if label.len() + character.len_utf8() > 48 {
            break;
        }
        label.push(character);
    }
    if label.is_empty() {
        label.push_str("branch");
    }
    worktrees_base()
        .join(&crate::workspace::active().name)
        .join(format!("repository-{repository_key}"))
        .join(format!("{label}-{checkout_key}"))
}

/// Reuse the worktree that already has the branch checked out, unless another
/// workspace manages it.
fn reuse_occupied(
    scope: &ManagedScope,
    branch: &str,
    record: WorktreeRecord,
) -> std::result::Result<BranchActivationOutcome, BranchActivationError> {
    match scope.held_elsewhere(branch, &record.path) {
        Some(held) => Err(BranchActivationError::HeldByOtherWorkspace(held)),
        None => Ok(BranchActivationOutcome::Reused(record)),
    }
}

/// Which managed worktree directories belong to this workspace.
///
/// Git keeps one worktree inventory per repository, and every baude workspace
/// that adds the repository reads the same one, so a worktree another workspace
/// created under `<managed root>/<that workspace>/` shows up here too. It is
/// recorded in that workspace's state, and taking it into this one leaves a
/// row that goes missing as soon as the other workspace removes it (#127).
/// Git checks a branch out in at most one worktree, so a branch held there
/// cannot be checked out here either: callers refuse rather than adopt.
#[derive(Clone, Debug)]
pub struct ManagedScope {
    base: PathBuf,
    workspace: String,
}

impl ManagedScope {
    /// `base` is the managed root that holds one directory per workspace, and
    /// `workspace` names this workspace's directory under it.
    pub fn new(base: impl Into<PathBuf>, workspace: impl Into<String>) -> Self {
        Self {
            base: base.into(),
            workspace: workspace.into(),
        }
    }

    /// The scope of the active workspace under the managed root.
    pub fn active() -> Self {
        Self::new(worktrees_base(), crate::workspace::active().name.clone())
    }

    /// The other workspace whose managed directory holds `path`, if any. A
    /// path outside the managed root, or in this workspace's directory, is
    /// nobody else's. Both paths are compared as given and canonicalized,
    /// because Git reports canonical paths and the root may sit under a
    /// symlink such as macOS `/var`.
    pub fn foreign_workspace(&self, path: &Path) -> Option<String> {
        let bases = spellings(&self.base);
        for candidate in spellings(path) {
            for base in &bases {
                let Ok(rest) = candidate.strip_prefix(base) else {
                    continue;
                };
                return match rest.components().next() {
                    Some(Component::Normal(name)) if name != self.workspace.as_str() => {
                        Some(name.to_string_lossy().into_owned())
                    }
                    _ => None,
                };
            }
        }
        None
    }

    fn held_elsewhere(&self, branch: &str, path: &Path) -> Option<HeldBranch> {
        self.foreign_workspace(path).map(|workspace| HeldBranch {
            branch: branch.to_owned(),
            workspace,
            path: path.to_path_buf(),
        })
    }
}

fn spellings(path: &Path) -> Vec<PathBuf> {
    let mut spellings = vec![path.to_path_buf()];
    if let Ok(canonical) = path.canonicalize() {
        if canonical != path {
            spellings.push(canonical);
        }
    }
    spellings
}

/// A branch this workspace cannot check out because another workspace's
/// managed worktree has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldBranch {
    pub branch: String,
    pub workspace: String,
    pub path: PathBuf,
}

impl fmt::Display for HeldBranch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "branch {} is checked out in workspace {}'s worktree {}; Git checks a branch out in \
             only one worktree, so remove that worktree in workspace {} or check {} out in this \
             repository's main checkout first",
            self.branch,
            self.workspace,
            self.path.display(),
            self.workspace,
            self.branch
        )
    }
}

/// A repo named for cloning: where it lives and the URL to clone with.
pub struct CloneTarget {
    pub host: String,
    pub owner: String,
    pub repo: String,
    /// Canonical URL handed to `git clone` — scp-style ssh unless the input
    /// was an `http(s)://` URL, which keeps https.
    pub url: String,
}

/// Parse user input naming a repo to clone. Accepts scp-style ssh
/// (`git@github.com:owner/repo.git`), `ssh://`/`http(s)://` URLs (browser
/// URLs with trailing segments like `/tree/main` are tolerated), a
/// scheme-less `host/owner/repo`, or the `owner/repo` shorthand (assumes
/// github.com). Everything except pasted https keeps ssh, so unattended
/// pushes ride the usual ssh auth.
/// Resolve the configured `origin` into a browser-addressable repository target.
/// Admission/reconciliation calls this once per repository; callers treat missing,
/// malformed, or non-Git origins as unavailable rather than guessing.
pub fn origin_target(repo: &Path) -> Option<CloneTarget> {
    let output = git_bytes(
        repo,
        &[
            OsStr::new("remote"),
            OsStr::new("get-url"),
            OsStr::new("origin"),
        ],
        "read origin URL",
    )
    .ok()?;
    let raw = std::str::from_utf8(&output.stdout).ok()?.trim();
    parse_clone_target(raw)
}

pub fn parse_clone_target(input: &str) -> Option<CloneTarget> {
    let input = input.trim().split(['?', '#']).next()?.trim_end_matches('/');
    // Strip a trailing `.git` and reject empty/nested segments.
    let clean = |s: &str| {
        let s = s.strip_suffix(".git").unwrap_or(s);
        (!s.is_empty() && !s.contains('/')).then(|| s.to_string())
    };
    let ssh_url = |h: &str, o: &str, r: &str| format!("git@{h}:{o}/{r}.git");
    if let Some(rest) = input.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        let mut seg = path.split('/');
        let (owner, repo) = (clean(seg.next()?)?, clean(seg.next()?)?);
        return Some(CloneTarget {
            url: ssh_url(host, &owner, &repo),
            host: host.to_string(),
            owner,
            repo,
        });
    }
    if let Some((scheme, rest)) = input.split_once("://") {
        let rest = rest.split_once('@').map_or(rest, |(_, r)| r);
        let mut seg = rest.split('/');
        let host = seg.next()?.split(':').next()?.to_string();
        if host.is_empty() {
            return None;
        }
        let (owner, repo) = (clean(seg.next()?)?, clean(seg.next()?)?);
        let url = match scheme {
            "http" | "https" => format!("https://{host}/{owner}/{repo}.git"),
            _ => ssh_url(&host, &owner, &repo),
        };
        return Some(CloneTarget {
            host,
            owner,
            repo,
            url,
        });
    }
    let segs: Vec<&str> = input.split('/').collect();
    let (host, owner, repo) = match segs.as_slice() {
        [owner, repo] => ("github.com".to_string(), clean(owner)?, clean(repo)?),
        [host, owner, repo, ..] if host.contains('.') => {
            (host.to_string(), clean(owner)?, clean(repo)?)
        }
        _ => return None,
    };
    Some(CloneTarget {
        url: ssh_url(&host, &owner, &repo),
        host,
        owner,
        repo,
    })
}

/// Clone `url` into `dest`, creating parent directories. Blocking — callers
/// run it off the UI thread.
pub fn clone_repo(url: &str, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let out = Command::new("git")
        .args(["clone", "--", url])
        .arg(dest)
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "git clone: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// A conclusive reason why a linked worktree cannot be removed safely.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RemovalBlocker {
    NotManaged,
    MainWorktree,
    NotLinked,
    Detached,
    Locked,
    Prunable,
    IdentityChanged,
    PathChanged,
    BranchChanged,
    StagedAdd { path: Vec<u8> },
    StagedDelete { path: Vec<u8> },
    StagedRename { path: Vec<u8> },
    StagedModification { path: Vec<u8> },
    UnstagedModification { path: Vec<u8> },
    UnstagedDelete { path: Vec<u8> },
    Conflict { path: Vec<u8> },
    Untracked { path: Vec<u8> },
    Ignored { path: Vec<u8> },
    SubmoduleChange { path: Vec<u8> },
    SubmodulePresent { path: Vec<u8>, status: u8 },
}

/// Git facts captured only after every removal inspection succeeds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedRemovalTarget {
    path: PathBuf,
    common_dir: PathBuf,
    main_worktree: PathBuf,
    branch_ref: String,
    branch_oid: String,
}

impl VerifiedRemovalTarget {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    pub fn main_worktree(&self) -> &Path {
        &self.main_worktree
    }

    pub fn branch_ref(&self) -> &str {
        &self.branch_ref
    }

    pub fn branch_oid(&self) -> &str {
        &self.branch_oid
    }
}

/// Removal is either conclusively blocked or carries an opaque verified target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RemovalSafety {
    Safe(VerifiedRemovalTarget),
    Blocked(Vec<RemovalBlocker>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedRemoval {
    removed_path: PathBuf,
    branch_ref: String,
    branch_oid: String,
}

impl VerifiedRemoval {
    pub fn removed_path(&self) -> &Path {
        &self.removed_path
    }

    pub fn branch_ref(&self) -> &str {
        &self.branch_ref
    }

    pub fn branch_oid(&self) -> &str {
        &self.branch_oid
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RemovalPostconditionFailure {
    RepositoryUnavailable(String),
    ParentIdentityChanged,
    InventoryStillPresent(PathBuf),
    PathPresent(PathBuf),
    PathInspection { path: PathBuf, detail: String },
    BranchUnavailable(String),
    BranchChanged { expected: String, observed: String },
}

#[derive(Debug)]
pub enum RemoveVerifiedError {
    CommandStart(std::io::Error),
    GitRefused { status: Option<i32>, stderr: String },
    Postcondition(RemovalPostconditionFailure),
}

impl fmt::Display for RemoveVerifiedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommandStart(error) => write!(f, "start Git worktree removal: {error}"),
            Self::GitRefused { status, stderr } => write!(
                f,
                "plain Git worktree removal refused (status {}): {stderr}",
                status.map_or_else(|| "signal".to_owned(), |code| code.to_string())
            ),
            Self::Postcondition(failure) => {
                write!(f, "worktree removal postcondition failed: {failure:?}")
            }
        }
    }
}

impl std::error::Error for RemoveVerifiedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CommandStart(error) => Some(error),
            _ => None,
        }
    }
}

/// External inspection failed, so removal authorization cannot be issued.
#[derive(Debug)]
pub enum InspectionError {
    CommandStart {
        operation: &'static str,
        source: std::io::Error,
    },
    GitCommand {
        operation: &'static str,
        status: Option<i32>,
        stderr: String,
    },
    MalformedStatus(String),
    MalformedSubmoduleStatus(String),
    Topology(RepositoryDiscoveryError),
    Canonicalize {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl fmt::Display for InspectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommandStart { operation, source } => {
                write!(f, "start Git {operation}: {source}")
            }
            Self::GitCommand {
                operation,
                status,
                stderr,
            } => write!(
                f,
                "Git {operation} failed (status {}): {stderr}",
                status.map_or_else(|| "signal".to_owned(), |code| code.to_string())
            ),
            Self::MalformedStatus(reason) => write!(f, "malformed Git status: {reason}"),
            Self::MalformedSubmoduleStatus(reason) => {
                write!(f, "malformed Git submodule status: {reason}")
            }
            Self::Topology(error) => write!(f, "inspect worktree topology: {error}"),
            Self::Canonicalize { path, source } => {
                write!(
                    f,
                    "canonicalize removal target {}: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for InspectionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CommandStart { source, .. } | Self::Canonicalize { source, .. } => Some(source),
            Self::Topology(error) => Some(error),
            _ => None,
        }
    }
}

fn removal_status_arguments() -> [&'static OsStr; 7] {
    [
        OsStr::new("--no-optional-locks"),
        OsStr::new("status"),
        OsStr::new("--porcelain=v2"),
        OsStr::new("-z"),
        OsStr::new("--untracked-files=all"),
        OsStr::new("--ignore-submodules=none"),
        OsStr::new("--ignored=matching"),
    ]
}

fn valid_xy(xy: &[u8]) -> bool {
    xy.len() == 2 && xy.iter().all(|byte| b".MADRCUT".contains(byte))
}

fn valid_submodule_field(field: &[u8]) -> bool {
    field == b"N..."
        || (field.len() == 4
            && field[0] == b'S'
            && b".C".contains(&field[1])
            && b".M".contains(&field[2])
            && b".U".contains(&field[3]))
}

fn valid_mode(field: &[u8]) -> bool {
    field.len() == 6 && field.iter().all(|byte| b"01234567".contains(byte))
}

fn valid_oid(field: &[u8]) -> bool {
    !field.is_empty() && field.iter().all(u8::is_ascii_hexdigit)
}

fn malformed_status(reason: impl Into<String>) -> InspectionError {
    InspectionError::MalformedStatus(reason.into())
}

fn tracked_blockers(
    xy: &[u8],
    submodule: &[u8],
    path: &[u8],
) -> std::result::Result<Vec<RemovalBlocker>, InspectionError> {
    if !valid_xy(xy) {
        return Err(malformed_status("invalid XY field"));
    }
    if !valid_submodule_field(submodule) {
        return Err(malformed_status("invalid submodule field"));
    }
    if path.is_empty() {
        return Err(malformed_status("tracked record has an empty path"));
    }

    let path = path.to_vec();
    let mut blockers = Vec::new();
    match xy[0] {
        b'.' => {}
        b'A' => blockers.push(RemovalBlocker::StagedAdd { path: path.clone() }),
        b'D' => blockers.push(RemovalBlocker::StagedDelete { path: path.clone() }),
        b'R' => blockers.push(RemovalBlocker::StagedRename { path: path.clone() }),
        b'U' => blockers.push(RemovalBlocker::Conflict { path: path.clone() }),
        b'M' | b'C' | b'T' => {
            blockers.push(RemovalBlocker::StagedModification { path: path.clone() })
        }
        _ => return Err(malformed_status("unsupported index status")),
    }
    match xy[1] {
        b'.' => {}
        b'D' => blockers.push(RemovalBlocker::UnstagedDelete { path: path.clone() }),
        b'M' | b'T' => blockers.push(RemovalBlocker::UnstagedModification { path: path.clone() }),
        b'A' | b'R' | b'C' | b'U' => blockers.push(RemovalBlocker::Conflict { path: path.clone() }),
        _ => return Err(malformed_status("unsupported worktree status")),
    }
    if submodule != b"N..." {
        blockers.push(RemovalBlocker::SubmoduleChange { path });
    }
    if blockers.is_empty() {
        return Err(malformed_status("tracked record reports no change"));
    }
    Ok(blockers)
}

fn parse_removal_status(bytes: &[u8]) -> std::result::Result<Vec<RemovalBlocker>, InspectionError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.ends_with(b"\0") {
        return Err(malformed_status("output is not NUL terminated"));
    }

    let fields: Vec<&[u8]> = bytes[..bytes.len() - 1].split(|byte| *byte == 0).collect();
    let mut blockers = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let record = fields[index];
        if record.is_empty() {
            return Err(malformed_status("empty status record"));
        }
        if let Some(path) = record.strip_prefix(b"? ") {
            if path.is_empty() {
                return Err(malformed_status("untracked record has an empty path"));
            }
            blockers.push(RemovalBlocker::Untracked {
                path: path.to_vec(),
            });
        } else if let Some(path) = record.strip_prefix(b"! ") {
            if path.is_empty() {
                return Err(malformed_status("ignored record has an empty path"));
            }
            blockers.push(RemovalBlocker::Ignored {
                path: path.to_vec(),
            });
        } else if record.starts_with(b"1 ") {
            let parts: Vec<_> = record.splitn(9, |byte| *byte == b' ').collect();
            if parts.len() != 9
                || parts[0] != b"1"
                || !parts[3..=5].iter().all(|field| valid_mode(field))
                || !parts[6..=7].iter().all(|field| valid_oid(field))
            {
                return Err(malformed_status("invalid ordinary tracked record"));
            }
            blockers.extend(tracked_blockers(parts[1], parts[2], parts[8])?);
        } else if record.starts_with(b"2 ") {
            let parts: Vec<_> = record.splitn(10, |byte| *byte == b' ').collect();
            if parts.len() != 10
                || parts[0] != b"2"
                || !parts[3..=5].iter().all(|field| valid_mode(field))
                || !parts[6..=7].iter().all(|field| valid_oid(field))
                || parts[8].len() < 2
                || !b"RC".contains(&parts[8][0])
                || !parts[8][1..].iter().all(u8::is_ascii_digit)
            {
                return Err(malformed_status("invalid renamed or copied record"));
            }
            index += 1;
            if index >= fields.len() || fields[index].is_empty() {
                return Err(malformed_status("renamed record has no original path"));
            }
            blockers.extend(tracked_blockers(parts[1], parts[2], parts[9])?);
        } else if record.starts_with(b"u ") {
            let parts: Vec<_> = record.splitn(11, |byte| *byte == b' ').collect();
            if parts.len() != 11
                || parts[0] != b"u"
                || !valid_xy(parts[1])
                || !valid_submodule_field(parts[2])
                || !parts[3..=6].iter().all(|field| valid_mode(field))
                || !parts[7..=9].iter().all(|field| valid_oid(field))
                || parts[10].is_empty()
            {
                return Err(malformed_status("invalid unmerged record"));
            }
            blockers.push(RemovalBlocker::Conflict {
                path: parts[10].to_vec(),
            });
            if parts[2] != b"N..." {
                blockers.push(RemovalBlocker::SubmoduleChange {
                    path: parts[10].to_vec(),
                });
            }
        } else {
            return Err(malformed_status("unknown status record kind"));
        }
        index += 1;
    }
    Ok(blockers)
}

fn inspect_removal_status_with_program(
    worktree: &Path,
    program: &OsStr,
) -> std::result::Result<Vec<RemovalBlocker>, InspectionError> {
    let arguments = removal_status_arguments();
    let output = Command::new(program)
        .arg(arguments[0])
        .arg("-C")
        .arg(worktree)
        .args(&arguments[1..])
        .output()
        .map_err(|source| InspectionError::CommandStart {
            operation: "removal status inspection",
            source,
        })?;
    if !output.status.success() {
        return Err(InspectionError::GitCommand {
            operation: "removal status inspection",
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    parse_removal_status(&output.stdout)
}

/// A pure-content predicate for one baude-seeded file.
type SeedPredicate = fn(&serde_json::Value) -> bool;

/// The checkout-relative files baude itself seeds at session spawn, paired
/// with the predicate proving on-disk content is still PURELY that seed.
/// Only these exact paths are ever eligible for removal-preflight exemption;
/// a user-modified seed fails its predicate and keeps blocking.
const SEED_ARTIFACTS: [(&str, SeedPredicate); 2] = [
    (
        ".claude/settings.local.json",
        crate::hook::is_pure_seed_settings,
    ),
    (".mcp.json", crate::permission::is_pure_seed_mcp),
];

/// True iff `relative` names a baude-seeded file whose current content is
/// purely baude's own seed. Reads the file fresh on every call so preflight
/// and deletion each judge the content in front of them, never a cached view.
fn is_pure_seed_artifact(worktree: &Path, relative: &[u8]) -> bool {
    SEED_ARTIFACTS.iter().any(|(path, is_pure)| {
        relative == path.as_bytes()
            && std::fs::read_to_string(worktree.join(path))
                .ok()
                .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
                .is_some_and(|value| is_pure(&value))
    })
}

/// Delete baude's own seed artifacts (and a then-empty `.claude` dir) so the
/// plain non-force `git worktree remove` below sees a clean tree. Each file
/// is re-proven pure immediately before deletion; anything else — a user-
/// modified seed, an unreadable file, a failed delete — is left in place for
/// Git's own refusal to fail closed on.
fn remove_seed_artifacts(worktree: &Path) {
    for (relative, _) in SEED_ARTIFACTS {
        if is_pure_seed_artifact(worktree, relative.as_bytes()) {
            let _ = std::fs::remove_file(worktree.join(relative));
        }
    }
    // Only ever an empty directory: remove_dir refuses non-empty ones.
    let _ = std::fs::remove_dir(worktree.join(".claude"));
}

fn inspect_removal_status(
    worktree: &Path,
) -> std::result::Result<Vec<RemovalBlocker>, InspectionError> {
    let blockers = inspect_removal_status_with_program(worktree, OsStr::new("git"))?;
    // Baude's own spawn-time seeds are not user work: an untracked or ignored
    // report for one of them stops blocking while its content is provably the
    // pure seed. Every other status record keeps its fail-closed authority.
    Ok(blockers
        .into_iter()
        .filter(|blocker| match blocker {
            RemovalBlocker::Untracked { path } | RemovalBlocker::Ignored { path } => {
                !is_pure_seed_artifact(worktree, path)
            }
            _ => true,
        })
        .collect())
}

fn parse_submodule_status(
    bytes: &[u8],
) -> std::result::Result<Vec<RemovalBlocker>, InspectionError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.ends_with(b"\n") {
        return Err(InspectionError::MalformedSubmoduleStatus(
            "output is not newline terminated".into(),
        ));
    }

    let mut blockers = Vec::new();
    for row in bytes[..bytes.len() - 1].split(|byte| *byte == b'\n') {
        if row.len() < 43 || !b" -+U".contains(&row[0]) {
            return Err(InspectionError::MalformedSubmoduleStatus(
                "invalid row prefix".into(),
            ));
        }
        let oid_end = row[1..]
            .iter()
            .position(|byte| *byte == b' ')
            .map(|position| position + 1)
            .ok_or_else(|| {
                InspectionError::MalformedSubmoduleStatus("row has no path separator".into())
            })?;
        let oid = &row[1..oid_end];
        if !matches!(oid.len(), 40 | 64) || !oid.iter().all(u8::is_ascii_hexdigit) {
            return Err(InspectionError::MalformedSubmoduleStatus(
                "row has an invalid object ID".into(),
            ));
        }
        let remainder = &row[oid_end + 1..];
        if remainder.is_empty() {
            return Err(InspectionError::MalformedSubmoduleStatus(
                "row has an empty path".into(),
            ));
        }
        let path_end = remainder
            .windows(2)
            .rposition(|window| window == b" (")
            .unwrap_or(remainder.len());
        let path = &remainder[..path_end];
        if path.is_empty() {
            return Err(InspectionError::MalformedSubmoduleStatus(
                "row has an empty path".into(),
            ));
        }
        blockers.push(RemovalBlocker::SubmodulePresent {
            path: path.to_vec(),
            status: row[0],
        });
    }
    Ok(blockers)
}

fn inspect_submodules_with_program(
    worktree: &Path,
    program: &OsStr,
) -> std::result::Result<Vec<RemovalBlocker>, InspectionError> {
    let output = Command::new(program)
        .arg("-C")
        .arg(worktree)
        .args(["submodule", "status", "--recursive"])
        .output()
        .map_err(|source| InspectionError::CommandStart {
            operation: "recursive submodule inspection",
            source,
        })?;
    if !output.status.success() {
        return Err(InspectionError::GitCommand {
            operation: "recursive submodule inspection",
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    parse_submodule_status(&output.stdout)
}

fn inspect_submodules(
    worktree: &Path,
) -> std::result::Result<Vec<RemovalBlocker>, InspectionError> {
    inspect_submodules_with_program(worktree, OsStr::new("git"))
}

fn removal_oid(worktree: &Path, revision: &OsStr) -> std::result::Result<String, InspectionError> {
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(worktree)
        .args([OsStr::new("rev-parse"), OsStr::new("--verify")])
        .arg(revision)
        .output()
        .map_err(|source| InspectionError::CommandStart {
            operation: "removal branch OID inspection",
            source,
        })?;
    if !output.status.success() {
        return Err(InspectionError::GitCommand {
            operation: "removal branch OID inspection",
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let oid = std::str::from_utf8(&output.stdout)
        .map_err(|_| InspectionError::MalformedStatus("branch OID is not UTF-8".into()))?
        .trim_end_matches(['\r', '\n']);
    if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(InspectionError::MalformedStatus(
            "branch OID is not a full object ID".into(),
        ));
    }
    Ok(oid.to_owned())
}

fn topology_blockers(
    expected_common_dir: &Path,
    expected_path: &Path,
    expected_branch: Option<&str>,
    managed_by_baude: bool,
    snapshot: &RepositorySnapshot,
) -> Vec<RemovalBlocker> {
    let mut blockers = Vec::new();
    if !managed_by_baude {
        blockers.push(RemovalBlocker::NotManaged);
    }
    if snapshot.common_dir != expected_common_dir {
        blockers.push(RemovalBlocker::IdentityChanged);
    }
    if snapshot.selected_worktree.path != expected_path {
        blockers.push(RemovalBlocker::PathChanged);
    }
    if snapshot.selected_worktree.path == snapshot.main_worktree {
        blockers.push(RemovalBlocker::MainWorktree);
    }
    if snapshot.selected_worktree.bare {
        blockers.push(RemovalBlocker::NotLinked);
    }
    if snapshot.selected_worktree.detached {
        blockers.push(RemovalBlocker::Detached);
    }
    if snapshot.selected_worktree.branch.as_deref() != expected_branch {
        blockers.push(RemovalBlocker::BranchChanged);
    }
    if snapshot.selected_worktree.locked {
        blockers.push(RemovalBlocker::Locked);
    }
    if snapshot.selected_worktree.prunable {
        blockers.push(RemovalBlocker::Prunable);
    }
    blockers
}

/// Prove persisted ownership against fresh topology, status, and submodule facts.
/// No caller can construct a verified removal target directly.
pub fn inspect_removal(
    expected_common_dir: &Path,
    checkout: &SavedCheckout,
) -> std::result::Result<RemovalSafety, InspectionError> {
    let persisted_path = checkout.observed_path.to_path_buf();
    let expected_path =
        persisted_path
            .canonicalize()
            .map_err(|source| InspectionError::Canonicalize {
                path: persisted_path,
                source,
            })?;
    let first = discover_repository(&expected_path).map_err(InspectionError::Topology)?;
    let mut blockers = topology_blockers(
        expected_common_dir,
        &expected_path,
        checkout.observed_branch.as_deref(),
        checkout.managed_by_baude,
        &first,
    );
    if !blockers.is_empty() {
        return Ok(RemovalSafety::Blocked(blockers));
    }

    blockers.extend(inspect_removal_status(&expected_path)?);
    blockers.extend(inspect_submodules(&expected_path)?);
    if !blockers.is_empty() {
        return Ok(RemovalSafety::Blocked(blockers));
    }

    let branch_ref = checkout
        .observed_branch
        .as_deref()
        .ok_or_else(|| InspectionError::MalformedStatus("managed target has no branch".into()))?;
    let revision = OsString::from(format!("{branch_ref}^{{commit}}"));
    let branch_oid = removal_oid(&expected_path, &revision)?;
    let head_oid = removal_oid(&expected_path, OsStr::new("HEAD"))?;
    if branch_oid != head_oid {
        return Ok(RemovalSafety::Blocked(vec![RemovalBlocker::BranchChanged]));
    }

    let final_snapshot = discover_repository(&expected_path).map_err(InspectionError::Topology)?;
    blockers.extend(topology_blockers(
        expected_common_dir,
        &expected_path,
        Some(branch_ref),
        true,
        &final_snapshot,
    ));
    if !blockers.is_empty() || first != final_snapshot {
        if blockers.is_empty() {
            blockers.push(RemovalBlocker::PathChanged);
        }
        return Ok(RemovalSafety::Blocked(blockers));
    }

    Ok(RemovalSafety::Safe(VerifiedRemovalTarget {
        path: expected_path,
        common_dir: final_snapshot.common_dir,
        main_worktree: final_snapshot.main_worktree,
        branch_ref: branch_ref.to_owned(),
        branch_oid,
    }))
}

fn verified_remove_arguments() -> [&'static OsStr; 3] {
    [
        OsStr::new("worktree"),
        OsStr::new("remove"),
        OsStr::new("--"),
    ]
}

fn verify_removal_postconditions(
    target: &VerifiedRemovalTarget,
) -> std::result::Result<VerifiedRemoval, RemoveVerifiedError> {
    let fresh = discover_repository(&target.main_worktree).map_err(|error| {
        RemoveVerifiedError::Postcondition(RemovalPostconditionFailure::RepositoryUnavailable(
            error.to_string(),
        ))
    })?;
    if fresh.common_dir != target.common_dir || fresh.main_worktree != target.main_worktree {
        return Err(RemoveVerifiedError::Postcondition(
            RemovalPostconditionFailure::ParentIdentityChanged,
        ));
    }
    if fresh
        .worktrees
        .iter()
        .any(|record| record.path == target.path)
    {
        return Err(RemoveVerifiedError::Postcondition(
            RemovalPostconditionFailure::InventoryStillPresent(target.path.clone()),
        ));
    }
    match std::fs::symlink_metadata(&target.path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(RemoveVerifiedError::Postcondition(
                RemovalPostconditionFailure::PathPresent(target.path.clone()),
            ));
        }
        Err(error) => {
            return Err(RemoveVerifiedError::Postcondition(
                RemovalPostconditionFailure::PathInspection {
                    path: target.path.clone(),
                    detail: error.to_string(),
                },
            ));
        }
    }
    let revision = OsString::from(format!("{}^{{commit}}", target.branch_ref));
    let observed = removal_oid(&target.main_worktree, &revision).map_err(|error| {
        RemoveVerifiedError::Postcondition(RemovalPostconditionFailure::BranchUnavailable(
            error.to_string(),
        ))
    })?;
    if observed != target.branch_oid {
        return Err(RemoveVerifiedError::Postcondition(
            RemovalPostconditionFailure::BranchChanged {
                expected: target.branch_oid.clone(),
                observed,
            },
        ));
    }
    Ok(VerifiedRemoval {
        removed_path: target.path.clone(),
        branch_ref: target.branch_ref.clone(),
        branch_oid: target.branch_oid.clone(),
    })
}

fn remove_verified_worktree_with_post_remove_hook(
    target: &VerifiedRemovalTarget,
    after_remove: impl FnOnce(),
) -> std::result::Result<VerifiedRemoval, RemoveVerifiedError> {
    // Preflight exempted pure seed artifacts, but plain `git worktree remove`
    // still refuses any untracked file — clear baude's own seeds first so the
    // non-force removal below stays the fail-closed authority for the rest.
    remove_seed_artifacts(&target.path);
    let arguments = verified_remove_arguments();
    let output = run_worktree_command(
        &target.main_worktree,
        arguments.into_iter().chain([target.path.as_os_str()]),
    )
    .map_err(RemoveVerifiedError::CommandStart)?;
    if !output.status.success() {
        return Err(RemoveVerifiedError::GitRefused {
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    after_remove();
    verify_removal_postconditions(target)
}

/// Invoke plain, non-force Git removal for a target produced by `inspect_removal`,
/// then prove the exact path/inventory record disappeared while its parent and
/// unchanged local branch remain.
pub fn remove_verified_worktree(
    target: &VerifiedRemovalTarget,
) -> std::result::Result<VerifiedRemoval, RemoveVerifiedError> {
    remove_verified_worktree_with_post_remove_hook(target, || {})
}

/// How a forced managed-worktree removal reached its postcondition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForcedRemovalMethod {
    /// `git worktree remove --force --force` succeeded.
    GitRemove,
    /// Git refused or the directory was already gone; the directory was
    /// deleted directly and the administrative entry removed per entry. No
    /// repository-wide `git worktree prune` ever runs: other registered
    /// worktrees whose directories are temporarily absent keep their entries.
    DeleteFallback,
    /// Nothing was registered and nothing was on disk: no command ran and
    /// nothing was deleted.
    AlreadyAbsent,
}

/// A proven forced removal: the canonical path is gone from disk and from the
/// inventory. `deleted_directory` is whether a directory existed at the path
/// when the call began and was deleted by it, so the caller's report can
/// tell a deletion from a path that was already gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForcedRemoval {
    pub path: PathBuf,
    pub method: ForcedRemovalMethod,
    pub deleted_directory: bool,
}

/// Typed refusals and failures of [`remove_managed_worktree_forced`]. Every
/// arm except `Fallback` and `Postcondition` is raised before anything on
/// disk or in Git has changed.
#[derive(Debug)]
pub enum ForcedRemovalError {
    OutsideManagedRoot {
        path: PathBuf,
        managed_root: PathBuf,
    },
    Symlink {
        path: PathBuf,
    },
    IdentityMismatch {
        path: PathBuf,
        expected_common_dir: PathBuf,
        observed_common_dir: PathBuf,
    },
    MainWorktree {
        path: PathBuf,
    },
    NotRegistered {
        path: PathBuf,
    },
    ForeignRepository {
        path: PathBuf,
        observed_common_dir: PathBuf,
    },
    CommandStart(std::io::Error),
    Fallback {
        path: PathBuf,
        git_stderr: String,
        error: std::io::Error,
    },
    Uninspectable {
        path: PathBuf,
        detail: String,
    },
    Marker {
        path: PathBuf,
        error: std::io::Error,
    },
    Postcondition {
        path: PathBuf,
        detail: String,
    },
}

impl fmt::Display for ForcedRemovalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideManagedRoot { path, managed_root } => write!(
                f,
                "refusing forced removal of {} outside the managed worktree root {}",
                path.display(),
                managed_root.display()
            ),
            Self::Symlink { path } => write!(
                f,
                "refusing forced removal of {}: path is a symlink",
                path.display()
            ),
            Self::IdentityMismatch {
                path,
                expected_common_dir,
                observed_common_dir,
            } => write!(
                f,
                "refusing forced removal of {}: repository identity changed from {} to {}",
                path.display(),
                expected_common_dir.display(),
                observed_common_dir.display()
            ),
            Self::MainWorktree { path } => write!(
                f,
                "refusing forced removal of {}: it is the main worktree",
                path.display()
            ),
            Self::NotRegistered { path } => write!(
                f,
                "refusing forced removal of {}: not a registered linked worktree",
                path.display()
            ),
            Self::ForeignRepository {
                path,
                observed_common_dir,
            } => write!(
                f,
                "refusing forced removal of {}: directory holds another repository at {}",
                path.display(),
                observed_common_dir.display()
            ),
            Self::CommandStart(error) => write!(f, "start Git worktree command: {error}"),
            Self::Fallback {
                path,
                git_stderr,
                error,
            } => write!(
                f,
                "forced removal of {} failed after Git refused ({git_stderr}): {error}",
                path.display()
            ),
            Self::Uninspectable { path, detail } => write!(
                f,
                "refusing forced removal of {}: git identity could not be inspected: {detail}",
                path.display()
            ),
            Self::Marker { path, error } => write!(
                f,
                "forced removal of {} aborted: removal marker: {error}",
                path.display()
            ),
            Self::Postcondition { path, detail } => write!(
                f,
                "forced removal postcondition failed for {}: {detail}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ForcedRemovalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CommandStart(error) => Some(error),
            Self::Fallback { error, .. } | Self::Marker { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// The single source of the forced removal argument vector. The second
/// `--force` is the locked-worktree decision (RESEARCH Open Question 1): a
/// lock inside baude's own root does not outrank an explicit user removal.
/// `--` precedes the path so a stored path beginning with `-` is never read as
/// an option. No branch verb ever appears here.
fn forced_remove_arguments() -> [&'static OsStr; 5] {
    [
        OsStr::new("worktree"),
        OsStr::new("remove"),
        OsStr::new("--force"),
        OsStr::new("--force"),
        OsStr::new("--"),
    ]
}

/// Canonicalize a path that may no longer exist: a symlink at the path itself
/// or at the nearest existing ancestor is refused before anything resolves,
/// a missing path canonicalizes its nearest existing ancestor and re-joins the
/// remainder (which must be plain components, so a `..` after a missing
/// ancestor cannot escape the managed root), and any other inspection failure
/// is `Uninspectable`. One helper serves the root, the target and the gitdir.
fn canonicalize_through_missing(path: &Path) -> std::result::Result<PathBuf, ForcedRemovalError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(ForcedRemovalError::Symlink {
                path: path.to_path_buf(),
            });
        }
        Ok(_) => {
            return path
                .canonicalize()
                .map_err(|error| ForcedRemovalError::Uninspectable {
                    path: path.to_path_buf(),
                    detail: error.to_string(),
                });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(ForcedRemovalError::Uninspectable {
                path: path.to_path_buf(),
                detail: error.to_string(),
            });
        }
    }
    for ancestor in path.ancestors().skip(1) {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(ForcedRemovalError::Symlink {
                    path: ancestor.to_path_buf(),
                });
            }
            Ok(_) => {
                let canonical =
                    ancestor
                        .canonicalize()
                        .map_err(|error| ForcedRemovalError::Uninspectable {
                            path: path.to_path_buf(),
                            detail: error.to_string(),
                        })?;
                let remainder = path
                    .strip_prefix(ancestor)
                    .expect("ancestor is a prefix of its path");
                if remainder
                    .components()
                    .any(|component| !matches!(component, std::path::Component::Normal(_)))
                {
                    return Err(ForcedRemovalError::OutsideManagedRoot {
                        path: path.to_path_buf(),
                        managed_root: worktrees_base(),
                    });
                }
                return Ok(canonical.join(remainder));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ForcedRemovalError::Uninspectable {
                    path: path.to_path_buf(),
                    detail: error.to_string(),
                });
            }
        }
    }
    Err(ForcedRemovalError::Uninspectable {
        path: path.to_path_buf(),
        detail: String::from("no existing ancestor"),
    })
}

/// Resolve the managed root itself. Unlike a target, the root may be a
/// symlink: relocating `$XDG_DATA_HOME/baude/worktrees` to another disk is
/// routine, creation and discovery follow the link, and the containment
/// check below compares both sides after they resolve, so refusing the link
/// would protect nothing. A missing root resolves through its nearest
/// existing ancestor like any other path.
fn resolve_managed_root(root: &Path) -> std::result::Result<PathBuf, ForcedRemovalError> {
    match std::fs::symlink_metadata(root) {
        Ok(_) => root
            .canonicalize()
            .map_err(|error| ForcedRemovalError::Uninspectable {
                path: root.to_path_buf(),
                detail: error.to_string(),
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            canonicalize_through_missing(root)
        }
        Err(error) => Err(ForcedRemovalError::Uninspectable {
            path: root.to_path_buf(),
            detail: error.to_string(),
        }),
    }
}

/// Prove `path` lies strictly inside baude's managed worktree root. The root
/// itself is not inside itself; the target resolves through the
/// nearest-existing-ancestor walk so a vanished workspace directory or a wiped
/// data directory still resolves and its stale entry can be dropped. The
/// symlink refusal applies to the target and its ancestors below the root: a
/// missing target spelled through the root link is re-rooted first so its
/// ancestor walk never meets the link, while a present one resolves as
/// spelled and is itself refused when it is a link.
fn managed_root_contains(path: &Path) -> std::result::Result<PathBuf, ForcedRemovalError> {
    let base = worktrees_base();
    let root = resolve_managed_root(&base)?;
    let missing = matches!(
        std::fs::symlink_metadata(path),
        Err(ref error) if error.kind() == std::io::ErrorKind::NotFound
    );
    let rerooted = match path.strip_prefix(&base) {
        Ok(rest)
            if missing
                && rest
                    .components()
                    .all(|component| matches!(component, std::path::Component::Normal(_))) =>
        {
            root.join(rest)
        }
        _ => path.to_path_buf(),
    };
    let canonical = canonicalize_through_missing(&rerooted)?;
    if canonical != root && canonical.starts_with(&root) {
        Ok(canonical)
    } else {
        Err(ForcedRemovalError::OutsideManagedRoot {
            path: canonical,
            managed_root: root,
        })
    }
}

fn discovery_to_forced(path: &Path, error: RepositoryDiscoveryError) -> ForcedRemovalError {
    match error {
        RepositoryDiscoveryError::CommandStart { source, .. } => {
            ForcedRemovalError::CommandStart(source)
        }
        other => ForcedRemovalError::Uninspectable {
            path: path.to_path_buf(),
            detail: other.to_string(),
        },
    }
}

/// The inventory's identity for a record: canonical when the directory exists,
/// otherwise resolved through the nearest existing ancestor (macOS reports a
/// vanished `/var` path while the live tree canonicalizes to `/private/var`).
fn record_identity(record: &WorktreeRecord) -> PathBuf {
    canonicalize_through_missing(&record.path).unwrap_or_else(|_| record.path.clone())
}

/// Re-prove on the live tree that `expected_common_dir` is the common
/// directory of a repository (git run from inside it must report it back),
/// that `canonical` is not that repository's main worktree, and return the
/// registered linked-worktree record equal to `canonical`, if any. Every
/// command runs against the common dir rather than the main checkout, so a
/// main checkout deleted outside baude does not block cleanup of its
/// children inside the managed root.
fn registered_linked_worktree(
    expected_common_dir: &Path,
    canonical: &Path,
) -> std::result::Result<Option<WorktreeRecord>, ForcedRemovalError> {
    let common_output = git_bytes(
        expected_common_dir,
        &[
            OsStr::new("rev-parse"),
            OsStr::new("--path-format=absolute"),
            OsStr::new("--git-common-dir"),
        ],
        "rev-parse common directory",
    )
    .map_err(|error| discovery_to_forced(canonical, error))?;
    let observed_common_dir =
        path_from_git_stdout(common_output.stdout, "rev-parse common directory")
            .map_err(|error| discovery_to_forced(canonical, error))?;
    let observed_common_dir = canonicalize_through_missing(&observed_common_dir)?;
    if observed_common_dir != expected_common_dir {
        return Err(ForcedRemovalError::IdentityMismatch {
            path: canonical.to_path_buf(),
            expected_common_dir: expected_common_dir.to_path_buf(),
            observed_common_dir,
        });
    }
    let inventory = worktree_inventory(expected_common_dir)
        .map_err(|error| discovery_to_forced(canonical, error))?;
    if let Some(main) = inventory.first() {
        if record_identity(main) == canonical {
            return Err(ForcedRemovalError::MainWorktree {
                path: canonical.to_path_buf(),
            });
        }
    }
    Ok(inventory
        .into_iter()
        .find(|record| record_identity(record) == canonical))
}

/// Probe the bare-repository signature of a directory with no `.git` entry.
/// A regular `HEAD` beside `objects/` and `refs/`, or a `config` line
/// `bare = true` (git's spelling of `core.bare`), is a foreign repository. A
/// symlinked or unreadable entry is `Uninspectable`. Every other successfully
/// inspected shape is no repository and passes: the deletion then rests on the
/// registration or marker proof that already named this path.
fn bare_signature_guard(canonical: &Path) -> std::result::Result<(), ForcedRemovalError> {
    let probe = |name: &str| -> std::result::Result<Option<std::fs::FileType>, ForcedRemovalError> {
        match std::fs::symlink_metadata(canonical.join(name)) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                Err(ForcedRemovalError::Uninspectable {
                    path: canonical.to_path_buf(),
                    detail: format!("{name} is a symlink"),
                })
            }
            Ok(metadata) => Ok(Some(metadata.file_type())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ForcedRemovalError::Uninspectable {
                path: canonical.to_path_buf(),
                detail: format!("{name}: {error}"),
            }),
        }
    };
    let head = probe("HEAD")?;
    let objects = probe("objects")?;
    let refs = probe("refs")?;
    let config = probe("config")?;
    let bare_layout = head.is_some_and(|kind| kind.is_file())
        && objects.is_some_and(|kind| kind.is_dir())
        && refs.is_some_and(|kind| kind.is_dir());
    if bare_layout {
        return Err(ForcedRemovalError::ForeignRepository {
            path: canonical.to_path_buf(),
            observed_common_dir: canonical.to_path_buf(),
        });
    }
    if config.is_some_and(|kind| kind.is_file()) {
        let text = std::fs::read_to_string(canonical.join("config")).map_err(|error| {
            ForcedRemovalError::Uninspectable {
                path: canonical.to_path_buf(),
                detail: format!("config: {error}"),
            }
        })?;
        if text.lines().any(|line| line.trim() == "bare = true") {
            return Err(ForcedRemovalError::ForeignRepository {
                path: canonical.to_path_buf(),
                observed_common_dir: canonical.to_path_buf(),
            });
        }
    }
    Ok(())
}

/// Refuse to delete a directory that holds a repository other than a linked
/// worktree of `expected_common_dir`. Filesystem inspection only, never a
/// subprocess: every outcome is typed, and a failure to inspect can only
/// refuse. A linked worktree of ours always carries a `.git` file naming a
/// gitdir under `<common>/worktrees`; a `.git` directory is a repository of
/// its own; a missing `.git` is checked for the bare-repository signature.
fn foreign_repository_guard(
    canonical: &Path,
    expected_common_dir: &Path,
) -> std::result::Result<(), ForcedRemovalError> {
    let uninspectable = |detail: String| ForcedRemovalError::Uninspectable {
        path: canonical.to_path_buf(),
        detail,
    };
    let gitfile = canonical.join(".git");
    let metadata = match std::fs::symlink_metadata(&gitfile) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return bare_signature_guard(canonical);
        }
        Err(error) => return Err(uninspectable(error.to_string())),
    };
    let kind = metadata.file_type();
    if kind.is_symlink() {
        return Err(uninspectable(String::from(".git is a symlink")));
    }
    if kind.is_dir() {
        return Err(ForcedRemovalError::ForeignRepository {
            path: canonical.to_path_buf(),
            observed_common_dir: gitfile,
        });
    }
    let content =
        std::fs::read_to_string(&gitfile).map_err(|error| uninspectable(error.to_string()))?;
    let Some(target) = content.strip_prefix("gitdir: ") else {
        let head: String = content.chars().take(64).collect();
        return Err(uninspectable(format!(".git is not a gitfile: {head:?}")));
    };
    let target = PathBuf::from(target.trim_end_matches(['\r', '\n']));
    let gitdir = if target.is_absolute() {
        target
    } else {
        canonical.join(target)
    };
    let resolved = canonicalize_through_missing(&gitdir)
        .map_err(|error| uninspectable(format!("gitdir {}: {error}", gitdir.display())))?;
    if resolved.starts_with(expected_common_dir.join("worktrees")) {
        Ok(())
    } else {
        Err(ForcedRemovalError::ForeignRepository {
            path: canonical.to_path_buf(),
            observed_common_dir: resolved,
        })
    }
}

/// Path of the removal marker written beside a managed worktree before the
/// forced Git command runs: `<parent>/.<name>.baude-removal`.
pub(crate) fn removal_marker_path(canonical: &Path) -> PathBuf {
    let name = canonical
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    canonical
        .parent()
        .unwrap_or(canonical)
        .join(format!(".{name}.baude-removal"))
}

/// Persist proof that `canonical` was a registered linked worktree of
/// `expected_common_dir` when removal began. Git drops the administrative
/// entry even when deleting the working tree fails, so a retry would
/// otherwise see an unregistered directory. Follows `marker::write_marker`:
/// a symlink at the marker path is refused before anything is opened, a stale
/// regular marker is replaced, and the file is created with `create_new`.
fn write_removal_marker(
    canonical: &Path,
    expected_common_dir: &Path,
) -> std::result::Result<(), ForcedRemovalError> {
    use std::io::Write;

    let marker = removal_marker_path(canonical);
    match std::fs::symlink_metadata(&marker) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(ForcedRemovalError::Marker {
                path: marker,
                error: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "removal marker is a symlink",
                ),
            });
        }
        Ok(_) => match std::fs::remove_file(&marker) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ForcedRemovalError::Marker {
                    path: marker,
                    error,
                });
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(ForcedRemovalError::Marker {
                path: marker,
                error,
            });
        }
    }
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create_new(&marker)?;
        writeln!(file, "path={}", canonical.display())?;
        writeln!(file, "common_dir={}", expected_common_dir.display())?;
        file.sync_all()
    };
    write().map_err(|error| ForcedRemovalError::Marker {
        path: marker.clone(),
        error,
    })
}

/// Whether a regular, small removal marker beside `canonical` names exactly
/// this path and this common dir. Never reads through a symlink.
fn removal_marker_matches(canonical: &Path, expected_common_dir: &Path) -> bool {
    let marker = removal_marker_path(canonical);
    let Ok(metadata) = std::fs::symlink_metadata(&marker) else {
        return false;
    };
    if !metadata.file_type().is_file() || metadata.len() > 4096 {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(&marker) else {
        return false;
    };
    let mut lines = text.lines();
    lines.next() == Some(format!("path={}", canonical.display()).as_str())
        && lines.next() == Some(format!("common_dir={}", expected_common_dir.display()).as_str())
}

/// Run `git -C <repository> <args>` and capture its output, where
/// `repository` is a worktree for the verified path and the common dir for
/// the forced path. Shared so neither builds its own `Command`.
fn run_worktree_command(
    repository: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> std::io::Result<Output> {
    Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(args)
        .output()
}

/// `git worktree remove --force --force -- <canonical>`: the one command that
/// drops a single administrative entry, whether or not the directory is still
/// on disk. Never `git worktree prune`, which is repository-wide and would
/// also drop every other registered worktree whose directory is temporarily
/// absent (an unmounted volume the startup reconcile keeps as unavailable).
fn remove_worktree_entry(
    common_dir: &Path,
    canonical: &Path,
) -> std::result::Result<Output, ForcedRemovalError> {
    run_worktree_command(
        common_dir,
        forced_remove_arguments()
            .into_iter()
            .chain([canonical.as_os_str()]),
    )
    .map_err(ForcedRemovalError::CommandStart)
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_owned()
}

enum ForcedStep {
    GitRemoved,
    Nothing,
    Fallback(String),
}

/// Force-remove a managed worktree directory inside baude's managed root.
///
/// Callers must classify upstream (`removal::select_rows`) and never pass a
/// Main, unmanaged or standalone path. Explicit user removal bypasses only the
/// clean-tree, lock and submodule checks that `inspect_removal` / `topology_blockers`
/// enforce for the verified path; common-dir identity, main-worktree exclusion
/// and registration are re-proven here on the live tree. Every git command
/// runs against `expected_common_dir`, never the main checkout, so a main
/// checkout that vanished outside baude does not strand its children.
/// Containment in the managed root is checked before any effect. No branch
/// command is ever issued. A registered path whose directory is already gone is accepted so
/// its own administrative entry is dropped; a directory that Git half-removed is
/// reclaimed only through the removal marker written before the Git command;
/// a target whose Git identity cannot be inspected is refused; the `.git`
/// shape is inspected before the Git command is spawned as well as before the
/// fallback, and a bare repository occupying the path is a foreign repository.
pub fn remove_managed_worktree_forced(
    expected_common_dir: &Path,
    path: &Path,
) -> std::result::Result<ForcedRemoval, ForcedRemovalError> {
    let canonical = managed_root_contains(path)?;
    let expected_common_dir = canonicalize_through_missing(expected_common_dir)?;
    let record = registered_linked_worktree(&expected_common_dir, &canonical)?;
    let present = match std::fs::symlink_metadata(&canonical) {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(ForcedRemovalError::Uninspectable {
                path: canonical,
                detail: error.to_string(),
            });
        }
    };

    let step = match (record, present) {
        (None, false) => ForcedStep::Nothing,
        (None, true) => {
            let claimed_beneath = worktree_inventory(&expected_common_dir)
                .map_err(|error| discovery_to_forced(&canonical, error))?
                .iter()
                .any(|record| record_identity(record).starts_with(&canonical));
            if claimed_beneath || !removal_marker_matches(&canonical, &expected_common_dir) {
                return Err(ForcedRemovalError::NotRegistered { path: canonical });
            }
            foreign_repository_guard(&canonical, &expected_common_dir)?;
            ForcedStep::Fallback(String::new())
        }
        // Registered, directory gone: git drops a missing worktree per entry.
        (Some(_), false) => {
            let output = remove_worktree_entry(&expected_common_dir, &canonical)?;
            if output.status.success() {
                ForcedStep::GitRemoved
            } else {
                ForcedStep::Fallback(stderr_of(&output))
            }
        }
        (Some(_), true) => {
            foreign_repository_guard(&canonical, &expected_common_dir)?;
            write_removal_marker(&canonical, &expected_common_dir)?;
            let output = remove_worktree_entry(&expected_common_dir, &canonical)?;
            if output.status.success() {
                ForcedStep::GitRemoved
            } else {
                let git_stderr = stderr_of(&output);
                foreign_repository_guard(&canonical, &expected_common_dir)?;
                ForcedStep::Fallback(git_stderr)
            }
        }
    };

    let method = match step {
        ForcedStep::GitRemoved if present => ForcedRemovalMethod::GitRemove,
        ForcedStep::GitRemoved => ForcedRemovalMethod::DeleteFallback,
        ForcedStep::Nothing => ForcedRemovalMethod::AlreadyAbsent,
        ForcedStep::Fallback(git_stderr) => {
            match std::fs::remove_dir_all(&canonical) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(ForcedRemovalError::Fallback {
                        path: canonical,
                        git_stderr,
                        error,
                    });
                }
            }
            // With the directory gone git drops the entry per path; the
            // postcondition below surfaces an entry that still survives
            // rather than reaching for a repository-wide prune.
            let _ = remove_worktree_entry(&expected_common_dir, &canonical)?;
            ForcedRemovalMethod::DeleteFallback
        }
    };

    match std::fs::symlink_metadata(&canonical) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(ForcedRemovalError::Postcondition {
                path: canonical,
                detail: String::from("path still present"),
            });
        }
        Err(error) => {
            return Err(ForcedRemovalError::Postcondition {
                path: canonical,
                detail: error.to_string(),
            });
        }
    }
    let inventory = worktree_inventory(&expected_common_dir).map_err(|error| {
        ForcedRemovalError::Postcondition {
            path: canonical.clone(),
            detail: error.to_string(),
        }
    })?;
    if inventory
        .iter()
        .any(|record| record_identity(record) == canonical)
    {
        return Err(ForcedRemovalError::Postcondition {
            path: canonical,
            detail: String::from("inventory still lists the path"),
        });
    }
    match std::fs::remove_file(removal_marker_path(&canonical)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(ForcedRemovalError::Postcondition {
                path: canonical,
                detail: format!("removal marker: {error}"),
            });
        }
    }
    Ok(ForcedRemoval {
        path: canonical,
        method,
        deleted_directory: present,
    })
}
/// Compensation for a save-only admission whose save failed before the
/// replacement, after `ensure_default_worktree` created a managed default
/// worktree: remove it again with plain `git worktree remove`, which keeps
/// the local branch the add may have created, then require the path gone.
/// Without this a retry finds the worktree registered on the default branch
/// and classifies it `ExistingLinked`, saving it as not baude-managed.
pub fn compensate_created_default_worktree(main_worktree: &Path, path: &Path) -> Result<()> {
    remove_added_worktree(main_worktree, path)?;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(anyhow!(
            "compensated worktree path {} still exists",
            path.display()
        )),
        Err(error) => Err(anyhow!(
            "inspect compensated worktree path {}: {error}",
            path.display()
        )),
    }
}

/// Compensation-only removal for a worktree that the current uncommitted
/// activation just added. Safe user-requested removal must instead consume a
/// `VerifiedRemovalTarget` through `remove_verified_worktree`.
pub(crate) fn remove_added_worktree(main_worktree: &Path, added_path: &Path) -> Result<()> {
    let output = Command::new("git")
        .arg("-C")
        .arg(main_worktree)
        .args(["worktree", "remove", "--"])
        .arg(added_path)
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "git worktree remove compensation: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        activate_branch, activate_branch_with_post_add_hook, classify_branch, discover_repository,
        ensure_default_worktree, existing_branch_add_arguments, inspect_removal,
        inspect_removal_status, inspect_removal_status_with_program, inspect_submodules,
        inspect_submodules_with_program, managed_branch_worktree_path,
        managed_default_worktree_path, new_branch_add_arguments, parse_clone_target,
        parse_removal_status, parse_submodule_status, parse_worktree_porcelain, reconcile_checkout,
        removal_status_arguments, remove_verified_worktree,
        remove_verified_worktree_with_post_remove_hook, resolve_default_branch,
        verified_remove_arguments, BranchActivation, BranchActivationError,
        BranchActivationOutcome, DefaultBranch, DefaultBranchUnavailable, DefaultWorktreeOutcome,
        EnsureDefaultWorktreeError, InspectionError, ManagedScope, ReconciliationUnavailable,
        RemovalBlocker, RemovalPostconditionFailure, RemovalSafety, RemoveVerifiedError,
        RepositoryDiscoveryError, RepositorySnapshot,
    };
    use super::{
        apply_default_branch_proposal, ensure_default_worktree_with_post_add_hook,
        exact_tracking_ref, observe_head, parse_git_version, propose_remote_default_branch,
        record_remote_head, repository_identity, supports_symref_update, valid_remote_branch,
        DefaultBranchSource, ObservedHead, RemoteQuery, RemoteSilence, TrackingRef,
        BETWEEN_HEAD_READS,
    };
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    /// Propose a default from the remote and apply it on the same snapshot:
    /// the whole online round trip later tests of this phase build on.
    fn ask_and_apply(
        snapshot: &RepositorySnapshot,
        bound: Duration,
    ) -> Result<DefaultBranch, DefaultBranchUnavailable> {
        let proposal = propose_remote_default_branch(snapshot, &RemoteQuery::within(bound))?;
        apply_default_branch_proposal(snapshot, &proposal)
    }

    /// Exit status and trimmed stdout of one read-only fixture Git command.
    /// The repository overrides are removed, so it reads the repository it
    /// names even when a test process inherits them.
    fn git_read(cwd: &Path, args: &[&str]) -> (Option<i32>, String) {
        let output = Command::new("git")
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .expect("run fixture Git read");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        )
    }

    /// `git symbolic-ref -q refs/remotes/<remote>/HEAD`: exit 1 when the
    /// remote HEAD is absent or not symbolic, else its (followed) target.
    fn recorded_remote_head(repo: &Path, remote: &str) -> (Option<i32>, String) {
        let head = format!("refs/remotes/{remote}/HEAD");
        git_read(repo, &["symbolic-ref", "-q", &head])
    }

    /// [`git_ok`] for plain string arguments.
    fn git_run(cwd: &Path, args: &[&str]) -> String {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        String::from_utf8_lossy(&git_ok(cwd, &args))
            .trim()
            .to_owned()
    }

    /// A scope no fixture path sits under, for tests about something else.
    fn unscoped() -> ManagedScope {
        ManagedScope::new("/nonexistent/baude-managed-root", "test")
    }

    struct GitFixture {
        root: crate::testing::FixtureRoot,
    }

    impl GitFixture {
        fn new() -> Self {
            let root = crate::testing::FixtureRoot::new("baude-git-test");
            Self { root }
        }

        fn repo(&self, relative: impl AsRef<Path>) -> PathBuf {
            let repo = self.root.join(relative);
            // Starts on `topic`, so the one commit lands there and no other
            // local branch ever exists.
            crate::testing::committed_repo(
                &repo,
                &crate::testing::CommittedRepo {
                    branch: Some("topic"),
                    file: "tracked.txt",
                    contents: b"fixture\n",
                    name: "Baude Test",
                    email: "baude@example.invalid",
                    message: "fixture",
                },
            );
            repo
        }

        /// The `git init` + `remote add origin` + `push -u origin <branch>` shape against a
        /// real bare origin, so `git ls-remote` gets a real answer. Leaves no
        /// `refs/remotes/origin/HEAD`. Returns `(repo, origin)`.
        fn pushed(&self, name: &str, branch: &str) -> (PathBuf, PathBuf) {
            let repo = self.root.join(name);
            let origin = self.root.join(format!("{name}-origin.git"));
            crate::testing::pushed_repo(
                &origin,
                &repo,
                &crate::testing::CommittedRepo {
                    branch: Some(branch),
                    file: "tracked.txt",
                    contents: b"fixture\n",
                    name: "Baude Test",
                    email: "baude@example.invalid",
                    message: "fixture",
                },
            );
            (repo, origin)
        }

        fn unborn_repo(&self, relative: impl AsRef<Path>) -> PathBuf {
            let repo = self.root.join(relative);
            git_ok(&self.root, &[OsStr::new("init"), repo.as_os_str()]);
            repo
        }

        /// The `git init` + `remote add` + `push -u` shape (what `gh repo create` leaves
        /// behind): a remote and a tracking ref, but no `refs/remotes/<remote>/HEAD`.
        /// Only `git clone` writes that ref, so this is the majority real-world shape.
        fn remote_tracking(&self, repo: &Path, remote: &str, branch: &str) {
            let url = self.root.join(format!("{remote}-remote.git"));
            git_ok(
                repo,
                &[
                    OsStr::new("remote"),
                    OsStr::new("add"),
                    OsStr::new(remote),
                    url.as_os_str(),
                ],
            );
            let tracking = format!("refs/remotes/{remote}/{branch}");
            git_ok(
                repo,
                &[
                    OsStr::new("update-ref"),
                    OsStr::new(&tracking),
                    OsStr::new("HEAD"),
                ],
            );
        }

        /// The post-`git clone` shape: [`Self::remote_tracking`] plus the
        /// `refs/remotes/<remote>/HEAD` symbolic ref that `clone` records.
        fn remote_head(&self, repo: &Path, remote: &str, branch: &str) {
            self.remote_tracking(repo, remote, branch);
            let tracking = format!("refs/remotes/{remote}/{branch}");
            let remote_head = format!("refs/remotes/{remote}/HEAD");
            git_ok(
                repo,
                &[
                    OsStr::new("symbolic-ref"),
                    OsStr::new(&remote_head),
                    OsStr::new(&tracking),
                ],
            );
        }

        /// Point the fixture's `topic` branch at a specific remote-tracking branch, so
        /// `%(upstream)` resolves to `refs/remotes/<remote>/<branch>` the way `push -u` does.
        fn set_main_upstream(&self, repo: &Path, remote: &str, branch: &str) {
            git_ok(
                repo,
                &[
                    OsStr::new("config"),
                    OsStr::new("branch.topic.remote"),
                    OsStr::new(remote),
                ],
            );
            let merge = format!("refs/heads/{branch}");
            git_ok(
                repo,
                &[
                    OsStr::new("config"),
                    OsStr::new("branch.topic.merge"),
                    OsStr::new(&merge),
                ],
            );
        }

        /// Track an extra remote branch without re-adding the remote, so a
        /// fixture can express two plausible defaults at once.
        fn remote_tracking_branch(&self, repo: &Path, remote: &str, branch: &str) {
            let tracking = format!("refs/remotes/{remote}/{branch}");
            git_ok(
                repo,
                &[
                    OsStr::new("update-ref"),
                    OsStr::new(&tracking),
                    OsStr::new("HEAD"),
                ],
            );
        }

        /// [`Self::set_main_upstream`] for any branch, not just `topic` — the
        /// default branch of a pushed repo often lives outside the main worktree.
        fn set_branch_upstream(&self, repo: &Path, branch: &str, remote: &str, tracked: &str) {
            let remote_key = format!("branch.{branch}.remote");
            git_ok(
                repo,
                &[
                    OsStr::new("config"),
                    OsStr::new(&remote_key),
                    OsStr::new(remote),
                ],
            );
            let merge_key = format!("branch.{branch}.merge");
            let merge = format!("refs/heads/{tracked}");
            git_ok(
                repo,
                &[
                    OsStr::new("config"),
                    OsStr::new(&merge_key),
                    OsStr::new(&merge),
                ],
            );
        }

        fn set_main_upstream_remote(&self, repo: &Path, remote: &str) {
            git_ok(
                repo,
                &[
                    OsStr::new("config"),
                    OsStr::new("branch.topic.remote"),
                    OsStr::new(remote),
                ],
            );
            git_ok(
                repo,
                &[
                    OsStr::new("config"),
                    OsStr::new("branch.topic.merge"),
                    OsStr::new("refs/heads/topic"),
                ],
            );
        }

        fn linked_worktree(
            &self,
            repo: &Path,
            relative: impl AsRef<Path>,
            branch: &str,
        ) -> PathBuf {
            let path = self.root.join(relative);
            git_ok(repo, &[OsStr::new("branch"), OsStr::new(branch)]);
            git_ok(
                repo,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("add"),
                    path.as_os_str(),
                    OsStr::new(branch),
                ],
            );
            path
        }
    }

    fn git_ok(cwd: &Path, args: &[&OsStr]) -> Vec<u8> {
        let output = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .expect("run fixture Git command");
        assert!(
            output.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    mod admission_identity {
        use super::*;

        #[test]
        fn aliases_converge_on_common_directory_and_main_record() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("main repo");
            let nested = repo.join("nested");
            std::fs::create_dir(&nested).unwrap();
            let linked = fixture.linked_worktree(&repo, "linked checkout", "linked");

            let mut inputs = vec![repo.clone(), nested, linked];
            #[cfg(unix)]
            {
                let alias = fixture.root.join("repo alias");
                std::os::unix::fs::symlink(&repo, &alias).unwrap();
                inputs.push(alias);
            }

            let snapshots: Vec<_> = inputs
                .iter()
                .map(|path| discover_repository(path).unwrap())
                .collect();
            let expected_common = snapshots[0].common_dir.clone();
            let expected_main = snapshots[0].main_worktree.clone();
            for snapshot in snapshots {
                assert_eq!(snapshot.common_dir, expected_common);
                assert_eq!(snapshot.main_worktree, expected_main);
                assert_eq!(snapshot.worktrees.first().unwrap().path, expected_main);
                assert!(snapshot.worktrees.contains(&snapshot.selected_worktree));
            }
        }

        #[test]
        fn repositories_with_the_same_basename_remain_distinct() {
            let fixture = GitFixture::new();
            let first = fixture.repo("first/same-name");
            let second = fixture.repo("second/same-name");

            let first = discover_repository(&first).unwrap();
            let second = discover_repository(&second).unwrap();
            assert_ne!(first.common_dir, second.common_dir);
            assert_ne!(first.main_worktree, second.main_worktree);
        }

        #[cfg(unix)]
        #[test]
        fn nul_inventory_preserves_spaces_and_newlines_in_paths() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("unusual repo");
            let linked = fixture.linked_worktree(&repo, "linked space\nline", "unusual");

            let snapshot = discover_repository(&linked).unwrap();
            assert_eq!(
                snapshot.selected_worktree.path,
                linked.canonicalize().unwrap()
            );
            assert!(snapshot
                .worktrees
                .iter()
                .any(|record| record.path == linked.canonicalize().unwrap()));
        }

        #[test]
        fn malformed_porcelain_fails_closed() {
            let malformed = b"worktree /tmp/example\0HEAD deadbeef\0branch refs/heads/main\0";
            assert!(parse_worktree_porcelain(malformed).is_err());
        }

        #[test]
        fn invalid_inputs_are_actionable_and_non_mutating() {
            let fixture = GitFixture::new();
            let ordinary = fixture.root.join("ordinary");
            std::fs::create_dir(&ordinary).unwrap();
            let missing = fixture.root.join("missing");

            let ordinary_error = discover_repository(&ordinary).unwrap_err();
            assert!(matches!(
                ordinary_error,
                RepositoryDiscoveryError::NotRepository(ref path)
                    if path == &ordinary.canonicalize().unwrap()
            ));
            let ordinary_error = ordinary_error.to_string();
            assert!(ordinary_error.contains("Git") || ordinary_error.contains("repository"));
            let missing_error = discover_repository(&missing).unwrap_err().to_string();
            assert!(missing_error.contains("canonicalize"));
            assert!(!missing.exists());
        }
    }

    mod default_branch {
        use super::*;

        /// Phase 23's order, the main branch's upstream remote before origin,
        /// read with "the main branch" as the repository's default local
        /// branch, the one origin's recorded HEAD names, never as whatever
        /// the main checkout has checked out (review 24-03 HIGH). Inverted
        /// from `main_upstream_remote_wins_and_slash_branch_is_preserved`,
        /// which set the upstream on the checked-out `topic`.
        #[test]
        fn default_branch_upstream_remote_wins_and_slash_branch_is_preserved() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("preferred");
            fixture.remote_head(&repo, "origin", "origin-default");
            fixture.remote_head(&repo, "upstream", "team/default");
            git_run(&repo, &["branch", "origin-default"]);
            fixture.set_branch_upstream(&repo, "origin-default", "upstream", "team/default");

            let default = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(default.remote, "upstream");
            assert_eq!(default.local_branch, "team/default");
            assert_eq!(default.local_ref, "refs/heads/team/default");
            assert_eq!(default.remote_ref, "refs/remotes/upstream/team/default");

            // The checked-out branch's upstream alone no longer decides.
            let topic_only = fixture.repo("topic upstream only");
            fixture.remote_head(&topic_only, "origin", "origin-default");
            fixture.remote_head(&topic_only, "upstream", "team/default");
            fixture.set_main_upstream_remote(&topic_only, "upstream");
            let default =
                resolve_default_branch(&discover_repository(&topic_only).unwrap()).unwrap();
            assert_eq!(default.remote, "origin");
            assert_eq!(default.local_branch, "origin-default");
        }

        /// A real clone of an upstream on `main`, built under `name`.
        fn clone_fixture(fixture: &GitFixture, name: &str) -> crate::testing::DefaultRowRepo {
            let root = fixture.root.join(name);
            std::fs::create_dir_all(&root).unwrap();
            crate::testing::default_row_clone(&root)
        }

        /// A bare repository `<root>/<remote>.git` whose HEAD names `head`,
        /// holding the clone's HEAD commit as `head` and as each of `also`,
        /// added to `clone` as `remote`, fetched, and recorded as
        /// `refs/remotes/<remote>/HEAD`, so this remote records its own
        /// default beside origin's.
        fn second_remote(root: &Path, clone: &Path, remote: &str, head: &str, also: &[&str]) {
            let bare = root.join(format!("{remote}.git"));
            std::fs::create_dir_all(&bare).unwrap();
            git_run(&bare, &["init", "--bare", "-q", "-b", head]);
            let url = bare.to_str().unwrap();
            for branch in std::iter::once(&head).chain(also) {
                let refspec = format!("HEAD:refs/heads/{branch}");
                git_run(clone, &["push", "-q", url, &refspec]);
            }
            git_run(clone, &["remote", "add", remote, url]);
            git_run(clone, &["fetch", "-q", remote]);
            git_run(clone, &["remote", "set-head", remote, head]);
            let recorded = format!("refs/remotes/{remote}/{head}");
            assert_eq!(recorded_remote_head(clone, remote), (Some(0), recorded));
        }

        /// Both contacts resolve `remote`/`branch` in `repo`.
        fn assert_resolves(repo: &Path, remote: &str, branch: &str, label: &str) {
            for result in both_contacts(repo) {
                let default = result.unwrap_or_else(|error| panic!("{label}: {error:?}"));
                assert_eq!(
                    (default.remote.as_str(), default.local_branch.as_str()),
                    (remote, branch),
                    "{label}"
                );
            }
        }

        /// Two remotes whose recorded HEADs name different branches. No
        /// checkout's HEAD decides which remote is asked, so switching the
        /// main checkout to a branch that tracks the other remote, or
        /// detaching it, leaves the default on origin's `main`, offline and
        /// online (review 24-03 HIGH).
        #[test]
        fn remote_authority_ignores_the_main_checkout_head() {
            let fixture = GitFixture::new();
            let repo = clone_fixture(&fixture, "two remotes");
            second_remote(&repo.root, &repo.clone, "fork", "develop", &[]);
            assert_eq!(
                recorded_remote_head(&repo.clone, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );

            assert_resolves(&repo.clone, "origin", "main", "on main");
            git_run(
                &repo.clone,
                &["switch", "-q", "-c", "topic", "--track", "fork/develop"],
            );
            assert_eq!(
                git_read(
                    &repo.clone,
                    &[
                        "for-each-ref",
                        "--format=%(upstream:remotename)",
                        "refs/heads/topic"
                    ]
                ),
                (Some(0), "fork".to_owned())
            );
            assert_resolves(&repo.clone, "origin", "main", "on a branch tracking fork");
            git_run(&repo.clone, &["switch", "-q", "--detach"]);
            assert_resolves(&repo.clone, "origin", "main", "detached");
        }

        /// The fork workflow: origin's recorded HEAD names `main`, the local
        /// `main` tracks `upstream`, and upstream's recorded HEAD names
        /// `trunk`. Phase 23's order asks the default branch's upstream
        /// remote first, so the default is upstream's `trunk`, and it stays
        /// there when the main checkout moves to a branch tracking origin or
        /// detaches.
        #[test]
        fn remote_authority_prefers_the_default_branch_upstream() {
            let fixture = GitFixture::new();
            let repo = clone_fixture(&fixture, "fork workflow");
            second_remote(&repo.root, &repo.clone, "upstream", "trunk", &["main"]);
            git_run(
                &repo.clone,
                &["branch", "-q", "--set-upstream-to", "upstream/main", "main"],
            );

            assert_resolves(&repo.clone, "upstream", "trunk", "on main");
            git_run(
                &repo.clone,
                &["push", "-q", "origin", "HEAD:refs/heads/feature"],
            );
            git_run(&repo.clone, &["fetch", "-q", "origin"]);
            git_run(
                &repo.clone,
                &["switch", "-q", "-c", "feature", "--track", "origin/feature"],
            );
            assert_resolves(
                &repo.clone,
                "upstream",
                "trunk",
                "on a branch tracking origin",
            );
            git_run(&repo.clone, &["switch", "-q", "--detach"]);
            assert_resolves(&repo.clone, "upstream", "trunk", "detached");
        }

        /// RESEARCH Pitfall 7: the main checkout switching to a branch that
        /// tracks origin leaves the resolved default exactly as it was.
        #[test]
        fn default_branch_survives_main_switch_to_a_tracking_branch() {
            let fixture = GitFixture::new();
            let repo = clone_fixture(&fixture, "tracking switch");
            git_run(
                &repo.clone,
                &["push", "-q", "origin", "HEAD:refs/heads/feature"],
            );
            git_run(&repo.clone, &["fetch", "-q", "origin"]);
            let before =
                resolve_default_branch(&discover_repository(&repo.clone).unwrap()).unwrap();
            assert_eq!(
                (before.remote.as_str(), before.local_branch.as_str()),
                ("origin", "main")
            );
            git_run(
                &repo.clone,
                &["switch", "-q", "-c", "feature", "--track", "origin/feature"],
            );
            let after = resolve_default_branch(&discover_repository(&repo.clone).unwrap()).unwrap();
            assert_eq!(after, before);
        }

        #[test]
        fn origin_is_deduplicated_fallback() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("origin fallback");
            fixture.remote_head(&repo, "origin", "trunk");

            let default = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(default.remote, "origin");
            assert_eq!(default.local_branch, "trunk");
        }

        /// Guards the fixture itself. Writing `refs/remotes/origin/HEAD` into the pushed shape
        /// is exactly what hid the adoption gap for the whole v2.0 cycle, and it hid it by
        /// making every success-path test pass. If this fails, a repair step came back.
        #[test]
        fn remote_tracking_fixture_records_no_remote_head() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("shape guard");
            fixture.remote_tracking(&repo, "origin", "trunk");

            let probe = crate::git::git_probe(
                &repo,
                &[
                    OsStr::new("symbolic-ref"),
                    OsStr::new("-q"),
                    OsStr::new("refs/remotes/origin/HEAD"),
                ],
                "fixture shape guard",
            )
            .unwrap();
            assert!(
                !probe.status.success(),
                "remote_tracking must leave refs/remotes/origin/HEAD absent; use remote_head \
                 for the cloned shape instead of repairing this one"
            );
        }

        /// `refs/remotes/<remote>/HEAD` does not exist at all: not as a
        /// symref, not as a direct ref.
        fn assert_no_remote_head(repo: &Path, remote: &str) {
            let head = format!("refs/remotes/{remote}/HEAD");
            assert_eq!(
                git_read(repo, &["for-each-ref", "--format=%(refname)", &head]),
                (Some(0), String::new()),
                "{head} must not be written"
            );
        }

        /// Offline and online (the fixture's remote URL does not exist) resolves
        /// of the same repository, each from a fresh snapshot.
        fn both_contacts(repo: &Path) -> [Result<DefaultBranch, DefaultBranchUnavailable>; 2] {
            [
                resolve_default_branch(&discover_repository(repo).unwrap()),
                propose_remote_default_branch(
                    &discover_repository(repo).unwrap(),
                    &RemoteQuery::within(BOUND),
                )
                .map(|proposal| proposal.default().clone()),
            ]
        }

        /// The `gh repo create` shape with the main checkout on a feature branch
        /// that tracks `origin/trunk`: no remote HEAD and no `origin/main` or
        /// `origin/master`. The checkout's branch is never the default (#73 is
        /// removed), so both contacts refuse and nothing is written.
        #[test]
        fn pushed_repo_tracking_a_feature_branch_is_never_adopted() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("pushed no head");
            fixture.remote_tracking(&repo, "origin", "trunk");
            fixture.set_main_upstream(&repo, "origin", "trunk");

            for result in both_contacts(&repo) {
                let error = result.unwrap_err();
                assert!(
                    matches!(error, DefaultBranchUnavailable::NoCandidate { .. }),
                    "{error:?}"
                );
                assert!(
                    error.to_string().contains("git remote set-head origin -a"),
                    "{error}"
                );
            }
            assert_no_remote_head(&repo, "origin");
        }

        /// What replaced adoption's write: an online answer from a real bare
        /// remote is recorded, and a later offline resolve reads it back.
        #[test]
        fn online_answer_is_recorded_for_later_offline_resolves() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("answer persists", "trunk");
            assert_no_remote_head(&repo, "origin");

            let online = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(online.local_branch, "trunk");
            assert_eq!(online.source, DefaultBranchSource::Remote);
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/trunk".to_owned())
            );

            let offline = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(offline.remote, "origin");
            assert_eq!(offline.local_branch, "trunk");
            assert_eq!(offline.source, DefaultBranchSource::Recorded);
        }

        /// The shape #73 named: the main checkout on a branch that tracks
        /// nothing, and `trunk` living in a linked worktree tracking
        /// `origin/trunk`. A linked worktree's branch is not evidence of the
        /// default, so it is never adopted.
        #[test]
        fn default_branch_in_a_linked_worktree_is_not_adopted() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("linked default");
            fixture.remote_tracking(&repo, "origin", "trunk");
            fixture.linked_worktree(&repo, "wt-trunk", "trunk");
            fixture.set_branch_upstream(&repo, "trunk", "origin", "trunk");

            for result in both_contacts(&repo) {
                assert!(
                    matches!(result, Err(DefaultBranchUnavailable::NoCandidate { .. })),
                    "{result:?}"
                );
            }
            assert_no_remote_head(&repo, "origin");
        }

        /// Two linked worktrees tracking different remote branches: still a
        /// refusal naming the command that settles it, and nothing is written.
        #[test]
        fn linked_worktrees_tracking_branches_still_fail_closed() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("ambiguous linked");
            fixture.remote_tracking(&repo, "origin", "trunk");
            fixture.remote_tracking_branch(&repo, "origin", "side");
            fixture.linked_worktree(&repo, "wt-trunk", "trunk");
            fixture.set_branch_upstream(&repo, "trunk", "origin", "trunk");
            fixture.linked_worktree(&repo, "wt-side", "side");
            fixture.set_branch_upstream(&repo, "side", "origin", "side");

            for result in both_contacts(&repo) {
                let error = result.unwrap_err();
                assert!(
                    matches!(error, DefaultBranchUnavailable::NoCandidate { .. }),
                    "{error:?}"
                );
                assert!(
                    error.to_string().contains("git remote set-head origin -a"),
                    "{error}"
                );
            }
            assert_no_remote_head(&repo, "origin");
        }

        /// A remote with no tracked upstream is genuinely ambiguous, so it still fails closed.
        #[test]
        fn remote_without_tracked_upstream_still_fails_closed() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("no upstream");
            fixture.remote_tracking(&repo, "origin", "trunk");

            assert!(matches!(
                resolve_default_branch(&discover_repository(&repo).unwrap()),
                Err(DefaultBranchUnavailable::NoCandidate { .. })
            ));
        }

        /// A dangling recorded HEAD is stale metadata worth surfacing. With the
        /// remote silent, the name fallback never rewrites it, even though
        /// `origin/main` exists to rewrite it with.
        #[test]
        fn silent_remote_never_rewrites_a_dangling_remote_head() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("dangling with main");
            fixture.remote_tracking(&repo, "origin", "main");
            git_run(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/HEAD",
                    "refs/remotes/origin/gone",
                ],
            );

            for result in both_contacts(&repo) {
                assert!(
                    matches!(
                        &result,
                        Err(DefaultBranchUnavailable::DanglingTarget { remote, target })
                            if remote == "origin" && target == "refs/remotes/origin/gone"
                    ),
                    "{result:?}"
                );
            }
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/gone".to_owned())
            );
        }

        #[test]
        fn fallback_prefers_main_over_master() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("main and master");
            fixture.remote_tracking(&repo, "origin", "main");
            fixture.remote_tracking_branch(&repo, "origin", "master");

            for result in both_contacts(&repo) {
                let default = result.unwrap();
                assert_eq!(default.remote_ref, "refs/remotes/origin/main");
                assert_eq!(default.local_branch, "main");
            }
            assert_no_remote_head(&repo, "origin");
        }

        #[test]
        fn fallback_uses_master_when_main_is_absent() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("master only");
            fixture.remote_tracking(&repo, "origin", "master");

            let offline = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(offline.local_branch, "master");
            assert_no_remote_head(&repo, "origin");

            let online = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(online.local_branch, "master");
            assert_eq!(online.remote_ref, "refs/remotes/origin/master");
            assert!(
                matches!(
                    online.source,
                    DefaultBranchSource::NameFallback {
                        silence: RemoteSilence::Unreachable { .. },
                        recorded: true,
                    }
                ),
                "{:?}",
                online.source
            );
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/master".to_owned())
            );
        }

        /// A reachable remote whose bare HEAD is detached answers without a
        /// `ref:` line. That is no answer, so the name fallback decides.
        #[test]
        fn reachable_remote_without_a_head_symref_falls_back_by_name() {
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("detached remote", "main");
            let oid = git_run(&origin, &["rev-parse", "main"]);
            git_run(&origin, &["update-ref", "--no-deref", "HEAD", &oid]);
            let (_, answer) = git_read(&repo, &["ls-remote", "--symref", "origin", "HEAD"]);
            assert!(
                !answer.contains("ref:"),
                "the remote must answer without a symref: {answer}"
            );

            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert_eq!(proposal.default().local_branch, "main");
            assert_eq!(
                proposal.default().source,
                DefaultBranchSource::NameFallback {
                    silence: RemoteSilence::NoSymref,
                    recorded: true,
                }
            );
            apply_default_branch_proposal(&snapshot, &proposal).unwrap();
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        /// DEFR-01: a verified recorded HEAD is never downgraded to a name
        /// guess when the remote is silent, even with `origin/main` present.
        #[test]
        fn unreachable_remote_keeps_a_verified_recorded_head() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("keep release");
            fixture.remote_head(&repo, "origin", "release");
            fixture.remote_tracking_branch(&repo, "origin", "main");

            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert_eq!(proposal.default().local_branch, "release");
            assert!(
                matches!(
                    &proposal.default().source,
                    DefaultBranchSource::KeptRecorded {
                        silence: RemoteSilence::Unreachable { .. }
                    }
                ),
                "{:?}",
                proposal.default().source
            );
            assert!(!proposal.writes());
            apply_default_branch_proposal(&snapshot, &proposal).unwrap();
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/release".to_owned())
            );
        }

        #[test]
        fn malformed_recorded_head_fails_closed_when_the_remote_is_silent() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("malformed silent");
            fixture.remote_tracking(&repo, "origin", "main");
            git_run(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/HEAD",
                    "refs/heads/topic",
                ],
            );

            for result in both_contacts(&repo) {
                assert!(
                    matches!(
                        &result,
                        Err(DefaultBranchUnavailable::MalformedTarget { target, .. })
                            if target == "refs/heads/topic"
                    ),
                    "{result:?}"
                );
            }
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/heads/topic".to_owned())
            );
        }

        /// Empty edge: no remote at all. `origin` is still the one candidate
        /// name, and the refusal names the command for it.
        #[test]
        fn no_configured_remote_is_refused_naming_set_head_origin() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("bare");
            assert_eq!(git_read(&repo, &["remote"]), (Some(0), String::new()));

            for result in both_contacts(&repo) {
                let error = result.unwrap_err();
                assert_eq!(
                    error,
                    DefaultBranchUnavailable::NoCandidate {
                        remotes: vec!["origin".to_owned()],
                    }
                );
                assert!(
                    error.to_string().contains("git remote set-head origin -a"),
                    "{error}"
                );
            }
        }

        /// Adjacency edge: origin is listed and asked once. The checked-out
        /// `topic` tracking origin no longer feeds the order (review 24-03
        /// HIGH), and origin names no candidate branch here, so the list is
        /// the anchor alone; the expectation is the same as before.
        #[test]
        fn origin_is_asked_once_when_it_is_also_the_upstream() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("origin upstream");
            fixture.remote_tracking(&repo, "origin", "trunk");
            fixture.set_main_upstream_remote(&repo, "origin");
            assert_eq!(
                git_read(
                    &repo,
                    &[
                        "for-each-ref",
                        "--format=%(upstream:remotename)",
                        "refs/heads/topic"
                    ]
                ),
                (Some(0), "origin".to_owned())
            );

            for result in both_contacts(&repo) {
                assert_eq!(
                    result.unwrap_err(),
                    DefaultBranchUnavailable::NoCandidate {
                        remotes: vec!["origin".to_owned()],
                    }
                );
            }
            assert_no_remote_head(&repo, "origin");
        }

        /// 23-01 Round 3 guard on the fallback's write: a direct
        /// `refs/remotes/origin/HEAD` is never written over online, while the
        /// offline resolve still answers by name and writes nothing.
        #[test]
        fn online_fallback_refuses_to_replace_a_direct_remote_head() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("direct");
            fixture.remote_tracking(&repo, "origin", "main");
            let oid = git_run(&repo, &["rev-parse", "refs/remotes/origin/main"]);
            git_run(&repo, &["update-ref", "refs/remotes/origin/HEAD", &oid]);
            let direct = || {
                assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
                assert_eq!(
                    git_read(&repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
                    (Some(0), oid.clone())
                );
            };

            let error = propose_remote_default_branch(
                &discover_repository(&repo).unwrap(),
                &RemoteQuery::within(BOUND),
            )
            .unwrap_err();
            assert_eq!(
                error,
                DefaultBranchUnavailable::DirectRemoteHead {
                    remote: "origin".into(),
                    branch: "main".into(),
                }
            );
            direct();

            let offline = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(offline.local_branch, "main");
            assert_eq!(
                offline.source,
                DefaultBranchSource::NameFallback {
                    silence: RemoteSilence::NotAsked,
                    recorded: false,
                }
            );
            direct();
        }

        /// The pushed shape after `git switch -c feature` and `git branch -D
        /// main`: only `refs/remotes/origin/main` names the default.
        fn tracking_ref_only(fixture: &GitFixture, name: &str) -> PathBuf {
            let (repo, _origin) = fixture.pushed(name, "main");
            git_run(&repo, &["switch", "-q", "-c", "feature"]);
            git_run(&repo, &["branch", "-q", "-D", "main"]);
            let default = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(default.local_branch, "main");
            assert_eq!(
                default.source,
                DefaultBranchSource::NameFallback {
                    silence: RemoteSilence::NotAsked,
                    recorded: false,
                }
            );
            assert_no_remote_head(&repo, "origin");
            repo
        }

        /// Exit status and stderr of one fixture Git command run for its effect.
        fn git_attempt(repo: &Path, args: &[&str]) -> (Option<i32>, String) {
            let output = Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(args)
                .output()
                .expect("run fixture Git command");
            (
                output.status.code(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
            )
        }

        /// The activation refusal names the Git command that creates the
        /// missing local default branch, and that exact command repairs it,
        /// whether or not a retained primary sits on another branch.
        #[test]
        fn activation_on_a_tracking_ref_only_shape_names_the_local_branch_repair() {
            let fixture = GitFixture::new();
            let repo = tracking_ref_only(&fixture, "tracking only");
            let managed = fixture.root.join("managed/topic");

            let error = activate_branch(&repo, "topic", &managed, &unscoped()).unwrap_err();
            let BranchActivationError::DefaultLocalRefMissing {
                local_ref,
                remote_ref,
                local_branch,
            } = &error
            else {
                panic!("{error:?}");
            };
            assert_eq!(local_ref, "refs/heads/main");
            assert_eq!(remote_ref, "refs/remotes/origin/main");
            assert_eq!(local_branch, "main");
            let message = error.to_string();
            assert!(
                message.contains("git branch --track main refs/remotes/origin/main"),
                "{message}"
            );
            assert!(
                !message.contains("reopen the repository primary"),
                "{message}"
            );
            assert!(!managed.exists());

            git_run(
                &repo,
                &["branch", "--track", "main", "refs/remotes/origin/main"],
            );
            assert_eq!(
                git_read(&repo, &["rev-parse", "--verify", "refs/heads/main"]).0,
                Some(0)
            );
            assert!(matches!(
                activate_branch(&repo, "topic", &managed, &unscoped()).unwrap(),
                BranchActivationOutcome::CreatedManaged(_)
            ));
        }

        /// No fetch refspec maps `refs/remotes/origin/main`, so `--track`
        /// cannot set up tracking. The hint also names the `--no-track` form,
        /// which does repair it.
        #[test]
        fn activation_with_an_unmapped_default_tracking_ref_names_the_no_track_command() {
            let fixture = GitFixture::new();
            let repo = tracking_ref_only(&fixture, "unmapped");
            git_run(
                &repo,
                &[
                    "config",
                    "--replace-all",
                    "remote.origin.fetch",
                    "+refs/heads/release:refs/remotes/origin/release",
                ],
            );
            assert_eq!(
                resolve_default_branch(&discover_repository(&repo).unwrap())
                    .unwrap()
                    .local_branch,
                "main"
            );
            let managed = fixture.root.join("managed/unmapped");

            let error = activate_branch(&repo, "topic", &managed, &unscoped()).unwrap_err();
            assert!(
                matches!(error, BranchActivationError::DefaultLocalRefMissing { .. }),
                "{error:?}"
            );
            let message = error.to_string();
            assert!(
                message.contains("git branch --track main refs/remotes/origin/main"),
                "{message}"
            );
            assert!(
                message.contains("git branch --no-track main refs/remotes/origin/main"),
                "{message}"
            );

            // The control: `--track` really cannot repair this shape.
            let (status, stderr) = git_attempt(
                &repo,
                &["branch", "--track", "main", "refs/remotes/origin/main"],
            );
            assert_eq!(status, Some(128), "{stderr}");
            assert!(
                stderr.contains("cannot set up tracking information"),
                "{stderr}"
            );
            assert_eq!(
                git_read(&repo, &["rev-parse", "--verify", "-q", "refs/heads/main"]).0,
                Some(1)
            );

            git_run(
                &repo,
                &["branch", "--no-track", "main", "refs/remotes/origin/main"],
            );
            assert!(matches!(
                activate_branch(&repo, "topic", &managed, &unscoped()).unwrap(),
                BranchActivationOutcome::CreatedManaged(_)
            ));
        }

        /// `refs/heads/main` exists but names a tree, so the commit check fails
        /// while the ref is still listed. Creating it is refused by Git; the
        /// hint names the reset that does repair it.
        #[test]
        fn activation_with_an_unreadable_local_default_branch_names_the_reset_command() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("unreadable", "main");
            git_run(&repo, &["switch", "-q", "-c", "feature"]);
            let tree = git_run(&repo, &["rev-parse", "main^{tree}"]);
            let git_dir = PathBuf::from(git_run(&repo, &["rev-parse", "--absolute-git-dir"]));
            std::fs::write(git_dir.join("refs/heads/main"), format!("{tree}\n")).unwrap();
            assert_eq!(
                git_read(
                    &repo,
                    &["for-each-ref", "--format=%(refname)", "refs/heads/main"]
                ),
                (Some(0), "refs/heads/main".to_owned())
            );
            assert_eq!(
                git_read(
                    &repo,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        "refs/heads/main^{commit}"
                    ]
                )
                .0,
                Some(1)
            );
            let managed = fixture.root.join("managed/unreadable");

            let error = activate_branch(&repo, "topic", &managed, &unscoped()).unwrap_err();
            let BranchActivationError::DefaultLocalRefUnverifiable {
                local_ref,
                remote_ref,
                local_branch,
            } = &error
            else {
                panic!("{error:?}");
            };
            assert_eq!(local_ref, "refs/heads/main");
            assert_eq!(remote_ref, "refs/remotes/origin/main");
            assert_eq!(local_branch, "main");
            let message = error.to_string();
            assert!(
                message.contains("git branch -f --track main refs/remotes/origin/main"),
                "{message}"
            );
            assert!(!message.contains("git branch --track main"), "{message}");
            assert!(!managed.exists());

            // The control: the create command cannot repair this shape.
            let (status, stderr) = git_attempt(
                &repo,
                &["branch", "--track", "main", "refs/remotes/origin/main"],
            );
            assert_eq!(status, Some(128), "{stderr}");
            assert!(stderr.contains("already exists"), "{stderr}");

            git_run(
                &repo,
                &[
                    "branch",
                    "-f",
                    "--track",
                    "main",
                    "refs/remotes/origin/main",
                ],
            );
            assert_eq!(
                git_read(
                    &repo,
                    &["rev-parse", "--verify", "refs/heads/main^{commit}"]
                )
                .0,
                Some(0)
            );
            assert!(matches!(
                activate_branch(&repo, "topic", &managed, &unscoped()).unwrap(),
                BranchActivationOutcome::CreatedManaged(_)
            ));
        }

        /// A detached main checkout counts as off the default branch (phase 24
        /// CONTEXT, Detached-main), so it no longer blocks resolution: with
        /// a remote it resolves like an attached one, and without one it
        /// gives the same NoCandidate an attached checkout gets. Inverted
        /// from `detached_unborn_and_no_remote_are_unavailable`.
        #[test]
        fn unborn_and_no_remote_are_unavailable_and_detached_resolves() {
            let fixture = GitFixture::new();

            let detached = fixture.repo("detached");
            git_ok(&detached, &[OsStr::new("checkout"), OsStr::new("--detach")]);
            assert!(matches!(
                resolve_default_branch(&discover_repository(&detached).unwrap()),
                Err(DefaultBranchUnavailable::NoCandidate { .. })
            ));

            let detached_with_remote = fixture.repo("detached with remote");
            fixture.remote_head(&detached_with_remote, "origin", "trunk");
            git_ok(
                &detached_with_remote,
                &[OsStr::new("checkout"), OsStr::new("--detach")],
            );
            let default =
                resolve_default_branch(&discover_repository(&detached_with_remote).unwrap())
                    .unwrap();
            assert_eq!(default.remote, "origin");
            assert_eq!(default.local_branch, "trunk");
            assert_eq!(default.source, DefaultBranchSource::Recorded);

            let unborn = fixture.unborn_repo("unborn");
            assert!(matches!(
                resolve_default_branch(&discover_repository(&unborn).unwrap()),
                Err(DefaultBranchUnavailable::UnbornMainHead { .. })
            ));

            let no_remote = fixture.repo("no remote");
            assert!(matches!(
                resolve_default_branch(&discover_repository(&no_remote).unwrap()),
                Err(DefaultBranchUnavailable::NoCandidate { .. })
            ));
        }

        #[test]
        fn malformed_and_dangling_remote_heads_fail_closed() {
            let fixture = GitFixture::new();
            let malformed = fixture.repo("malformed");
            fixture.remote_head(&malformed, "origin", "trunk");
            git_ok(
                &malformed,
                &[
                    OsStr::new("symbolic-ref"),
                    OsStr::new("refs/remotes/origin/HEAD"),
                    OsStr::new("refs/heads/topic"),
                ],
            );
            assert!(matches!(
                resolve_default_branch(&discover_repository(&malformed).unwrap()),
                Err(DefaultBranchUnavailable::MalformedTarget { .. })
            ));

            let dangling = fixture.repo("dangling");
            fixture.remote_head(&dangling, "origin", "trunk");
            git_ok(
                &dangling,
                &[
                    OsStr::new("update-ref"),
                    OsStr::new("-d"),
                    OsStr::new("refs/remotes/origin/trunk"),
                ],
            );
            assert!(matches!(
                resolve_default_branch(&discover_repository(&dangling).unwrap()),
                Err(DefaultBranchUnavailable::DanglingTarget { .. })
            ));
        }

        /// The tracer for the whole phase: on the pushed shape the remote is asked
        /// with a real `git ls-remote`, the proposal writes nothing, apply records
        /// the answer, and the offline resolver then reads it back as recorded.
        #[test]
        fn online_resolve_records_the_remote_answer_on_the_pushed_shape() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("pushed", "main");
            assert_eq!(
                recorded_remote_head(&repo, "origin").0,
                Some(1),
                "the pushed shape starts without refs/remotes/origin/HEAD"
            );

            let snapshot = discover_repository(&repo).unwrap();
            let proposal = propose_remote_default_branch(
                &snapshot,
                &RemoteQuery::within(Duration::from_secs(8)),
            )
            .unwrap();
            let default = proposal.default().clone();
            assert_eq!(default.remote, "origin");
            assert_eq!(default.local_branch, "main");
            assert_eq!(default.remote_ref, "refs/remotes/origin/main");
            assert_eq!(default.local_ref, "refs/heads/main");
            assert_eq!(default.source, DefaultBranchSource::Remote);
            assert!(proposal.writes());
            assert_eq!(
                recorded_remote_head(&repo, "origin").0,
                Some(1),
                "a proposal writes nothing"
            );

            let applied = apply_default_branch_proposal(&snapshot, &proposal).unwrap();
            assert_eq!(applied, default);
            assert_eq!(
                git_read(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );

            let offline = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(offline.local_branch, "main");
            assert_eq!(offline.source, DefaultBranchSource::Recorded);

            let snapshot = discover_repository(&repo).unwrap();
            let second = propose_remote_default_branch(
                &snapshot,
                &RemoteQuery::within(Duration::from_secs(8)),
            )
            .unwrap();
            assert_eq!(second.default().source, DefaultBranchSource::Remote);
            assert!(!second.writes());
            apply_default_branch_proposal(&snapshot, &second).unwrap();
            assert_eq!(
                git_read(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        /// The name fallback's tracer: a configured origin whose URL does not
        /// exist (`git ls-remote` exits 128), no recorded HEAD, and
        /// `refs/remotes/origin/main` present. The proposal names main by
        /// name, writes nothing until apply, and apply records it.
        #[test]
        fn online_resolve_falls_back_to_main_and_records_it_when_the_remote_is_unreachable() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("unreachable");
            fixture.remote_tracking(&repo, "origin", "main");

            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            let default = proposal.default().clone();
            assert_eq!(default.remote, "origin");
            assert_eq!(default.local_branch, "main");
            assert_eq!(default.remote_ref, "refs/remotes/origin/main");
            assert!(
                matches!(
                    &default.source,
                    DefaultBranchSource::NameFallback {
                        silence: RemoteSilence::Unreachable { .. },
                        recorded: true,
                    }
                ),
                "{:?}",
                default.source
            );
            assert!(proposal.writes());
            assert_eq!(
                recorded_remote_head(&repo, "origin").0,
                Some(1),
                "a proposal writes nothing"
            );

            apply_default_branch_proposal(&snapshot, &proposal).unwrap();
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        /// The same shape offline: main by name, and nothing is written.
        #[test]
        fn offline_resolve_falls_back_to_main_without_writing() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("offline fallback");
            fixture.remote_tracking(&repo, "origin", "main");

            let default = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(default.remote, "origin");
            assert_eq!(default.local_branch, "main");
            assert_eq!(default.remote_ref, "refs/remotes/origin/main");
            assert_eq!(
                default.source,
                DefaultBranchSource::NameFallback {
                    silence: RemoteSilence::NotAsked,
                    recorded: false,
                }
            );
            assert_eq!(
                git_read(&repo, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]).0,
                Some(1),
                "the offline fallback writes nothing"
            );
        }

        /// What one remote looks like in a precedence row.
        struct RemoteSetup {
            /// `Some(head)`: a real bare repository whose HEAD names `head`;
            /// `None`: a configured remote whose URL does not exist.
            live: Option<&'static str>,
            recorded: Recorded,
            /// Branches with a local `refs/remotes/<remote>/<branch>`: fetched
            /// from a live remote, written directly for an unreachable one.
            tracking: &'static [&'static str],
        }

        /// What `refs/remotes/<remote>/HEAD` is recorded as.
        enum Recorded {
            Nothing,
            Verified(&'static str),
            Dangling,
            Malformed,
        }

        /// One contact's expected outcome.
        #[derive(Debug)]
        enum Expect {
            Default {
                remote: &'static str,
                branch: &'static str,
                source: Kind,
                /// Remote HEADs the online apply must change, with their new
                /// target. Every other remote HEAD must be byte-identical.
                writes: &'static [(&'static str, &'static str)],
            },
            Malformed(&'static str),
            Dangling(&'static str),
            Unfetched(&'static str, &'static str),
        }

        #[derive(Debug)]
        enum Kind {
            Recorded,
            Remote,
            Corrected(&'static str),
            KeptRecorded,
            Fallback { recorded: bool },
        }

        impl Kind {
            fn matches(&self, source: &DefaultBranchSource) -> bool {
                match (self, source) {
                    (Kind::Recorded, DefaultBranchSource::Recorded)
                    | (Kind::Remote, DefaultBranchSource::Remote)
                    | (Kind::KeptRecorded, DefaultBranchSource::KeptRecorded { .. }) => true,
                    (Kind::Corrected(expected), DefaultBranchSource::Corrected { from }) => {
                        from == expected
                    }
                    (
                        Kind::Fallback { recorded: expected },
                        DefaultBranchSource::NameFallback { recorded, .. },
                    ) => recorded == expected,
                    _ => false,
                }
            }
        }

        struct PrecedenceRow {
            name: &'static str,
            upstream: RemoteSetup,
            origin: RemoteSetup,
            online: Expect,
            offline: Expect,
        }

        const PRECEDENCE_REMOTES: [&str; 2] = ["upstream", "origin"];

        /// One remote of a row, built into `repo`. A live remote gets a fresh
        /// bare repository holding every branch the row names for it, and only
        /// the `tracking` ones are fetched, with `followRemoteHEAD=never` so
        /// the fetch never records a HEAD on git 2.48 and later.
        fn build_remote(repo: &Path, bare_dir: &Path, remote: &str, setup: &RemoteSetup) {
            let url = bare_dir.join(format!("{remote}.git"));
            let url_text = url.to_str().unwrap();
            if let Some(head) = setup.live {
                std::fs::create_dir_all(&url).unwrap();
                git_run(&url, &["init", "--bare", "-q", "-b", head]);
                let mut branches: Vec<&str> = setup.tracking.to_vec();
                branches.push(head);
                for branch in branches {
                    let target = format!("HEAD:refs/heads/{branch}");
                    git_run(repo, &["push", "-q", url_text, &target]);
                }
            }
            git_run(repo, &["remote", "add", remote, url_text]);
            for branch in setup.tracking {
                let tracking = format!("refs/remotes/{remote}/{branch}");
                if setup.live.is_some() {
                    let follow = format!("remote.{remote}.followRemoteHEAD=never");
                    let refspec = format!("+refs/heads/{branch}:{tracking}");
                    git_run(repo, &["-c", &follow, "fetch", "-q", remote, &refspec]);
                } else {
                    git_run(repo, &["update-ref", &tracking, "HEAD"]);
                }
            }
            let head = format!("refs/remotes/{remote}/HEAD");
            let target = match setup.recorded {
                Recorded::Nothing => None,
                Recorded::Verified(branch) => Some(format!("refs/remotes/{remote}/{branch}")),
                Recorded::Dangling => Some(format!("refs/remotes/{remote}/gone")),
                Recorded::Malformed => Some("refs/heads/topic".to_owned()),
            };
            if let Some(target) = target {
                git_run(repo, &["symbolic-ref", &head, &target]);
            }
        }

        /// A fresh repository for one row and one contact, in its own fixture
        /// directory, whose main branch's upstream remote is `upstream`.
        ///
        /// "The main branch" is the repository's default local branch, the
        /// one origin's evidence names, never the checked-out `topic` (review
        /// 24-03 HIGH). Every row's origin records or tracks `main`, so a
        /// local `main` tracking `upstream` puts upstream first; the main
        /// checkout stays on `topic`, whose upstream no longer counts.
        fn build_row(fixture: &GitFixture, row: &PrecedenceRow, contact: &str) -> PathBuf {
            let dir = format!("{}-{contact}", row.name);
            let repo = fixture.repo(format!("{dir}/repo"));
            let bare_dir = fixture.root.join(format!("{dir}/remotes"));
            build_remote(&repo, &bare_dir, "upstream", &row.upstream);
            build_remote(&repo, &bare_dir, "origin", &row.origin);
            git_run(&repo, &["branch", "main"]);
            fixture.set_branch_upstream(&repo, "main", "upstream", "main");
            assert_eq!(
                git_read(
                    &repo,
                    &[
                        "for-each-ref",
                        "--format=%(upstream:remotename)",
                        "refs/heads/main"
                    ]
                ),
                (Some(0), "upstream".to_owned()),
                "{}: the default local branch's upstream remote must be upstream",
                row.name
            );
            assert!(
                row.origin.tracking.contains(&"main")
                    || matches!(row.origin.recorded, Recorded::Verified("main")),
                "{}: origin must name main for the local main to be the default branch",
                row.name
            );
            for (remote, setup) in [("upstream", &row.upstream), ("origin", &row.origin)] {
                if setup.live.is_none() {
                    assert_ne!(
                        git_read(&repo, &["ls-remote", remote]).0,
                        Some(0),
                        "{}: {remote} must be unreachable",
                        row.name
                    );
                }
            }
            repo
        }

        /// The immediate state of every remote HEAD, read without following
        /// it: the first link of a symref (dangling or not), else a direct
        /// ref's line, else nothing.
        fn remote_heads(repo: &Path) -> Vec<(Option<i32>, String, String)> {
            PRECEDENCE_REMOTES
                .iter()
                .map(|remote| {
                    let head = format!("refs/remotes/{remote}/HEAD");
                    let (status, symbolic) =
                        git_read(repo, &["symbolic-ref", "-q", "--no-recurse", &head]);
                    let (_, direct) = git_read(
                        repo,
                        &["for-each-ref", "--format=%(refname) %(objectname)", &head],
                    );
                    (status, symbolic, direct)
                })
                .collect()
        }

        /// Check one contact's result against its expectation, including which
        /// remote HEADs changed between `before` and `after`.
        fn check_expect(
            row: &str,
            contact: &str,
            expect: &Expect,
            result: &Result<DefaultBranch, DefaultBranchUnavailable>,
            before: &[(Option<i32>, String, String)],
            after: &[(Option<i32>, String, String)],
        ) {
            let label = format!("{row} {contact}");
            let mut writes: &[(&str, &str)] = &[];
            match expect {
                Expect::Default {
                    remote,
                    branch,
                    source,
                    writes: expected_writes,
                } => {
                    let default = result
                        .as_ref()
                        .unwrap_or_else(|error| panic!("{label}: {error:?}"));
                    assert_eq!(default.remote, *remote, "{label}");
                    assert_eq!(default.local_branch, *branch, "{label}");
                    assert_eq!(
                        default.remote_ref,
                        format!("refs/remotes/{remote}/{branch}"),
                        "{label}"
                    );
                    assert!(
                        source.matches(&default.source),
                        "{label}: expected {source:?}, got {:?}",
                        default.source
                    );
                    if contact == "online" {
                        writes = expected_writes;
                    }
                }
                Expect::Malformed(remote) => assert!(
                    matches!(
                        result,
                        Err(DefaultBranchUnavailable::MalformedTarget { remote: got, .. })
                            if got == remote
                    ),
                    "{label}: {result:?}"
                ),
                Expect::Dangling(remote) => assert!(
                    matches!(
                        result,
                        Err(DefaultBranchUnavailable::DanglingTarget { remote: got, .. })
                            if got == remote
                    ),
                    "{label}: {result:?}"
                ),
                Expect::Unfetched(remote, branch) => assert!(
                    matches!(
                        result,
                        Err(DefaultBranchUnavailable::UnfetchedRemoteDefault {
                            remote: got_remote,
                            branch: got_branch,
                        }) if got_remote == remote && got_branch == branch
                    ),
                    "{label}: {result:?}"
                ),
            }
            for (index, remote) in PRECEDENCE_REMOTES.iter().enumerate() {
                match writes.iter().find(|(written, _)| written == remote) {
                    Some((_, branch)) => assert_eq!(
                        (after[index].0, after[index].1.as_str()),
                        (Some(0), format!("refs/remotes/{remote}/{branch}").as_str()),
                        "{label}: {remote}/HEAD must now name {branch}"
                    ),
                    None => assert_eq!(
                        after[index], before[index],
                        "{label}: {remote}/HEAD must be unchanged"
                    ),
                }
            }
        }

        /// The two-tier precedence contract ratified in 23-01-PLAN.md
        /// `<interfaces>`: evidence remote by remote, the main branch's
        /// upstream remote before origin, the first remote with evidence
        /// deciding (its own answer when asked, else its verified recorded
        /// HEAD); only then `<remote>/main` then `<remote>/master`, remote by
        /// remote. Each row is built twice, once per contact, so an online
        /// apply can never change the evidence the offline expectation reads.
        #[test]
        fn default_branch_precedence_follows_the_contract_table() {
            use Recorded::{Dangling, Malformed, Nothing, Verified};
            let unreachable = |recorded: Recorded, tracking: &'static [&'static str]| RemoteSetup {
                live: None,
                recorded,
                tracking,
            };
            let rows = [
                PrecedenceRow {
                    name: "P1 upstream live vs origin recorded",
                    upstream: RemoteSetup {
                        live: Some("trunk"),
                        recorded: Nothing,
                        tracking: &["trunk"],
                    },
                    origin: unreachable(Verified("main"), &["main"]),
                    online: Expect::Default {
                        remote: "upstream",
                        branch: "trunk",
                        source: Kind::Remote,
                        writes: &[("upstream", "trunk")],
                    },
                    offline: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::Recorded,
                        writes: &[],
                    },
                },
                PrecedenceRow {
                    name: "P2 upstream malformed and silent vs origin recorded",
                    upstream: unreachable(Malformed, &[]),
                    origin: unreachable(Verified("main"), &["main"]),
                    // Refuses online: no convergence step.
                    online: Expect::Malformed("upstream"),
                    offline: Expect::Malformed("upstream"),
                },
                PrecedenceRow {
                    name: "P3 upstream live corrects its malformed HEAD vs origin recorded",
                    upstream: RemoteSetup {
                        live: Some("trunk"),
                        recorded: Malformed,
                        tracking: &["trunk"],
                    },
                    origin: unreachable(Verified("main"), &["main"]),
                    online: Expect::Default {
                        remote: "upstream",
                        branch: "trunk",
                        source: Kind::Corrected("refs/heads/topic"),
                        writes: &[("upstream", "trunk")],
                    },
                    offline: Expect::Malformed("upstream"),
                },
                PrecedenceRow {
                    name: "P4 upstream dangling and silent vs origin recorded",
                    upstream: unreachable(Dangling, &[]),
                    origin: unreachable(Verified("main"), &["main"]),
                    online: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::KeptRecorded,
                        writes: &[],
                    },
                    offline: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::Recorded,
                        writes: &[],
                    },
                },
                PrecedenceRow {
                    name: "P5 upstream silent with nothing vs origin live",
                    upstream: unreachable(Nothing, &[]),
                    origin: RemoteSetup {
                        live: Some("main"),
                        recorded: Nothing,
                        tracking: &["main"],
                    },
                    online: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::Remote,
                        writes: &[("origin", "main")],
                    },
                    offline: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::Fallback { recorded: false },
                        writes: &[],
                    },
                },
                PrecedenceRow {
                    name: "P6 upstream recorded and silent vs origin live",
                    upstream: unreachable(Verified("trunk"), &["trunk"]),
                    origin: RemoteSetup {
                        live: Some("main"),
                        recorded: Nothing,
                        tracking: &["main"],
                    },
                    online: Expect::Default {
                        remote: "upstream",
                        branch: "trunk",
                        source: Kind::KeptRecorded,
                        writes: &[],
                    },
                    offline: Expect::Default {
                        remote: "upstream",
                        branch: "trunk",
                        source: Kind::Recorded,
                        writes: &[],
                    },
                },
                PrecedenceRow {
                    name: "P7 upstream master vs origin main by name",
                    upstream: unreachable(Nothing, &["master"]),
                    origin: unreachable(Nothing, &["main"]),
                    online: Expect::Default {
                        remote: "upstream",
                        branch: "master",
                        source: Kind::Fallback { recorded: true },
                        writes: &[("upstream", "master")],
                    },
                    offline: Expect::Default {
                        remote: "upstream",
                        branch: "master",
                        source: Kind::Fallback { recorded: false },
                        writes: &[],
                    },
                },
                PrecedenceRow {
                    name: "P8 upstream answers an unfetched branch vs origin recorded",
                    upstream: RemoteSetup {
                        live: Some("moved"),
                        recorded: Nothing,
                        tracking: &[],
                    },
                    origin: unreachable(Verified("main"), &["main"]),
                    // Refuses online: no convergence step.
                    online: Expect::Unfetched("upstream", "moved"),
                    offline: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::Recorded,
                        writes: &[],
                    },
                },
                PrecedenceRow {
                    name: "P9 upstream dangling vs origin main by name",
                    upstream: unreachable(Dangling, &[]),
                    origin: unreachable(Nothing, &["main"]),
                    // Refuses online: no convergence step.
                    online: Expect::Dangling("upstream"),
                    offline: Expect::Dangling("upstream"),
                },
                PrecedenceRow {
                    name: "P10 upstream main by name vs origin recorded",
                    upstream: unreachable(Nothing, &["main"]),
                    origin: unreachable(Verified("main"), &["main"]),
                    online: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::KeptRecorded,
                        writes: &[],
                    },
                    offline: Expect::Default {
                        remote: "origin",
                        branch: "main",
                        source: Kind::Recorded,
                        writes: &[],
                    },
                },
            ];
            assert_eq!(rows.len(), 10);

            let fixture = GitFixture::new();
            for row in &rows {
                let offline_repo = build_row(&fixture, row, "offline");
                let before = remote_heads(&offline_repo);
                let offline = resolve_default_branch(&discover_repository(&offline_repo).unwrap());
                let after = remote_heads(&offline_repo);
                check_expect(row.name, "offline", &row.offline, &offline, &before, &after);
                assert_eq!(before, after, "{}: offline writes nothing", row.name);

                let online_repo = build_row(&fixture, row, "online");
                assert_ne!(online_repo, offline_repo);
                let before = remote_heads(&online_repo);
                let online = ask_and_apply(&discover_repository(&online_repo).unwrap(), BOUND);
                let after = remote_heads(&online_repo);
                check_expect(row.name, "online", &row.online, &online, &before, &after);

                // Convergence: what online recorded, offline reads back.
                if let Ok(online) = &online {
                    let again = resolve_default_branch(&discover_repository(&online_repo).unwrap())
                        .unwrap_or_else(|error| {
                            panic!("{}: offline after online: {error:?}", row.name)
                        });
                    assert_eq!(
                        (again.remote.as_str(), again.local_branch.as_str()),
                        (online.remote.as_str(), online.local_branch.as_str()),
                        "{}: offline after online must converge",
                        row.name
                    );
                }
            }
        }

        const BOUND: Duration = Duration::from_secs(8);

        /// `git fetch <remote>` that never writes `refs/remotes/<remote>/HEAD`:
        /// git 2.48 and later create it on a plain fetch when it is missing,
        /// git 2.39 in the Linux gate does not, and the fixture must mean the
        /// same on both.
        fn fetch(repo: &Path, remote: &str) {
            let follow = format!("remote.{remote}.followRemoteHEAD=never");
            git_run(repo, &["-c", &follow, "fetch", "-q", remote]);
        }

        /// A pushed repo on main with `release` pushed too, so both are fetched.
        fn pushed_with_release(fixture: &GitFixture, name: &str) -> (PathBuf, PathBuf) {
            let (repo, origin) = fixture.pushed(name, "main");
            git_run(&repo, &["switch", "-q", "-c", "release"]);
            git_run(&repo, &["push", "-q", "-u", "origin", "release"]);
            git_run(&repo, &["switch", "-q", "main"]);
            (repo, origin)
        }

        /// A pushed repo whose bare origin's HEAD names `moved`, which the
        /// repository under test has never fetched.
        fn pushed_with_unfetched_origin_head(
            fixture: &GitFixture,
            name: &str,
        ) -> (PathBuf, PathBuf) {
            let (repo, origin) = fixture.pushed(name, "main");
            git_run(&origin, &["branch", "moved", "main"]);
            git_run(&origin, &["symbolic-ref", "HEAD", "refs/heads/moved"]);
            (repo, origin)
        }

        fn record_origin_head(repo: &Path, branch: &str) {
            let target = format!("refs/remotes/origin/{branch}");
            git_run(repo, &["symbolic-ref", "refs/remotes/origin/HEAD", &target]);
        }

        #[test]
        fn online_resolve_corrects_a_recorded_head_the_remote_disagrees_with() {
            let fixture = GitFixture::new();
            let (repo, origin) = pushed_with_release(&fixture, "correct");
            record_origin_head(&repo, "main");
            git_run(&origin, &["symbolic-ref", "HEAD", "refs/heads/release"]);

            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert_eq!(proposal.default().local_branch, "release");
            assert_eq!(
                proposal.default().source,
                DefaultBranchSource::Corrected {
                    from: "refs/remotes/origin/main".into()
                }
            );
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned()),
                "a proposal writes nothing"
            );

            apply_default_branch_proposal(&snapshot, &proposal).unwrap();
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/release".to_owned())
            );
        }

        #[test]
        fn online_resolve_corrects_a_dangling_recorded_head_from_the_remote_answer() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("dangling corrected", "main");
            record_origin_head(&repo, "gone");

            let default = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(default.local_branch, "main");
            assert_eq!(
                default.source,
                DefaultBranchSource::Corrected {
                    from: "refs/remotes/origin/gone".into()
                }
            );
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        #[test]
        fn online_resolve_refuses_an_unfetched_remote_default_without_a_recorded_head() {
            let fixture = GitFixture::new();
            let (repo, _origin) = pushed_with_unfetched_origin_head(&fixture, "unfetched");

            let error = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap_err();
            assert_eq!(
                error,
                DefaultBranchUnavailable::UnfetchedRemoteDefault {
                    remote: "origin".into(),
                    branch: "moved".into(),
                }
            );
            assert!(error.to_string().contains("git fetch origin"), "{error}");
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
        }

        #[test]
        fn online_resolve_keeps_a_recorded_head_when_the_remote_names_an_unfetched_branch() {
            let fixture = GitFixture::new();
            let (repo, _origin) = pushed_with_unfetched_origin_head(&fixture, "unfetched kept");
            record_origin_head(&repo, "main");

            let default = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(default.local_branch, "main");
            assert_eq!(
                default.source,
                DefaultBranchSource::RemoteMovedUnfetched {
                    branch: "moved".into()
                }
            );
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        #[test]
        fn online_resolve_reads_only_the_head_line_of_a_non_bare_remote() {
            let fixture = GitFixture::new();
            let upstream = fixture.repo("non-bare upstream");
            // The upstream itself records origin/HEAD -> trunk, so ls-remote
            // prints a second `ref:` line for refs/remotes/origin/HEAD.
            fixture.remote_head(&upstream, "origin", "trunk");
            let local = fixture.repo("non-bare local");
            git_run(
                &local,
                &["remote", "add", "origin", upstream.to_str().unwrap()],
            );
            fetch(&local, "origin");

            let default = ask_and_apply(&discover_repository(&local).unwrap(), BOUND).unwrap();
            assert_eq!(default.local_branch, "topic");
            assert_eq!(
                recorded_remote_head(&local, "origin"),
                (Some(0), "refs/remotes/origin/topic".to_owned())
            );
        }

        #[test]
        fn online_resolve_preserves_a_slash_branch_from_the_remote() {
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("slash", "main");
            git_run(&repo, &["switch", "-q", "-c", "team/default"]);
            git_run(&repo, &["push", "-q", "-u", "origin", "team/default"]);
            git_run(&repo, &["switch", "-q", "main"]);
            git_run(
                &origin,
                &["symbolic-ref", "HEAD", "refs/heads/team/default"],
            );
            fetch(&repo, "origin");

            let default = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(default.local_branch, "team/default");
            assert_eq!(default.remote_ref, "refs/remotes/origin/team/default");
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/team/default".to_owned())
            );
        }

        #[test]
        fn online_resolve_asks_the_main_upstream_remote_before_origin() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("two remotes", "main");
            let upstream = fixture.root.join("two remotes-upstream.git");
            git_run(
                &fixture.root,
                &[
                    "init",
                    "--bare",
                    "-q",
                    "-b",
                    "trunk",
                    upstream.to_str().unwrap(),
                ],
            );
            git_run(
                &repo,
                &["remote", "add", "upstream", upstream.to_str().unwrap()],
            );
            git_run(&repo, &["push", "-q", "upstream", "main:trunk"]);
            fetch(&repo, "upstream");
            fetch(&repo, "origin");
            git_run(&repo, &["config", "branch.main.remote", "upstream"]);
            git_run(&repo, &["config", "branch.main.merge", "refs/heads/trunk"]);

            let default = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(default.remote, "upstream");
            assert_eq!(default.local_branch, "trunk");
            assert_eq!(
                recorded_remote_head(&repo, "upstream"),
                (Some(0), "refs/remotes/upstream/trunk".to_owned())
            );
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
        }

        #[test]
        fn online_resolve_stops_at_the_first_remote_that_decides() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("first decides", "main");
            // A verified recorded HEAD for a remote whose URL does not exist.
            fixture.remote_head(&repo, "upstream", "trunk");
            git_run(&repo, &["config", "branch.main.remote", "upstream"]);
            git_run(&repo, &["config", "branch.main.merge", "refs/heads/trunk"]);

            let default = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(default.remote, "upstream");
            assert_eq!(default.local_branch, "trunk");
            assert!(
                matches!(
                    default.source,
                    DefaultBranchSource::KeptRecorded {
                        silence: RemoteSilence::Unreachable { .. }
                    }
                ),
                "{:?}",
                default.source
            );
            assert_eq!(
                recorded_remote_head(&repo, "origin").0,
                Some(1),
                "origin is never asked once upstream decides"
            );
        }

        #[test]
        fn default_branch_summary_names_each_source() {
            let with = |source: DefaultBranchSource| DefaultBranch {
                remote: "origin".into(),
                remote_ref: "refs/remotes/origin/main".into(),
                local_branch: "main".into(),
                local_ref: "refs/heads/main".into(),
                source,
            };
            let secret = || RemoteSilence::Unreachable {
                detail: "fatal: secret-token".into(),
            };
            let sources = [
                DefaultBranchSource::Recorded,
                DefaultBranchSource::Remote,
                DefaultBranchSource::Corrected {
                    from: "refs/remotes/origin/release".into(),
                },
                DefaultBranchSource::KeptRecorded { silence: secret() },
                DefaultBranchSource::RemoteMovedUnfetched {
                    branch: "moved".into(),
                },
                DefaultBranchSource::NameFallback {
                    silence: secret(),
                    recorded: true,
                },
            ];
            let summaries: Vec<String> = sources
                .into_iter()
                .map(|source| with(source).summary())
                .collect();
            for summary in &summaries {
                assert!(!summary.is_empty());
                assert!(summary.contains("origin"), "{summary}");
                assert!(!summary.contains("secret-token"), "{summary}");
            }
            let distinct: std::collections::HashSet<&String> = summaries.iter().collect();
            assert_eq!(distinct.len(), summaries.len(), "{summaries:#?}");
            assert!(summaries[2].contains("release"), "{}", summaries[2]);
            assert!(
                summaries[4].contains("git fetch origin"),
                "{}",
                summaries[4]
            );
        }

        #[test]
        fn online_resolve_does_not_record_a_remote_default_whose_tracking_ref_is_not_a_commit() {
            let fixture = GitFixture::new();
            for (name, recorded) in [("tree ref", false), ("tree ref kept", true)] {
                let (repo, _origin) = pushed_with_unfetched_origin_head(&fixture, name);
                let tree = git_run(&repo, &["rev-parse", "main^{tree}"]);
                git_run(&repo, &["update-ref", "refs/remotes/origin/moved", &tree]);
                // The exact tracking ref exists but does not peel to a commit.
                assert_eq!(
                    git_read(
                        &repo,
                        &[
                            "for-each-ref",
                            "--format=%(refname)",
                            "refs/remotes/origin/moved"
                        ]
                    )
                    .1,
                    "refs/remotes/origin/moved"
                );
                assert_eq!(
                    git_read(
                        &repo,
                        &[
                            "rev-parse",
                            "--verify",
                            "--quiet",
                            "refs/remotes/origin/moved^{commit}"
                        ]
                    )
                    .0,
                    Some(1)
                );
                if recorded {
                    record_origin_head(&repo, "main");
                }

                let result = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND);
                if recorded {
                    let default = result.unwrap();
                    assert_eq!(default.local_branch, "main");
                    assert_eq!(
                        default.source,
                        DefaultBranchSource::RemoteMovedUnfetched {
                            branch: "moved".into()
                        }
                    );
                    assert_eq!(
                        recorded_remote_head(&repo, "origin"),
                        (Some(0), "refs/remotes/origin/main".to_owned())
                    );
                } else {
                    assert_eq!(
                        result.unwrap_err(),
                        DefaultBranchUnavailable::UnfetchedRemoteDefault {
                            remote: "origin".into(),
                            branch: "moved".into(),
                        }
                    );
                    assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
                }
            }
        }

        /// The child process marker for the override test: it names the target repo.
        const OVERRIDE_CHILD: &str = "BAUDE_GIT_OVERRIDE_CHILD";

        /// An inherited GIT_DIR, GIT_COMMON_DIR, GIT_WORK_TREE or GIT_INDEX_FILE
        /// must never retarget a lookup, the query or the write. The case runs in
        /// a re-executed child so the overrides reach every git command baude starts.
        #[test]
        fn online_resolve_ignores_inherited_git_dir_overrides() {
            if let Some(target) = std::env::var_os(OVERRIDE_CHILD) {
                let snapshot = discover_repository(Path::new(&target)).unwrap();
                ask_and_apply(&snapshot, BOUND).unwrap();
                return;
            }
            let fixture = GitFixture::new();
            let (target, _) = fixture.pushed("override target", "main");
            let (decoy, _) = fixture.pushed("override decoy", "main");
            let decoy_git = decoy.join(".git");

            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "git::tests::default_branch::online_resolve_ignores_inherited_git_dir_overrides",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("GIT_DIR", &decoy_git)
                .env("GIT_COMMON_DIR", &decoy_git)
                .env("GIT_WORK_TREE", &decoy)
                .env("GIT_INDEX_FILE", decoy_git.join("index"))
                .env(OVERRIDE_CHILD, &target)
                .output()
                .expect("re-exec the test binary");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "override child failed\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
            );
            assert!(
                stdout.contains("1 passed"),
                "the child must have RUN the case:\n{stdout}"
            );

            assert_eq!(
                git_read(&target, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
            assert_eq!(
                recorded_remote_head(&decoy, "origin").0,
                Some(1),
                "the decoy named by the inherited overrides is never written"
            );
        }

        #[test]
        fn online_resolve_never_records_head_as_its_own_target() {
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("self target", "main");
            record_origin_head(&repo, "main");
            let oid = git_run(&origin, &["rev-parse", "main"]);
            git_run(&origin, &["update-ref", "refs/heads/HEAD", &oid]);
            git_run(&origin, &["symbolic-ref", "HEAD", "refs/heads/HEAD"]);

            let default = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND).unwrap();
            assert_eq!(default.local_branch, "main");
            assert_eq!(
                default.source,
                DefaultBranchSource::KeptRecorded {
                    silence: RemoteSilence::NoSymref
                }
            );
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        #[test]
        fn exact_tracking_ref_tells_present_symbolic_and_missing_apart() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("exact refs", "main");
            record_origin_head(&repo, "main");

            for (reference, expected) in [
                ("refs/remotes/origin/main", TrackingRef::Present),
                ("refs/remotes/origin/HEAD", TrackingRef::Symbolic),
                ("refs/remotes/origin/nothere", TrackingRef::Missing),
                ("refs/remotes/origin/ma", TrackingRef::Missing),
            ] {
                assert_eq!(
                    exact_tracking_ref(&repo, reference).unwrap(),
                    expected,
                    "{reference}"
                );
            }
        }

        #[test]
        fn remote_branch_name_validation_rejects_malformed_names() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("branch names", "main");
            assert!(valid_remote_branch(&repo, "origin", "team/default").unwrap());
            for name in ["HEAD", "../x", "a..b", "x.lock", "with space", ""] {
                assert!(
                    !valid_remote_branch(&repo, "origin", name).unwrap(),
                    "{name:?} must be rejected"
                );
            }
        }

        #[test]
        fn apply_refuses_a_proposal_for_another_repository() {
            let fixture = GitFixture::new();
            let (first, _) = fixture.pushed("first repo", "main");
            let (second, _) = fixture.pushed("second repo", "main");
            let proposal = propose_remote_default_branch(
                &discover_repository(&first).unwrap(),
                &RemoteQuery::within(BOUND),
            )
            .unwrap();

            assert!(matches!(
                apply_default_branch_proposal(&discover_repository(&second).unwrap(), &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(recorded_remote_head(&first, "origin").0, Some(1));
            assert_eq!(recorded_remote_head(&second, "origin").0, Some(1));
        }

        #[test]
        fn apply_refuses_a_proposal_whose_recorded_head_changed() {
            let fixture = GitFixture::new();
            let (repo, _origin) = pushed_with_release(&fixture, "head changed");
            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert!(proposal.writes());
            record_origin_head(&repo, "release");

            assert!(matches!(
                apply_default_branch_proposal(&snapshot, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/release".to_owned())
            );
        }

        #[test]
        fn apply_refuses_a_proposal_whose_target_was_deleted() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("target deleted", "main");
            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            git_run(&repo, &["update-ref", "-d", "refs/remotes/origin/main"]);

            assert!(matches!(
                apply_default_branch_proposal(&snapshot, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
        }

        /// Built on a pushed `trunk`, so no main or master name fallback can ever
        /// apply, in this wave or after plan 23-02 adds one.
        #[test]
        fn online_resolve_treats_a_non_utf8_remote_answer_as_no_answer() {
            use std::os::unix::ffi::OsStrExt;
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("non utf8", "trunk");
            let oid = git_run(&origin, &["rev-parse", "trunk"]);
            let name: &[u8] = b"refs/heads/caf\xe9";
            // APFS refuses a non-UTF-8 file name, so `git update-ref` cannot write
            // this as a loose ref on macOS. A packed ref lives inside a file, so
            // the same repository can be built on every filesystem. No header:
            // git then sorts the entries itself.
            let packed = origin.join("packed-refs");
            let mut refs: Vec<u8> = std::fs::read(&packed)
                .unwrap_or_default()
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
                .flat_map(|line| line.iter().copied().chain(*b"\n"))
                .collect();
            refs.extend_from_slice(oid.as_bytes());
            refs.push(b' ');
            refs.extend_from_slice(name);
            refs.push(b'\n');
            std::fs::write(&packed, refs).unwrap();
            git_ok(
                &origin,
                &[
                    OsStr::new("symbolic-ref"),
                    OsStr::new("HEAD"),
                    OsStr::from_bytes(name),
                ],
            );
            // The remote now really answers with a non-UTF-8 branch name.
            let answer = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["ls-remote", "--symref", "origin", "HEAD"])
                .output()
                .unwrap();
            assert!(answer.status.success());
            assert!(std::str::from_utf8(&answer.stdout).is_err());

            assert!(matches!(
                ask_and_apply(&discover_repository(&repo).unwrap(), BOUND),
                Err(DefaultBranchUnavailable::NoCandidate { .. })
            ));
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
        }

        /// `origin` is always a candidate name, configured or not. Unconfigured,
        /// `git ls-remote origin` would read `./origin` as a path, so it is never asked.
        #[test]
        fn online_resolve_never_queries_an_unconfigured_remote_name() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("no remote");
            crate::testing::committed_repo(
                &repo.join("origin"),
                &crate::testing::CommittedRepo {
                    branch: Some("evil"),
                    file: "evil.txt",
                    contents: b"evil\n",
                    name: "Baude Test",
                    email: "baude@example.invalid",
                    message: "evil",
                },
            );

            let result = ask_and_apply(&discover_repository(&repo).unwrap(), BOUND);
            assert!(
                matches!(result, Err(DefaultBranchUnavailable::NoCandidate { .. })),
                "{result:?}"
            );
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
        }

        /// Phase 24 decides the detached case: a detached main checkout
        /// resolves offline and online with the same remote order, and the
        /// online answer is recorded. The unborn refusal is unchanged.
        /// Inverted from `online_resolve_keeps_the_detached_and_unborn_main_refusals`.
        #[test]
        fn online_resolve_resolves_a_detached_main_and_keeps_the_unborn_refusal() {
            let fixture = GitFixture::new();
            let (detached, _) = fixture.pushed("detached online", "main");
            git_run(&detached, &["checkout", "-q", "--detach"]);
            let snapshot = discover_repository(&detached).unwrap();
            let offline = resolve_default_branch(&snapshot).unwrap();
            assert_eq!(
                (offline.remote.as_str(), offline.local_branch.as_str()),
                ("origin", "main")
            );
            let online = ask_and_apply(&snapshot, BOUND).unwrap();
            assert_eq!(
                (online.remote.as_str(), online.local_branch.as_str()),
                ("origin", "main")
            );
            assert_eq!(online.source, DefaultBranchSource::Remote);
            assert_eq!(
                recorded_remote_head(&detached, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );

            let unborn = fixture.unborn_repo("unborn online");
            let snapshot = discover_repository(&unborn).unwrap();
            assert!(matches!(
                resolve_default_branch(&snapshot),
                Err(DefaultBranchUnavailable::UnbornMainHead { .. })
            ));
            assert!(matches!(
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)),
                Err(DefaultBranchUnavailable::UnbornMainHead { .. })
            ));
        }

        #[test]
        fn observe_head_tells_absent_direct_and_symbolic_apart() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("observe", "main");
            assert_eq!(observe_head(&repo, "origin").unwrap(), ObservedHead::Absent);

            let oid = git_run(&repo, &["rev-parse", "main"]);
            git_run(&repo, &["update-ref", "refs/remotes/origin/HEAD", &oid]);
            assert_eq!(
                observe_head(&repo, "origin").unwrap(),
                ObservedHead::Direct { oid: oid.clone() }
            );

            git_run(
                &repo,
                &["update-ref", "-d", "--no-deref", "refs/remotes/origin/HEAD"],
            );
            record_origin_head(&repo, "gone");
            assert_eq!(
                observe_head(&repo, "origin").unwrap(),
                ObservedHead::Symbolic {
                    target: "refs/remotes/origin/gone".into()
                }
            );

            git_run(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/alias",
                    "refs/remotes/origin/main",
                ],
            );
            record_origin_head(&repo, "alias");
            assert_eq!(
                observe_head(&repo, "origin").unwrap(),
                ObservedHead::Symbolic {
                    target: "refs/remotes/origin/alias".into()
                }
            );
        }

        #[test]
        fn apply_refuses_when_an_absent_head_became_a_direct_ref() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("absent to direct", "main");
            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert!(proposal.writes());
            let oid = git_run(&repo, &["rev-parse", "main"]);
            git_run(&repo, &["update-ref", "refs/remotes/origin/HEAD", &oid]);

            assert!(matches!(
                apply_default_branch_proposal(&snapshot, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
            assert_eq!(
                git_read(&repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
                (Some(0), oid)
            );
        }

        #[test]
        fn apply_refuses_when_the_head_alias_changed_but_the_final_target_did_not() {
            let fixture = GitFixture::new();
            let (repo, origin) = pushed_with_release(&fixture, "alias swap");
            record_origin_head(&repo, "main");
            git_run(&origin, &["symbolic-ref", "HEAD", "refs/heads/release"]);
            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert!(proposal.writes());

            git_run(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/alias",
                    "refs/remotes/origin/main",
                ],
            );
            record_origin_head(&repo, "alias");
            // A recursive read cannot see the swap: it still ends at main.
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );

            assert!(matches!(
                apply_default_branch_proposal(&snapshot, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(
                git_read(
                    &repo,
                    &["symbolic-ref", "--no-recurse", "refs/remotes/origin/HEAD"]
                ),
                (Some(0), "refs/remotes/origin/alias".to_owned())
            );
        }

        /// A byte-identical copy restored at the same path, as a restore from
        /// backup produces: every ref recheck passes, so only identity can refuse.
        #[test]
        fn apply_refuses_a_proposal_after_the_repository_was_replaced_at_the_same_path() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("replaced", "main");
            let original = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&original, &RemoteQuery::within(BOUND)).unwrap();

            let aside = fixture.root.join("replaced-aside");
            std::fs::rename(&repo, &aside).unwrap();
            let copied = Command::new("cp")
                .arg("-R")
                .arg(&aside)
                .arg(&repo)
                .status()
                .unwrap();
            assert!(copied.success());

            let fresh = discover_repository(&repo).unwrap();
            assert_eq!(fresh.common_dir, original.common_dir);
            assert_ne!(
                &repository_identity(&fresh).unwrap(),
                proposal.identity(),
                "the copy is a different directory object at the same path"
            );
            assert!(matches!(
                apply_default_branch_proposal(&fresh, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
            assert_eq!(recorded_remote_head(&aside, "origin").0, Some(1));
        }

        #[test]
        fn symref_transaction_refuses_a_stale_expected_value() {
            let version = Command::new("git").arg("version").output().unwrap();
            let version = parse_git_version(&String::from_utf8_lossy(&version.stdout));
            if !supports_symref_update(version) {
                let version = version.expect("the installed git version parses");
                assert!(version < (2, 46), "{version:?} supports symref-update");
                return;
            }

            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("transaction", "main");
            git_run(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/alias",
                    "refs/remotes/origin/main",
                ],
            );
            record_origin_head(&repo, "alias");
            let snapshot = discover_repository(&repo).unwrap();
            let no_recurse = ["symbolic-ref", "--no-recurse", "refs/remotes/origin/HEAD"];
            let expected_main = ObservedHead::Symbolic {
                target: "refs/remotes/origin/main".into(),
            };

            let stale =
                |result| matches!(result, Err(DefaultBranchUnavailable::ProposalStale { .. }));
            assert!(stale(record_remote_head(
                &snapshot,
                "origin",
                "main",
                &expected_main
            )));
            assert_eq!(
                git_read(&repo, &no_recurse),
                (Some(0), "refs/remotes/origin/alias".to_owned())
            );
            assert!(stale(record_remote_head(
                &snapshot,
                "origin",
                "main",
                &ObservedHead::Absent
            )));
            assert_eq!(
                git_read(&repo, &no_recurse),
                (Some(0), "refs/remotes/origin/alias".to_owned())
            );

            // The type case: a symref was expected, a direct ref at the same commit is there.
            let oid = git_run(&repo, &["rev-parse", "main"]);
            git_run(
                &repo,
                &["update-ref", "-d", "--no-deref", "refs/remotes/origin/HEAD"],
            );
            git_run(&repo, &["update-ref", "refs/remotes/origin/HEAD", &oid]);
            assert!(stale(record_remote_head(
                &snapshot,
                "origin",
                "main",
                &expected_main
            )));
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
            assert_eq!(
                git_read(&repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
                (Some(0), oid)
            );
        }

        /// Review 23 WR-03: a write that fails while the HEAD still holds the
        /// expected value, here over a stale `HEAD.lock` a crashed git left,
        /// is reported as Git's failure, never as a race, and changes
        /// nothing. No version gate: the symref transaction and the older
        /// `symbolic-ref` both refuse a held lock.
        #[test]
        fn record_remote_head_reports_a_stale_lock_as_a_git_failure() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("stale lock", "main");
            git_run(
                &repo,
                &["update-ref", "refs/remotes/origin/release", "main"],
            );
            record_origin_head(&repo, "main");
            let lock = repo.join(".git/refs/remotes/origin/HEAD.lock");
            std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
            std::fs::write(&lock, b"").unwrap();
            let snapshot = discover_repository(&repo).unwrap();
            let expected = ObservedHead::Symbolic {
                target: "refs/remotes/origin/main".into(),
            };

            let result = record_remote_head(&snapshot, "origin", "release", &expected);
            let after = git_read(
                &repo,
                &["symbolic-ref", "--no-recurse", "refs/remotes/origin/HEAD"],
            );
            std::fs::remove_file(&lock).unwrap();

            assert!(
                matches!(
                    &result,
                    Err(DefaultBranchUnavailable::RecordFailed {
                        remote,
                        lock_held: true,
                        detail,
                    }) if remote == "origin" && detail.contains(".lock")
                ),
                "a held lock is a failed write, not a race and not a Git version gap: {result:?}"
            );
            // Review 23 WR-01: the public text names the lock, so the user can
            // clear the one cause that fails every retry, and says nothing of
            // the installed Git lacking the feature.
            let public = result.unwrap_err().public_message();
            assert!(
                public.contains("refs/remotes/origin/HEAD.lock exists"),
                "{public}"
            );
            assert!(!public.contains("cannot perform"), "{public}");
            assert!(
                !public.contains(&*repo.to_string_lossy()),
                "no Git stderr or local path: {public}"
            );
            assert_eq!(after, (Some(0), "refs/remotes/origin/main".to_owned()));
        }

        /// Review 23 WR-01: a write Git refuses with no lock held, here a
        /// remote-tracking directory the user cannot write, is a failed write
        /// whose public text points at permissions and space, never at the
        /// lock and never at the installed Git.
        #[test]
        fn record_remote_head_reports_an_unwritable_ref_directory_without_a_lock() {
            use std::os::unix::fs::PermissionsExt;

            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("unwritable refs", "main");
            git_run(
                &repo,
                &["update-ref", "refs/remotes/origin/release", "main"],
            );
            record_origin_head(&repo, "main");
            let dir = repo.join(".git/refs/remotes/origin");
            let original = std::fs::metadata(&dir).unwrap().permissions();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            // Root ignores directory modes, so the fixture would not model
            // a refused write there; check it does before trusting it.
            let probe = dir.join("probe");
            if std::fs::write(&probe, b"").is_ok() {
                std::fs::remove_file(&probe).unwrap();
                std::fs::set_permissions(&dir, original).unwrap();
                eprintln!("skipped: directory modes do not bind this user");
                return;
            }
            let snapshot = discover_repository(&repo).unwrap();
            let expected = ObservedHead::Symbolic {
                target: "refs/remotes/origin/main".into(),
            };

            let result = record_remote_head(&snapshot, "origin", "release", &expected);
            std::fs::set_permissions(&dir, original).unwrap();
            let after = git_read(
                &repo,
                &["symbolic-ref", "--no-recurse", "refs/remotes/origin/HEAD"],
            );

            assert!(
                matches!(
                    &result,
                    Err(DefaultBranchUnavailable::RecordFailed {
                        lock_held: false,
                        ..
                    })
                ),
                "{result:?}"
            );
            let public = result.unwrap_err().public_message();
            assert!(public.contains("permissions"), "{public}");
            assert!(!public.contains(".lock"), "{public}");
            assert!(!public.contains("cannot perform"), "{public}");
            assert_eq!(after, (Some(0), "refs/remotes/origin/main".to_owned()));
        }

        /// Review 23 WR-06: the public text drops Git's stderr from
        /// `UnsupportedCommand` and is the Display text for every variant
        /// that names only remotes, refs and fixed reasons.
        #[test]
        fn public_message_never_carries_command_detail() {
            let command = DefaultBranchUnavailable::UnsupportedCommand {
                operation: "record remote HEAD",
                detail: "fatal: https://user:secret-token@example.invalid/repo.git".into(),
            };
            let unfetched = DefaultBranchUnavailable::UnfetchedRemoteDefault {
                remote: "origin".into(),
                branch: "renamed".into(),
            };

            assert_eq!(
                command.public_message(),
                "installed Git cannot perform record remote HEAD"
            );
            assert!(command.to_string().contains("secret-token"));
            assert_eq!(unfetched.public_message(), unfetched.to_string());
            let record = DefaultBranchUnavailable::RecordFailed {
                remote: "origin".into(),
                lock_held: true,
                detail: "fatal: Unable to create '/home/someone/repo/.git/refs/remotes/origin/HEAD.lock': File exists".into(),
            };
            assert!(record.to_string().contains("File exists"));
            assert!(!record.public_message().contains("File exists"));
            assert!(!record.public_message().contains("/home/someone"));
            assert_eq!(
                DefaultBranchUnavailable::QueryCancelled.public_message(),
                DefaultBranchUnavailable::QueryCancelled.to_string()
            );
        }

        /// No version gate: Git cannot type-check a direct expected value on any
        /// version, so the refusal must hold on 2.54.0 and on 2.39.5 alike.
        #[test]
        fn record_remote_head_never_writes_over_an_expected_direct_head() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("expected direct", "main");
            let oid = git_run(&repo, &["rev-parse", "main"]);
            git_run(&repo, &["update-ref", "refs/remotes/origin/HEAD", &oid]);
            let snapshot = discover_repository(&repo).unwrap();
            let expected = ObservedHead::Direct { oid: oid.clone() };
            let refused = DefaultBranchUnavailable::DirectRemoteHead {
                remote: "origin".into(),
                branch: "main".into(),
            };

            assert_eq!(
                record_remote_head(&snapshot, "origin", "main", &expected),
                Err(refused.clone())
            );
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
            assert_eq!(
                git_read(&repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
                (Some(0), oid.clone())
            );

            // The swap the review named: direct replaced by a symref to the same commit.
            git_run(
                &repo,
                &["update-ref", "-d", "--no-deref", "refs/remotes/origin/HEAD"],
            );
            record_origin_head(&repo, "main");
            assert_eq!(
                record_remote_head(&snapshot, "origin", "main", &expected),
                Err(refused)
            );
            assert_eq!(
                git_read(
                    &repo,
                    &["symbolic-ref", "--no-recurse", "refs/remotes/origin/HEAD"]
                ),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        #[test]
        fn online_resolve_refuses_to_replace_a_direct_remote_head() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("direct head", "main");
            let oid = git_run(&repo, &["rev-parse", "main"]);
            git_run(&repo, &["update-ref", "refs/remotes/origin/HEAD", &oid]);

            let error = propose_remote_default_branch(
                &discover_repository(&repo).unwrap(),
                &RemoteQuery::within(BOUND),
            )
            .unwrap_err();
            assert_eq!(
                error,
                DefaultBranchUnavailable::DirectRemoteHead {
                    remote: "origin".into(),
                    branch: "main".into(),
                }
            );
            assert!(
                error
                    .to_string()
                    .contains("git remote set-head origin main"),
                "{error}"
            );
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
            assert_eq!(
                git_read(&repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
                (Some(0), oid)
            );

            // The repair the message names makes the next proposal succeed.
            git_run(&repo, &["remote", "set-head", "origin", "main"]);
            let proposal = propose_remote_default_branch(
                &discover_repository(&repo).unwrap(),
                &RemoteQuery::within(BOUND),
            )
            .unwrap();
            assert_eq!(proposal.default().source, DefaultBranchSource::Remote);
            assert!(!proposal.writes());
        }

        #[test]
        fn apply_refuses_when_a_symbolic_head_became_a_direct_ref_at_the_same_commit() {
            let fixture = GitFixture::new();
            let (repo, origin) = pushed_with_release(&fixture, "symbolic to direct");
            record_origin_head(&repo, "main");
            git_run(&origin, &["symbolic-ref", "HEAD", "refs/heads/release"]);
            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert!(proposal.writes());

            let oid = git_run(&repo, &["rev-parse", "main"]);
            git_run(
                &repo,
                &["update-ref", "-d", "--no-deref", "refs/remotes/origin/HEAD"],
            );
            git_run(&repo, &["update-ref", "refs/remotes/origin/HEAD", &oid]);
            // An OID-only comparison would pass: HEAD still resolves to main's commit.
            assert_eq!(
                git_read(&repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
                (Some(0), oid.clone())
            );

            assert!(matches!(
                apply_default_branch_proposal(&snapshot, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(recorded_remote_head(&repo, "origin").0, Some(1));
            assert_eq!(
                git_read(&repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
                (Some(0), oid)
            );
        }

        #[test]
        fn apply_refuses_when_a_downstream_alias_moved_under_a_no_write_proposal() {
            let fixture = GitFixture::new();
            let (repo, _origin) = pushed_with_release(&fixture, "downstream alias");
            git_run(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/alias",
                    "refs/remotes/origin/main",
                ],
            );
            record_origin_head(&repo, "alias");
            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert_eq!(proposal.default().source, DefaultBranchSource::Remote);
            assert!(!proposal.writes());

            git_run(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/alias",
                    "refs/remotes/origin/release",
                ],
            );
            // The first link and the selected tracking ref are both unchanged.
            assert_eq!(
                git_read(
                    &repo,
                    &["symbolic-ref", "--no-recurse", "refs/remotes/origin/HEAD"]
                ),
                (Some(0), "refs/remotes/origin/alias".to_owned())
            );
            assert_eq!(
                git_read(
                    &repo,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        "refs/remotes/origin/main^{commit}"
                    ]
                )
                .0,
                Some(0)
            );

            assert!(matches!(
                apply_default_branch_proposal(&snapshot, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            let offline = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(offline.local_branch, "release");
            assert_eq!(offline.source, DefaultBranchSource::Recorded);
        }

        #[test]
        fn proposal_ties_its_decision_to_the_head_it_observed() {
            let fixture = GitFixture::new();
            let (repo, _origin) = pushed_with_release(&fixture, "tied");
            record_origin_head(&repo, "main");
            let hook_repo = repo.clone();
            BETWEEN_HEAD_READS.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    record_origin_head(&hook_repo, "release");
                }));
            });

            let snapshot = discover_repository(&repo).unwrap();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(BOUND)).unwrap();
            assert!(matches!(
                apply_default_branch_proposal(&snapshot, &proposal),
                Err(DefaultBranchUnavailable::ProposalStale { .. })
            ));
            assert_eq!(
                recorded_remote_head(&repo, "origin"),
                (Some(0), "refs/remotes/origin/release".to_owned())
            );
            let offline = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(offline.local_branch, "release");
        }
    }

    /// Pure parsing of `git ls-remote --symref <remote> HEAD` output, fed the
    /// shapes probed on git 2.54.0 and 2.39.5 (RESEARCH Q1).
    mod remote_head_parse {
        use crate::git::parse_symref_head;

        const OID: &str = "d8ea53b4748bb4568a5c31cd97a58a3137c1cbbf";

        #[test]
        fn parse_symref_head_reads_a_bare_answer() {
            let stdout = format!("ref: refs/heads/main\tHEAD\n{OID}\tHEAD\n");
            assert_eq!(parse_symref_head(&stdout), Some("main"));
        }

        #[test]
        fn parse_symref_head_preserves_a_slash_branch() {
            let stdout = format!("ref: refs/heads/team/default\tHEAD\n{OID}\tHEAD\n");
            assert_eq!(parse_symref_head(&stdout), Some("team/default"));
        }

        #[test]
        fn parse_symref_head_treats_empty_output_as_no_answer() {
            assert_eq!(parse_symref_head(""), None);
        }

        #[test]
        fn parse_symref_head_treats_a_detached_remote_as_no_answer() {
            let stdout = format!("{OID}\tHEAD\n");
            assert_eq!(parse_symref_head(&stdout), None);
        }

        #[test]
        fn parse_symref_head_ignores_a_non_bare_remotes_tracking_head_line() {
            let stdout = format!(
                "ref: refs/heads/feat\tHEAD\n{OID}\tHEAD\n\
                 ref: refs/remotes/origin/main\trefs/remotes/origin/HEAD\n\
                 {OID}\trefs/remotes/origin/HEAD\n"
            );
            assert_eq!(parse_symref_head(&stdout), Some("feat"));
        }

        #[test]
        fn parse_symref_head_treats_conflicting_head_lines_as_no_answer() {
            let stdout = "ref: refs/heads/main\tHEAD\nref: refs/heads/other\tHEAD\n";
            assert_eq!(parse_symref_head(stdout), None);
        }

        #[test]
        fn parse_symref_head_rejects_a_target_outside_refs_heads() {
            assert_eq!(parse_symref_head("ref: refs/tags/v1\tHEAD\n"), None);
        }

        #[test]
        fn parse_symref_head_rejects_an_empty_branch() {
            assert_eq!(parse_symref_head("ref: refs/heads/\tHEAD\n"), None);
        }

        #[test]
        fn parse_git_version_reads_release_and_vendor_strings() {
            use crate::git::{parse_git_version, supports_symref_update};
            assert_eq!(
                parse_git_version("git version 2.54.0 (Apple Git-157)\n"),
                Some((2, 54))
            );
            assert_eq!(parse_git_version("git version 2.39.5\n"), Some((2, 39)));
            assert_eq!(parse_git_version("git version 2.46.0.rc0"), Some((2, 46)));
            assert_eq!(parse_git_version("garbage"), None);
            assert!(supports_symref_update(Some((2, 46))));
            assert!(supports_symref_update(Some((3, 0))));
            assert!(!supports_symref_update(Some((2, 45))));
            assert!(!supports_symref_update(Some((2, 39))));
            assert!(!supports_symref_update(None));
        }
    }

    /// The bounded, non-interactive remote query, driven through an ssh
    /// command double that models a real SSH remote (`baude_core::testing`).
    mod remote_query {
        use super::*;
        use crate::git::{
            query_remote_head, read_chunk, settle_query, ChunkRead, LeaderState, QueryStep,
            RemoteAnswer, READ_CHUNK,
        };
        use crate::testing::{process_is_gone, ssh_double, use_ssh_double, SshBehavior, SshDouble};
        use std::time::Instant;

        /// The ssh double's pid. A run whose bound passed before git started
        /// ssh cannot show anything reaching ssh, so that is a precondition
        /// of the test: it fails loudly instead of being retried, the suite's
        /// rule for timing (ci.yml: a flake never hides behind a retry).
        fn started_ssh(double: &SshDouble) -> i32 {
            SshDouble::recorded_pid(&double.pid_file).expect(
                "git never started the ssh double before the bound passed: \
                 the resolve's local commands took the whole bound on this host",
            )
        }

        /// A bound for a test that goes through the whole resolve and needs
        /// git to reach ssh first: the deadline also covers the resolve's
        /// local commands, about seven git starts, which take most of 500 ms
        /// on a loaded macOS host.
        const END_TO_END_BOUND: Duration = Duration::from_millis(1500);
        /// For tests whose double answers: long enough for a heavily loaded
        /// host, and never waited out when the remote answers.
        const LOADED_HOST_BOUND: Duration = Duration::from_secs(30);

        /// An SSH remote that connects and never answers, the unapproved
        /// 1Password sign request, costs one bound: the query gives up, its
        /// ssh is gone, and the proposal falls back to origin/main by name.
        #[test]
        fn remote_query_times_out_and_falls_back_within_the_bound() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("silent", "main");
            let double = ssh_double(&fixture.root.join("ssh"), SshBehavior::Hang);
            use_ssh_double(&repo, "origin", &double);

            let snapshot = discover_repository(&repo).unwrap();
            let started = Instant::now();
            let proposal =
                propose_remote_default_branch(&snapshot, &RemoteQuery::within(END_TO_END_BOUND))
                    .unwrap();
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(3),
                "a silent remote must cost one {END_TO_END_BOUND:?} bound, not its 30 s hang: \
                 took {elapsed:?}"
            );
            assert_eq!(proposal.default().local_branch, "main");
            assert_eq!(
                proposal.default().source,
                DefaultBranchSource::NameFallback {
                    silence: RemoteSilence::TimedOut,
                    recorded: true,
                }
            );

            apply_default_branch_proposal(&snapshot, &proposal).unwrap();
            assert_eq!(
                git_read(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
            let pid = started_ssh(&double);
            assert!(
                process_is_gone(pid, Duration::from_secs(5)),
                "the ssh double {pid} outlived the timed-out query"
            );
        }

        /// Cancellation, then the deadline, are decided before an exit is
        /// accepted, so an answer first seen after either never wins.
        #[test]
        fn query_step_never_accepts_an_exit_after_the_deadline_or_a_cancel() {
            use LeaderState::{Exited, Running, Unobservable};
            let cases = [
                (Exited, false, false, QueryStep::Accept),
                (Exited, false, true, QueryStep::Expire),
                (Running, false, true, QueryStep::Expire),
                (Unobservable, false, true, QueryStep::Expire),
                (Exited, true, false, QueryStep::Cancel),
                (Exited, true, true, QueryStep::Cancel),
                (Running, true, false, QueryStep::Cancel),
                (Unobservable, false, false, QueryStep::Abandon),
                (Running, false, false, QueryStep::Wait),
            ];
            for (leader, cancelled, expired, expected) in cases {
                assert_eq!(
                    settle_query(&leader, cancelled, expired),
                    expected,
                    "leader {leader:?}, cancelled {cancelled}, expired {expired}"
                );
            }
        }

        /// One call reads one chunk, never the whole pipe, so a pipe that is
        /// always readable cannot hold off the deadline or a cancel.
        #[test]
        fn read_chunk_reads_at_most_one_chunk_per_call() {
            use std::io::Write;
            use std::os::unix::io::AsRawFd;
            use std::os::unix::net::UnixStream;

            let (mut writer, mut reader) = UnixStream::pair().unwrap();
            // Room for the whole 16 KiB, so the write never blocks the test.
            for fd in [writer.as_raw_fd(), reader.as_raw_fd()] {
                for option in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
                    let size: libc::c_int = 256 * 1024;
                    // SAFETY: fd is a live socket owned by this test, and the
                    // option value is a c_int of the size passed.
                    let set = unsafe {
                        libc::setsockopt(
                            fd,
                            libc::SOL_SOCKET,
                            option,
                            std::ptr::addr_of!(size).cast(),
                            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                        )
                    };
                    assert_eq!(set, 0, "setsockopt: {}", std::io::Error::last_os_error());
                }
            }
            reader.set_nonblocking(true).unwrap();
            let mut buffer = Vec::new();

            assert_eq!(
                read_chunk(&mut reader, &mut buffer, usize::MAX).unwrap(),
                ChunkRead::WouldBlock,
                "an empty open stream has nothing to read"
            );
            writer.write_all(&[7u8; 16 * 1024]).unwrap();
            assert_eq!(
                read_chunk(&mut reader, &mut buffer, usize::MAX).unwrap(),
                ChunkRead::Data(READ_CHUNK)
            );
            assert_eq!(buffer.len(), READ_CHUNK);
            assert_eq!(
                read_chunk(&mut reader, &mut buffer, usize::MAX).unwrap(),
                ChunkRead::Data(READ_CHUNK)
            );
            assert_eq!(buffer.len(), 2 * READ_CHUNK);

            drop(writer);
            let mut last = ChunkRead::WouldBlock;
            for _ in 0..16 {
                last = read_chunk(&mut reader, &mut buffer, usize::MAX).unwrap();
                if last == ChunkRead::Closed {
                    break;
                }
            }
            assert_eq!(last, ChunkRead::Closed);
            assert_eq!(buffer.len(), 16 * 1024);
        }

        /// Each line the ssh double recorded in `file`.
        fn recorded_lines(file: &Path) -> Vec<String> {
            std::fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("read {}: {error}", file.display()))
                .lines()
                .map(str::to_owned)
                .collect()
        }

        /// The query can neither prompt nor reach a terminal: ssh sees every
        /// documented non-interactive switch and cannot open `/dev/tty`.
        #[test]
        fn remote_query_runs_without_a_terminal_or_prompts() {
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("no-prompt", "main");
            // The double answers, so a healthy run ends as soon as ssh has
            // recorded what it saw. A hanging double made the bound cover the
            // resolve's local commands too, which a loaded host overran.
            let double = ssh_double(
                &fixture.root.join("ssh"),
                SshBehavior::Answer {
                    upload_pack_repo: origin,
                },
            );
            use_ssh_double(&repo, "origin", &double);

            let snapshot = discover_repository(&repo).unwrap();
            propose_remote_default_branch(&snapshot, &RemoteQuery::within(LOADED_HOST_BOUND))
                .unwrap();
            started_ssh(&double);
            assert!(
                double.tty_file.exists(),
                "the ssh double never wrote its last record, the tty file, within \
                 {LOADED_HOST_BOUND:?}"
            );
            let env = recorded_lines(&double.env_file);
            for line in [
                "GIT_TERMINAL_PROMPT=0",
                "GIT_ASKPASS=",
                "SSH_ASKPASS_REQUIRE=never",
                "GCM_INTERACTIVE=never",
            ] {
                assert!(
                    env.iter().any(|recorded| recorded == line),
                    "ssh did not see {line}: {env:?}"
                );
            }
            assert_eq!(recorded_lines(&double.tty_file), ["no-tty"]);
        }

        /// Marks the re-executed child of the PTY test: names its repository.
        const PTY_QUERY_CHILD: &str = "BAUDE_PTY_QUERY_CHILD";
        /// Where the PTY child writes what it saw.
        const PTY_QUERY_OUT: &str = "BAUDE_PTY_QUERY_OUT";

        /// The query is started from a process whose controlling terminal is
        /// a real PTY, and ssh still cannot reach it. Proving the child had a
        /// terminal first keeps this from passing merely because the test
        /// runner has none (review 23-03 MEDIUM).
        #[test]
        fn remote_query_launched_from_a_controlling_pty_never_reaches_it() {
            if let Some(repo) = std::env::var_os(PTY_QUERY_CHILD) {
                let out = PathBuf::from(std::env::var_os(PTY_QUERY_OUT).expect("PTY out dir"));
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open("/dev/tty")
                    .expect("the PTY child must have a controlling terminal");
                std::fs::write(out.join("child.tty"), "tty").unwrap();
                let snapshot = discover_repository(Path::new(&repo)).unwrap();
                let default = ask_and_apply(&snapshot, Duration::from_secs(5)).unwrap();
                std::fs::write(out.join("child.result"), format!("{:?}", default.source)).unwrap();
                return;
            }
            use portable_pty::{native_pty_system, CommandBuilder, PtySize};
            use std::io::Read;

            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("pty", "main");
            let double = ssh_double(
                &fixture.root.join("ssh"),
                SshBehavior::Answer {
                    upload_pack_repo: origin,
                },
            );
            use_ssh_double(&repo, "origin", &double);
            let out = fixture.root.join("pty-out");
            std::fs::create_dir_all(&out).unwrap();

            let pair = native_pty_system()
                .openpty(PtySize {
                    rows: 24,
                    cols: 80,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .unwrap();
            let mut command = CommandBuilder::new(std::env::current_exe().unwrap());
            command.args([
                "--exact",
                "git::tests::remote_query::remote_query_launched_from_a_controlling_pty_never_reaches_it",
                "--nocapture",
                "--test-threads=1",
            ]);
            command.cwd(std::env::current_dir().unwrap());
            command.env(PTY_QUERY_CHILD, &repo);
            command.env(PTY_QUERY_OUT, &out);
            let mut child = pair.slave.spawn_command(command).unwrap();
            drop(pair.slave);
            let mut reader = pair.master.try_clone_reader().unwrap();
            let (sender, transcript) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut all = Vec::new();
                let mut chunk = [0u8; 4096];
                while let Ok(read) = reader.read(&mut chunk) {
                    if read == 0 {
                        break;
                    }
                    all.extend_from_slice(&chunk[..read]);
                }
                let _ = sender.send(all);
            });
            let deadline = Instant::now() + Duration::from_secs(20);
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    panic!("the PTY child did not finish within 20 s");
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            drop(pair.master);
            let transcript = transcript
                .recv_timeout(Duration::from_secs(5))
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            assert!(status.success(), "the PTY child failed:\n{transcript}");
            assert!(
                transcript.contains("1 passed"),
                "the PTY child must have RUN the case:\n{transcript}"
            );

            assert_eq!(
                std::fs::read_to_string(out.join("child.tty")).unwrap(),
                "tty",
                "the query's parent had a controlling terminal"
            );
            assert_eq!(recorded_lines(&double.tty_file), ["no-tty"]);
            assert_eq!(
                std::fs::read_to_string(out.join("child.result")).unwrap(),
                "Remote"
            );
            assert_eq!(
                git_read(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
                (Some(0), "refs/remotes/origin/main".to_owned())
            );
        }

        /// git runs the repository's own `core.sshCommand`, and a remote
        /// reached through it answers normally; baude adds no ssh of its own.
        #[test]
        fn remote_query_answers_through_the_users_ssh_command() {
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("users-ssh", "main");
            let double = ssh_double(
                &fixture.root.join("ssh"),
                SshBehavior::Answer {
                    upload_pack_repo: origin,
                },
            );
            use_ssh_double(&repo, "origin", &double);

            let snapshot = discover_repository(&repo).unwrap();
            let proposal = propose_remote_default_branch(
                &snapshot,
                &RemoteQuery::within(Duration::from_secs(10)),
            )
            .unwrap();
            assert_eq!(proposal.default().local_branch, "main");
            assert_eq!(proposal.default().source, DefaultBranchSource::Remote);

            let args = recorded_lines(&double.args_file);
            assert!(
                args.iter().any(|arg| arg == "example.invalid"),
                "ssh was not given the remote's host: {args:?}"
            );
            assert!(
                args.iter().any(|arg| arg.starts_with("git-upload-pack")),
                "ssh was not asked to run git-upload-pack: {args:?}"
            );
            let env = recorded_lines(&double.env_file);
            assert!(
                !env.iter().any(|line| line.starts_with("GIT_SSH_COMMAND=")),
                "baude must not override the ssh command: {env:?}"
            );
        }

        /// Two silent remotes share one deadline: the second is not given a
        /// bound of its own.
        #[test]
        fn remote_query_uses_one_deadline_across_remotes() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("one-deadline", "main");
            let double = ssh_double(&fixture.root.join("ssh"), SshBehavior::Hang);
            git_run(
                &repo,
                &[
                    "remote",
                    "add",
                    "upstream",
                    "ssh://example.invalid/team/repo.git",
                ],
            );
            use_ssh_double(&repo, "origin", &double);
            use_ssh_double(&repo, "upstream", &double);
            git_run(&repo, &["config", "branch.main.remote", "upstream"]);
            git_run(&repo, &["config", "branch.main.merge", "refs/heads/main"]);

            let snapshot = discover_repository(&repo).unwrap();
            let started = Instant::now();
            let proposal = propose_remote_default_branch(
                &snapshot,
                &RemoteQuery::within(Duration::from_millis(1500)),
            )
            .unwrap();
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_millis(2600),
                "two silent remotes must share one 1500 ms bound, took {elapsed:?}"
            );
            let default = proposal.default();
            assert_eq!(default.remote, "origin");
            assert_eq!(default.local_branch, "main");
            assert_eq!(
                default.source,
                DefaultBranchSource::NameFallback {
                    silence: RemoteSilence::TimedOut,
                    recorded: true,
                }
            );
        }

        /// Join `worker` if it finishes within `within`, else fail naming how
        /// long it ran.
        fn join_within<T>(worker: std::thread::JoinHandle<T>, within: Duration) -> T {
            let started = Instant::now();
            while !worker.is_finished() {
                assert!(
                    started.elapsed() < within,
                    "the query was still running {within:?} after cancel"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            worker.join().expect("the query thread panicked")
        }

        /// Start a proposal for `repo` on a worker thread with a 5 s bound,
        /// wait for the ssh double to start, cancel, and return the result
        /// and the double's pid. The worker must finish within 1 s of cancel.
        fn propose_then_cancel(
            repo: &Path,
            double: &SshDouble,
        ) -> (
            Result<super::super::DefaultBranchProposal, DefaultBranchUnavailable>,
            i32,
        ) {
            let snapshot = discover_repository(repo).unwrap();
            let query = RemoteQuery::within(Duration::from_secs(5));
            let cancel = query.cancel_handle();
            let worker =
                std::thread::spawn(move || propose_remote_default_branch(&snapshot, &query));
            let pid = SshDouble::await_pid(&double.pid_file, Duration::from_secs(4))
                .expect("git started the ssh double");
            cancel.cancel();
            (join_within(worker, Duration::from_secs(1)), pid)
        }

        /// A cancelled query returns at once, leaves no ssh behind and
        /// records nothing.
        #[test]
        fn remote_query_cancel_ends_the_query_and_reaps_it() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("cancel", "main");
            let double = ssh_double(&fixture.root.join("ssh"), SshBehavior::Hang);
            use_ssh_double(&repo, "origin", &double);

            let (result, pid) = propose_then_cancel(&repo, &double);
            assert_eq!(
                result.unwrap_err(),
                DefaultBranchUnavailable::QueryCancelled
            );
            assert!(
                process_is_gone(pid, Duration::from_secs(5)),
                "the ssh double {pid} outlived the cancelled query"
            );
            assert_eq!(
                recorded_remote_head(&repo, "origin").0,
                Some(1),
                "a cancelled query records nothing"
            );
        }

        /// Review 23 WR-02: a thread that unwinds out of a running query, a
        /// panic after spawn and before any end, still kills its process
        /// group, ssh included, and reaps the leader.
        #[test]
        fn remote_query_unwinding_out_of_the_loop_kills_its_group() {
            use crate::git::AFTER_QUERY_SPAWN;
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("unwind", "main");
            let double = ssh_double(&fixture.root.join("ssh"), SshBehavior::Hang);
            use_ssh_double(&repo, "origin", &double);
            let pid_file = double.pid_file.clone();
            AFTER_QUERY_SPAWN.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    let pid = SshDouble::await_pid(&pid_file, Duration::from_secs(20));
                    panic!("unwinding out of the query; ssh double {pid:?}");
                }));
            });

            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                query_remote_head(
                    &repo,
                    "origin",
                    &RemoteQuery::within(Duration::from_secs(60)),
                )
            }));
            AFTER_QUERY_SPAWN.with(|hook| hook.borrow_mut().take());
            let pid = started_ssh(&double);
            assert!(unwound.is_err(), "the hook unwound out of the query");
            assert!(
                process_is_gone(pid, Duration::from_secs(5)),
                "the ssh double {pid} outlived the unwound query"
            );
        }

        /// ssh exits leaving a same-group child on stderr: the query does not
        /// wait for it, and the group sweep after the exit kills it.
        #[test]
        fn remote_query_sweeps_an_in_group_stderr_holder() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("in-group", "main");
            let double = ssh_double(
                &fixture.root.join("ssh"),
                SshBehavior::ExitLeavingStderrHolder,
            );
            use_ssh_double(&repo, "origin", &double);

            // Timed at the query, the unit the bound covers: the resolve's
            // local commands are not deadline-bounded (REMOTE_QUERY_BOUND).
            let started = Instant::now();
            let answer = query_remote_head(
                &repo,
                "origin",
                &RemoteQuery::within(Duration::from_millis(3000)),
            );
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_millis(1500),
                "an in-group stderr holder held the query for {elapsed:?}"
            );
            assert!(
                matches!(
                    answer,
                    RemoteAnswer::Silent(RemoteSilence::Unreachable { .. })
                ),
                "ssh exited without speaking the protocol: {answer:?}"
            );
            let holder = SshDouble::recorded_pid(&double.holder_pid_file).expect("holder pid");
            assert!(
                process_is_gone(holder, Duration::from_secs(5)),
                "the in-group stderr holder {holder} survived the sweep"
            );
        }

        /// A holder that left the group cannot be swept, and the query does
        /// not wait for it: the answer is used, and the fixture kills it.
        #[test]
        fn remote_query_does_not_wait_for_an_escaped_stderr_holder() {
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("escaped", "main");
            let double = ssh_double(
                &fixture.root.join("ssh"),
                SshBehavior::AnswerLeavingEscapedStderrHolder {
                    upload_pack_repo: origin,
                },
            );
            use_ssh_double(&repo, "origin", &double);

            // Timed at the query, the unit the bound covers. The window still
            // includes the fixture's own perl start-up, which the double waits
            // for before it answers; the answer below already proves the
            // query neither waited for the 30 s holder nor reached the bound.
            let started = Instant::now();
            let answer = query_remote_head(
                &repo,
                "origin",
                &RemoteQuery::within(Duration::from_millis(3000)),
            );
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_millis(2500),
                "an escaped stderr holder held the query for {elapsed:?}"
            );
            assert_eq!(answer, RemoteAnswer::Branch("main".into()));

            let holder = SshDouble::recorded_pid(&double.holder_pid_file).expect("holder pid");
            assert!(
                !process_is_gone(holder, Duration::ZERO),
                "the escaped holder {holder} is outside the group, so it is still alive"
            );
            drop(double);
            assert!(
                process_is_gone(holder, Duration::from_secs(5)),
                "dropping the double kills the escaped holder {holder}"
            );
        }

        /// An answer that arrives after the deadline is never used, not even
        /// written later: the default stays on origin/main.
        #[test]
        fn remote_query_never_uses_a_late_answer() {
            const DELAY: Duration = Duration::from_secs(3);
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("late", "main");
            git_run(&repo, &["switch", "-q", "-c", "release"]);
            git_run(&repo, &["push", "-q", "-u", "origin", "release"]);
            git_run(&repo, &["switch", "-q", "main"]);
            git_run(&origin, &["symbolic-ref", "HEAD", "refs/heads/release"]);
            let double = ssh_double(
                &fixture.root.join("ssh"),
                SshBehavior::AnswerAfter {
                    delay: DELAY,
                    upload_pack_repo: origin,
                },
            );
            use_ssh_double(&repo, "origin", &double);

            let snapshot = discover_repository(&repo).unwrap();
            let default = ask_and_apply(&snapshot, END_TO_END_BOUND).unwrap();
            assert_eq!(default.local_branch, "main");
            assert!(
                matches!(
                    default.source,
                    DefaultBranchSource::NameFallback {
                        silence: RemoteSilence::TimedOut,
                        ..
                    }
                ),
                "{:?}",
                default.source
            );
            let pid = started_ssh(&double);
            std::thread::sleep(DELAY + Duration::from_millis(500));
            assert_eq!(
                git_read(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
                (Some(0), "refs/remotes/origin/main".to_owned()),
                "the late answer, release, must never be recorded"
            );
            assert!(
                process_is_gone(pid, Duration::from_secs(5)),
                "the late ssh double {pid} outlived the query"
            );
        }

        /// The group is signalled while the leader is unreaped, then the
        /// leader is reaped; an unobservable leader is reaped, never signalled.
        #[test]
        fn query_cleanup_signals_the_group_before_reaping_the_leader() {
            use crate::git::cleanup_query_group;
            for (leader, expected) in [
                (LeaderState::Running, vec!["signal", "reap"]),
                (LeaderState::Exited, vec!["signal", "reap"]),
                (LeaderState::Unobservable, vec!["reap"]),
            ] {
                let calls = std::cell::RefCell::new(Vec::new());
                cleanup_query_group(
                    leader,
                    || calls.borrow_mut().push("signal"),
                    || calls.borrow_mut().push("reap"),
                );
                assert_eq!(calls.into_inner(), expected, "leader {leader:?}");
            }
        }

        /// A buffer keeps at most its cap and reports the bytes it dropped.
        #[test]
        fn bounded_append_keeps_at_most_the_cap() {
            use crate::git::bounded_append;
            let mut buffer = Vec::new();
            assert!(!bounded_append(&mut buffer, &[1; 10], 15));
            assert_eq!(buffer.len(), 10);
            assert!(bounded_append(&mut buffer, &[2; 10], 15));
            assert_eq!(buffer.len(), 15);
            assert_eq!(&buffer[10..], &[2; 5]);
        }

        /// A pipe that never stops being readable cannot hold off the deadline.
        #[test]
        fn remote_query_deadline_holds_under_a_stderr_flood() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("flood", "main");
            let double = ssh_double(&fixture.root.join("ssh"), SshBehavior::FloodStderr);
            use_ssh_double(&repo, "origin", &double);

            // Timed at the query, the unit the bound covers: the resolve's
            // local commands are not deadline-bounded (REMOTE_QUERY_BOUND).
            let started = Instant::now();
            let answer = query_remote_head(
                &repo,
                "origin",
                &RemoteQuery::within(Duration::from_millis(500)),
            );
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_millis(1500),
                "a stderr flood held off the 500 ms deadline for {elapsed:?}"
            );
            assert_eq!(answer, RemoteAnswer::Silent(RemoteSilence::TimedOut));
            let pid = started_ssh(&double);
            assert!(
                process_is_gone(pid, Duration::from_secs(5)),
                "the flooding ssh double {pid} outlived the query"
            );
        }

        /// A pipe that never stops being readable cannot hold off a cancel.
        #[test]
        fn remote_query_cancel_holds_under_a_stderr_flood() {
            let fixture = GitFixture::new();
            let (repo, _origin) = fixture.pushed("flood-cancel", "main");
            let double = ssh_double(&fixture.root.join("ssh"), SshBehavior::FloodStderr);
            use_ssh_double(&repo, "origin", &double);

            let (result, pid) = propose_then_cancel(&repo, &double);
            assert_eq!(
                result.unwrap_err(),
                DefaultBranchUnavailable::QueryCancelled
            );
            assert!(
                process_is_gone(pid, Duration::from_secs(5)),
                "the flooding ssh double {pid} outlived the cancelled query"
            );
        }

        /// git has answered and exited, complete and valid, but the loop first
        /// observes that exit after the deadline: the answer is not used.
        #[test]
        fn remote_query_ignores_an_answer_first_seen_after_the_deadline() {
            use crate::git::QUERY_FIRST_OBSERVE_DELAY;
            let fixture = GitFixture::new();
            let (repo, origin) = fixture.pushed("first-seen-late", "main");
            let double = ssh_double(
                &fixture.root.join("ssh"),
                SshBehavior::Answer {
                    upload_pack_repo: origin,
                },
            );
            use_ssh_double(&repo, "origin", &double);

            // At the query, so the 200 ms bound starts at the spawn: git
            // answers and exits within the 1500 ms before the loop first looks.
            QUERY_FIRST_OBSERVE_DELAY.with(|delay| delay.set(Some(Duration::from_millis(1500))));
            let answer = query_remote_head(
                &repo,
                "origin",
                &RemoteQuery::within(Duration::from_millis(200)),
            );
            QUERY_FIRST_OBSERVE_DELAY.with(|delay| delay.set(None));
            assert!(
                double.args_file.exists(),
                "the double must have run and answered"
            );
            assert_eq!(
                answer,
                RemoteAnswer::Silent(RemoteSilence::TimedOut),
                "an answer first seen after the deadline was used"
            );
            let pid = started_ssh(&double);
            assert!(
                process_is_gone(pid, Duration::from_secs(5)),
                "the answering ssh double {pid} is still alive"
            );
        }
    }

    /// Local resolver commands never reach the network: no transport, no lazy
    /// fetch, whatever the user or a parent process allows.
    mod local_transport {
        use super::*;
        use crate::git::{local_git, scoped_git};

        /// Whether `oid` is in `repo`'s object store, asked so that the
        /// question itself can never fetch on any git version: its own empty
        /// allow-list, no lazy fetch and `protocol.allow=never`, never through
        /// `local_git`, so a regression there cannot also blind this check.
        fn object_present_without_transport(repo: &Path, oid: &str) -> bool {
            Command::new("git")
                .env_remove("GIT_DIR")
                .env_remove("GIT_COMMON_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env("GIT_ALLOW_PROTOCOL", "")
                .env("GIT_NO_LAZY_FETCH", "1")
                .arg("-C")
                .arg(repo)
                .args(["-c", "protocol.allow=never", "cat-file", "-e", oid])
                .stderr(std::process::Stdio::null())
                .status()
                .expect("run git cat-file")
                .success()
        }

        /// A blobless partial clone whose recorded `origin/HEAD` names commit
        /// X, which the clone never fetched but its promisor origin holds: a
        /// loose `refs/remotes/origin/extra` stands in for a promised commit a
        /// fetch never brought in, the only way to get the shape without a
        /// network fetch. Returns `(clone, X)`.
        fn partial_clone_with_unfetched_head(
            fixture: &GitFixture,
            name: &str,
        ) -> (PathBuf, String) {
            let (work, origin) = fixture.pushed(name, "main");
            git_run(&origin, &["config", "uploadpack.allowFilter", "true"]);
            git_run(
                &origin,
                &["config", "uploadpack.allowAnySHA1InWant", "true"],
            );
            let url = format!("file://{}", origin.display());
            let clone = fixture.root.join(format!("{name}-clone"));
            git_run(
                &fixture.root,
                &[
                    "clone",
                    "-q",
                    "--filter=blob:none",
                    &url,
                    clone.to_str().unwrap(),
                ],
            );
            git_run(&work, &["switch", "-q", "-c", "extra"]);
            std::fs::write(work.join("extra.txt"), "extra\n").unwrap();
            git_run(&work, &["add", "extra.txt"]);
            git_run(&work, &["commit", "-q", "-m", "extra"]);
            git_run(&work, &["push", "-q", "origin", "extra"]);
            let oid = git_run(&work, &["rev-parse", "HEAD"]);

            let loose = clone.join(".git/refs/remotes/origin/extra");
            std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
            std::fs::write(&loose, format!("{oid}\n")).unwrap();
            git_run(
                &clone,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/HEAD",
                    "refs/remotes/origin/extra",
                ],
            );
            assert!(
                !object_present_without_transport(&clone, &oid),
                "the fixture clone must not hold X yet"
            );
            (clone, oid)
        }

        /// The offline resolve on `clone`: its result, and whether X is now present.
        fn offline_resolve_fetched(clone: &Path, oid: &str) -> (bool, bool) {
            let snapshot = discover_repository(clone).unwrap();
            let dangling = matches!(
                resolve_default_branch(&snapshot),
                Err(DefaultBranchUnavailable::DanglingTarget { .. })
            );
            (dangling, object_present_without_transport(clone, oid))
        }

        /// The plain-git control: the promisor would have served X.
        fn plain_git_fetches(clone: &Path, oid: &str) {
            let (status, _) = git_read(
                clone,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/remotes/origin/extra^{commit}",
                ],
            );
            assert_eq!(status, Some(0), "plain git must lazily fetch X");
            assert!(
                object_present_without_transport(clone, oid),
                "the control must have brought X in"
            );
        }

        /// Re-execute this test binary for `test` with `GIT_ALLOW_PROTOCOL=file`
        /// inherited plus `markers`; the child writes its result to `out`.
        fn run_child_with_inherited_allow(
            test: &str,
            markers: &[(&str, &OsStr)],
            out: &Path,
        ) -> String {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture", "--test-threads=1"])
                .env("GIT_ALLOW_PROTOCOL", "file")
                .envs(markers.iter().copied())
                .env(CHILD_OUT, out)
                .output()
                .expect("re-exec the test binary");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "child failed\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
            );
            assert!(
                stdout.contains("1 passed"),
                "the child must have RUN the case:\n{stdout}"
            );
            std::fs::read_to_string(out).expect("the child wrote its result")
        }

        /// Where a re-executed child writes its result.
        const CHILD_OUT: &str = "BAUDE_ALLOW_PROTOCOL_OUT";

        /// On a blobless partial clone whose recorded HEAD names a promised
        /// commit that was never fetched, the offline resolve reads it as
        /// dangling and fetches nothing.
        #[test]
        fn local_resolve_never_lazy_fetches_from_a_promisor() {
            let fixture = GitFixture::new();
            let (clone, oid) = partial_clone_with_unfetched_head(&fixture, "promisor");

            let (dangling, present) = offline_resolve_fetched(&clone, &oid);
            assert!(dangling, "the offline resolve must read X as dangling");
            assert!(!present, "the offline resolve fetched X from the promisor");

            plain_git_fetches(&clone, &oid);
        }

        /// `ls-remote` through each builder, from `repo`: the exit codes of
        /// `local_git` and `scoped_git`, and whether the second printed HEAD.
        fn ls_remote_pair(repo: &Path) -> String {
            let local = local_git(repo)
                .args(["ls-remote", "origin", "HEAD"])
                .output()
                .unwrap();
            let scoped = scoped_git(repo)
                .args(["ls-remote", "origin", "HEAD"])
                .output()
                .unwrap();
            let head = String::from_utf8_lossy(&scoped.stdout)
                .lines()
                .any(|line| line.ends_with("\tHEAD"));
            format!(
                "local={} scoped={} head={head}",
                local.status.success(),
                scoped.status.success()
            )
        }

        /// Marks the child of the transport test: names its repository.
        const ALLOW_PROTOCOL_CHILD: &str = "BAUDE_ALLOW_PROTOCOL_CHILD";

        /// The transport deny holds against a repository `protocol.file.allow`
        /// rule and an inherited `GIT_ALLOW_PROTOCOL` (review cycle 3, 23-03
        /// HIGH). ls-remote reads no objects, so only the deny can fail it.
        #[test]
        fn local_git_denies_transport_despite_allow_overrides() {
            if let Some(repo) = std::env::var_os(ALLOW_PROTOCOL_CHILD) {
                let out = std::env::var_os(CHILD_OUT).expect("child out file");
                std::fs::write(out, ls_remote_pair(Path::new(&repo))).unwrap();
                return;
            }
            let fixture = GitFixture::new();
            let expected = "local=false scoped=true head=true";

            let (rule, _) = fixture.pushed("allow-rule", "main");
            git_run(&rule, &["config", "protocol.file.allow", "always"]);
            assert_eq!(ls_remote_pair(&rule), expected, "repository allow rule");

            let (inherited, _) = fixture.pushed("allow-env", "main");
            let result = run_child_with_inherited_allow(
                "git::tests::local_transport::local_git_denies_transport_despite_allow_overrides",
                &[(ALLOW_PROTOCOL_CHILD, inherited.as_os_str())],
                &fixture.root.join("allow-env.result"),
            );
            assert_eq!(result, expected, "inherited GIT_ALLOW_PROTOCOL=file");
        }

        /// Marks the child of the lazy-fetch override test: names its clone.
        const LAZY_FETCH_CHILD: &str = "BAUDE_LAZY_FETCH_CHILD";
        /// The clone's missing commit, for the child.
        const LAZY_FETCH_OID: &str = "BAUDE_LAZY_FETCH_OID";

        /// The partial-clone resolve still fetches nothing under a repository
        /// allow rule or an inherited allow-list.
        #[test]
        fn local_resolve_never_lazy_fetches_despite_allow_overrides() {
            if let Some(clone) = std::env::var_os(LAZY_FETCH_CHILD) {
                let oid = std::env::var(LAZY_FETCH_OID).expect("child oid");
                let out = std::env::var_os(CHILD_OUT).expect("child out file");
                let (dangling, present) = offline_resolve_fetched(Path::new(&clone), &oid);
                std::fs::write(out, format!("dangling={dangling} present={present}")).unwrap();
                return;
            }
            let fixture = GitFixture::new();

            let (rule, oid) = partial_clone_with_unfetched_head(&fixture, "lazy-rule");
            git_run(&rule, &["config", "protocol.file.allow", "always"]);
            assert_eq!(
                offline_resolve_fetched(&rule, &oid),
                (true, false),
                "repository allow rule: dangling, and X still missing"
            );
            plain_git_fetches(&rule, &oid);

            let (inherited, oid) = partial_clone_with_unfetched_head(&fixture, "lazy-env");
            let result = run_child_with_inherited_allow(
                "git::tests::local_transport::local_resolve_never_lazy_fetches_despite_allow_overrides",
                &[
                    (LAZY_FETCH_CHILD, inherited.as_os_str()),
                    (LAZY_FETCH_OID, OsStr::new(&oid)),
                ],
                &fixture.root.join("lazy-env.result"),
            );
            assert_eq!(
                result, "dangling=true present=false",
                "inherited GIT_ALLOW_PROTOCOL=file"
            );
            plain_git_fetches(&inherited, &oid);
        }
    }

    #[test]
    fn foreign_workspace_names_only_another_workspaces_directory() {
        let fixture = GitFixture::new();
        let base = fixture.root.join("managed");
        std::fs::create_dir_all(base.join("smoke/repository-1/primary-3")).unwrap();
        std::fs::create_dir_all(base.join("claude/repository-1/primary-1")).unwrap();
        let scope = ManagedScope::new(&base, "claude");

        assert_eq!(
            scope.foreign_workspace(&base.join("smoke/repository-1/primary-3")),
            Some("smoke".into())
        );
        // Git reports the canonical spelling; the root may not be canonical.
        assert_eq!(
            scope.foreign_workspace(
                &base
                    .join("smoke/repository-1/primary-3")
                    .canonicalize()
                    .unwrap()
            ),
            Some("smoke".into())
        );
        assert_eq!(
            scope.foreign_workspace(&base.join("claude/repository-1/primary-1")),
            None
        );
        assert_eq!(scope.foreign_workspace(&base), None);
        assert_eq!(
            scope.foreign_workspace(&fixture.root.join("elsewhere")),
            None
        );
        // A workspace whose name only starts like ours is still another one.
        assert_eq!(
            scope.foreign_workspace(&base.join("claude-smoke/repository-1")),
            Some("claude-smoke".into())
        );
    }

    mod default_worktree {
        use super::*;

        /// A repository whose resolved default `main` is a local branch no
        /// worktree holds: the main checkout stays on `topic`.
        fn vacant_main_default(fixture: &GitFixture, name: &str) -> (PathBuf, DefaultBranch) {
            let repo = fixture.repo(name);
            git_ok(&repo, &[OsStr::new("branch"), OsStr::new("main")]);
            fixture.remote_head(&repo, "origin", "main");
            let default = resolve_default_branch(&discover_repository(&repo).unwrap()).unwrap();
            assert_eq!(default.local_ref, "refs/heads/main");
            (repo, default)
        }

        /// Review 24-03 HIGH: compensation starts at the add boundary. A
        /// failure injected after `git worktree add` succeeded, before the
        /// helper returns, removes that worktree with plain `git worktree
        /// remove` and returns the injected error.
        #[test]
        fn ensure_default_compensates_a_failure_inside_the_helper() {
            let fixture = GitFixture::new();
            let (repo, default) = vacant_main_default(&fixture, "inner compensation");
            let snapshot = discover_repository(&repo).unwrap();
            let managed = fixture.root.join("inner-managed/primary-1");
            let before = crate::testing::worktree_porcelain(&repo);

            let error = ensure_default_worktree_with_post_add_hook(
                &snapshot,
                &default,
                &managed,
                &unscoped(),
                |path| {
                    assert!(path.is_dir(), "the hook runs after the add");
                    Err(EnsureDefaultWorktreeError::Verification(
                        "injected after add".into(),
                    ))
                },
            )
            .unwrap_err();

            assert!(
                matches!(&error, EnsureDefaultWorktreeError::Verification(detail)
                    if detail == "injected after add"),
                "{error:?}"
            );
            assert!(!managed.exists(), "no worktree is left at the managed path");
            assert_eq!(crate::testing::worktree_porcelain(&repo), before);
            git_ok(
                &repo,
                &[
                    OsStr::new("rev-parse"),
                    OsStr::new("--verify"),
                    OsStr::new("refs/heads/main^{commit}"),
                ],
            );
        }

        /// When the compensating plain removal fails too, here because the
        /// new worktree holds an untracked file, the helper says so with
        /// `Uncompensated` naming the managed path, and the worktree stays.
        #[test]
        fn ensure_default_compensates_reports_an_uncompensated_worktree() {
            let fixture = GitFixture::new();
            let (repo, default) = vacant_main_default(&fixture, "inner uncompensated");
            let snapshot = discover_repository(&repo).unwrap();
            let managed = fixture.root.join("inner-stranded/primary-1");

            let error = ensure_default_worktree_with_post_add_hook(
                &snapshot,
                &default,
                &managed,
                &unscoped(),
                |path| {
                    std::fs::write(path.join("untracked"), b"retain me\n").unwrap();
                    Err(EnsureDefaultWorktreeError::Verification(
                        "injected after add".into(),
                    ))
                },
            )
            .unwrap_err();

            assert!(
                matches!(&error, EnsureDefaultWorktreeError::Uncompensated { path, .. }
                    if path == &managed),
                "{error:?}"
            );
            let canonical = managed.canonicalize().unwrap();
            assert!(discover_repository(&repo)
                .unwrap()
                .worktrees
                .iter()
                .any(|record| record.path == canonical));
            assert!(managed.join("untracked").is_file());
        }

        #[test]
        fn reuses_main_then_existing_linked_worktree() {
            let fixture = GitFixture::new();
            let main = fixture.repo("main default");
            fixture.remote_head(&main, "origin", "topic");
            let snapshot = discover_repository(&main).unwrap();
            let default = resolve_default_branch(&snapshot).unwrap();
            assert!(matches!(
                ensure_default_worktree(&snapshot, &default, &fixture.root.join("unused"), &unscoped())
                    .unwrap(),
                DefaultWorktreeOutcome::Main(record) if record.path == main.canonicalize().unwrap()
            ));

            let linked_repo = fixture.repo("linked default");
            fixture.remote_head(&linked_repo, "origin", "team/default");
            let linked = fixture.linked_worktree(&linked_repo, "external default", "team/default");
            let snapshot = discover_repository(&linked_repo).unwrap();
            let default = resolve_default_branch(&snapshot).unwrap();
            assert!(matches!(
                ensure_default_worktree(&snapshot, &default, &fixture.root.join("also unused"), &unscoped())
                    .unwrap(),
                DefaultWorktreeOutcome::ExistingLinked(record)
                    if record.path == linked.canonicalize().unwrap()
            ));
        }

        /// #127: another workspace added the same repository and its managed
        /// default worktree holds the branch. Git's inventory is shared, so this
        /// workspace sees it, and must refuse it rather than record it as its own.
        #[test]
        fn refuses_a_default_held_by_another_workspaces_managed_worktree() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("held default");
            fixture.remote_head(&repo, "origin", "trunk");
            let held =
                fixture.linked_worktree(&repo, "managed/smoke/repository-1/primary-3", "trunk");
            let snapshot = discover_repository(&repo).unwrap();
            let default = resolve_default_branch(&snapshot).unwrap();
            let before = snapshot.worktrees.len();
            let managed = fixture.root.join("managed/claude/repository-1/primary-1");
            let scope = ManagedScope::new(fixture.root.join("managed"), "claude");

            let error = ensure_default_worktree(&snapshot, &default, &managed, &scope).unwrap_err();
            let EnsureDefaultWorktreeError::HeldByOtherWorkspace(found) = &error else {
                panic!("expected a refusal naming the other workspace, got {error:?}");
            };
            assert_eq!(found.workspace, "smoke");
            assert_eq!(found.branch, "trunk");
            assert_eq!(found.path, held.canonicalize().unwrap());
            let message = error.to_string();
            assert!(message.contains("workspace smoke"), "{message}");
            assert!(!managed.exists());
            assert_eq!(discover_repository(&repo).unwrap().worktrees.len(), before);

            // The workspace that owns the worktree still reuses it.
            let own = ManagedScope::new(fixture.root.join("managed"), "smoke");
            assert!(matches!(
                ensure_default_worktree(&snapshot, &default, &managed, &own).unwrap(),
                DefaultWorktreeOutcome::ExistingLinked(record)
                    if record.path == held.canonicalize().unwrap()
            ));
        }

        #[test]
        fn creates_verified_default_without_mutating_main_checkout() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("creation");
            git_ok(&repo, &[OsStr::new("branch"), OsStr::new("team/default")]);
            fixture.remote_head(&repo, "origin", "team/default");
            let before_head = git_ok(&repo, &[OsStr::new("symbolic-ref"), OsStr::new("HEAD")]);
            let before_status = git_ok(
                &repo,
                &[
                    OsStr::new("status"),
                    OsStr::new("--porcelain"),
                    OsStr::new("-z"),
                ],
            );
            let before_file = std::fs::read(repo.join("tracked.txt")).unwrap();
            let before_index = std::fs::read(repo.join(".git/index")).unwrap();

            let snapshot = discover_repository(&repo).unwrap();
            let default = resolve_default_branch(&snapshot).unwrap();
            let managed = fixture.root.join("managed/default");
            let outcome =
                ensure_default_worktree(&snapshot, &default, &managed, &unscoped()).unwrap();
            assert!(matches!(
                outcome,
                DefaultWorktreeOutcome::CreatedManaged(record)
                    if record.path == managed.canonicalize().unwrap()
                        && record.branch.as_deref() == Some("refs/heads/team/default")
            ));

            assert_eq!(
                git_ok(&repo, &[OsStr::new("symbolic-ref"), OsStr::new("HEAD")]),
                before_head
            );
            assert_eq!(
                git_ok(
                    &repo,
                    &[
                        OsStr::new("status"),
                        OsStr::new("--porcelain"),
                        OsStr::new("-z")
                    ],
                ),
                before_status
            );
            assert_eq!(
                std::fs::read(repo.join("tracked.txt")).unwrap(),
                before_file
            );
            assert_eq!(
                std::fs::read(repo.join(".git/index")).unwrap(),
                before_index
            );
        }

        #[test]
        fn creates_local_branch_from_exact_verified_remote_source() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("remote source");
            fixture.remote_head(&repo, "origin", "team/default");
            let snapshot = discover_repository(&repo).unwrap();
            let default = resolve_default_branch(&snapshot).unwrap();
            let managed = fixture.root.join("remote-created");

            let outcome =
                ensure_default_worktree(&snapshot, &default, &managed, &unscoped()).unwrap();
            assert!(matches!(outcome, DefaultWorktreeOutcome::CreatedManaged(_)));
            git_ok(
                &repo,
                &[
                    OsStr::new("rev-parse"),
                    OsStr::new("--verify"),
                    OsStr::new("refs/heads/team/default^{commit}"),
                ],
            );
        }

        #[test]
        fn rejects_unregistered_managed_path_collision() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("collision");
            git_ok(&repo, &[OsStr::new("branch"), OsStr::new("trunk")]);
            fixture.remote_head(&repo, "origin", "trunk");
            let collision = fixture.root.join("collision path");
            std::fs::create_dir(&collision).unwrap();
            let snapshot = discover_repository(&repo).unwrap();
            let default = resolve_default_branch(&snapshot).unwrap();

            let error = ensure_default_worktree(&snapshot, &default, &collision, &unscoped())
                .unwrap_err()
                .to_string();
            assert!(error.contains("collision"));
            assert!(discover_repository(&collision).is_err());
        }
    }

    mod lifecycle {
        use super::*;

        mod removal_preflight {
            use super::*;

            fn linked_for_status(fixture: &GitFixture, label: &str) -> (PathBuf, PathBuf) {
                let repo = fixture.repo(format!("{label} repo"));
                let linked = fixture.linked_worktree(
                    &repo,
                    format!("{label} linked"),
                    &format!("{}-branch", label.replace(' ', "-")),
                );
                (repo, linked)
            }

            fn blockers(path: &Path) -> Vec<RemovalBlocker> {
                inspect_removal_status(path).expect("status inspection must be conclusive")
            }

            #[test]
            fn status_command_is_config_independent_and_complete() {
                let arguments: Vec<_> = removal_status_arguments()
                    .iter()
                    .map(|argument| argument.to_string_lossy().into_owned())
                    .collect();
                assert_eq!(
                    arguments,
                    [
                        "--no-optional-locks",
                        "status",
                        "--porcelain=v2",
                        "-z",
                        "--untracked-files=all",
                        "--ignore-submodules=none",
                        "--ignored=matching",
                    ]
                );
            }

            #[test]
            fn staged_and_unstaged_changes_are_distinct_blockers() {
                let fixture = GitFixture::new();

                let (_, staged_add) = linked_for_status(&fixture, "staged-add");
                std::fs::write(staged_add.join("added.txt"), b"added\n").unwrap();
                git_ok(&staged_add, &[OsStr::new("add"), OsStr::new("added.txt")]);
                assert!(blockers(&staged_add)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::StagedAdd { .. })));

                let (_, staged_delete) = linked_for_status(&fixture, "staged-delete");
                git_ok(
                    &staged_delete,
                    &[OsStr::new("rm"), OsStr::new("tracked.txt")],
                );
                assert!(blockers(&staged_delete)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::StagedDelete { .. })));

                let (_, staged_rename) = linked_for_status(&fixture, "staged-rename");
                git_ok(
                    &staged_rename,
                    &[
                        OsStr::new("mv"),
                        OsStr::new("tracked.txt"),
                        OsStr::new("renamed.txt"),
                    ],
                );
                assert!(blockers(&staged_rename)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::StagedRename { .. })));

                let (_, unstaged_edit) = linked_for_status(&fixture, "unstaged-edit");
                std::fs::write(unstaged_edit.join("tracked.txt"), b"changed\n").unwrap();
                assert!(blockers(&unstaged_edit)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::UnstagedModification { .. })));

                let (_, unstaged_delete) = linked_for_status(&fixture, "unstaged-delete");
                std::fs::remove_file(unstaged_delete.join("tracked.txt")).unwrap();
                assert!(blockers(&unstaged_delete)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::UnstagedDelete { .. })));
            }

            #[test]
            fn untracked_ignored_conflicted_and_unusual_names_block() {
                let fixture = GitFixture::new();

                let (_, untracked) = linked_for_status(&fixture, "untracked");
                std::fs::create_dir(untracked.join("new dir")).unwrap();
                std::fs::write(untracked.join("new dir/file.txt"), b"new\n").unwrap();
                assert!(blockers(&untracked)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::Untracked { .. })));

                let ignored_repo = fixture.repo("ignored repo");
                std::fs::write(ignored_repo.join(".gitignore"), b"ignored*\n").unwrap();
                git_ok(
                    &ignored_repo,
                    &[OsStr::new("add"), OsStr::new(".gitignore")],
                );
                git_ok(
                    &ignored_repo,
                    &[OsStr::new("commit"), OsStr::new("-m"), OsStr::new("ignore")],
                );
                let ignored =
                    fixture.linked_worktree(&ignored_repo, "ignored linked", "ignored-branch");
                std::fs::create_dir(ignored.join("ignored-dir")).unwrap();
                std::fs::write(ignored.join("ignored-dir/file"), b"ignored\n").unwrap();
                std::fs::write(ignored.join("ignored-file"), b"ignored\n").unwrap();
                assert!(blockers(&ignored)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::Ignored { .. })));

                let conflict_repo = fixture.repo("conflict repo");
                let conflict =
                    fixture.linked_worktree(&conflict_repo, "conflict linked", "conflict-branch");
                std::fs::write(conflict.join("tracked.txt"), b"linked\n").unwrap();
                git_ok(
                    &conflict,
                    &[
                        OsStr::new("commit"),
                        OsStr::new("-am"),
                        OsStr::new("linked"),
                    ],
                );
                std::fs::write(conflict_repo.join("tracked.txt"), b"main\n").unwrap();
                git_ok(
                    &conflict_repo,
                    &[OsStr::new("commit"), OsStr::new("-am"), OsStr::new("main")],
                );
                let merge = Command::new("git")
                    .arg("-C")
                    .arg(&conflict)
                    .args(["merge", "topic"])
                    .output()
                    .unwrap();
                assert!(!merge.status.success());
                assert!(blockers(&conflict)
                    .iter()
                    .any(|blocker| matches!(blocker, RemovalBlocker::Conflict { .. })));

                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    let (_, unusual) = linked_for_status(&fixture, "unusual");
                    let name = OsStr::from_bytes(b"line\nspace name");
                    std::fs::write(unusual.join(name), b"unusual\n").unwrap();
                    assert!(blockers(&unusual).iter().any(|blocker| {
                        matches!(blocker, RemovalBlocker::Untracked { path } if path == b"line\nspace name")
                    }));
                }
            }

            #[test]
            fn only_empty_valid_status_is_clean_and_malformed_output_fails_closed() {
                assert_eq!(parse_removal_status(b"").unwrap(), Vec::new());
                for malformed in [
                    b"x unknown\0".as_slice(),
                    b"?\0".as_slice(),
                    b"1 M. N... too few\0".as_slice(),
                    b"2 R. N... 100644 100644 100644 a b R100 path\0".as_slice(),
                    b"1 \xff. N... 100644 100644 100644 a b path\0".as_slice(),
                    b"? unterminated".as_slice(),
                ] {
                    assert!(matches!(
                        parse_removal_status(malformed),
                        Err(InspectionError::MalformedStatus(_))
                    ));
                }
            }

            #[test]
            fn process_start_and_nonzero_status_are_indeterminate() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("command failures");
                assert!(matches!(
                    inspect_removal_status_with_program(
                        &repo,
                        OsStr::new("baude-definitely-missing-git")
                    ),
                    Err(InspectionError::CommandStart { .. })
                ));

                let ordinary = fixture.root.join("not a repository");
                std::fs::create_dir(&ordinary).unwrap();
                assert!(matches!(
                    inspect_removal_status(&ordinary),
                    Err(InspectionError::GitCommand { .. })
                ));
            }
        }

        mod removal_topology {
            use super::*;
            use crate::repository::{
                CheckoutHealth, CheckoutLifecycle, CheckoutRole, PersistedPath, RepositoryState,
                RetainedSessionState, SavedCheckout,
            };

            pub(super) fn saved_checkout(
                path: &Path,
                branch: &str,
                managed: bool,
            ) -> SavedCheckout {
                let mut state = RepositoryState::default();
                let repository_key = state.allocate_repository_key().unwrap();
                let checkout_key = state.allocate_checkout_key().unwrap();
                SavedCheckout {
                    key: checkout_key,
                    repository_key,
                    role: CheckoutRole::ManagedBranch,
                    managed_by_baude: managed,
                    observed_path: PersistedPath::from_path(path),
                    observed_branch: Some(branch.to_owned()),
                    first_seen_order: state.allocate_first_seen_order().unwrap(),
                    lifecycle: CheckoutLifecycle::Active,
                    owned_runtime: None,
                    active_intent: true,
                    session: RetainedSessionState {
                        name: "managed".into(),
                        cwd: PersistedPath::from_path(path),
                        repo_root: PersistedPath::from_path(path),
                        branch: Some(branch.to_owned()),
                        is_worktree: true,
                        shell_open: false,
                        archived: false,
                        archived_by_user: false,
                        resume_id: None,
                    },
                    health: CheckoutHealth::Available,
                }
            }

            fn linked_target(
                fixture: &GitFixture,
                label: &str,
            ) -> (PathBuf, PathBuf, PathBuf, String, SavedCheckout) {
                let repo = fixture.repo(format!("{label} repo"));
                let linked = fixture.linked_worktree(
                    &repo,
                    format!("{label} linked"),
                    &format!("{}-branch", label.replace(' ', "-")),
                );
                let snapshot = discover_repository(&linked).unwrap();
                let branch = snapshot.selected_worktree.branch.clone().unwrap();
                let checkout = saved_checkout(&linked, &branch, true);
                (repo, linked, snapshot.common_dir, branch, checkout)
            }

            fn assert_blocked(safety: RemovalSafety, expected: RemovalBlocker) {
                match safety {
                    RemovalSafety::Blocked(blockers) => assert!(blockers.contains(&expected)),
                    RemovalSafety::Safe(_) => panic!("unsafe target received a removal token"),
                }
            }

            #[test]
            fn only_exact_managed_linked_topology_produces_an_opaque_target() {
                let fixture = GitFixture::new();
                let (repo, linked, common, branch, checkout) =
                    linked_target(&fixture, "safe topology");
                let expected_oid = String::from_utf8(git_ok(
                    &linked,
                    &[
                        OsStr::new("rev-parse"),
                        OsStr::new("--verify"),
                        OsStr::new("HEAD"),
                    ],
                ))
                .unwrap()
                .trim()
                .to_owned();

                let target = match inspect_removal(&common, &checkout).unwrap() {
                    RemovalSafety::Safe(target) => target,
                    RemovalSafety::Blocked(blockers) => {
                        panic!("clean target blocked: {blockers:?}")
                    }
                };
                assert_eq!(target.path(), linked.canonicalize().unwrap());
                assert_eq!(target.common_dir(), common);
                assert_eq!(target.main_worktree(), repo.canonicalize().unwrap());
                assert_eq!(target.branch_ref(), branch);
                assert_eq!(target.branch_oid(), expected_oid);
            }

            #[test]
            fn main_external_locked_detached_and_stale_facts_never_become_safe() {
                let fixture = GitFixture::new();

                let main = fixture.repo("main target");
                let main_snapshot = discover_repository(&main).unwrap();
                let main_branch = main_snapshot.selected_worktree.branch.clone().unwrap();
                let main_checkout = saved_checkout(&main, &main_branch, true);
                assert_blocked(
                    inspect_removal(&main_snapshot.common_dir, &main_checkout).unwrap(),
                    RemovalBlocker::MainWorktree,
                );

                let (_, linked, common, branch, mut checkout) =
                    linked_target(&fixture, "external target");
                checkout.managed_by_baude = false;
                assert_blocked(
                    inspect_removal(&common, &checkout).unwrap(),
                    RemovalBlocker::NotManaged,
                );

                checkout.managed_by_baude = true;
                git_ok(
                    &linked,
                    &[
                        OsStr::new("worktree"),
                        OsStr::new("lock"),
                        linked.as_os_str(),
                    ],
                );
                assert_blocked(
                    inspect_removal(&common, &checkout).unwrap(),
                    RemovalBlocker::Locked,
                );
                git_ok(
                    &linked,
                    &[
                        OsStr::new("worktree"),
                        OsStr::new("unlock"),
                        linked.as_os_str(),
                    ],
                );

                git_ok(&linked, &[OsStr::new("checkout"), OsStr::new("--detach")]);
                assert_blocked(
                    inspect_removal(&common, &checkout).unwrap(),
                    RemovalBlocker::Detached,
                );

                let (_, fresh_linked, fresh_common, fresh_branch, fresh_checkout) =
                    linked_target(&fixture, "stale target");
                assert_blocked(
                    inspect_removal(Path::new("/definitely/different/common"), &fresh_checkout)
                        .unwrap(),
                    RemovalBlocker::IdentityChanged,
                );
                let changed = saved_checkout(&fresh_linked, "refs/heads/other", true);
                assert_blocked(
                    inspect_removal(&fresh_common, &changed).unwrap(),
                    RemovalBlocker::BranchChanged,
                );

                let moved = fixture.root.join("moved outside git");
                std::fs::rename(&fresh_linked, &moved).unwrap();
                let moved_checkout = saved_checkout(&moved, &fresh_branch, true);
                assert!(inspect_removal(&fresh_common, &moved_checkout).is_err());

                assert_ne!(branch, fresh_branch);
            }

            #[test]
            fn every_submodule_row_blocks_and_malformed_or_failing_output_is_indeterminate() {
                let oid = b"0123456789012345678901234567890123456789";
                for status in *b" -+U" {
                    let mut row = vec![status];
                    row.extend_from_slice(oid);
                    row.extend_from_slice(b" modules/child (heads/main)\n");
                    assert_eq!(
                        parse_submodule_status(&row).unwrap(),
                        vec![RemovalBlocker::SubmodulePresent {
                            path: b"modules/child".to_vec(),
                            status,
                        }]
                    );
                }
                let nested = format!(
                    " {} modules/parent (heads/main)\n-{} modules/parent/nested\n",
                    String::from_utf8_lossy(oid),
                    String::from_utf8_lossy(oid)
                );
                assert_eq!(parse_submodule_status(nested.as_bytes()).unwrap().len(), 2);
                for malformed in [
                    b"x0123456789012345678901234567890123456789 path\n".as_slice(),
                    b" 0123 path\n".as_slice(),
                    b" 0123456789012345678901234567890123456789\n".as_slice(),
                    b" 0123456789012345678901234567890123456789 path".as_slice(),
                ] {
                    assert!(matches!(
                        parse_submodule_status(malformed),
                        Err(InspectionError::MalformedSubmoduleStatus(_))
                    ));
                }

                let fixture = GitFixture::new();
                let repo = fixture.repo("submodule command failures");
                assert!(matches!(
                    inspect_submodules_with_program(
                        &repo,
                        OsStr::new("baude-definitely-missing-git")
                    ),
                    Err(InspectionError::CommandStart { .. })
                ));
                let ordinary = fixture.root.join("ordinary submodule path");
                std::fs::create_dir(&ordinary).unwrap();
                assert!(matches!(
                    inspect_submodules(&ordinary),
                    Err(InspectionError::GitCommand { .. })
                ));
            }

            #[test]
            fn a_recorded_clean_submodule_blocks_real_git_removal_preflight() {
                let fixture = GitFixture::new();
                let submodule = fixture.repo("submodule source");
                let (_, linked, common, _, checkout) =
                    linked_target(&fixture, "submodule superproject");
                git_ok(
                    &linked,
                    &[
                        OsStr::new("-c"),
                        OsStr::new("protocol.file.allow=always"),
                        OsStr::new("submodule"),
                        OsStr::new("add"),
                        submodule.as_os_str(),
                        OsStr::new("modules/child"),
                    ],
                );
                git_ok(
                    &linked,
                    &[
                        OsStr::new("commit"),
                        OsStr::new("-am"),
                        OsStr::new("submodule"),
                    ],
                );

                let safety = inspect_removal(&common, &checkout).unwrap();
                match safety {
                    RemovalSafety::Blocked(blockers) => assert!(blockers.iter().any(|blocker| {
                        matches!(blocker, RemovalBlocker::SubmodulePresent { path, status: b' ' }
                            if path == b"modules/child")
                    })),
                    RemovalSafety::Safe(_) => panic!("recorded submodule received removal token"),
                }
            }
        }

        mod remove_postconditions {
            use super::*;

            fn verified_target(
                fixture: &GitFixture,
                label: &str,
            ) -> (
                PathBuf,
                PathBuf,
                String,
                String,
                crate::git::VerifiedRemovalTarget,
            ) {
                let repo = fixture.repo(format!("{label} repo"));
                let linked = fixture.linked_worktree(
                    &repo,
                    format!("{label} linked"),
                    &format!("{}-branch", label.replace(' ', "-")),
                );
                let snapshot = discover_repository(&linked).unwrap();
                let branch = snapshot.selected_worktree.branch.clone().unwrap();
                let checkout = removal_topology::saved_checkout(&linked, &branch, true);
                let target = match inspect_removal(&snapshot.common_dir, &checkout).unwrap() {
                    RemovalSafety::Safe(target) => target,
                    RemovalSafety::Blocked(blockers) => {
                        panic!("clean target blocked: {blockers:?}")
                    }
                };
                let linked = target.path().to_path_buf();
                let oid = target.branch_oid().to_owned();
                (repo, linked, branch, oid, target)
            }

            #[test]
            fn baude_seeded_artifacts_are_exempt_and_cleared_by_plain_removal() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("seed exemption repo");
                let linked =
                    fixture.linked_worktree(&repo, "seed exemption linked", "seed-exemption");
                // Seed what production seeds: under the harness `current_exe()`
                // is `target/debug/deps/baude-<hash>`, which baude does not
                // recognize as its own (#78). The scoped guard supplies the
                // production shape and reverts when it drops.
                let _hook = crate::testing::TestRedirect::with_hook_command("/opt/baude hook");
                crate::hook::seed_settings(&linked);
                std::fs::write(
                    linked.join(".mcp.json"),
                    crate::permission::mcp_server_config("/opt/baude").to_string(),
                )
                .unwrap();
                let snapshot = discover_repository(&linked).unwrap();
                let branch = snapshot.selected_worktree.branch.clone().unwrap();
                let checkout = removal_topology::saved_checkout(&linked, &branch, true);

                // A user file blocks even while both pure seeds sit beside it,
                // and the seeds themselves contribute no blocker.
                std::fs::write(linked.join("user-work"), b"unsaved\n").unwrap();
                match inspect_removal(&snapshot.common_dir, &checkout).unwrap() {
                    RemovalSafety::Blocked(blockers) => {
                        assert_eq!(blockers.len(), 1, "got: {blockers:?}");
                        assert!(matches!(
                            &blockers[0],
                            RemovalBlocker::Untracked { path } if path == b"user-work"
                        ));
                    }
                    RemovalSafety::Safe(_) => panic!("a user file must block removal"),
                }
                std::fs::remove_file(linked.join("user-work")).unwrap();

                // A user-modified seed regains its blocking authority.
                let settings = linked.join(".claude").join("settings.local.json");
                let pure = std::fs::read_to_string(&settings).unwrap();
                let mut edited: serde_json::Value = serde_json::from_str(&pure).unwrap();
                edited["statusLine"] = serde_json::json!({ "type": "command" });
                std::fs::write(&settings, edited.to_string()).unwrap();
                assert!(matches!(
                    inspect_removal(&snapshot.common_dir, &checkout).unwrap(),
                    RemovalSafety::Blocked(_)
                ));
                std::fs::write(&settings, pure).unwrap();

                // Pure seeds alone verify as safe, and plain non-force removal
                // clears them itself — no manual deletion step.
                let target = match inspect_removal(&snapshot.common_dir, &checkout).unwrap() {
                    RemovalSafety::Safe(target) => target,
                    RemovalSafety::Blocked(blockers) => {
                        panic!("pure seeds blocked removal: {blockers:?}")
                    }
                };
                let outcome = remove_verified_worktree(&target).unwrap();
                assert_eq!(outcome.removed_path(), target.path());
                assert!(!target.path().exists());
                assert!(repo.is_dir());
            }

            #[test]
            fn plain_remove_preserves_exact_branch_parent_and_sibling() {
                let fixture = GitFixture::new();
                let (repo, linked, branch, oid, target) =
                    verified_target(&fixture, "remove postconditions");
                let sibling = fixture
                    .linked_worktree(&repo, "preserved sibling", "sibling-branch")
                    .canonicalize()
                    .unwrap();
                let arguments = verified_remove_arguments();
                assert_eq!(
                    arguments,
                    [
                        OsStr::new("worktree"),
                        OsStr::new("remove"),
                        OsStr::new("--")
                    ]
                );
                assert!(!arguments.contains(&OsStr::new("--force")));

                let outcome = remove_verified_worktree(&target).unwrap();

                assert_eq!(outcome.removed_path(), linked);
                assert_eq!(outcome.branch_ref(), branch);
                assert_eq!(outcome.branch_oid(), oid);
                assert!(repo.is_dir());
                assert!(sibling.is_dir());
                assert!(!linked.exists());
                let fresh = discover_repository(&repo).unwrap();
                assert!(fresh.worktrees.iter().all(|record| record.path != linked));
                assert!(fresh.worktrees.iter().any(|record| record.path == sibling));
            }

            #[test]
            fn recreated_path_is_reported_and_never_recursively_deleted() {
                let fixture = GitFixture::new();
                let (_, linked, _, _, target) = verified_target(&fixture, "recreated path");

                let error = remove_verified_worktree_with_post_remove_hook(&target, || {
                    std::fs::create_dir(&linked).unwrap();
                    std::fs::write(linked.join("external-evidence"), b"keep me\n").unwrap();
                })
                .unwrap_err();

                assert!(matches!(
                    error,
                    RemoveVerifiedError::Postcondition(RemovalPostconditionFailure::PathPresent(path))
                        if path == linked
                ));
                assert_eq!(
                    std::fs::read(linked.join("external-evidence")).unwrap(),
                    b"keep me\n"
                );
            }

            #[test]
            fn externally_recreated_git_worktree_is_reported_and_preserved() {
                let fixture = GitFixture::new();
                let (repo, linked, branch, _, target) =
                    verified_target(&fixture, "recreated git worktree");
                let short_branch = branch.strip_prefix("refs/heads/").unwrap().to_owned();

                let error = remove_verified_worktree_with_post_remove_hook(&target, || {
                    git_ok(
                        &repo,
                        &[
                            OsStr::new("worktree"),
                            OsStr::new("add"),
                            OsStr::new("--"),
                            linked.as_os_str(),
                            OsStr::new(&short_branch),
                        ],
                    );
                })
                .unwrap_err();

                assert!(matches!(
                    error,
                    RemoveVerifiedError::Postcondition(
                        RemovalPostconditionFailure::InventoryStillPresent(path)
                    ) if path == linked
                ));
                assert!(linked.is_dir());
                assert!(discover_repository(&repo)
                    .unwrap()
                    .worktrees
                    .iter()
                    .any(|record| record.path == linked));
            }

            #[test]
            fn changed_branch_oid_after_git_remove_is_visible_degradation() {
                let fixture = GitFixture::new();
                let (repo, _, branch, oid, target) = verified_target(&fixture, "changed branch");
                std::fs::write(repo.join("later"), b"later\n").unwrap();
                git_ok(&repo, &[OsStr::new("add"), OsStr::new("later")]);
                git_ok(
                    &repo,
                    &[OsStr::new("commit"), OsStr::new("-m"), OsStr::new("later")],
                );
                let later = git_ok(&repo, &[OsStr::new("rev-parse"), OsStr::new("HEAD")]);
                let later = String::from_utf8(later).unwrap().trim().to_owned();

                let error = remove_verified_worktree_with_post_remove_hook(&target, || {
                    git_ok(
                        &repo,
                        &[
                            OsStr::new("branch"),
                            OsStr::new("-f"),
                            OsStr::new(branch.strip_prefix("refs/heads/").unwrap()),
                            OsStr::new(&later),
                        ],
                    );
                })
                .unwrap_err();

                assert!(matches!(
                    error,
                    RemoveVerifiedError::Postcondition(
                        RemovalPostconditionFailure::BranchChanged { expected, observed }
                    ) if expected == oid && observed == later
                ));
            }
        }

        mod branch_activation {
            use super::*;

            #[test]
            fn new_branch_from_child_starts_at_freshly_verified_default() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("new branch base");
                git_ok(&repo, &[OsStr::new("branch"), OsStr::new("trunk")]);
                fixture.remote_head(&repo, "origin", "trunk");
                let child = fixture.linked_worktree(&repo, "request child", "caller-feature");
                std::fs::write(child.join("child-only"), b"different head\n").unwrap();
                git_ok(&child, &[OsStr::new("add"), OsStr::new("child-only")]);
                git_ok(
                    &child,
                    &[OsStr::new("commit"), OsStr::new("-m"), OsStr::new("child")],
                );
                let default_oid = git_ok(
                    &repo,
                    &[
                        OsStr::new("rev-parse"),
                        OsStr::new("refs/heads/trunk^{commit}"),
                    ],
                );
                let child_oid = git_ok(&child, &[OsStr::new("rev-parse"), OsStr::new("HEAD")]);
                assert_ne!(default_oid, child_oid);

                let managed = fixture.root.join("managed/new literal");
                let outcome =
                    activate_branch(&child, "feature/literal", &managed, &unscoped()).unwrap();
                assert!(matches!(
                    outcome,
                    BranchActivationOutcome::CreatedManaged(_)
                ));
                assert_eq!(
                    git_ok(&managed, &[OsStr::new("rev-parse"), OsStr::new("HEAD")]),
                    default_oid
                );
                assert_eq!(
                    git_ok(&managed, &[OsStr::new("symbolic-ref"), OsStr::new("HEAD")]),
                    b"refs/heads/feature/literal\n"
                );
            }

            #[test]
            fn existing_local_branch_activates_without_resetting_oid() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("existing local");
                git_ok(&repo, &[OsStr::new("branch"), OsStr::new("existing")]);
                let before = git_ok(
                    &repo,
                    &[
                        OsStr::new("rev-parse"),
                        OsStr::new("refs/heads/existing^{commit}"),
                    ],
                );

                let managed = fixture.root.join("managed/existing");
                let outcome = activate_branch(&repo, "existing", &managed, &unscoped()).unwrap();
                assert!(matches!(
                    outcome,
                    BranchActivationOutcome::ActivatedManaged(_)
                ));
                assert_eq!(
                    git_ok(&managed, &[OsStr::new("rev-parse"), OsStr::new("HEAD")]),
                    before
                );
                assert_eq!(
                    git_ok(
                        &repo,
                        &[
                            OsStr::new("rev-parse"),
                            OsStr::new("refs/heads/existing^{commit}")
                        ]
                    ),
                    before
                );
            }

            #[test]
            fn occupied_branch_in_another_workspaces_worktree_is_refused() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("held branch");
                let held = fixture.linked_worktree(
                    &repo,
                    "managed/smoke/repository-1/feature-4",
                    "feature",
                );
                let managed = fixture.root.join("managed/claude/repository-1/feature-2");
                let scope = ManagedScope::new(fixture.root.join("managed"), "claude");

                let error = activate_branch(&repo, "feature", &managed, &scope).unwrap_err();
                assert!(
                    matches!(
                        &error,
                        BranchActivationError::HeldByOtherWorkspace(found)
                            if found.workspace == "smoke"
                                && found.path == held.canonicalize().unwrap()
                    ),
                    "{error:?}"
                );
                assert!(!managed.exists());
            }

            #[test]
            fn occupied_branch_reuses_inventory_record_without_second_add() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("occupied");
                let external = fixture.linked_worktree(&repo, "external occupied", "occupied");
                let before = discover_repository(&repo).unwrap().worktrees.len();

                assert!(matches!(
                    classify_branch(&discover_repository(&repo).unwrap(), "occupied").unwrap(),
                    BranchActivation::Occupied { ref record, .. }
                        if record.path == external.canonicalize().unwrap()
                ));
                let outcome = activate_branch(
                    &repo,
                    "occupied",
                    &fixture.root.join("must-not-be-created"),
                    &unscoped(),
                )
                .unwrap();
                assert!(matches!(
                    outcome,
                    BranchActivationOutcome::Reused(record)
                        if record.path == external.canonicalize().unwrap()
                ));
                assert_eq!(discover_repository(&repo).unwrap().worktrees.len(), before);
                assert!(!fixture.root.join("must-not-be-created").exists());
            }

            #[test]
            fn remote_only_and_previous_checkout_shorthand_are_rejected() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("remote only");
                git_ok(
                    &repo,
                    &[
                        OsStr::new("update-ref"),
                        OsStr::new("refs/remotes/origin/remote-only"),
                        OsStr::new("HEAD"),
                    ],
                );
                let snapshot = discover_repository(&repo).unwrap();

                assert!(matches!(
                    classify_branch(&snapshot, "remote-only"),
                    Err(BranchActivationError::RemoteOnly { .. })
                ));
                assert!(matches!(
                    classify_branch(&snapshot, "@{-1}"),
                    Err(BranchActivationError::InvalidLiteral { .. })
                ));
            }

            #[test]
            fn add_commands_are_explicit_and_never_force_reset_fetch_or_delete() {
                let path = Path::new("/tmp/literal target");
                let captured_oid = "0123456789abcdef0123456789abcdef01234567";
                let new = new_branch_add_arguments("feature/literal", path, captured_oid);
                let existing = existing_branch_add_arguments("feature/literal", path);
                let new: Vec<_> = new
                    .iter()
                    .map(|argument| argument.to_string_lossy().into_owned())
                    .collect();
                let existing: Vec<_> = existing
                    .iter()
                    .map(|argument| argument.to_string_lossy().into_owned())
                    .collect();

                assert_eq!(
                    new,
                    [
                        "worktree",
                        "add",
                        "-b",
                        "feature/literal",
                        "--",
                        "/tmp/literal target",
                        captured_oid,
                    ]
                );
                assert_eq!(
                    existing,
                    [
                        "worktree",
                        "add",
                        "--",
                        "/tmp/literal target",
                        "feature/literal",
                    ]
                );
                for forbidden in ["--force", "-B", "fetch", "delete", "remove"] {
                    assert!(!new.iter().chain(&existing).any(|arg| arg == forbidden));
                }
            }

            #[test]
            fn post_add_topology_failure_is_compensated_without_deleting_branch() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("post add compensation");
                git_ok(
                    &repo,
                    &[OsStr::new("branch"), OsStr::new("post-add-failure")],
                );
                let managed = fixture.root.join("post-add-managed");
                let hook_path = managed.clone();

                let error = activate_branch_with_post_add_hook(
                    &repo,
                    "post-add-failure",
                    &managed,
                    &unscoped(),
                    || {
                        git_ok(
                            &hook_path,
                            &[OsStr::new("checkout"), OsStr::new("--detach")],
                        );
                    },
                )
                .unwrap_err();

                assert!(
                    matches!(error, BranchActivationError::Verification(_)),
                    "unexpected post-add error: {error:?}"
                );
                assert!(!managed.exists());
                assert!(discover_repository(&repo)
                    .unwrap()
                    .worktrees
                    .iter()
                    .all(|record| record.path != managed));
                git_ok(
                    &repo,
                    &[
                        OsStr::new("show-ref"),
                        OsStr::new("--verify"),
                        OsStr::new("refs/heads/post-add-failure"),
                    ],
                );
            }

            #[test]
            fn post_add_compensation_refusal_returns_recoverable_topology() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("post add compensation refusal");
                git_ok(
                    &repo,
                    &[OsStr::new("branch"), OsStr::new("post-add-stranded")],
                );
                let managed = fixture.root.join("post-add-stranded");
                let hook_path = managed.clone();

                let error = activate_branch_with_post_add_hook(
                    &repo,
                    "post-add-stranded",
                    &managed,
                    &unscoped(),
                    || {
                        std::fs::write(hook_path.join("untracked"), b"retain me\n").unwrap();
                        git_ok(
                            &hook_path,
                            &[OsStr::new("checkout"), OsStr::new("--detach")],
                        );
                    },
                )
                .unwrap_err();

                assert!(matches!(
                    error,
                    BranchActivationError::PostAddCompensationFailed {
                        ref path,
                        ref branch,
                        created_branch: false,
                        ..
                    } if path == &managed && branch == "post-add-stranded"
                ));
                assert!(managed.join("untracked").is_file());
            }
        }

        mod creation_safety {
            use super::*;

            #[test]
            fn git_rejects_malformed_literals_before_allocating_a_path() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("invalid literals");
                let snapshot = discover_repository(&repo).unwrap();

                for (index, literal) in [
                    "-leading",
                    "name.lock",
                    "two..dots",
                    "@",
                    "@{-1}",
                    "with space",
                    "with\u{7f}control",
                ]
                .into_iter()
                .enumerate()
                {
                    let candidate = fixture.root.join(format!("candidate-{index}"));
                    assert!(matches!(
                        classify_branch(&snapshot, literal),
                        Err(BranchActivationError::InvalidLiteral { .. })
                    ));
                    assert!(!candidate.exists());
                }
            }

            #[test]
            fn every_filesystem_entry_blocks_a_managed_candidate() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("filesystem collisions");

                for (label, make) in [("file", 0_u8), ("directory", 1_u8), ("symlink", 2_u8)] {
                    let candidate = fixture.root.join(label);
                    match make {
                        0 => std::fs::write(&candidate, b"occupied").unwrap(),
                        1 => std::fs::create_dir(&candidate).unwrap(),
                        #[cfg(unix)]
                        2 => std::os::unix::fs::symlink(&repo, &candidate).unwrap(),
                        _ => continue,
                    }
                    let error =
                        activate_branch(&repo, "existing", &candidate, &unscoped()).unwrap_err();
                    assert!(
                        matches!(error, BranchActivationError::PathCollision(path) if path == candidate)
                    );
                    assert!(
                        classify_branch(&discover_repository(&repo).unwrap(), "existing").is_ok()
                    );
                }
            }

            #[test]
            fn missing_but_registered_prunable_path_still_blocks_reuse() {
                let fixture = GitFixture::new();
                let repo = fixture.repo("inventory collision");
                let registered = fixture.linked_worktree(&repo, "missing registered", "registered");
                let registered = registered.canonicalize().unwrap();
                git_ok(&repo, &[OsStr::new("branch"), OsStr::new("existing")]);
                git_ok(
                    &repo,
                    &[
                        OsStr::new("worktree"),
                        OsStr::new("lock"),
                        registered.as_os_str(),
                    ],
                );
                std::fs::remove_dir_all(&registered).unwrap();

                let snapshot = discover_repository(&repo).unwrap();
                assert!(snapshot
                    .worktrees
                    .iter()
                    .any(|record| record.path == registered));
                assert!(matches!(
                    activate_branch(&repo, "existing", &registered, &unscoped()),
                    Err(BranchActivationError::PathCollision(path)) if path == registered
                ));
            }

            #[test]
            fn durable_keys_not_labels_supply_bounded_path_identity() {
                // Root first, identity second: identity is restored before the
                // root it was resolved under. This test only composes paths, so
                // the root never needs to exist on disk.
                let _root = crate::testing::TestRedirect::new(format!(
                    "/nonexistent/baude-git-durable-keys-{}",
                    std::process::id()
                ));
                let _identity = crate::workspace::override_for_test(
                    &crate::persist::Config {
                        workspace: Some("durable-keys".to_string()),
                        ..crate::persist::Config::default()
                    },
                    None,
                );

                let slash = managed_branch_worktree_path("7", 11, "feature/a");
                let dash = managed_branch_worktree_path("7", 12, "feature-a");
                let other_repository = managed_branch_worktree_path("8", 11, "feature/a");
                assert_ne!(slash, dash);
                assert_ne!(slash, other_repository);
                assert!(slash.to_string_lossy().contains("repository-7"));
                assert!(slash
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with("-11"));

                let unicode = managed_branch_worktree_path("7", 13, &"界".repeat(40));
                let component = unicode.file_name().unwrap().to_string_lossy();
                assert!(!component.is_empty());
                assert!(component.len() <= 48 + "-13".len());
            }

            #[test]
            fn lifecycle_add_argv_has_no_bypass_or_destructive_command() {
                let path = Path::new("/tmp/untrusted target");
                let commands = [
                    new_branch_add_arguments("feature/literal", path, "refs/heads/main"),
                    existing_branch_add_arguments("feature/literal", path),
                ];
                let forbidden = [
                    "--force", "-B", "prune", "repair", "clean", "reset", "stash", "fetch",
                    "delete", "-d", "-D",
                ];
                for command in commands {
                    let command: Vec<_> = command
                        .iter()
                        .map(|argument| argument.to_string_lossy().into_owned())
                        .collect();
                    for forbidden in forbidden {
                        assert!(!command.iter().any(|argument| argument == forbidden));
                    }
                }
            }

            #[test]
            fn malformed_inventory_is_a_typed_refusal() {
                let malformed = b"worktree /tmp/example\0HEAD deadbeef\0branch refs/heads/main\0";
                assert!(matches!(
                    parse_worktree_porcelain(malformed),
                    Err(super::super::super::RepositoryDiscoveryError::MalformedTopology(_))
                ));
            }
        }
    }

    mod forced_removal {
        use super::*;
        use crate::git::{
            forced_remove_arguments, removal_marker_path, remove_managed_worktree_forced,
            worktree_inventory, worktrees_base, ForcedRemoval, ForcedRemovalError,
            ForcedRemovalMethod,
        };

        const MANAGED: &str = "data/baude/worktrees/ws/repo";

        /// Sorted `refs/heads` names and OIDs. Never the decorated branch listing:
        /// its `+` marker legitimately changes when a linked worktree goes.
        fn branch_snapshot(repo: &Path) -> Vec<String> {
            let output = git_ok(
                repo,
                &[
                    OsStr::new("for-each-ref"),
                    OsStr::new("--format=%(refname) %(objectname)"),
                    OsStr::new("refs/heads"),
                ],
            );
            let mut lines: Vec<String> = String::from_utf8_lossy(&output)
                .lines()
                .map(str::to_owned)
                .collect();
            lines.sort();
            assert!(!lines.is_empty(), "fixture repository has branches");
            lines
        }

        fn common_dir(repo: &Path) -> PathBuf {
            let output = git_ok(
                repo,
                &[
                    OsStr::new("rev-parse"),
                    OsStr::new("--path-format=absolute"),
                    OsStr::new("--git-common-dir"),
                ],
            );
            PathBuf::from(String::from_utf8_lossy(&output).trim())
                .canonicalize()
                .expect("canonicalize common dir")
        }

        /// Canonical form of a path that may no longer exist: the nearest
        /// existing ancestor is canonicalized and the remainder re-joined
        /// (macOS `/var` vs `/private/var`).
        fn canonical_through_missing(path: &Path) -> PathBuf {
            if let Ok(canonical) = path.canonicalize() {
                return canonical;
            }
            let mut remainder = Vec::new();
            let mut cursor = path;
            loop {
                if let Ok(canonical) = cursor.canonicalize() {
                    let mut rebuilt = canonical;
                    for part in remainder.iter().rev() {
                        rebuilt.push(part);
                    }
                    return rebuilt;
                }
                remainder.push(cursor.file_name().expect("component").to_owned());
                cursor = cursor.parent().expect("ancestor exists");
            }
        }

        fn inventory_lists(repo: &Path, path: &Path) -> bool {
            let target = canonical_through_missing(path);
            worktree_inventory(repo)
                .expect("worktree inventory")
                .iter()
                .any(|record| canonical_through_missing(&record.path) == target)
        }

        fn managed_worktree(fixture: &GitFixture, repo: &Path, name: &str) -> PathBuf {
            let wt = fixture.linked_worktree(
                repo,
                format!("{MANAGED}/{name}"),
                &format!("feature/{name}"),
            );
            let root = worktrees_base()
                .canonicalize()
                .expect("managed root exists");
            assert!(
                wt.canonicalize().unwrap().starts_with(&root),
                "{} is inside {}",
                wt.display(),
                root.display()
            );
            wt
        }

        fn make_unclean(wt: &Path) {
            std::fs::write(wt.join("untracked.txt"), b"scratch\n").unwrap();
            std::fs::write(wt.join("tracked.txt"), b"modified\n").unwrap();
        }

        struct ModeGuard {
            path: PathBuf,
        }

        impl ModeGuard {
            fn new(path: &Path, mode: u32) -> Self {
                set_mode(path, mode);
                Self {
                    path: path.to_path_buf(),
                }
            }
        }

        impl Drop for ModeGuard {
            fn drop(&mut self) {
                set_mode(&self.path, 0o755);
            }
        }

        fn set_mode(path: &Path, mode: u32) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                .expect("set fixture mode");
        }

        fn assert_untouched(repo: &Path, wt: &Path, before: &[String]) {
            assert!(wt.exists(), "{} survives", wt.display());
            assert!(inventory_lists(repo, wt), "{} still listed", wt.display());
            assert_eq!(branch_snapshot(repo), before);
        }

        #[test]
        fn inside_root_unclean_tree_is_removed_and_branch_kept() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            make_unclean(&wt);
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("unclean managed worktree is force-removed");

            assert_eq!(removal.method, ForcedRemovalMethod::GitRemove);
            assert_eq!(
                removal.path,
                wt.canonicalize().unwrap_or(removal.path.clone())
            );
            assert!(!wt.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn locked_worktree_inside_root_is_removed() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            git_ok(
                &repo,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("lock"),
                    OsStr::new("--"),
                    wt.as_os_str(),
                ],
            );
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("locked managed worktree is force-removed");

            assert_eq!(removal.method, ForcedRemovalMethod::GitRemove);
            assert!(!wt.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn git_refusal_inside_root_falls_back_to_prune_and_delete() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            std::fs::remove_file(wt.join(".git")).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("git refusal inside root falls back");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!wt.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn missing_directory_inside_root_prunes_admin_entry() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            std::fs::remove_dir_all(&wt).unwrap();
            assert!(inventory_lists(&repo, &wt), "stale entry is listed before");
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("missing registered directory is pruned");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!wt.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn outside_root_is_refused_and_untouched() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            std::fs::create_dir_all(worktrees_base()).unwrap();
            let wt = fixture.linked_worktree(&repo, "outside/wt-b", "feature/b");
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common, &wt)
                .expect_err("outside-root path is refused");

            match error {
                ForcedRemovalError::OutsideManagedRoot { path, managed_root } => {
                    assert_eq!(path, wt.canonicalize().unwrap());
                    assert_eq!(managed_root, worktrees_base().canonicalize().unwrap());
                }
                other => panic!("expected OutsideManagedRoot, got {other:?}"),
            }
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn managed_root_itself_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let root = worktrees_base();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common, &root)
                .expect_err("the managed root is not inside itself");

            assert!(
                matches!(error, ForcedRemovalError::OutsideManagedRoot { .. }),
                "expected OutsideManagedRoot, got {error:?}"
            );
            assert!(root.exists());
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn ancestor_directory_inside_root_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            for ancestor in [
                fixture.root.join("data/baude/worktrees/ws"),
                fixture.root.join(MANAGED),
            ] {
                let error = remove_managed_worktree_forced(&common, &ancestor)
                    .expect_err("an ancestor directory is refused");
                match error {
                    ForcedRemovalError::NotRegistered { path } => {
                        assert_eq!(path, ancestor.canonicalize().unwrap());
                    }
                    other => panic!("expected NotRegistered, got {other:?}"),
                }
                assert!(ancestor.exists());
                assert_untouched(&repo, &wt, &before);
            }
        }

        #[test]
        fn symlinked_path_inside_root_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let link = fixture.root.join(MANAGED).join("link");
            std::os::unix::fs::symlink(&wt, &link).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common, &link)
                .expect_err("a symlink inside the root is refused");

            match error {
                ForcedRemovalError::Symlink { path } => assert_eq!(path, link),
                other => panic!("expected Symlink, got {other:?}"),
            }
            assert!(std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_untouched(&repo, &wt, &before);
        }

        /// A managed root relocated to another disk through a symlink is
        /// followed: the target is compared after both sides resolve, so the
        /// link at the root protects nothing and must not refuse every row.
        #[test]
        fn symlinked_managed_root_is_followed() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let store = fixture.root.join("store");
            std::fs::create_dir_all(&store).unwrap();
            let base = worktrees_base();
            std::fs::create_dir_all(base.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&store, &base).unwrap();
            let wt_a = managed_worktree(&fixture, &repo, "wt-a");
            let wt_b = managed_worktree(&fixture, &repo, "wt-b");
            std::fs::remove_dir_all(&wt_b).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt_a)
                .expect("a present target under a symlinked root is removed");

            assert_eq!(removal.method, ForcedRemovalMethod::GitRemove);
            assert_eq!(
                removal.path,
                store.canonicalize().unwrap().join("ws/repo/wt-a")
            );
            assert!(!wt_a.exists());
            assert!(!inventory_lists(&repo, &wt_a));

            let removal = remove_managed_worktree_forced(&common, &wt_b)
                .expect("a missing target spelled through the root link is removed");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!inventory_lists(&repo, &wt_b));
            assert!(std::fs::symlink_metadata(&base)
                .unwrap()
                .file_type()
                .is_symlink());
            assert!(store.exists());
            assert_eq!(branch_snapshot(&repo), before);
        }

        /// A main checkout deleted outside baude, with its common dir kept
        /// apart, must not strand the managed children: every command runs
        /// against the common dir.
        #[test]
        fn vanished_main_checkout_still_removes_managed_child() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let store = fixture.root.join("store.git");
            git_ok(
                &repo,
                &[
                    OsStr::new("init"),
                    OsStr::new("-q"),
                    OsStr::new("--separate-git-dir"),
                    store.as_os_str(),
                ],
            );
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let common = common_dir(&repo);
            assert_eq!(common, store.canonicalize().unwrap());
            let before = branch_snapshot(&repo);
            std::fs::remove_dir_all(&repo).unwrap();
            assert!(!repo.exists());

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("a child is removable after its main checkout vanished");

            assert_eq!(removal.method, ForcedRemovalMethod::GitRemove);
            assert!(!wt.exists());
            assert!(!inventory_lists(&common, &wt));
            assert_eq!(branch_snapshot(&common), before);
        }

        /// Another repository's common dir does not register `wt`, so the
        /// removal is refused as unregistered and the directory survives.
        #[test]
        fn other_repository_common_dir_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let other = fixture.repo("other");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common_dir(&other), &wt)
                .expect_err("another repository's common dir is refused");

            match error {
                ForcedRemovalError::NotRegistered { path } => {
                    assert_eq!(path, wt.canonicalize().unwrap());
                }
                other => panic!("expected NotRegistered, got {other:?}"),
            }
            assert_untouched(&repo, &wt, &before);
        }

        /// Add `sub` as an absorbed submodule of linked worktree `wt`, so its
        /// gitdir lives under the worktree's own admin entry, and return that
        /// `modules/` directory.
        fn absorb_submodule(repo: &Path, sub: &Path, wt: &Path, name: &str) -> PathBuf {
            git_ok(
                wt,
                &[
                    OsStr::new("-c"),
                    OsStr::new("protocol.file.allow=always"),
                    OsStr::new("submodule"),
                    OsStr::new("add"),
                    OsStr::new("-q"),
                    sub.as_os_str(),
                    OsStr::new("subdir"),
                ],
            );
            git_ok(
                wt,
                &[
                    OsStr::new("commit"),
                    OsStr::new("-q"),
                    OsStr::new("-m"),
                    OsStr::new("add submodule"),
                ],
            );
            let modules = common_dir(repo)
                .join("worktrees")
                .join(name)
                .join("modules");
            assert!(
                modules.join("subdir").join("HEAD").is_file(),
                "submodule gitdir is absorbed"
            );
            modules
        }

        /// Explicit removal is a warned, unconditional delete: absorbed
        /// submodule gitdirs go with the worktree, whether its directory is
        /// still there or already vanished.
        #[test]
        fn worktree_with_submodule_gitdirs_is_removed_with_them() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let sub = fixture.repo("sub");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let gone = managed_worktree(&fixture, &repo, "wt-b");
            let modules = absorb_submodule(&repo, &sub, &wt, "wt-a");
            let gone_modules = absorb_submodule(&repo, &sub, &gone, "wt-b");
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            remove_managed_worktree_forced(&common, &wt)
                .expect("a worktree with submodules is force-removed");
            assert!(!wt.exists());
            assert!(!modules.exists(), "submodule gitdirs go with the entry");
            assert!(!inventory_lists(&repo, &wt));

            std::fs::remove_dir_all(&gone).unwrap();
            remove_managed_worktree_forced(&common, &gone)
                .expect("a vanished worktree with submodules is dropped");
            assert!(!gone_modules.exists());
            assert!(!inventory_lists(&repo, &gone));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn common_dir_mismatch_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let _wt_b = managed_worktree(&fixture, &repo, "wt-b");
            let observed = common_dir(&repo);
            let expected = observed.join("worktrees").join("wt-b");
            assert!(
                expected.join("HEAD").is_file(),
                "wt-b private gitdir exists"
            );
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&expected, &wt)
                .expect_err("a linked worktree's private gitdir is not the common dir");

            match error {
                ForcedRemovalError::IdentityMismatch {
                    path,
                    expected_common_dir,
                    observed_common_dir,
                } => {
                    assert_eq!(path, wt.canonicalize().unwrap());
                    assert_eq!(expected_common_dir, expected);
                    assert_eq!(observed_common_dir, observed);
                }
                other => panic!("expected IdentityMismatch, got {other:?}"),
            }
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn main_worktree_inside_root_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let main = fixture.repo("data/baude/worktrees/ws/other/main");
            let root = worktrees_base().canonicalize().unwrap();
            assert!(main.canonicalize().unwrap().starts_with(&root));
            let common = common_dir(&main);
            let before = branch_snapshot(&main);

            let error = remove_managed_worktree_forced(&common, &main)
                .expect_err("the main worktree is refused even inside the root");

            match error {
                ForcedRemovalError::MainWorktree { path } => {
                    assert_eq!(path, main.canonicalize().unwrap());
                }
                other => panic!("expected MainWorktree, got {other:?}"),
            }
            assert!(main.join("tracked.txt").exists());
            assert_untouched(&main, &main, &before);
        }

        #[test]
        fn unregistered_directory_inside_root_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let plain = fixture.root.join(MANAGED).join("plain");
            std::fs::create_dir_all(&plain).unwrap();
            std::fs::write(plain.join("keep.txt"), b"keep\n").unwrap();
            let stray = fixture.repo(format!("{MANAGED}/stray"));
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            for target in [&plain, &stray] {
                let error = remove_managed_worktree_forced(&common, target)
                    .expect_err("an unregistered directory is refused");
                match error {
                    ForcedRemovalError::NotRegistered { path } => {
                        assert_eq!(path, target.canonicalize().unwrap());
                    }
                    other => panic!("expected NotRegistered, got {other:?}"),
                }
            }
            assert!(plain.join("keep.txt").exists());
            assert!(stray.join("tracked.txt").exists());
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn replacement_repository_at_registered_path_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            std::fs::remove_dir_all(&wt).unwrap();
            let replacement = fixture.repo(format!("{MANAGED}/wt-a"));
            assert_eq!(replacement, wt);
            assert!(wt.join(".git").is_dir());
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common, &wt)
                .expect_err("a replacement repository is refused");

            match error {
                ForcedRemovalError::ForeignRepository {
                    path,
                    observed_common_dir,
                } => {
                    assert_eq!(path, wt.canonicalize().unwrap());
                    assert_eq!(observed_common_dir, wt.canonicalize().unwrap().join(".git"));
                }
                other => panic!("expected ForeignRepository, got {other:?}"),
            }
            assert!(wt.join(".git").is_dir());
            assert!(wt.join("tracked.txt").exists());
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn replacement_bare_repository_at_registered_path_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            std::fs::remove_dir_all(&wt).unwrap();
            git_ok(
                &fixture.root,
                &[
                    OsStr::new("init"),
                    OsStr::new("--bare"),
                    OsStr::new("--"),
                    wt.as_os_str(),
                ],
            );
            for entry in ["HEAD", "objects", "refs"] {
                assert!(wt.join(entry).exists(), "bare repository has {entry}");
            }
            assert!(!wt.join(".git").exists());
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);
            let canonical = wt.canonicalize().unwrap();

            let error = remove_managed_worktree_forced(&common, &wt)
                .expect_err("a bare replacement repository is refused");

            match error {
                ForcedRemovalError::ForeignRepository {
                    path,
                    observed_common_dir,
                } => {
                    assert_eq!(path, canonical);
                    assert_eq!(observed_common_dir, canonical);
                }
                other => panic!("expected ForeignRepository, got {other:?}"),
            }
            for entry in ["HEAD", "objects", "refs"] {
                assert!(wt.join(entry).exists(), "bare repository keeps {entry}");
            }
            assert!(!removal_marker_path(&canonical).exists());
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn symlinked_gitfile_at_registered_path_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let elsewhere = fixture.root.join("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            let copy = elsewhere.join("gitfile");
            std::fs::copy(wt.join(".git"), &copy).unwrap();
            std::fs::remove_file(wt.join(".git")).unwrap();
            std::os::unix::fs::symlink(&copy, wt.join(".git")).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);
            let canonical = wt.canonicalize().unwrap();

            let error = remove_managed_worktree_forced(&common, &wt)
                .expect_err("a symlinked gitfile is refused before git runs");

            match error {
                ForcedRemovalError::Uninspectable { path, detail } => {
                    assert_eq!(path, canonical);
                    assert!(
                        detail.contains("symlink"),
                        "detail names the symlink: {detail}"
                    );
                }
                other => panic!("expected Uninspectable, got {other:?}"),
            }
            assert!(wt.join("tracked.txt").exists());
            assert!(std::fs::symlink_metadata(wt.join(".git"))
                .unwrap()
                .file_type()
                .is_symlink());
            assert!(!removal_marker_path(&canonical).exists());
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn partial_git_removal_leaves_retryable_orphan() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let pin = wt.join("pin");
            std::fs::create_dir(&pin).unwrap();
            std::fs::write(pin.join("held"), b"held\n").unwrap();
            let guard = ModeGuard::new(&pin, 0o555);
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);
            let canonical = wt.canonicalize().unwrap();
            let marker = removal_marker_path(&canonical);

            let error = remove_managed_worktree_forced(&common, &wt)
                .expect_err("git drops the entry but the directory cannot be deleted");

            match error {
                ForcedRemovalError::Fallback { path, error, .. } => {
                    assert_eq!(path, canonical);
                    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                }
                other => panic!("expected Fallback, got {other:?}"),
            }
            assert!(wt.exists(), "orphaned directory survives the first call");
            assert!(
                !inventory_lists(&repo, &wt),
                "git already dropped the administrative entry (fixture output)"
            );
            assert!(marker.exists(), "removal marker persists for the retry");
            assert_eq!(branch_snapshot(&repo), before);

            drop(guard);
            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("orphan is reclaimed through the removal marker");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!wt.exists());
            assert!(!marker.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn unregistered_directory_with_foreign_marker_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let plain = fixture.root.join(MANAGED).join("plain");
            std::fs::create_dir_all(&plain).unwrap();
            std::fs::write(plain.join("keep.txt"), b"keep\n").unwrap();
            let canonical = plain.canonicalize().unwrap();
            let marker = removal_marker_path(&canonical);
            std::fs::write(
                &marker,
                format!("path={}\ncommon_dir=/nowhere/common\n", canonical.display()),
            )
            .unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common, &plain)
                .expect_err("a marker naming another common dir is no proof");

            match error {
                ForcedRemovalError::NotRegistered { path } => assert_eq!(path, canonical),
                other => panic!("expected NotRegistered, got {other:?}"),
            }
            assert!(plain.join("keep.txt").exists());
            assert!(marker.exists());
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn uninspectable_git_identity_is_refused() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            std::fs::write(wt.join(".git"), b"not a gitfile\n").unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common, &wt)
                .expect_err("a malformed gitfile is refused");

            match error {
                ForcedRemovalError::Uninspectable { path, .. } => {
                    assert_eq!(path, wt.canonicalize().unwrap());
                }
                other => panic!("expected Uninspectable, got {other:?}"),
            }
            assert!(wt.join("tracked.txt").exists());
            assert_eq!(std::fs::read(wt.join(".git")).unwrap(), b"not a gitfile\n");
            assert_untouched(&repo, &wt, &before);
        }

        #[test]
        fn missing_directory_and_repository_dir_inside_root_prunes_admin_entry() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt =
                fixture.linked_worktree(&repo, "data/baude/worktrees/ws/solo/wt-s", "feature/solo");
            let root = worktrees_base().canonicalize().unwrap();
            assert!(wt.canonicalize().unwrap().starts_with(&root));
            std::fs::remove_dir_all(fixture.root.join("data/baude/worktrees/ws/solo")).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("vanished repository directory still prunes");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!wt.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn lone_head_file_at_registered_path_is_not_a_bare_signature() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            std::fs::remove_file(wt.join(".git")).unwrap();
            std::fs::write(wt.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("a lone HEAD file is no repository");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!wt.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn non_bare_config_file_at_registered_path_is_not_a_bare_signature() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            std::fs::remove_file(wt.join(".git")).unwrap();
            std::fs::write(
                wt.join("config"),
                b"[core]\n\trepositoryformatversion = 0\n\tbare = false\n",
            )
            .unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("a config without bare = true is no repository");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!wt.exists());
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn wiped_managed_root_still_prunes_admin_entry() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt =
                fixture.linked_worktree(&repo, "data/baude/worktrees/ws/solo/wt-s", "feature/solo");
            let root = worktrees_base();
            assert!(wt
                .canonicalize()
                .unwrap()
                .starts_with(root.canonicalize().unwrap()));
            std::fs::remove_dir_all(&root).unwrap();
            assert!(!root.exists());
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt)
                .expect("a wiped managed root still prunes");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!inventory_lists(&repo, &wt));
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn symlinked_removal_marker_is_refused_before_git_runs() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt = managed_worktree(&fixture, &repo, "wt-a");
            let canonical = wt.canonicalize().unwrap();
            let victim = fixture.root.join("victim");
            let victim_bytes = b"do not overwrite\n";
            std::fs::write(&victim, victim_bytes).unwrap();
            let marker = removal_marker_path(&canonical);
            std::os::unix::fs::symlink(&victim, &marker).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let error = remove_managed_worktree_forced(&common, &wt)
                .expect_err("a symlinked marker is refused");

            match error {
                ForcedRemovalError::Marker { path, .. } => assert_eq!(path, marker),
                other => panic!("expected Marker, got {other:?}"),
            }
            assert_eq!(std::fs::read(&victim).unwrap(), victim_bytes);
            assert!(std::fs::symlink_metadata(&marker)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_untouched(&repo, &wt, &before);
        }

        /// Names of the administrative directories under `<common>/worktrees`.
        fn admin_entries(common: &Path) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(common.join("worktrees"))
                .expect("read admin dir")
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        /// Whether some administrative entry's `gitdir` file still names `wt`,
        /// which is what lets git re-attach the worktree when its volume
        /// returns.
        fn admin_entry_names(common: &Path, wt: &Path) -> bool {
            let expected = format!("{}/.git", canonical_through_missing(wt).display());
            std::fs::read_dir(common.join("worktrees"))
                .expect("read admin dir")
                .map(|entry| entry.unwrap().path().join("gitdir"))
                .filter_map(|gitdir| std::fs::read_to_string(gitdir).ok())
                .any(|text| text.trim_end() == expected)
        }

        /// A sibling worktree on an unmounted volume is an "unavailable" row
        /// at startup, not garbage: removing another row's vanished directory
        /// must drop only that row's administrative entry.
        #[test]
        fn missing_target_removal_keeps_sibling_whose_directory_is_absent() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt_a = managed_worktree(&fixture, &repo, "wt-a");
            let wt_b = managed_worktree(&fixture, &repo, "wt-b");
            std::fs::remove_dir_all(&wt_a).unwrap();
            std::fs::remove_dir_all(&wt_b).unwrap();
            let common = common_dir(&repo);
            assert_eq!(admin_entries(&common).len(), 2);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt_a)
                .expect("missing registered directory is removed per entry");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(!removal.deleted_directory);
            assert!(!inventory_lists(&repo, &wt_a));
            assert!(inventory_lists(&repo, &wt_b), "sibling stays registered");
            assert_eq!(admin_entries(&common).len(), 1);
            assert!(
                admin_entry_names(&common, &wt_b),
                "sibling admin entry survives"
            );
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn git_refusal_fallback_keeps_sibling_whose_directory_is_absent() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt_a = managed_worktree(&fixture, &repo, "wt-a");
            let wt_b = managed_worktree(&fixture, &repo, "wt-b");
            std::fs::remove_file(wt_a.join(".git")).unwrap();
            std::fs::remove_dir_all(&wt_b).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt_a)
                .expect("git refusal inside root falls back");

            assert_eq!(removal.method, ForcedRemovalMethod::DeleteFallback);
            assert!(removal.deleted_directory);
            assert!(!wt_a.exists());
            assert!(!inventory_lists(&repo, &wt_a));
            assert!(inventory_lists(&repo, &wt_b), "sibling stays registered");
            assert!(
                admin_entry_names(&common, &wt_b),
                "sibling admin entry survives"
            );
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn unregistered_missing_target_is_already_absent_and_touches_nothing() {
            let fixture = GitFixture::new();
            let _root = crate::testing::TestRedirect::new(&fixture.root);
            let repo = fixture.repo("repo");
            let wt_a = managed_worktree(&fixture, &repo, "wt-a");
            let wt_b = managed_worktree(&fixture, &repo, "wt-b");
            git_ok(
                &repo,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("remove"),
                    OsStr::new("--force"),
                    OsStr::new("--"),
                    wt_a.as_os_str(),
                ],
            );
            std::fs::remove_dir_all(&wt_b).unwrap();
            let common = common_dir(&repo);
            let before = branch_snapshot(&repo);

            let removal = remove_managed_worktree_forced(&common, &wt_a)
                .expect("an unregistered missing path is already absent");

            assert_eq!(removal.method, ForcedRemovalMethod::AlreadyAbsent);
            assert!(!removal.deleted_directory);
            assert!(inventory_lists(&repo, &wt_b), "sibling stays registered");
            assert!(
                admin_entry_names(&common, &wt_b),
                "sibling admin entry survives"
            );
            assert_eq!(branch_snapshot(&repo), before);
        }

        #[test]
        fn forced_arguments_never_touch_branches() {
            let arguments = forced_remove_arguments();
            assert_eq!(
                arguments,
                [
                    OsStr::new("worktree"),
                    OsStr::new("remove"),
                    OsStr::new("--force"),
                    OsStr::new("--force"),
                    OsStr::new("--"),
                ]
            );
            for forbidden in [
                "branch", "-d", "-D", "delete", "push", "fetch", "reset", "clean", "prune",
            ] {
                assert!(
                    !arguments.contains(&OsStr::new(forbidden)),
                    "{forbidden} must never appear in the forced vector"
                );
            }
            let _ = ForcedRemoval {
                path: PathBuf::new(),
                method: ForcedRemovalMethod::GitRemove,
                deleted_directory: true,
            };
        }
    }

    mod reconciliation {
        use super::*;

        #[test]
        fn accepts_only_the_expected_common_dir_path_and_full_branch() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("reconcile available");
            let snapshot = discover_repository(&repo).unwrap();
            let branch = snapshot.selected_worktree.branch.clone().unwrap();
            assert!(reconcile_checkout(
                &snapshot.common_dir,
                &snapshot.selected_worktree.path,
                Some(&branch),
            )
            .is_ok());

            let other = fixture.repo("other identity");
            assert!(matches!(
                reconcile_checkout(
                    &discover_repository(&other).unwrap().common_dir,
                    &snapshot.selected_worktree.path,
                    Some(&branch),
                ),
                Err(ReconciliationUnavailable::IdentityChanged { .. })
            ));
        }

        #[test]
        fn missing_changed_detached_and_locked_checkouts_fail_closed() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("reconcile stale");
            let linked = fixture.linked_worktree(&repo, "reconcile linked", "linked");
            let expected = discover_repository(&linked).unwrap();
            let common = expected.common_dir.clone();
            let branch = expected.selected_worktree.branch.clone().unwrap();
            let linked = expected.selected_worktree.path;

            git_ok(&linked, &[OsStr::new("checkout"), OsStr::new("--detach")]);
            assert!(matches!(
                reconcile_checkout(&common, &linked, Some(&branch)),
                Err(ReconciliationUnavailable::Detached)
                    | Err(ReconciliationUnavailable::BranchChanged { .. })
            ));

            git_ok(
                &repo,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("lock"),
                    linked.as_os_str(),
                ],
            );
            assert!(matches!(
                reconcile_checkout(&common, &linked, None),
                Err(ReconciliationUnavailable::LockedOrPrunable)
            ));

            let missing = fixture.root.join("missing checkout");
            assert!(matches!(
                reconcile_checkout(&common, &missing, Some(&branch)),
                Err(ReconciliationUnavailable::Missing { .. })
            ));
        }

        /// SQ-5: `branch_drift` lets a branch-following role adopt the new
        /// branch without a second reconcile, which is only sound while a
        /// branch refusal proves every identity fact held. A checkout whose
        /// branch moved AND that is locked must report the lock, and a branch
        /// move alone must carry the ref Git now reports.
        #[test]
        fn branch_drift_is_reported_only_after_every_identity_fact_verified() {
            let fixture = GitFixture::new();
            let repo = fixture.repo("drift order");
            let linked = fixture.linked_worktree(&repo, "drift linked", "drift");
            let expected = discover_repository(&linked).unwrap();
            let common = expected.common_dir.clone();
            let branch = expected.selected_worktree.branch.clone().unwrap();
            let linked = expected.selected_worktree.path;

            git_ok(
                &linked,
                &[
                    OsStr::new("switch"),
                    OsStr::new("-q"),
                    OsStr::new("-c"),
                    OsStr::new("drift-other"),
                ],
            );
            let moved = reconcile_checkout(&common, &linked, Some(&branch)).unwrap_err();
            assert_eq!(moved.branch_drift(), Some(Some("refs/heads/drift-other")));

            git_ok(&linked, &[OsStr::new("switch"), OsStr::new("--detach")]);
            let detached = reconcile_checkout(&common, &linked, Some(&branch)).unwrap_err();
            assert_eq!(detached, ReconciliationUnavailable::Detached);
            assert_eq!(detached.branch_drift(), Some(None));

            git_ok(
                &repo,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("lock"),
                    linked.as_os_str(),
                ],
            );
            let locked = reconcile_checkout(&common, &linked, Some(&branch)).unwrap_err();
            assert_eq!(locked, ReconciliationUnavailable::LockedOrPrunable);
            assert_eq!(locked.branch_drift(), None);

            let other = fixture.repo("drift other identity");
            let foreign = reconcile_checkout(
                &discover_repository(&other).unwrap().common_dir,
                &linked,
                Some(&branch),
            )
            .unwrap_err();
            assert!(matches!(
                foreign,
                ReconciliationUnavailable::IdentityChanged { .. }
            ));
            assert_eq!(foreign.branch_drift(), None);
        }
    }

    fn parts(input: &str) -> (String, String, String, String) {
        let t = parse_clone_target(input).expect(input);
        (t.host, t.owner, t.repo, t.url)
    }

    #[test]
    fn scp_style_ssh() {
        assert_eq!(
            parts("git@github.com:poindexter12/baude.git"),
            (
                "github.com".into(),
                "poindexter12".into(),
                "baude".into(),
                "git@github.com:poindexter12/baude.git".into()
            )
        );
    }

    #[test]
    fn https_url_keeps_https() {
        let (host, owner, repo, url) = parts("https://github.com/poindexter12/baude");
        assert_eq!(host, "github.com");
        assert_eq!(owner, "poindexter12");
        assert_eq!(repo, "baude");
        assert_eq!(url, "https://github.com/poindexter12/baude.git");
    }

    #[test]
    fn browser_url_extra_segments_and_query() {
        let (_, owner, repo, _) =
            parts("https://github.com/poindexter12/baude/tree/main?tab=readme");
        assert_eq!(owner, "poindexter12");
        assert_eq!(repo, "baude");
    }

    #[test]
    fn ssh_scheme_url() {
        let (_, _, _, url) = parts("ssh://git@github.com/poindexter12/baude.git");
        assert_eq!(url, "git@github.com:poindexter12/baude.git");
    }

    #[test]
    fn shorthand_defaults_to_github_ssh() {
        let (host, owner, repo, url) = parts("poindexter12/baude");
        assert_eq!(host, "github.com");
        assert_eq!(owner, "poindexter12");
        assert_eq!(repo, "baude");
        assert_eq!(url, "git@github.com:poindexter12/baude.git");
    }

    #[test]
    fn schemeless_host_path() {
        let (host, _, _, url) = parts("github.com/poindexter12/baude");
        assert_eq!(host, "github.com");
        assert_eq!(url, "git@github.com:poindexter12/baude.git");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_clone_target("").is_none());
        assert!(parse_clone_target("baude").is_none());
        assert!(parse_clone_target("https://github.com/").is_none());
        assert!(parse_clone_target("a/b/c").is_none());
    }

    #[test]
    fn managed_default_worktree_path_accepts_string_digest() {
        let _root = crate::testing::TestRedirect::new(format!(
            "/test/baude-string-digest-{}",
            std::process::id()
        ));
        let _identity = crate::workspace::override_for_test(
            &crate::persist::Config {
                workspace: Some("test-ws".to_string()),
                ..crate::persist::Config::default()
            },
            None,
        );
        let path = managed_default_worktree_path("abcdef123456", 1);
        let path_str = path.to_string_lossy();
        assert!(path_str.contains("repository-abcdef123456"));
        assert!(path_str.contains("primary-1"));
    }

    #[test]
    fn managed_branch_worktree_path_accepts_string_digest() {
        let _root = crate::testing::TestRedirect::new(format!(
            "/test/baude-branch-string-{}",
            std::process::id()
        ));
        let _identity = crate::workspace::override_for_test(
            &crate::persist::Config {
                workspace: Some("test-ws".to_string()),
                ..crate::persist::Config::default()
            },
            None,
        );
        let path = managed_branch_worktree_path("abcdef123456", 2, "feature/foo");
        let path_str = path.to_string_lossy();
        assert!(path_str.contains("repository-abcdef123456"));
        assert!(path_str.ends_with("feature-foo-2"));
    }

    #[test]
    fn legacy_counter_path_composition_still_works() {
        let _root = crate::testing::TestRedirect::new(format!(
            "/test/baude-legacy-counter-{}",
            std::process::id()
        ));
        let _identity = crate::workspace::override_for_test(
            &crate::persist::Config {
                workspace: Some("test-ws".to_string()),
                ..crate::persist::Config::default()
            },
            None,
        );
        let path = managed_default_worktree_path("1", 1);
        let path_str = path.to_string_lossy();
        assert!(path_str.contains("repository-1"));
        assert!(path_str.contains("primary-1"));
    }

    #[test]
    fn path_composition_is_unchanged() {
        let _root = crate::testing::TestRedirect::new(format!(
            "/test/baude-path-unchanged-{}",
            std::process::id()
        ));
        let _identity = crate::workspace::override_for_test(
            &crate::persist::Config {
                workspace: Some("test-ws".to_string()),
                ..crate::persist::Config::default()
            },
            None,
        );
        let digest_key = "abcdef123456";
        let legacy_key = "1";
        let suffixed_key = "abcdef123456-2";

        let digest_path = managed_default_worktree_path(digest_key, 1);
        let legacy_path = managed_default_worktree_path(legacy_key, 1);
        let suffixed_path = managed_default_worktree_path(suffixed_key, 1);

        let digest_str = digest_path.to_string_lossy();
        let legacy_str = legacy_path.to_string_lossy();
        let suffixed_str = suffixed_path.to_string_lossy();

        // All should follow repository-<key>/<role>-<checkout_key> shape
        assert!(digest_str.contains("repository-abcdef123456/primary-1"));
        assert!(legacy_str.contains("repository-1/primary-1"));
        assert!(suffixed_str.contains("repository-abcdef123456-2/primary-1"));
    }
}
