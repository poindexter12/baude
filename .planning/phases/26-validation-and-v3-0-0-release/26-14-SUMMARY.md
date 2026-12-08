---
phase: 26-validation-and-v3-0-0-release
plan: "14"
subsystem: tui-tests
status: complete
tags: [e2e, criterion-1, fixture-realism, coverage-matrix, REL-03]
requires:
  - plan 26-03, the pinning walks, the R1, R4 and R7 init tests, the init M1 and P2b tests and the saved-state helpers
  - plan 26-04, the core and daemon init-shape tests the matrix's closing note cites
  - plan 26-06, the finding that a real v2 daemon never writes a primary_default row
provides:
  - 26-CRITERION-1-MATRIX.md, 19 routes by 2 shapes, each cell a named TUI test with disk and git notes
  - scripts/check-matrix.py, per-cell validation and the exact nextest filter of the named tests
  - admission_repo_cloned_on, a clone fixture on any branch
  - eleven new e2e_ tests closing every single-shape cell
  - disk and Git assertions added to the inherited clone R7, R8b, P2b, P4, P5, P6 and M1 tests
affects:
  - plan 26-08 and the release evidence, which can cite the matrix and rerun its exact filter
tech-stack:
  added: []
  patterns:
    - a coverage matrix whose cells are machine-checked against cargo nextest list, then run as an exact test(=path) set with the selected count checked
    - new assertions placed before an inherited test's existing ones, so a control breaks on the new claim and not an older one
key-files:
  created:
    - .planning/phases/26-validation-and-v3-0-0-release/26-CRITERION-1-MATRIX.md
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/check-matrix.py
  modified:
    - baude/src/app.rs
decisions:
  - Inherited clone tests that asserted nothing on the saved file or Git got those assertions added, so every matrix cell states disk and Git evidence instead of recording a gap
  - The matrix's closing note records that the daemon migration test starts from a row shape a real v2 daemon never wrote, and claims no daemon migration realism beyond plan 26-06's pair-v3 evidence
  - Controls that a fixture guard would catch first drop that guard or move the fixture change past it, so the behavior assertion is what breaks
metrics:
  duration: 22min
  completed: 2026-12-08
actuals:
  tokens: 15750
  tasks: 3
  commits: 3
plan_head_before: 6ca71d37fb81536d5c3a70a5c9d001574d1fb1ce
plan_head_after: 44fc1a3df75c125964084ceb21498a1d20b66b2e
---

# Phase 26 Plan 14: Criterion 1 route-by-shape matrix and shape-parity tests Summary

`26-CRITERION-1-MATRIX.md` now records criterion 1 route by route and shape by shape. It has 19 routes, R1 to R8b, P1 to P6 and M1, each with a clone cell and a `git init` cell. Every cell names one TUI test with `disk:` and `git:` notes stating what that test asserts. `check-matrix.py` validates every cell, resolves each name to exactly one listed test, and writes the exact nextest filter. That filter runs 30 tests, all green. Eleven new `e2e_` tests fill the cells that earlier plans proved on one shape only. Seven inherited clone tests also got the saved-file and Git assertions their cells claim. Every new or extended assertion was shown to discriminate by a control that changes a fixture action. No test exposed a production defect, and no production code changed.

## Final matrix check

```
matrix ok rows=19 cells=38 tests=30
matrix-tests-exist
```

`cargo nextest list -p baude -E "$(cat $F)"` selected 30 tests, equal to `$F.count` = 30. Then:

```
Summary [  63.605s] 30 tests run: 30 passed, 487 skipped
matrix-set-green
```

## What changed

