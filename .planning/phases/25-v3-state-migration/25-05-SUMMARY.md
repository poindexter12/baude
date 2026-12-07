---
phase: 25-v3-state-migration
plan: "05"
subsystem: daemon
tags: [state-migration, schema-4, daemon, get-rows, pwa, restore, default-rows, tdd]
status: complete

requires:
  - phase: 25-v3-state-migration
    provides: "plan 25-01: the NeedsDefaultMigration arm in Manager::restore_loaded, migrate_default_rows_for_test, MigrationError::still_schema3, Schema3Source::source_path, fail_read_back_for_test, fault_backups_for_test, created_temps_for_test, drift_like_v2, write_schema3_state, raw_schema_version; plan 25-02: MigrationReport::message with left clauses and RepositoryMigration::row"
  - phase: 24-pinned-default-rows
    provides: "DefaultCacheEntry, describe_default, publish_default, poll_default_rows with its Gathering hook, RepositoryRowView.default, the PWA defaultLine"
provides:
  - "seed_migrated_defaults: the daemon default cache seeded from the report on Ok, fingerprint taken before the gather"
  - "migration_log_line: one state migration line on stderr and in default_row_log_for_test, no default_row_moved event"
  - "migration_left and the GET /rows migration note, MigrationNoteView with state left and the reason, omitted when absent, dropped by publish_default"
  - "the PWA migrationLine: migration, left as it was and the escaped reason under the repository heading"
  - "failure wording chosen by still_schema3, naming source_path, else restart bauded to load the state file as it is on disk"
  - "test seams: last_migration_for_test, migration_failure_for_test, repository_state_for_test"
  - "11 migration_ tests in the bauded package and 1 PWA test"
affects: [25-06, 25-07]

actuals:
  tokens: 12936
  tasks: 3
  commits: 6
plan_head_before: e87cefcce66759790c358c1daafc09c5f75d2c12
plan_head_after: 11cfe144e474b2a3b05983422710f0967b8eee69

tech-stack:
  added: []
  patterns:
    - "A test-only boundary record taken at the migration arm, so a state the closing save clears is still assertable"
    - "A fault seam only one writer can consume, consulted ahead of the scheduled save window, so an ordering mutant shows up as an early schema 4 write"
    - "An additive GET /rows key serialized only when present, filled from an in-memory map at restore so rows stays a pure read"

key-files:
  created: []
  modified:
    - bauded/src/manager.rs
    - bauded/src/api.rs
    - bauded/web/removal-controller.js
    - bauded/web/tests/removal-controller.test.js

key-decisions:
  - "migration_left holds only Left with row None; a held or unresolved repository already carries its reason in default.reason"
  - "publish_default is the one published insert into default_rows, so it is the one place migration_left is cleared; the poll and the reopen transition both reach it through commit_default_facts"
  - "migration_failure_for_test is pub(crate) and taken by the arm, with the scheduled window consulted lazily only when it is None"
  - "sw.js CACHE was not bumped: the plan does not list sw.js or the web.rs parity test that pins baude-v11"

requirements-completed: [MIGR-01, MIGR-02, MIGR-03]

coverage:
  - id: D1
    description: "A v3 daemon started on a drifted v2 file serves the moved default on its first GET /rows, the next poll makes no repeat gather for the seeded unchanged repository and gathers it once its HEAD changes, and one migration line is logged"
    requirement: MIGR-01
    verification:
      - kind: integration
        ref: "cargo nextest run -p bauded -E 'test(migration_rows_)'"
        status: pass
    human_judgment: false
  - id: D2
    description: "The daemon-made default becomes a removable managed branch, a held default carries its reason, a missing checkout is left by the migration and handled by ordinary restore, and every repository left with no default row carries a migration note on GET /rows and in the PWA until a default is published"
    requirement: MIGR-03
    verification:
      - kind: integration
        ref: "cargo nextest run -p bauded -E 'test(migration_shapes_) | test(migration_own_file_) | test(migration_rows_left_)'"
        status: pass
      - kind: unit
        ref: "bash scripts/check-web-suites.sh"
        status: pass
    human_judgment: false
  - id: D3
    description: "A failed daemon migration keeps the v2 file ahead of every recovery with the hint still_schema3 allows, a degraded write is visible at the arm and cleared by the closing save, the next start finishes a failed one, and a migrated file is not migrated again"
    requirement: MIGR-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p bauded -E 'test(migration_)'"
        status: pass
    human_judgment: false

duration: "37m"
completed: 2026-12-07
---

# Phase 25 Plan 05: v3 State Migration, Daemon Side Summary

