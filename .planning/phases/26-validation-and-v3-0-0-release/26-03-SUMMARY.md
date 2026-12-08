---
phase: 26-validation-and-v3-0-0-release
plan: "03"
subsystem: tui-tests
status: complete
tags: [e2e, criterion-1, fixture-realism, pinning, resolution, migration, REL-03]
requires:
  - plan 26-01, the TUI migration note store the migration test restores through
provides:
  - e2e_ pinning walk on a clone and on a git init repository, P1, P2, back, P2c and P3
  - four e2e_ online-add tests, R1 on both shapes told apart from the name fallback, R4 on master, R7 on init
  - e2e_ schema 3 migration and P2b reuse on the git init shape
  - state-file read-back in five existing online-add tests
  - admission_repo_on, advertise_trunk, pinning_walk, porcelain_worktrees and saved-state helpers
affects:
  - plan 26-14, whose route-by-shape matrix cites these tests as cells
tech-stack:
  added: []
  patterns:
    - a remote that advertises trunk while origin/main stays present, so only the ls-remote answer can reach trunk
    - an in-test unreachable control beside the reachable case
    - a fetch with remote.origin.followRemoteHEAD=never to keep a clone without origin/HEAD on Git 2.48 or later
key-files:
  created: []
  modified:
    - baude/src/app.rs
decisions:
  - The walk's P2c opens the default through enter_on_default_slot, the production Enter on the pending row
  - The clone without origin/HEAD fetches with followRemoteHEAD=never, because Git 2.48 and later recreate a missing origin/HEAD on fetch
metrics:
  duration: 15min
  completed: 2026-12-08
actuals:
  tokens: 10000
  tasks: 3
  commits: 3
plan_head_before: 6569ab1932b22a3274ee363ed709c5d5b1294911
plan_head_after: 3e3cf906780a1be14edbde6c656f7f1f2f09c5d2
---

# Phase 26 Plan 03: Criterion 1 end to end on clone and git init shapes Summary

Eight new `e2e_` tests in `baude/src/app.rs` prove criterion 1's named routes on a real clone and on the `git init` plus `push -u` shape. Each one reads the App, the state file read back from disk, `git worktree list --porcelain` and every ref. The remote's ls-remote answer is now told apart from the `origin/main` fallback, and each new test has a behavior-changing control that was run red and then restored. No production code changed.

## What changed

- **Fixtures:**
  - `admission_repo_on(name, branch)` now holds the body of `admission_repo`, keeps `must_use`, and passes `CommittedRepo.branch: Some(branch)`. `admission_repo(name)` calls it with `"main"`.
  - `advertise_trunk(fixture, repo)` switches `repo` to a new `trunk`, runs `push -u` on it, and points the bare origin's HEAD at `refs/heads/trunk`.
  - Helpers: `porcelain_worktrees`, `saved_has_primary`, `saved_repository_at`, `saved_primary_branches`, `saved_role_at`, `online_add_result`, `assert_remote_answer_recorded`, `assert_unreachable_falls_back_to_main` and `clone_without_origin_head_advertising_trunk`.
- **Task 1, `c1156e4`:**
  - `pinning_walk(fixture)` is shared by `e2e_pinning_walk_on_a_clone` and `e2e_pinning_walk_on_an_init_repository`. The init test first asserts that no `origin/HEAD` exists.
  - **P1:** the main checkout row is `PrimaryDefault` on main in memory and on disk. There is one worktree, the default is `Checkout(key)`, and refs are unchanged.
  - **P2:** the same key becomes `Main` on feature in memory and on disk. The saved file has no `primary_default` row, the default is `NotCreated main`, porcelain and heads are unchanged by the tick, and no notice is shown.
  - **Back:** the row is `PrimaryDefault` on main again, on disk, and the default is that checkout.
  - **P2c:** `enter_on_default_slot` creates a new row. On disk it is `PrimaryDefault`, `managed_by_baude`, on main, under the fixture's managed root. Porcelain gains exactly one worktree, on `refs/heads/main`, at that saved path, and no ref moves.
  - **P3:** a switch to `other` inside the made worktree leaves `ManagedBranch` on other, `managed_by_baude`, in memory and on disk. The message equals `DefaultNotice{..}.message(<main folder name>)`, the default is `NotCreated main`, and Git is unchanged by the tick.