- **Task 1, `dbf03ff`:**
  - **Matrix:** a header quoting criterion 1, then the 19-row table. The header says the matrix, not any plan's task title, is the record of which routes have disk and Git evidence. A closing note lists the core and daemon tests as supporting evidence and records two things: why the TUI M1 cells are realistic, and the daemon migration caveat below.
  - **`check-matrix.py`:** standard library only, run as `python3 -I`. It FAILs on rows out of order, a cell without exactly one `t:` name, an empty or missing `disk:` or `git:` note or one out of order, a `missing` or `ambiguous` name, or fewer than 30 distinct tests. It writes `test(=<path>)` joined by ` | `, plus `FILE.count`. Negative runs against scratch copies of the matrix each FAILed as expected: R3 and R4 swapped gave `FAIL rows`; an empty P6 git note gave `FAIL cell P6 Clone: empty git: note`; two names in one cell gave `FAIL cell P2b Clone: 2 t: names`; a duplicated test path gave `FAIL ambiguous`.
  - **`e2e_default_held_by_another_workspace_on_an_init_repository`:** runs the clone test's steps on `admission_repo`, so there is no `origin/HEAD`. It checks:
    - in memory: the default is `Held`, the message names `workspace smoke`, the main row is `Main` on `feature/work` and opened, and no row points into the other workspace
    - on disk: no saved `primary_default` row, the main checkout saved as `Main` on `refs/heads/feature/work`, and no saved row in the other workspace
    - in Git: porcelain and heads unchanged by the admission
  - **Inherited clone P4 test, extended:** checks the same saved rows and the same unchanged porcelain and heads.
- **Task 2, `ffa97a9`:**
  - **`e2e_removed_default_stays_removed_on_an_init_repository`:** the default is `Removed`, the removal message is shown, the sibling is opened and the suppression is kept. On disk, the sibling is saved on `refs/heads/feature/kept` and there is no `primary_default` row. Porcelain and heads are unchanged by the restore.
  - **`e2e_detached_main_on_an_init_repository`:** the row is `Main` with no branch, opened, and the default is `NotCreated main`. A shared helper checks the saved `Main` row with no branch, that there is no saved default, that HEAD is still detached, and that porcelain and heads are unchanged.
  - **`e2e_online_add_keeps_the_recorded_default_on_an_init_repository`:** the main checkout stays on `trunk`, as review cycle 3 asked. It checks:
    - in Git: `origin/HEAD` stays `origin/trunk`, `origin/main` is present, and porcelain and every ref are unchanged
    - on disk: the default is `trunk`, and the only saved `primary_default` row is the main checkout's path on `refs/heads/trunk`
  - **`e2e_online_add_corrects_a_stale_recorded_head_on_an_init_repository`:** `push origin main:old`, then `set-head origin old`, with the remote reachable. It checks:
    - in Git: `origin/HEAD` is corrected to `origin/main`, and only `origin/HEAD` changes among the refs
    - the message says `corrected`
    - on disk: one saved `primary_default` row, the main checkout on `refs/heads/main`
  - **`e2e_refresh_keeps_the_recorded_head_when_unfetched_on_an_init_repository`:** `set-head origin main`, an offline admit, then the bare origin moved to `moved`. After `r`, it checks:
    - the default stays on main, and the message names `git fetch origin`
    - in Git: `origin/HEAD` stays `origin/main`, and porcelain and heads are unchanged
    - on disk: one saved default, on main, at the main checkout
  - **Inherited clone P5 and P6 tests, extended:** each now checks the same saved rows and unchanged Git as its init twin.