**On its first v3 start the daemon seeds its default rows from the migration report, so the first `GET /rows` serves every migrated default before any poll, and the next poll does not gather an unchanged migrated repository again. It logs `state migration: ` followed by `MigrationReport::message()` exactly once. Every repository the migration left with no default row carries a `migration` note on `GET /rows`, which the PWA draws under the repository heading. A failed migration blocks persistence with wording chosen by `still_schema3()` that names `source_path()`.**

## Performance

- **Duration:** 37m, from 2026-12-07T03:37:52Z to 2026-12-07T04:15:13Z, at load averages of 28 to 31.
- **Tasks:** 3 of 3, each as TDD RED then GREEN.
- **Files modified:** 4.

## Accomplishments

- **Seeding.** On `Ok`, `seed_migrated_defaults` inserts one `DefaultCacheEntry` per `MigratedRepository`, with the report's fingerprint, `outcome.row()` cloned, and the current time. It runs before `reconcile_teardown_recoveries` and before reopen. Nothing is seeded on `Err`.
- **Log line.** `migration_log_line` gives `state migration: {message}`. It goes to stderr once, and to `default_row_log_for_test` under `cfg(test)`. No `default_row_moved` event is published.
- **Boundary record.** `last_migration_for_test` holds the report and `persistence_status()` as they were at the end of the arm, before any recovery, reopen or closing save can change them.
- **Migration note.** `migration_left` holds the reason for each `Left { row: None }` repository and nothing else. `publish_default` is the only published insert into `default_rows`, and it clears the entry. `RepositoryRowView.migration` is a `MigrationNoteView { state: "left", reason }`, skipped when `None`. `rows` sets it in one line from `migration_note_view` and stays a pure read.
- **PWA.** `migrationLine` draws a `rowwrap pendingdefault migrationleft` block. Its first line is `<span class="role">migration</span>left as it was` and its second is the escaped reason, placed right after `defaultLine`. The markup matches `defaultLine`'s, so `style.css` is unchanged.
- **Failure wording.** When `still_schema3()` holds: `{error}; {source_path} is still at schema 3 and the next start retries the migration`. Otherwise: `{error}; restart bauded to load the state file as it is on disk`. Both go to `persistence_error` and to stderr after `daemon persistence blocked: `.
- **Ordering seam.** The arm consults `migration_failure_for_test.take()` first, and asks the scheduled save window only when that is `None`.

## Task Commits

| Task | RED | GREEN |
|------|-----|-------|
| 1 Tracer: first GET /rows, no repeat gather, one log line | `a0a953d` | `3d27b37` |
| 2 Shapes, the migration note on GET /rows and in the PWA | `73e3e46` | `8d73a89` |
| 3 Failure wording, migration-only fault, degraded and relaunch | `2d17ede` | `11cfe14` |

No REFACTOR commits.

## TDD Gate Compliance

The RED records are under `.gsd/tdd-evidence/25-05/`, which is gitignored, so this section is the durable record. Each was captured as nextest JUnit, and `gsd_run check tdd-red-evidence` returned `RED_EVIDENCE_OK` for every one.

- **Task 1 RED, `t1`.** Exit 100, 1 of 1 failed, on the log line: `left: []`, where one `state migration: ` line was expected. Three assertions already passed at RED: the first-request default, the zero repeat gather, and the gather after a HEAD change. Restore reopens the active main row, and reopen runs `transition_default_locked` when the cache has no entry, which publishes the same `NotCreated` default under the current fingerprint before any request. The TUI twin, 25-04, saw the same thing. The tracer feedback gate re-ran the tracer and the 25-01 daemon tracer at GREEN: 2 of 2 passed.
- **Task 2 RED, `t2`.** Exit 100. Two tests failed on the migration note, `Null` where `{state: left, reason}` was expected: the inactive repository test and the three-repository test. Every boundary, held-reason, healthy-session and no-key assertion above the note in the three-repository test had already passed. The PWA test failed with 0 `migrationleft` lines, expecting 1. The daemon-made-default and own-file tests passed at RED as pins, which the plan allows. Two fixture faults of my own were fixed before the recorded run; see Deviations.
- **Task 3 RED, `t3`.** Exit 100, 3 of 5 failed, each on its planned assertion:
  - the backup write test, on the missing schema 3 ending;
  - the read-back test, on the missing restart ending;
  - the ordering test, on raw schema 4, because `migration_failure_for_test` was compile-only in that commit, so the migration succeeded.

  Two passed at RED as pins. In the degraded test, 25-01 already marks dirty and Task 1 already records the boundary. In the relaunch test, 25-01 already loads schema 4 as current.

## Tests Added, Before and After

