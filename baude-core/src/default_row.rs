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
//!   branch deletion. [`gather_default_facts`] only reads.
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

use crate::git::{
    self, DefaultBranch, DefaultBranchUnavailable, HeldBranch, ManagedScope,
    ReconciliationUnavailable, RepositoryDiscoveryError, RepositorySnapshot,
};
use crate::repository::{
    AllocationError, CheckoutKey, CheckoutRole, RepositoryKey, RepositoryState, SavedCheckout,
    ValidationError,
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
    pub fn read(
        snapshot: RepositorySnapshot,
        default: Result<DefaultBranch, DefaultBranchUnavailable>,
    ) -> Self {
        Self {
            snapshot,
            default,
            scope: ManagedScope::active(),
            suppressed: Vec::new(),
            removed_primary: None,
            holder_check: None,
        }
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
/// records `main_worktree` and `common_dir`.
pub fn gather_default_facts(
    main_worktree: &Path,
    common_dir: &Path,
) -> Result<DefaultFacts, GatherDefaultError> {
    let _ = common_dir;
    let snapshot =
        git::discover_repository(main_worktree).map_err(GatherDefaultError::Discovery)?;
    let default = git::resolve_default_branch(&snapshot);
    Ok(DefaultFacts::read(snapshot, default))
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
}

/// A visible notice a transition asks a surface to show. Emitted from plan
/// 24-02 on; defined here so the outcome's shape is stable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultNotice {
    pub repository: RepositoryKey,
    pub checkout: CheckoutKey,
    pub branch: Option<String>,
    pub default_branch: String,
    pub resulting: DefaultState,
    pub resulting_detail: Option<String>,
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

/// Decide the repository's default row from one snapshot. Pure.
pub fn plan_default_transition(
    state: &RepositoryState,
    repository: RepositoryKey,
    facts: &DefaultFacts,
) -> DefaultTransition {
    let _ = (state, repository, facts);
    DefaultTransition {
        default_row: Some(DefaultRow::Unresolved {
            reason: String::new(),
        }),
        changes: Vec::new(),
        reobserve: Vec::new(),
        adoption: None,
    }
}

/// Apply [`plan_default_transition`] on a clone and commit it only when the
/// clone is valid for save.
pub fn apply_default_transition(
    state: &mut RepositoryState,
    repository: RepositoryKey,
    facts: &DefaultFacts,
) -> Result<DefaultOutcome, DefaultTransitionError> {
    let plan = plan_default_transition(state, repository, facts);
    Ok(DefaultOutcome {
        default_row: plan.default_row.unwrap_or(DefaultRow::Removed),
        changes: plan.changes,
        adopted: None,
        reobserved: Vec::new(),
        notices: Vec::new(),
    })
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

/// The one value every surface projects for a repository's default row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultDescription {
    pub state: DefaultState,
    pub checkout: Option<CheckoutKey>,
    pub path: Option<PathBuf>,
    pub branch: Option<String>,
    pub reason: Option<String>,
}

#[allow(dead_code)]
fn short_branch(branch: &str) -> &str {
    branch.strip_prefix("refs/heads/").unwrap_or(branch)
}

#[allow(dead_code)]
fn row_of(state: &RepositoryState, key: CheckoutKey) -> Option<&SavedCheckout> {
    state.checkouts.iter().find(|checkout| checkout.key == key)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::git::DefaultBranchSource;
    use crate::repository::{
        CheckoutLifecycle, PersistedPath, RepositoryHealth, RetainedSessionState, SavedRepository,
    };
    use crate::testing::{self, git_in, DefaultRowRepo};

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
            &["-b", "feature/kept"],
            None,
        );
        let kept = push_row(
            &mut state,
            repository,
            CheckoutRole::ManagedBranch,
            false,
            &kept_path,
            Some("feature/kept"),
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
}