- **Task 3, `44fc1a3`:**
  - **`admission_repo_cloned_on(name, branch)`:** builds on `admission_repo_on`, points the bare origin's HEAD at `branch`, then clones. `admission_repo_cloned(name)` calls it with `main`, so the callers keep the same shape. The 153-test regression below runs through it.
  - **`e2e_online_add_falls_back_to_main_on_a_clone_without_origin_head`, R3:** checks:
    - in Git: no `origin/HEAD` before, `origin/main` recorded after, porcelain unchanged, and the refs unchanged apart from `origin/HEAD`
    - on disk: the saved default is on main
  - **`e2e_online_add_falls_back_to_master_on_a_clone`, R4:** uses `admission_repo_cloned_on(.., "master")`, and the clone is checked to be on master. It checks:
    - in Git: `origin/master` recorded, `origin/master` present and `origin/main` absent, porcelain unchanged, and the refs unchanged apart from `origin/HEAD`
    - on disk: the saved default is on master
  - **`e2e_online_add_refuses_a_clone_with_no_resolvable_default`, R5:** checks:
    - the message names `git remote set-head origin -a` and ends with the repair step
    - in Git: nothing recorded, `trunk` and `origin/trunk` present, no `origin/main`, and the refs unchanged
    - in memory and on disk: no default in memory, the saved health is `Unavailable`, and there is no saved default
  - **R8a on both shapes:** `e2e_online_add_refuses_an_unfetched_remote_default_on_an_init_repository` and `..._on_a_clone_without_origin_head` share a helper. Before the add it checks that there is no `origin/HEAD` and that `origin/moved` is absent. After the add it checks:
    - no default, and the message names `git fetch origin`
    - in Git: nothing recorded, and the refs unchanged
    - on disk: no saved default
  - **Step 5a, inherited R7:** the test now pushes `feature` with `git push -q -u origin feature`. It checks the clone saved as `Main` on `refs/heads/feature`, no saved default on feature, that `origin/feature` exists, and that `origin/HEAD` is still `origin/main`.
  - **Step 5a, inherited R8b:** the test reads the saved file after the refresh and checks one saved default, on main, at the clone's path. In both tests the new assertions come before the existing ones.
  - **Inherited clone P2b and M1 tests, extended:** each now checks its saved rows and unchanged porcelain and heads.
  - The matrix notes were tightened so each states only what its test asserts.

## Verify results

All exit codes were captured directly, with no pipe. Logs are in the session scratchpad.

| Command | Exit | Result |
|---|---|---|
| Task 1: `cargo nextest run -p baude -E 'test(e2e_default_held_by_another_workspace_on_an_init_repository)'` | 0 | 1 passed |
| Task 1 matrix check, at that point | 1 | exactly 10 `missing` lines, see below |
| Task 2 filter, five tests | 0 | 5 passed |
| Task 3 filter, five tests | 0 | 5 passed |
| Task 3 matrix check | 0 | `matrix ok rows=19 cells=38 tests=30`, `matrix-tests-exist` |
| Task 3 exact matrix set | 0 | 30 selected = count 30, 30 passed, `matrix-set-green` |
| Regression `test(default_row_) \| test(pending_default_) \| test(online_add_) \| test(refresh_default_) \| test(migration_) \| test(/e2e_/) \| test(admission) \| test(admit_)` | 0 | 153 passed, 1 slow |
| `cargo fmt -p baude -- --check`, `cargo clippy -p baude --tests -- -D warnings` | 0, 0 | after each task |

At Task 1, the matrix check's `missing` lines named exactly the ten Task 2 and Task 3 tests:

```
FAIL missing e2e_online_add_keeps_the_recorded_default_on_an_init_repository
FAIL missing e2e_online_add_falls_back_to_main_on_a_clone_without_origin_head
FAIL missing e2e_online_add_falls_back_to_master_on_a_clone
FAIL missing e2e_online_add_refuses_a_clone_with_no_resolvable_default
FAIL missing e2e_online_add_corrects_a_stale_recorded_head_on_an_init_repository
FAIL missing e2e_online_add_refuses_an_unfetched_remote_default_on_a_clone_without_origin_head
FAIL missing e2e_online_add_refuses_an_unfetched_remote_default_on_an_init_repository
FAIL missing e2e_refresh_keeps_the_recorded_head_when_unfetched_on_an_init_repository
FAIL missing e2e_removed_default_stays_removed_on_an_init_repository
FAIL missing e2e_detached_main_on_an_init_repository
```

No load-sensitive test needed a rerun.

## Behavior-changing controls

Each control was a temporary fixture edit to `app.rs`. The test was run alone and went red, and the file was then restored from a byte copy, confirmed with `cmp`. The filters above are the green reruns.

