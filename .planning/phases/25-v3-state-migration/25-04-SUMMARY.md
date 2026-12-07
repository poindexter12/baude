---
phase: 25-v3-state-migration
plan: "04"
subsystem: tui
tags: [state-migration, schema-4, status-bar, restore, default-rows, tdd]
status: complete

requires:
  - phase: 25-v3-state-migration
    provides: "plan 25-01: the NeedsDefaultMigration arm in App::restore, migration_failure_for_test, MigrationError::still_schema3, Schema3Source::source_path, fail_read_back_for_test, fault_backups_for_test, created_temps_for_test; plan 25-02: MigrationReport::message with left clauses and RepositoryMigration::row"
  - phase: 24-pinned-default-rows
    provides: "DefaultCacheEntry, describe_default, publish_default, the pending default line and the repository info modal"
provides:
  - "seed_migrated_defaults: the TUI default cache seeded from the report on Ok, fingerprint taken before the gather"
  - "status_notices with a drawn-frame TTL: status_text, note_frame_drawn, queue_restore_notices, advance_status_notices"
  - "restore_error kept apart from progress, written only by note_restore_error, which every restore error site uses"
  - "migration_left and migration_left_reason, drawn as a migration line and why lines in the repository info modal"
  - "failure wording chosen by still_schema3, naming source_path"
  - "fix: a failed Phase B release is remembered and skipped, so restore finishes and later sessions release"
  - "test seams: age_status_notice_for_test, fail_release_for_test"
  - "16 migration_ tests in the baude package"
affects: [25-05, 25-06, 25-07]

actuals:
  tokens: 18573
  tasks: 3
  commits: 7
plan_head_before: 232d945a3585f4f8c301bf65df59190856623fbf
plan_head_after: 010d8d1bae726d3fa6408c7a127c2f735d3e2542

tech-stack:
  added: []
  patterns:
    - "A notice slot rendered ahead of the shared message slot, whose TTL starts at the first frame the loop reports drawn"
    - "One writer for restore errors, so a queue that clears the message slot cannot erase one"
    - "Frame assertions through crate::step_with on a TestBackend, with Terminal::resize after a backend resize so the cached viewport is current"

key-files:
  created: []
  modified:
    - baude/src/app.rs
    - baude/src/ui.rs
    - baude/src/main.rs

key-decisions:
  - "The test seam age_status_notice_for_test sets a flag instead of moving status_notice_drawn_at back, because now_ms counts from process start and early in a test process there is no earlier time"
  - "A failed Phase B release is tracked by session id in restore_release_failed, because the killed PTY keeps its gated flag and restore_step otherwise retried the same session forever"
  - "The degraded-success test clears persistence_dirty through App::save, the save that owns that flag; save_durable_status takes &self and never clears it"

requirements-completed: [MIGR-01, MIGR-02, MIGR-03]

coverage:
  - id: D1
    description: "The first v3 launch shows the moved default at once from the migration's own facts and draws the one message from its own slot, held from its first drawn frame through a sync_sizes write and an event message"
    requirement: MIGR-01
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(migration_restore_)'"
        status: pass
    human_judgment: false
  - id: D2
    description: "The baude-made default, a held default and a missing folder end as the shared rule says, and each left repository's reason is readable on its own row through i"
    requirement: MIGR-03
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(migration_shapes_) | test(migration_own_file_)'"
        status: pass
    human_judgment: false
  - id: D3
    description: "A failed migration keeps the v2 file ahead of every recovery with the right hint, an unconfirmed write never claims schema 3, every restore error is drawn before the announcement, and a migrated file is not migrated again"
    requirement: MIGR-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(migration_)'"
        status: pass
    human_judgment: false

duration: "1h 49m"
completed: 2026-12-07
---

# Phase 25 Plan 04: v3 State Migration, TUI Side Summary

