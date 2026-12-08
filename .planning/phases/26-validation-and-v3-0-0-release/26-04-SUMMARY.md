---
phase: 26-validation-and-v3-0-0-release
plan: "04"
subsystem: core-and-daemon-tests
status: complete
tags: [e2e, criterion-1, fixture-realism, pinning, migration, daemon, REL-03]
requires:
  - plan 26-01, RepositoryMigration::Demoted and the report accessors
  - plan 26-02, the daemon migration boundary record last_migration_for_test
provides:
  - shape_init_repository_main_checkout_that_followed_moves, the core schema 3 migration on the git init shape
  - migration_tracer_daemon_restore_on_an_init_repository, the daemon restore attributed to the migration and right on the first GET /rows before any poll
  - e2e_daemon_pinning_walk_on_an_init_repository, P1, P2, back, P2c and P3 through the daemon poll
  - porcelain_worktrees helper in mod default_row_api
affects:
  - plan 26-14, whose route-by-shape matrix can cite these tests as the core and daemon cells for the git init shape
tech-stack:
  added: []
  patterns:
    - read the migration-boundary report and the first GET /rows before any poll, then keep the poll as a separate idempotence check
    - two controls for a restore test, one that skips the migration entirely and one that keeps it but leaves nothing to move
key-files:
  created: []
  modified:
    - baude-core/src/migration.rs
    - bauded/src/api.rs
decisions:
  - The daemon restore test also asserts the idempotence poll returns 0, beyond the plan's equal-response and equal-saved-row checks, because migration_rows_are_right_on_the_first_request already proves a freshly seeded unchanged repository is not regathered
  - The core control also drops the fixture-shape guard that asserts the row followed the switch, since that guard would otherwise trip first and hide whether the Moved assertion discriminates
metrics:
  duration: 8min
  completed: 2026-12-08
actuals:
  tokens: 5223
  tasks: 2
  commits: 2
plan_head_before: 29c30a330c7b8b0ef6580c9ebe0df0a0e9e7928c
plan_head_after: 6c9b295425699b318cf115f579a1a04b31a2afd5
---

# Phase 26 Plan 04: Criterion 1 in the core and the daemon on the git init shape Summary

Three new tests prove criterion 1 on the `git init` plus `push -u` shape, which has no `refs/remotes/origin/HEAD`. The first covers the schema 3 migration in the shared core. The second covers the same migration inside the daemon's restore. The third walks every pinning transition through the daemon's poll and `GET /rows`. Each assertion checks the saved file and Git. The daemon restore test reads the report recorded at the migration boundary and the first `GET /rows` before any poll runs, so the transition is credited to the migration and not to the recovery, reopen or save that come after it. Every new test was run red once with a control that changes its behavior, then restored. No production code changed.

## What changed

- **Task 1, `c46acd1`:**
  - **Core, `shape_init_repository_main_checkout_that_followed_moves`:**
    - Builds the repository with `testing::default_row_pushed`. It asserts `refs/remotes/origin/main` is present and `refs/remotes/origin/HEAD` is absent, then runs a real `git switch -c claude/deps-sweep-in-range`.
    - Captures porcelain and heads, then applies `drift_like_v2` and `write_schema3_state`. The file loads as `NeedsDefaultMigration`, and `migrate_default_rows` runs on it.
    - Asserts `moved() == 1`, `demoted() == 0` and `left() == 0`, and the outcome `Moved(NotCreated { branch: "main" })`. The row is `Main` on `refs/heads/claude/deps-sweep-in-range`. The file is at raw schema 4 and equals the staged state, the backup is byte-equal, there is no `.tmp-` entry, and porcelain and heads are unchanged. The state lock is released at the end.
  - **Daemon, `migration_tracer_daemon_restore_on_an_init_repository`:**
    - Built on `default_row_fixture_with("migration-tracer-daemon-init", default_row_pushed)`. The test admits through `POST /sessions`, kills and reaps, runs a real switch, rewrites the file the v2 way through `rewrite_like_v2`, captures porcelain and heads, and restores a fresh persisting `Manager` through `restored_daemon`.
    - **Migration boundary:** `last_migration_for_test()` is Some, the status is neither blocked nor dirty, `degraded` is None, and there is exactly one repository with outcome `Moved(NotCreated { branch: "main" })`. The report's state has the admitted key as `Main` on `refs/heads/claude/deps-sweep-in-range`.
    - **First response, before any poll:** the entry is `main` on `claude/deps-sweep-in-range`, and the default is `not_created` on `main`.
    - **Disk and Git:** raw schema 4. The backup equals the v2 bytes. The saved row read from disk is `Main` on `refs/heads/claude/deps-sweep-in-range`. Porcelain and heads equal the capture taken before the restore.
    - **Idempotence:** `poll` returns 0. The second `GET /rows` entry and default equal the first, and the saved row is unchanged.