- **Task 2, `f0b201d`:**
  - `e2e_online_add_records_the_remote_answer_on_an_init_repository` and `..._on_a_clone_without_origin_head` check that `origin/HEAD` is `origin/trunk`, the default in memory is `refs/heads/trunk`, the saved `primary_default` rows are exactly `[refs/heads/trunk]`, and `refs/remotes/origin/main` is present. Each test then runs its own unreachable control on a fresh fixture, which records `origin/main` and saves no trunk default.
  - `e2e_online_add_falls_back_to_master_on_an_init_repository` checks that `origin/HEAD` is `origin/master`, the default is on `refs/heads/master` in memory, the description branch is `Some("master")`, and the saved default rows are `[refs/heads/master]`. The message names `origin/master`, porcelain is unchanged, and the refs are unchanged except the added `refs/remotes/origin/HEAD`.
  - `e2e_online_add_of_an_init_repository_on_a_feature_branch_uses_the_default` checks that `origin/HEAD` is `origin/main` and that no feature default exists in memory or on disk. The main checkout is `Main` on feature in memory and on disk, and the default is `NotCreated main`.
  - The five existing tests now read `saved_state_at(&state_root)`:
    - R1 init and R3: a saved default on main.
    - R2: the saved `Main` row on feature and no saved default.
    - R6: the saved `Main` row on main and no saved default, because the corrected release default is not created.
    - R5: the saved repository's health is `Unavailable(_)` and the file has no `PrimaryDefault` row with its key.
- **Task 3, `3e3cf90`:**
  - `e2e_migration_restore_on_an_init_repository_moves_the_default` checks:
    - raw schema 4 on disk, with the `.schema3.bak` byte-equal to the schema 3 file
    - the row `Main` on `refs/heads/claude/deps-sweep-in-range` in memory and on disk
    - the default `NotCreated main`
    - porcelain and heads unchanged by `restore()`
  - `e2e_admission_reuses_a_worktree_on_default_on_an_init_repository` checks that `wt-main` is `PrimaryDefault` and not managed, in memory and on disk, with the default `Checkout(wt-main)`. The main row is `Main` on feature, on disk too, and admission created no worktree and moved no ref.

## Verification

| Filter | Result |
|---|---|
| `cargo nextest run -p baude -E 'test(/e2e_pinning_walk_/)'` | exit 0, 2 tests run, 2 passed |
| `cargo nextest run -p baude -E 'test(/e2e_online_add_/) \| test(online_add_)'` | exit 0, 11 tests run, 11 passed; all four `e2e_online_add_` tests listed |
| `cargo nextest run -p baude -E 'test(/e2e_migration_/) \| test(/e2e_admission_/) \| test(migration_tracer_tui_)'` | exit 0, 3 tests run, 3 passed |
| Regression `test(default_row_) \| test(pending_default_) \| test(online_add_) \| test(refresh_default_) \| test(migration_) \| test(/e2e_/)` | exit 0, 119 tests run, 119 passed, 1 slow |
| `cargo fmt --check -p baude`, `cargo clippy -p baude --tests -- -D warnings` | exit 0, exit 0 |

All exit codes were captured directly. Logs are in the session scratchpad.

Acceptance greps:
- `enter_on_default_slot(` appears 9 times.
- In the `pinning_walk` body, `tick_now(&mut app)` appears 4 times: the lines at P2, Back, P2c and P3. The helper's only default-check calls are `tick_now(&mut app);`, and its default is opened by `let outcome = enter_on_default_slot(&mut app, &main_path, repository, None);`. A grep of the body for the core-direct opener and for a bare App tick returns 0.
- `refs/remotes/origin/trunk` appears 2 times and `Some("master")` once.
- `saved_state_at(&state_root)` appears 19 times; it was 11.