| Test | RED | GREEN |
|------|-----|-------|
| `migration_rows_are_right_on_the_first_request` | FAIL | PASS |
| `migration_shapes_daemon_made_default_becomes_removable` | PASS, pin | PASS |
| `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` | FAIL | PASS |
| `migration_rows_left_inactive_repository_shows_its_reason_until_a_default_is_published` | FAIL | PASS |
| `migration_own_file_leaves_the_tui_state_alone` | PASS, pin | PASS |
| PWA `migration_left_repository_shows_its_reason_line` | FAIL | PASS |
| `migration_failure_save_before_replacement_keeps_schema_3_and_retries` | FAIL | PASS |
| `migration_failure_backup_write_blocks_and_changes_nothing` | FAIL | PASS |
| `migration_failure_read_back_after_replacement_is_not_called_schema_3` | FAIL | PASS |
| `migration_failure_after_replacement_is_degraded_at_the_migration_and_cleared_by_the_next_save` | PASS, pin | PASS |
| `migration_relaunch_after_success_does_nothing_again` | PASS, pin | PASS |

The 25-01 tracer `migration_tracer_daemon_restore_saves_schema_4` is unchanged and still passes. `manager_persistence_migrates_selected_legacy_once_without_field_loss` passes in the regression filter.

## Verify Commands Run

Every exit code was captured directly, with output redirected to a log and never piped.

| Command | Exit | Result |
|---------|------|--------|
| `cargo nextest run -p bauded -E 'test(migration_rows_)'`, and the tracer gate with `test(migration_tracer_)` | 0, 0 | 1 of 1; 2 of 2 |
| `cargo nextest run -p bauded -E 'test(migration_shapes_) \| test(migration_own_file_) \| test(migration_rows_left_)'` | 0 | 4 of 4 |
| `bash scripts/check-web-suites.sh` | 0 | 99 of 99 |
| `cargo nextest run -p bauded -E 'test(migration_)'` | 0 | 11 of 11 |
| `cargo nextest run -p bauded -E 'test(default_row) \| test(manager_persistence) \| test(restore)'` | 0 | 43 of 43 |
| `cargo nextest run -p bauded --no-fail-fast` | 100 | 263 of 266. The 3 failures are timing checks under load, none in migration code. The two rerun alone passed, and the third misses at the plan base too; see Issues |
| `cargo fmt --check` | 0 | |
| `cargo clippy -p bauded --all-targets -- -D warnings` | 0 | |
| `cargo clippy --all-targets -- -D warnings`, the workspace | 0 | |

## Guard Mutations

Each mutation was applied by a script that refuses to run unless its anchor matches exactly once. The script then ran the guarding test and restored the file with a per-file `git checkout`. Every mutant failed with a non-zero exit, and the tree ended clean.

| Mutation | Guarding test | Failed on |
|----------|---------------|-----------|
| `migration_left` filled for every `Left`, held included | `…left_repositories_are_named…` | the held repository's entry carried a `migration` key |
| `publish_default` no longer clears `migration_left` | `…left_inactive_repository…` | the last GET /rows still had `migration` after a `not_created` default was published |
| `renderRowsList` drops the `migrationLine` call | PWA `migration_left_repository_shows_its_reason_line` | migration lines 0, expected 1; exit 1 |
| A `NotCreated` entry seeded for every repository before `migrate_default_rows` returns | `…save_before_replacement…` | GET /rows served `default` `not_created` where `null` was expected |
| At the top of the arm: install `source.file().state` and run `reconcile_activation_recoveries` before the migration | `…save_before_replacement…` | the raw schema 3 assertion, which saw raw schema **4**. A second run printed the temp order the mutant produced: `.daemon-state-claude.json.tmp-…-5`, an ordinary save temp, first, then `.schema3.bak.tmp-…-6` and `.schema4.tmp-…-7` |
| `last_migration_for_test` re-recorded after the closing `save_at` | `…degraded_at_the_migration…` | `at_migration.dirty`, which read `dirty: false, error: None` |
| The schema 3 wording for every error | `…read_back…` | the error ended `is still at schema 3 and the next start retries the migration` |

## Acceptance Greps

- `fn seed_migrated_defaults`: 1. `state migration: `: 2. `last_migration_for_test`: 5.
- The `rows` body grep for `migrat`: exactly 1. `pub migration: Option<MigrationNoteView>`: 1. `left as it was` in removal-controller.js: 1.
- `the next start retries the migration`: 1. `restart bauded to load the state file as it is on disk`: 1. `migration_failure_for_test`: 3. `source_path()`: 1.

## Decisions Made