**On the first v3 launch the TUI seeds its default rows from the migration report, so the moved default shows at once without a second gather. It draws `MigrationReport::message()` verbatim from a status-notice slot that holds the status row for its full TTL from the first drawn frame, whatever `tick`, `sync_sizes` or an event writes. Every restore error is queued ahead of it, each left repository's reason is on its own row through `i`, and a failed migration blocks persistence with wording chosen by `still_schema3()` and naming `source_path()`.**

## Performance

- **Duration:** 1h 49m, from 2026-12-07T01:44:18Z to 2026-12-07T03:33:38Z, at load averages of 27 to 38.
- **Tasks:** 3 of 3, each as TDD RED then GREEN.
- **Files modified:** 3.

## Accomplishments

- **Seeding.** On `Ok`, `seed_migrated_defaults` inserts one `DefaultCacheEntry` per `MigratedRepository`: the report's fingerprint, `outcome.row()` cloned, and the current time. `default_row_due` is false right after restore. Nothing is seeded on `Err`.
- **Announcement.** The report's message is held in `migration_message`. `queue_restore_notices`, called from `tick`, queues it once restore has finished and saves are no longer deferred. Any `restore_error` is queued ahead of it, and the message slot is cleared.
- **Status row.** `draw_status_bar` renders `App::status_text()`, which is the front notice, else the message. `step_with` calls `note_frame_drawn()` right after `terminal.draw`, which starts the front notice's TTL. While a notice shows, the message slot cannot expire, and it gets a fresh TTL when the last notice goes.
- **Restore errors.** `note_restore_error` is the only writer of `restore_error`, and every restore error goes through it:
  - both Phase A failure paths;
  - a failed release;
  - the teardown, activation and standalone recovery errors;
  - `restore primary`;
  - the folder-context load note;
  - a refused launch directory.

  Progress stays on `set_message`.
- **Left reasons.** `migration_left` holds each `Left` repository's reason. The repository info modal draws `migration · left as it was` and the reason on `why` lines, whether or not a default line exists. `publish_default` clears the entry.
- **Failure wording.** When `still_schema3()` holds: `persistence is blocked: {error}; {source_path} is still at schema 3 and the next start retries the migration`. Otherwise: `persistence is blocked: {error}; restart baude to load the state file as it is on disk`.
- **All-stop Phase A.** The held announcement and the seeded entries survive the all-stop path, and the code says why.

## Task Commits

| Task | RED | GREEN |
|------|-----|-------|
| 1 Tracer: seeded default and the announcement in its own slot | `fe1d7f6` | `1b8e1fa` |
| 2 Shapes and left reasons on their rows | `e396266` | `0f3ba09` |
| 3 Failure wording, restore-error routing, release seam | `fd2c28e` | `dbc3c99` |

There was one follow-up commit, `010d8d1` `style(25-04)`, which removes an unneeded `mut` that clippy flagged in the Task 2 fixture.

## TDD Gate Compliance

The RED records are under `.gsd/tdd-evidence/25-04/`, which is gitignored, so this section is the durable record. Each was captured as nextest JUnit, and `gsd_run check tdd-red-evidence` returned `RED_EVIDENCE_OK` for every one.

- **Task 1 RED, `t1`.** Exit 100, 1 of 1 failed, at `a frame draws the announcement`. The drawn rows were the pre-restore key hints and ` restoring 1/1`. The cache, schema and backup assertions above it already passed at RED. Phase A's reopen gathers and publishes the same `NotCreated` row after its write, so the RED target is the rendered status rows alone. The plan expected the cache assertions to fail too.
- **Task 2 RED, `t2`.** Exit 100. `migration_shapes_a_left_reason_is_readable_on_its_row` failed because the missing repository's info modal had no `migration` line. The other three passed at RED, as the plan allows: Task 1 already seeds every repository, and the own-file test pins 25-01's behavior. A first RED run had two faults of my own, fixed before the recorded run:
  - The own-file test read the schema 3 file through `saved_state_at`.
  - The left-clause assertion expected `describe_default`'s reason, where the message carries 25-02's `left_reason` wording.