## Behavior-changing controls

Each control changed a fixture action. The file was then restored from a backup and the filter rerun green, as shown in the table above.

| Test | Control | Red run, the failing assertion |
|---|---|---|
| `e2e_pinning_walk_on_a_clone` | `git switch -q -c feature` removed from P2 | `P2: the same row is Main`, left `PrimaryDefault` |
| `e2e_pinning_walk_on_an_init_repository` | same | `P2: the same row is Main`, left `PrimaryDefault` |
| `e2e_online_add_records_the_remote_answer_on_an_init_repository` | In-test control: the unreachable half passes, recording `origin/main`. Also run: `make_origin_unreachable` added to the reachable half | `the remote's answer is recorded`, left `refs/remotes/origin/main`, message `using origin/main, recorded as origin/HEAD` |
| `e2e_online_add_records_the_remote_answer_on_a_clone_without_origin_head` | same two | same, left `refs/remotes/origin/main` |
| `e2e_online_add_falls_back_to_master_on_an_init_repository` | `git push -q origin master:main` before the origin is made unreachable | `origin/HEAD` assertion, left `refs/remotes/origin/main`, right `refs/remotes/origin/master` |
| `e2e_online_add_of_an_init_repository_on_a_feature_branch_uses_the_default` | `git switch -q main` after the feature push | `the main checkout is the Main row on feature`, left `(PrimaryDefault, refs/heads/main)` |
| `e2e_migration_restore_on_an_init_repository_moves_the_default` | No-switch: the `git switch -c claude/deps-sweep-in-range` is omitted, and `drift_like_v2` and `write_schema3_state` are kept | `row.role == Main`, left `PrimaryDefault` |
| same | Current-schema: the switch is kept, and `drift_like_v2` and `write_schema3_state` are skipped | `the backup holds the schema 3 bytes`, left `None` |
| `e2e_admission_reuses_a_worktree_on_default_on_an_init_repository` | `git worktree add wt-main main` omitted | `the wt-main row exists`, panic with the message |

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug, test fixture] Managed-root containment compared an uncanonicalized path**
- **Found during:** Task 1, first run
- **Issue:** On macOS the saved path is under `/private/var` and `managed_root()` is under `/var`, so `starts_with` failed.
- **Fix:** canonicalize both sides before comparing. No production change.
- **Commit:** `c1156e4`

**2. [Rule 1 - Fixture realism] The clone without origin/HEAD fetches with `followRemoteHEAD=never`**
- **Found during:** Task 2
- **Issue:** The plan's `git fetch -q origin` would, on Git 2.48 and later, the suite runs on 2.54, recreate `refs/remotes/origin/HEAD` and let the test pass without the ls-remote answer.
- **Fix:** fetch with `-c remote.origin.followRemoteHEAD=never`, as `online_add_corrects_a_stale_recorded_head` does, and assert that `origin/HEAD` is absent and `origin/trunk` is a commit before the add.
- **Commit:** `f0b201d`

**3. [Rule 1 - Test robustness] The reuse test looks up `wt-main` only when the folder exists**
- **Found during:** Task 3 control
- **Issue:** `row_at_path` canonicalizes and unwraps, so the no-worktree control panicked inside the lookup instead of on the named assertion.
- **Fix:** look the row up only when `wt_main.exists()`. The control then fails on `the wt-main row exists`.
- **Commit:** `3e3cf90`

No new test exposed a production defect, and no production code changed.

## Known Stubs

None.

## Self-Check: PASSED

- `baude/src/app.rs` contains `fn e2e_pinning_walk_on_an_init_repository` and the seven other `e2e_` tests; `grep -c 'fn e2e_'` returns 8.
- Commits `c1156e4`, `f0b201d` and `3e3cf90` are ancestors of HEAD.