- **Where the note clears.** `publish_default` is where it clears, because it is the one published insert into `default_rows`. The poll and the reopen transition both reach it through `commit_default_facts`. A failure memo in `refuse_default` is not a publication, so it leaves the note.
- **Test seam visibility.** `migration_failure_for_test` is `pub(crate)` so the api tests can set it. `repository_state_for_test` was added so the failure test can compare memory against the schema 3 source.
- **The held worktree.** It sits at `<managed root>/other/repository-1/primary-1`, the path Phase 24 proved through `managed_worktree_dir`, under the same base the plan's `worktrees_base()/other/...` names. The reason carries `workspace other`.
- **A real resume id.** The missing repository's session gets one through `session_id_for_test` and a save before the stop. Without it, the resume-id check after restore would compare `None` to `None`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Test faults] Two fixture faults of my own in Task 2, both fixed before the recorded RED run**
- **Made default.** `baude_made_default` admits only the worktree, so the main checkout had no row to become `primary_default`. The test now also admits the main checkout through `POST /sessions`, as a user working in both would. It asserts that the checkout's role is `main` before the stop.
- **Live lifecycle.** The active-row precondition expected `Active`, but a live row is saved as `Running(_)`. Restore reopens both. The test now accepts either and prints the lifecycle.
- **Commit:** `73e3e46`.

**2. [Plan detail] What failed at Task 1 RED**
- The plan said RED fails on the first-request default and on the gather count, as well as the log line. Only the log line failed, because reopen's locked transition already publishes for an active row; see TDD Gate Compliance.
- The zero-gather and HEAD-change assertions are still the plan's, read from the `Gathering` hook.
- The seeding's effect on reopen is not observable through that hook, which sees only poll passes. The inactive-repository test is where seeding visibly decides the first response.

**3. [Plan detail] Additions to the tracer and the ordering test**
- The tracer also asserts the boundary record: moved 1, and neither blocked nor dirty. This uses the accessor from Task 1 onward.
- The ordering test also asserts that the second temp is the migration's `.schema4.tmp-`.

**Total deviations:** 1 pair of test-fixture faults fixed and 2 plan-detail notes. **Impact:** none on product behavior.

## Issues Encountered

- **Full bauded run at load 28 to 31.** Three tests outside the migration work failed on timing. Each is logged in `deferred-items.md`.
  - `matrix_drift_row_set_change_is_409_then_resend_executes_then_replay_is_404`, "a 409 stopped agent": passed alone.
  - `refresh_default_refuses_refreshes_beyond_capacity`, "the ssh double never started within 5 s": passed alone.
  - `removals_admission_in_another_repository_survives_the_commit`, the 2 s window pin: took 4.45 s in the full run and 2.54 s alone.

  For the third, I checked out e87cefc's `manager.rs` and `api.rs` and ran it twice: it passed once and missed once at 2.27 s. I then restored both files from HEAD, where it passed. It is load-sensitive at the base, not a regression from this plan.
- **sw.js.** `CACHE` stays `baude-v11`. The plan does not list `sw.js` or the `web.rs` parity test that pins `baude-v11`, and the shell fetch is network-first, so an online phone gets the new `removal-controller.js`. Bumping it is a call for 25-07 or the release.

## Known Stubs

None. The RED-only `migration_failure_for_test` field is read by the arm in GREEN.

## Threat Flags

None beyond the plan's threat model. The `migration` key is covered by T-25-25, T-25-26, T-25-50 and T-25-53, and the new seams are `#[cfg(test)]` only.

## Next Phase Readiness: What Plans 25-06 and 25-07 Need to Know

- **25-06.**
  - On a failed migration write, the daemon returns before every recovery and reopen. Memory holds the schema 3 rows, nothing is seeded, no note is recorded, and no session is spawned.
  - `created_temps_for_test` shows the backup temp first, then the schema4 temp.
  - `migration_failure_for_test` fails only the migration's write. `fail_saves_after_for_test(0, 1, f)` still reaches it when the first is `None`.
- **25-07.**
  - Run the full gates on a quieter host, and watch the three timing tests in `deferred-items.md`.
  - Decide whether the PWA shell change warrants `baude-v12` in `sw.js` and in the `web.rs` parity test.
  - `api.rs` grew by about 820 lines, nearly all in `mod migration_api`.

## Self-Check: PASSED

- `bauded/src/manager.rs`, `bauded/src/api.rs`, `bauded/web/removal-controller.js`, `bauded/web/tests/removal-controller.test.js` and this SUMMARY exist on disk.
- All 6 commits are ancestors of HEAD: `a0a953d`, `3d27b37`, `73e3e46`, `8d73a89`, `2d17ede` and `11cfe14`.
- `git rev-list --count e87cefc..11cfe14` is 6.