| Test | Control | Red run, the assertion that broke |
|---|---|---|
| `e2e_default_held_by_..._init_repository` | the other workspace's worktree on `main` omitted | `the default is held by another workspace: Some(NotCreated { branch: "main" })` |
| `admit_repository_reports_a_default_held_...`, clone P4, extended | the switch is to `feature/other` instead of `feature/work` | `the state file holds the main checkout as Main on its branch`, left `feature/other` |
| `e2e_removed_default_stays_removed_on_an_init_repository` | the removed primary is not recorded, `suppress_primary` skipped | the removal message assertion, `message: None` |
| `default_row_admission_with_a_removed_default_...`, clone P5, extended | the sibling is made on `feature/other` | `the state file holds the admitted sibling on feature/kept`, left `feature/other` |
| `e2e_detached_main_on_an_init_repository` | the detach omitted | role, left `PrimaryDefault`, right `Main` |
| `default_row_admission_of_a_detached_main_...`, clone P6, extended | the porcelain and heads capture moved before the detach | `the admission created no worktree`, porcelain `detached` vs `branch refs/heads/main` |
| `e2e_online_add_keeps_the_recorded_default_on_an_init_repository` | the `set-head origin trunk` skipped | `the recorded HEAD is kept`, left `origin/main`; message `using origin/main, recorded as origin/HEAD`, so the default is main and no saved default is on trunk |
| `e2e_online_add_corrects_a_stale_..._init_repository` | the origin made unreachable before the add | `the recorded HEAD is corrected`, left `origin/old`; message `kept recorded default old` |
| `e2e_refresh_keeps_..._unfetched_on_an_init_repository` | `git fetch -q origin` before the refresh | `the default stays on main`, left `refs/heads/moved`; message `origin/HEAD corrected from main to moved`. A first try put the fetch before the fixture guard, which broke on `origin/moved is not fetched`; it was moved after the guard so the behavior assertion is what breaks |
| `e2e_online_add_falls_back_to_main_on_a_clone_without_origin_head` | `trunk` pushed and `set-head origin trunk` instead of `-d`, with the no-`origin/HEAD` guard dropped | `the fallback is recorded`, left `origin/trunk`; message `kept recorded default trunk` |
| `e2e_online_add_falls_back_to_master_on_a_clone` | `git push -q origin master:main` before the origin is made unreachable | `the master fallback is recorded`, left `origin/main` |
| `e2e_online_add_refuses_a_clone_with_no_resolvable_default` | the `set-head -d` skipped | the refusal message assertion. The dangling recorded HEAD gives `remote origin HEAD target refs/remotes/origin/main is missing; refresh local remote metadata; fix it, then press r on the repository row`, with no `set-head origin -a` |
| `e2e_online_add_refuses_an_unfetched_..._init_repository` | `git fetch -q origin` just before the add | `no default resolves`, left `refs/heads/moved`; message `origin default branch is moved` |
| `e2e_online_add_refuses_an_unfetched_..._clone_without_origin_head` | same | same, left `refs/heads/moved` |
| `online_add_of_a_clone_on_a_feature_branch_...`, inherited R7 | the clone switched back to `main` after the push, before the add | `the state file holds the clone as Main on feature`, left `(PrimaryDefault, refs/heads/main)` |
| `refresh_default_keeps_the_recorded_head_...`, inherited R8b | `git fetch -q origin` before the refresh | `the state file holds one default row, on main`, left `[]`. The default moved to `moved`, not created yet, per the message `origin/HEAD corrected from main to moved; the default checkout on moved is not created yet` |
| `default_row_admission_reuses_a_worktree_on_default`, clone P2b, extended | the porcelain capture moved before the `wt-main` add | `admission created no worktree`, the porcelain had one worktree vs two |
| `migration_tracer_tui_restore_saves_schema_4`, clone M1, extended | the porcelain and heads capture moved before the switch | `the restore changed no worktree`, branch `claude/deps-sweep-in-range` vs `main` |

## Daemon migration caveat, per the orchestrator note