- **Task 3 RED, `t3`.** Exit 100, 6 of 10 failed, each on its planned assertion:
  - three on the `still at schema 3` ending;
  - one on the unconfirmed ending;
  - one with no frame showing the injected release failure, because the seam was compile-only;
  - one with an empty `restore_error`, because the standalone error went through `set_message` alone.

  Four passed at RED as pins: degraded success, Phase A after a committed migration, the isolated Phase A row, and the relaunch.

Each RED commit carried compile-only additions so the tests built: the new fields, a no-op `age_status_notice_for_test`, a `migration_left_reason` that always returned `None`, and the `fail_release_for_test` field. GREEN replaced each one.

## Tests Added, Before and After

| Test | RED | GREEN |
|------|-----|-------|
| `migration_restore_seeds_the_default_and_announces_after_restore` | FAIL | PASS |
| `migration_shapes_baude_made_default_becomes_removable_and_main_is_the_default` | PASS, pin | PASS |
| `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` | PASS, pin | PASS |
| `migration_shapes_a_left_reason_is_readable_on_its_row` | FAIL | PASS |
| `migration_own_file_leaves_the_daemon_state_alone` | PASS, pin | PASS |
| `migration_failure_save_before_replacement_keeps_schema_3_and_retries` | FAIL | PASS |
| `migration_failure_backup_write_blocks_and_changes_nothing` | FAIL | PASS |
| `migration_failure_unusable_backup_blocks_and_touches_nothing` | FAIL | PASS |
| `migration_failure_read_back_after_replacement_is_not_called_schema_3` | FAIL | PASS |
| `migration_failure_after_replacement_is_a_degraded_success` | PASS, pin | PASS |
| `migration_failure_phase_a_after_a_committed_migration_still_announces` | PASS, pin | PASS |
| `migration_failure_isolated_phase_a_error_is_drawn_before_the_announcement` | PASS, pin | PASS |
| `migration_failure_early_release_error_is_drawn_before_the_announcement` | FAIL | PASS |
| `migration_failure_standalone_recovery_error_is_drawn_before_the_announcement` | FAIL | PASS |
| `migration_relaunch_after_success_does_nothing_again` | PASS, pin | PASS |

## Verify Commands Run

Every exit code was captured directly, with output redirected to a log and never piped.

| Command | Exit | Result |
|---------|------|--------|
| `cargo nextest run -p baude -E 'test(migration_restore_)'`, and again for the tracer feedback gate | 0, 0 | 1 of 1 |
| `cargo nextest run -p baude -E 'test(migration_shapes_) \| test(migration_own_file_)'` | 0 | 4 of 4 |
| `cargo nextest run -p baude -E 'test(migration_)'`, at `dbc3c99` and at `010d8d1` | 0, 0 | 16 of 16 both times |
| `cargo nextest run -p baude -E 'test(default_row_) \| test(pending_default_) \| test(restore)'` | 0 | 85 of 85, `restore_progress_visible` included and unchanged |
| `cargo nextest run -p baude --no-fail-fast` | 0 | 492 of 492 |
| `cargo fmt --check` | 0 | |
| `cargo clippy --all-targets -- -D warnings` | 101 | `baude-core/src/persist.rs:3217`, from plan 25-01 and outside this plan; deferred to 25-07, see Issues |
| `cargo clippy -p baude --all-targets -- -D warnings`, after `010d8d1` | 0 | |

## Guard Mutations

Each mutation was applied by a script that refuses to run unless its anchor matches exactly once. The script then ran the guarding test and restored the file with a per-file `git checkout`. Every mutant failed with exit 100, and the tree ended clean.