- **Task 2, `6c9b295`, `e2e_daemon_pinning_walk_on_an_init_repository`:**
  - Built on `default_row_fixture_with("e2e-daemon-walk-init", default_row_pushed)`. It first asserts that no `origin/HEAD` exists.
  - Every step is checked on `GET /rows`, on the saved role and `observed_branch` read from disk, and on porcelain and heads. Those are captured right after each user `git` command and compared after the poll.
  - **P1:** the entry is `primary_default` on main, and the default is `checkout` with that key. The saved row is `PrimaryDefault` on `refs/heads/main`, and porcelain lists one worktree.
  - **P2:** after `switch -c feature`, poll returns 1. The entry is `main` on feature, the default is `not_created` on main, and the saved row is `Main` on `refs/heads/feature`.
  - **Back:** after `switch main`, poll returns 1. The entry and the saved row are `PrimaryDefault` on main again, and the default is that checkout.
  - **P2c:** after `switch feature`, poll returns 1. Then `POST /sessions` with `worktree: main` creates a new key whose entry is `primary_default` on main, `managed_by_baude` true, and the default's `checkout_key`. The main checkout's entry is `main`. The saved row is `PrimaryDefault`, `managed_by_baude`, on `refs/heads/main`. Porcelain gains exactly one block, and that block's `worktree` line equals the saved `observed_path` and its `branch` line is `refs/heads/main`. `branch_heads` equals its value from before the admission.
  - **P3:** after `switch -c other` inside the made worktree, poll returns 1. The entry is `managed_branch` on other, `managed_by_baude` true, and the default is `not_created` on main. The saved row is `ManagedBranch` on `refs/heads/other`, and the main checkout's saved row is still `Main` on `refs/heads/feature`. Git is unchanged by the poll, and a second poll returns 0.
  - Adds the `porcelain_worktrees(porcelain) -> Vec<(path, branch)>` helper in `mod default_row_api`.

## Verify results

All exit codes were captured directly. Logs are in the session scratchpad.

| Command | Exit | Result |
|---|---|---|
| `cargo nextest run -p baude-core -E 'test(migration::tests::shape_init_)'` | 0 | 1 passed |
| `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | 0 | 2 passed |
| `cargo nextest run -p bauded -E 'test(/e2e_daemon_/)'` | 0 | 1 passed |
| `cargo nextest run -p bauded -E 'test(default_row_) \| test(migration_) \| test(refresh_default) \| test(/e2e_daemon_/)'` | 0 | 63 passed, no load-sensitive reruns needed |
| `cargo fmt --all -- --check` | 0 | clean |
| `cargo clippy -p baude-core -p bauded --all-targets` | 0 | only the existing `package.homepage` manifest warning |

Acceptance greps: `last_migration_for_test()` appears 6 times in `bauded/src/api.rs`, at least 4 required. `default_row_fixture_with(` appears 5 times, at least 5 required. The awk check that the first `only_repository` comes before the first `poll(` in the restore test returns 1.

## Behavior-changing controls

Each control was a temporary edit. The test was run red, then the file was restored from a copy and run green again.

| Test | Control | Assertion that broke |
|---|---|---|
| `shape_init_repository_main_checkout_that_followed_moves` | skip the `git switch`, together with the fixture-shape guard that would trip first | `assert_eq!(report.moved(), 1)`: left 0, right 1, outcome `Unchanged(Checkout(CheckoutKey(1)))` |
| `migration_tracer_daemon_restore_on_an_init_repository`, current-schema control | skip the whole v2 rewrite, so the file stays at schema 4 as the admitting daemon saved it | `boundary.expect("the migration arm recorded its report")` panicked because `last_migration_for_test()` was None |
| `migration_tracer_daemon_restore_on_an_init_repository`, no-switch control | keep the v2 rewrite at schema 3 but skip the `git switch` | the outcome assertion: left `Unchanged(Checkout(CheckoutKey(1)))`, right `Moved(NotCreated { branch: "main" })`, which shows the report tells Unchanged apart from Moved |
| `e2e_daemon_pinning_walk_on_an_init_repository` | skip the P3 `git switch -q -c other` | `P3: one pass applies the switch`: left 0, right 1 |

## Deviations from Plan

None. The plan was executed as written. Two choices noted under `decisions` stay inside the plan's scope: the idempotence poll count is asserted to be 0, and the core control also drops the shape guard so that the `Moved` assertion is the one that breaks.

## Threat surface

There is no new surface. All three tests run under isolated fixture roots with `TestRedirect`. T-26-09 is mitigated by the porcelain and ref comparisons around every migration and poll. T-26-10 is mitigated by the boundary report, the first response read before any poll, and the recorded controls.

## Self-Check: PASSED

- FOUND: baude-core/src/migration.rs with `fn shape_init_repository_main_checkout_that_followed_moves`
- FOUND: bauded/src/api.rs with `fn migration_tracer_daemon_restore_on_an_init_repository` and `fn e2e_daemon_pinning_walk_on_an_init_repository`
- FOUND: c46acd1, 6c9b295 in HEAD's history