The matrix's cells are TUI tests, so no cell is a daemon migration cell. Both TUI M1 cells start from a TUI state file. Plan 26-06's `pair-v2` check P2 read a `primary_default` row from TUI files that v2.8.1 and v2.9.0 wrote themselves, so those cells model a row shape v2 really wrote. The closing note lists `migration_tracer_daemon_restore_on_an_init_repository` as supporting evidence only. It says that test builds its schema 3 file from a v3-saved daemon file holding a `primary_default` row, a shape no v2 daemon wrote. The test therefore proves the migration code moves such a row. It does not prove what a real v2 daemon file does on upgrade; that evidence is plan 26-06's `pair-v3` "no default rows moved". This does not hide a production defect within this plan's reach. A real v2 daemon row is `main`, the migration leaves `main` rows as they are, and the TUI cells and their controls show the moved-row path running on files shaped like the ones v2 wrote.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing evidence] Inherited clone tests extended beyond R7 and R8b**
- **Found during:** Task 1, writing the matrix
- **Issue:** The clone P4, P5, P6 and P2b tests asserted nothing on the saved file. P4, P6 and P2b also asserted nothing on Git. M1 asserted the file's schema and backup but not the saved row or Git. Their cells would have had to record a gap, while criterion 1 asks for assertions on Git metadata and state files.
- **Fix:** Added saved-file and porcelain and heads assertions to each, without changing any existing assertion. Each has a control in the table above that breaks a new assertion. The only edits to existing lines rename a `_state_root` binding to `state_root`.
- **Files modified:** baude/src/app.rs
- **Commits:** `dbf03ff` P4, `ffa97a9` P5 and P6, `44fc1a3` P2b and M1

**2. [Rule 1 - Test fixture] R6 init uses `push origin main:old` with no fetch**
- **Found during:** Task 2
- **Issue:** The plan says to push a second branch `old`. A `git fetch` after the push would, on Git 2.48 and later, create `origin/HEAD` as `origin/main` before the `set-head`.
- **Fix:** Push `main:old`, which writes `refs/remotes/origin/old` itself, then `set-head origin old`. The test asserts the stale head is `origin/old` before the add. The main checkout stays on main.
- **Commit:** `ffa97a9`

**3. [Rule 1 - Test robustness] Controls kept past fixture guards**
- **Found during:** Task 2 R8b and Task 3 R3
- **Issue:** Fixture guards added for realism, such as "no origin/HEAD" and "origin/moved is not fetched", catch a control's fixture change before the behavior assertion.
- **Fix:** The R8b control fetches after the guard. The R3 control drops its no-`origin/HEAD` guard together with the `-d`, the same pattern plan 26-04 used. The R8a controls fetch inside the shared helper, after its guards.
- **Commits:** none, since controls are temporary

**4. Stray bytecode.** A probe that imported `check-matrix.py` through importlib wrote `scripts/__pycache__`, and it was removed before any commit. The verifies ran the script only as `python3 -I`, which this plan's runs never saw write bytecode.

No new test exposed a production defect, and no production code changed.

## Known Stubs

None.

## Threat surface

There is no new surface. Every new test builds through `admission_repo`, `admission_repo_cloned` or `admission_repo_cloned_on`, all of which hold a `TestRedirect` and a workspace override (T-26-07). T-26-08 and T-26-55 are mitigated by the per-test controls, the per-cell matrix check and the exact set run with its count checked.

## Self-Check: PASSED

- FOUND: `.planning/phases/26-validation-and-v3-0-0-release/26-CRITERION-1-MATRIX.md`, which contains `t:e2e_pinning_walk_on_an_init_repository`
- FOUND: `.planning/phases/26-validation-and-v3-0-0-release/scripts/check-matrix.py`, which contains `def check`
- FOUND: `baude/src/app.rs` with `fn e2e_default_held_by_another_workspace_on_an_init_repository` and `fn admission_repo_cloned_on`. `grep -c 'fn e2e_'` returns 19, the 8 from 26-03 plus 11 new.
- FOUND: commits `dbf03ff`, `ffa97a9` and `44fc1a3` are ancestors of HEAD
- Acceptance greps: there are 30 distinct `` `t:` `` names in the matrix. `"push", "-q", "-u", "origin", "feature"` appears 2 times, and each Task 2 and Task 3 `fn` name appears once.