| Mutation | Guarding test | Failed on |
|----------|---------------|-----------|
| Drop `terminal.resize` from the test | `migration_restore_…` | `sync_sizes saw 12 rows and hid the shell`: focus was still Shell |
| `draw_status_bar` renders `app.message` | `migration_restore_…` | `a frame draws the announcement`: the queue clears the slot, so no frame showed it |
| Announcement through `set_message` in `restore()` | `migration_restore_…` | the same assertion, because ` restoring 1/1` replaced it in the same pass |
| Extra: `set_message` at queue time instead of the notice slot | `migration_restore_…` | `the first frame starts it`, because no notice existed |
| Extra: `status_text` puts the message ahead of the notice | `migration_restore_…` | `the resize step's frame still shows the announcement`: the drawn row was the shell-hidden text |
| `migration` line only when `default_description` is `Some` | `migration_shapes_a_left_reason_…` | the missing repository's `migration` rows were empty |
| Seed the cache before `migrate_default_rows` returns | `…save_before_replacement…` | `no default is published`: 2 entries, expected 0 |
| Install `source.file().state` and run `reconcile_activation_recoveries`, saves not deferred, before the migration | `…save_before_replacement…` | the raw schema 3 assertion, which saw raw schema **4**; the first created temp was the ordinary `.state-migration-failure-before-replacement.json.tmp-88089-6`, not the backup temp |
| Standalone recovery error through `set_message` alone | `…standalone_recovery…` | the `restore_error` assertion: empty |
| Queue only the announcement, not `restore_error` | `…early_release…` | `after[0]` was the announcement, not the release failure |
| A successful release clears `restore_error` | `…early_release…` | the same assertion |
| Drop the held message on the all-stop path | `…phase_a_after_a_committed_migration…` | the second frame still showed the failure, not the announcement |
| Schema 3 wording for every error | `…read_back…` | the message ended `is still at schema 3 and the next start retries the migration` |

The plan expected the `draw_status_bar` and `set_message` mutants to fail on the frame after the competing writes. They fail earlier, because without the slot the announcement never reaches any frame. The second extra mutant proves the competing-writer frames themselves: everything before them behaves, and the resize step's frame is what catches it.

## Acceptance Greps

- `fn seed_migrated_defaults`: 1. `fn queue_restore_notices`: 1. `note_frame_drawn` in main.rs: 1. `status_text` in ui.rs: 1. `status_notices`: 13.
- `left as it was` in ui.rs: 1. `fn migration_left_reason`: 1.
- The comment-filtered `set_message(format!("(teardown recovery|activation recovery|standalone recovery|restore primary): ` grep: 0.
- `fn note_restore_error`: 1. `source_path()`: 1.
- `the next start retries the migration`: 2. `restart baude to load the state file as it is on disk`: 2. The product string keeps that phrase on one source line so the grep sees it.
- `fail_release_for_test`: 4.

## Decisions Made

- **Aging seam.** `age_status_notice_for_test` sets a flag instead of moving `status_notice_drawn_at` back. `now_ms()` counts milliseconds from process start, so subtracting `MESSAGE_TTL_MS` saturates at 0 early in a test process and never expires the notice.
- **Readable fixtures.** The three-repository fixture and the pending-activation repository are real `git clone`s inside the relaunch fixture's root, made by `cloned_sibling`. They are not separate `admission_repo_cloned` fixtures, because each of those installs its own thread-local redirect and the managed root and workspace would then disagree. The held worktree uses Phase 24's proven path, `managed_root()/other/repository-1/primary-1`, under the same base the plan's `worktrees_base()/other/...` names.
- **Pending activation.** The pending activation is recorded on the first App's state with `prepare_activation` and `record_pending_activation`, exactly as the Phase 24 recovery test makes one, without admitting the second repository first.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] `restore_step` retried a failed release forever and released nothing after it**
- **Found during:** Task 3 GREEN, on `migration_failure_early_release_error_is_drawn_before_the_announcement`.
- **Issue:** On a failed gate write, `restore_step` kills the session, but `Pty::release_gate` returns before clearing `gated`. The next step's `find(|s| s.is_gated())` therefore picks the same dead session again. `restore_releasing` never turns false, restore never finishes, and every later session stays gated. No fixture could reach this before `fail_release_for_test`, which handles the failure exactly as the real path does.
- **Fix:** `restore_release_failed: Vec<u64>` records each failed session. Both the release search and `restore_releasing` skip those sessions, and the list is cleared when Phase B starts.
- **Files modified:** `baude/src/app.rs`.
- **Commit:** `dbc3c99`.

**2. [Plan detail] The aging seam is a flag**
- **Reason:** see Decisions Made. The test-visible behavior is the plan's: the next tick advances the queue.

**3. [Plan detail] Assertion wording that differs from the plan text**
- **Held sidebar line.** Phase 24 draws the HeldBranch reason there, `default · main · branch main is…`, not the word `held`. The test asserts that line, and the info modal's `default` row, which reads `main · held`.
- **Degraded success.** The test clears `persistence_dirty` through `App::save()`, because `save_durable_status` takes `&self` and never touches that flag.
- **Early release.** "The first session has no runtime" is asserted as "its session is not running". The killed session keeps its runtime mapping, as the real failure path leaves it.

**4. [Rule 1 - Test faults] Three faults in my own tests, each fixed before the recorded run**
- The shell had to be opened through `toggle_shell`, because a tick drops Shell focus from a session with no live shell.
- `info_rows` first assumed the modal starts at the left edge, but it is centered over the panes.
- The two Task 2 RED faults are listed under TDD Gate Compliance.

**Total deviations:** 1 product bug fixed and 3 plan-detail or test adaptations. **Impact:** the bug fix changes behavior only after a failed release, and every other change is in tests.

## Issues Encountered

- **Workspace clippy.** `cargo clippy --all-targets -- -D warnings` exits 101 on `baude-core/src/persist.rs:3217`, `assert!(SCHEMA_VERSION > LAST_V2_SCHEMA_VERSION);`, from plan 25-01 commit `8235db4`. That file is outside this plan, and plans 25-01 and 25-02 both left the first clippy pass to 25-07. The item is logged in `deferred-items.md`, and the baude-scoped clippy exits 0.
- **Host load.** Load averages ran from 27 to 38. No wall-clock test outside this plan's files missed a bound, and the full baude run passed 492 of 492.

## Known Stubs

None. Every RED compile-only item was replaced in its GREEN commit.

## Threat Flags

None beyond the plan's threat model. The new seams, `fail_release_for_test` and `status_notice_aged_for_test`, are `#[cfg(test)]` only.

## Next Phase Readiness: What Plans 25-05 to 25-07 Need to Know

- **25-05, the daemon.**
  - The TUI's wording is the reference to mirror: choose by `still_schema3()`, name `source.source_path()` in the schema 3 hint, and say `restart … load the state file as it is on disk` for an unconfirmed write.
  - Show `report.message()` and the unusable-backup text verbatim.
  - The daemon has no status row, so the queue machinery stays in the TUI.
- **25-06.** A failed migration write returns before Phase A and before every recovery, with memory holding the schema 3 rows and no session spawned. `created_temps_for_test` reliably shows the backup temp first when nothing saved ahead.
- **25-07.**
  - Fix `persist.rs:3217`, a `const { assert!(..) }` block, then run the full gates.
  - `app.rs` grew by about 1,450 lines, nearly all tests.
  - The `restore_release_failed` fix is worth a line in release notes: before it, a release failure on the PTY gate write hung Phase B.

## Self-Check: PASSED

- `baude/src/app.rs`, `baude/src/ui.rs`, `baude/src/main.rs` and this SUMMARY exist on disk.
- All 7 commits are ancestors of HEAD: `fe1d7f6`, `1b8e1fa`, `e396266`, `0f3ba09`, `fd2c28e`, `dbc3c99` and `010d8d1`.
- `git rev-list --count 232d945..010d8d1` is 7.
