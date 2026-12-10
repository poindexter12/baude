---
phase: 25-v3-state-migration
plan: "06"
subsystem: persistence
tags: [state-migration, crash-safety, sigkill, test-seams, tdd]
status: complete

requires:
  - phase: 25-v3-state-migration
    provides: "25-01 migrate_default_rows, write_schema3_backup, save_migrated and sweep_migration_leftovers; 25-02 the case a and case b shapes; 25-03 the scanner reading schema 3 backups and keeping migration temps fail-closed"
provides:
  - "MigrationStep, StopAction, stop_migration_for_test and MigrationError::Interrupted, test-support only"
  - "SavePark and park_save_for_test inside atomic_save_current, after the temp sync and after the rename"
  - "BackupPark and park_backup_for_test inside write_schema3_backup, mid temp write"
  - "persist::park_until_killed, the one ready-then-sleep park every seam shares"
  - "a re-executed child entry, crash_child_parks_at_a_step, with a load mode and six park modes"
  - "14 migration tests proving MIGR-02 in process and under a real SIGKILL"
affects: [25-07]

actuals:
  tokens: 13164
  tasks: 3
  commits: 7
plan_head_before: 2bd9895bba2d46347bc1f80dc3ac2772a938240f
plan_head_after: 1b3e8d1ea0aea1296103962baa3cdde4cc3961dc

tech-stack:
  added: []
  patterns:
    - "Kill tests re-execute the test binary for one child entry, wait at most 30 s for a ready file, SIGKILL it and assert signal 9"
    - "A parametrized crash test runs every case under catch_unwind and fails once at the end, so a regression names each case it breaks"

key-files:
  created: []
  modified:
    - baude-core/src/migration.rs
    - baude-core/src/persist.rs

key-decisions:
  - "The two-loaders test uses a re-executed child, because a second load in the same process hits the process-wide lock cache and would prove nothing"
  - "The StopAfterLink case relaunches once with a stop after the backup step, because the full rerun's post-commit sweep also removes backup temps and hid a Kept path that skipped its own sweep"
  - "park_until_killed lives in persist, the lower layer, and the migration's Park calls it"

requirements-completed: [MIGR-02]

coverage:
  - id: D1
    description: "Every in-process stop, an adoption replay, a degraded write, a relaunch after success and a downgrade then re-upgrade end as an uninterrupted run would"
    requirement: MIGR-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(migration::tests::crash_) | test(migration::tests::relaunch_) | test(migration::tests::downgrade_)'"
        status: pass
    human_judgment: false
  - id: D2
    description: "A real SIGKILL at six parks relaunches to the uninterrupted result, orphans and scanner verdict included, on macOS and on the Linux gate image"
    requirement: MIGR-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(migration::)'"
        status: pass
      - kind: integration
        ref: "scripts/gate.sh --linux-tests 'test(migration::) | test(persist::tests::backup_)'"
        status: pass
    human_judgment: false

duration: "about 30 min"
completed: 2026-12-07
---

# Phase 25 Plan 06: Crash Safety of the v3 Migration Summary

**Killing baude anywhere in the v3 migration and relaunching ends exactly as an uninterrupted run. That holds for in-process stops at every step and for a real SIGKILL of a child process at six parks: before the write, inside the writer on both sides of its rename, mid backup temp write, and after a forced temp-name collision on both sides of the retry's rename. Each run ends with the state file byte-equal to the reference, the v2 backup kept, no temp left and the leak scanner complete, on macOS and on the Linux gate image.**

## Performance

- **Duration:** about 30 min, from 2026-12-07T04:22:36Z. Load averages ran from 27 to 35 throughout.
- **Tasks:** 3 of 3, each as TDD RED then GREEN.
- **Files modified:** 2.

## Accomplishments

- **Stop seam.** `stop_migration_for_test(step, action)` is consulted right after the backup and right after the last transition. `Interrupt` returns `MigrationError::Interrupted(step)`, whose `still_schema3()` is true. `Park` writes a ready file and sleeps until killed.
- **Writer parks.** `park_save_for_test` parks `atomic_save_current` after the temp's `sync_all` and the close of its handle, or right after `replacement_committed` is set. `park_backup_for_test` parks `write_schema3_backup` after half the bytes are written and flushed, before the sync. None of it compiles without `test-support`; `cargo build -p baude-core` exits 0.
- **In-process proof.** Seven stops each relaunch to the reference: AfterBackup, AfterTransitions, the three backup faults and the Write, Sync and Rename failures. An adoption replays to the same key and counters. DirectorySync is a degraded success whose next load is `Current`. A relaunch after success writes nothing. A downgrade then re-upgrade keeps the first backup byte for byte.
- **Kill proof.** A real SIGKILL at each of six parks. Before every relaunch, the scanner reports each orphan the kill leaves as incomplete, with nothing Removable. The relaunch clears every orphan, whether it migrates or loads a schema 4 file as `Current`, and the scanner then matches the reference root: complete, over the same files.
- **Concurrency.** A second process loading a workspace whose lock this process holds gets `Locked` naming this pid, writes nothing and backs nothing up.

## Task Commits

| Task | RED | GREEN |
|------|-----|-------|
| 1 Tracer: stop after the backup, relaunch | `5095b42` | `9e32daa` |
| 2 Every in-process stop, replay, degraded write, relaunch, downgrade | `ba6a979` | `85f8e40`, then `e123ba0`, the Rule 1 test fix below |
| 3 Six SIGKILL parks | `0051adc` | `1b3e8d1` |

Tracer feedback gate: the Task 1 filter was rerun at `9e32daa` and exited 0, so the plan expanded.

## TDD Gate Compliance

The RED records are under `.gsd/tdd-evidence/25-06/`, which is gitignored, so this section is the durable record. Each record holds nextest JUnit output, and `gsd_run check tdd-red-evidence` returned `RED_EVIDENCE_OK` for all three.

- **Task 1 RED, `t1`:** 1 of 1 failed with exit 100 on its first planned assertion. Under the AfterBackup stop the migration completed and reported `moved 1 default row`, because the RED seam set its thread-local and `migrate` never read it.
- **Task 2 RED, `t2`:** 1 of 8 failed with exit 100, the target `crash_two_loaders_of_one_workspace_cannot_both_migrate`. The child ran through the no-op entry and wrote no load result.
  - The other six new tests passed at RED as pins the design already guarantees.
  - Task 1 had already wired both stop points, as its own step 2 requires.
  - The backup writer already swept its temps on every call, the writer already cleaned up on Write, Sync and Rename, DirectorySync was already degraded, and a schema 4 load already wrote nothing.
  - The guard mutations below prove these pins are not vacuous.
- **Task 3 RED, `t3`:** 5 of 6 failed with exit 100. Each child set its compile-only park, ran the whole migration and panicked with `returned from <park> instead of parking`, so the parent saw it exit before any ready file. `crash_killed_between_transitions_and_write_relaunches_to_the_same_result` passed as a pin, because Task 1's `StopAction::Park` already parked.

## Tests Added, Before and After

| Test | RED | GREEN |
|------|-----|-------|
| `crash_after_backup_then_relaunch_matches_an_uninterrupted_run` | FAIL | PASS |
| `crash_two_loaders_of_one_workspace_cannot_both_migrate` | FAIL | PASS |
| `crash_at_every_step_then_relaunch_matches_an_uninterrupted_run` | PASS, a pin | PASS |
| `crash_after_transitions_with_an_adoption_replays_to_the_same_keys` | PASS, a pin | PASS |
| `crash_after_rename_is_a_degraded_success_and_is_not_rerun` | PASS, a pin | PASS |
| `relaunch_after_success_writes_nothing` | PASS, a pin | PASS |
| `downgrade_and_reupgrade_keeps_the_first_backup` | PASS, a pin | PASS |
| `crash_child_parks_at_a_step`, the child entry, a no-op without markers | PASS | PASS |
| `crash_killed_between_transitions_and_write_relaunches_to_the_same_result` | PASS, a pin | PASS |
| `crash_killed_inside_the_write_before_rename_relaunches_to_the_same_result` | FAIL | PASS |
| `crash_killed_after_rename_before_directory_sync_relaunches_as_current` | FAIL | PASS |
| `crash_killed_mid_backup_temp_write_relaunches_unattended` | FAIL | PASS |
| `crash_killed_after_a_temp_collision_leaves_only_migration_orphans` | FAIL | PASS |
| `crash_killed_after_a_temp_collision_and_the_rename_relaunches_as_current_and_clean` | FAIL | PASS |

All 14 are in `migration::tests`. The adoption test compares the adopted checkout key, the checkout count, `next_checkout_key` and `next_first_seen_order` with the reference run by value. It also checks that exactly one key was allocated. Each of the six kill tests asserts `ExitStatusExt::signal() == Some(9)` and `code() == None`. Only the load-mode child, which exits normally, is checked for `1 passed`.

## Verify Commands Run

Every exit code below was captured directly. No command was piped into tail or grep.

| Command | Exit | Result |
|---------|------|--------|
| `cargo nextest run -p baude-core -E 'test(migration::tests::crash_after_backup)'` | 0 | 1 of 1, and 0 again for the tracer gate |
| `cargo nextest run -p baude-core -E 'test(migration::tests::crash_) \| test(migration::tests::relaunch_) \| test(migration::tests::downgrade_)'` | 0 | 8 of 8, at least 7 required |
| `cargo nextest run -p baude-core -E 'test(migration::)'` at `1b3e8d1` | 0 | 33 of 33, at least 33 required |
| `scripts/gate.sh --linux-tests 'test(migration::) \| test(persist::tests::backup_)'` | 0 | 44 of 44 in the container, at least 44 required |
| `cargo fmt --check` | 0 | clean |
| `cargo clippy --all-targets -- -D warnings`, workspace | 0 | clean |
| `cargo build -p baude-core`, no `test-support` | 0 | the seams compile out |

**Linux proof record:**

- **Run:** the first run produced the proof. No E0463 occurred, so the `/tmp/linux-gate-target` fallback was not needed.
- **Target directory:** a per-run `GATE_LINUX_TARGET_DIR=/work/target/linux-gate/p0256-1796618534-76840`, built fresh in 2m 14s, then removed.
- **Host and commit:** host `Darwin 27.3.0`, Docker server `29.10.1`, commit `1b3e8d1`.
- **Coverage:** all six `crash_killed_` tests and the two-loaders test passed in the container. That run exercised SIGKILL, flock release on death, fsync and rename on rust:1-bookworm.

## Guard Mutations

Each mutation was applied by a script that refuses to run if an anchor matches anything other than exactly once. The script then ran the guarding test and restored both files with a per-file `git checkout`. Both files ended clean after every batch.

| Mutation | Guarding test | Exit | Failed on |
|----------|---------------|------|-----------|
| Backup written after the state write | `crash_at_every_step_…` | 100 | All 7 cases. The four backup cases failed on "the stop left the v2 bytes". The others failed on the backup existing before publication |
| An existing usable backup removed and rewritten | `downgrade_and_reupgrade_keeps_the_first_backup` | 100 | "the first backup is kept" |
| Backup temp sweep moved after the inspection | `crash_at_every_step_…` | 100 | Only `backup-stop-after-link`, on a leftover `.….schema3.bak.tmp-*` after the backup-only relaunch |
| AfterTempSync park moved after the rename | `crash_killed_inside_the_write_before_rename_…` | 100 | The v2-bytes assertion right after the kill, which comes before the orphan assertion |
| Both of `save_migrated`'s sweeps removed | the same test | 100 | The leftover `.….schema4.tmp-<child pid>-2` after the relaunch, in `assert_no_temps`, which runs before the scanner check |
| Only `save_migrated`'s pre-write sweep removed | the same test | 0, survives | The post-commit sweep removes the orphan too. The pre-write sweep's own case is guarded by 25-01's `migrated_save_sweeps_its_own_stale_temps_and_no_other` |
| Schema 4 arm sweep removed from the locked loader | `crash_killed_after_a_temp_collision_and_the_rename_…` | 100 | "the locked load removed the collision entry" |
| Backup written at its final name with no temp or link | `crash_killed_mid_backup_temp_write_…` | 100 | "a kill mid temp write leaves no entry at the backup name". `crash_after_backup_…` still passed under it, so the mutant keeps the normal path working |
| Retry candidates without the infix, first attempt kept | `crash_killed_after_a_temp_collision_leaves_only_…` | 100 | One `.schema4.tmp-` entry where two were expected; the retry's orphan was in the ordinary namespace |

My first try at the direct-write mutant also broke the uninterrupted run, so it failed in the reference migration before any kill. It was replaced by the faithful version in the table, and only that version counts.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The StopAfterLink case could not see a Kept path that skipped its own sweep**
- **Found during:** Task 2, the planned guard mutation.
- **Issue:** The planned mutation, moving the backup temp sweep after the inspection, survived. 25-01's cycle 3 post-commit `sweep_migration_leftovers` also removes `.schema3.bak.tmp-*`, so the full rerun cleaned the leftover regardless.
- **Fix:** The StopAfterLink case now relaunches once with a stop right after the backup step and requires no temp at that point. Each case also asserts whether its stop published the backup, and every case runs under `catch_unwind`, so a regression names each case it breaks.
- **Files modified:** `baude-core/src/migration.rs`, tests only.
- **Verification:** the mutant now fails exactly the StopAfterLink case; the test passes.
- **Commit:** `e123ba0`.

**2. [Plan detail] The two-loaders test uses a child process**
- **Found during:** Task 2.
- **Issue:** The locked loader caches its lock per path in this process, so a second load in the same process succeeds and proves nothing. The plan allowed a second open file description or a child test process.
- **Fix:** The child entry gained a `load` mode, which Task 3 extended with the six parks. The RED for Task 2 is the child not yet running that mode.
- **Commit:** `ba6a979`, `85f8e40`.

**3. [Plan detail] RED children fail before the 30 s bound**
- **Found during:** Task 3 RED.
- **Issue:** The plan expected the RED failures on the bounded wait for ready.
- **Fix:** None needed. The parent polls `try_wait` and fails as soon as an unparked child exits. The cause is the same, it is just reported sooner. The 30 s bound still covers a child that hangs.

**Total deviations:** 1 auto-fixed test bug and 2 plan details. **Impact:** no production change beyond the plan's seams; the tests are stronger than planned.

## Issues Encountered

- **Host load.** Load averages were 27 to 35. No wall-clock test failed, so `deferred-items.md` is unchanged.
- **Pins at RED.** Seven of the 14 tests were green before their GREEN commits, as the plan anticipated. The guard mutations above are the evidence that they guard something.

## Known Stubs

None.

## Threat Flags

None. The new surface is test-support only, and the threat model covers it: T-25-29 to T-25-33, T-25-42, T-25-51 and T-25-54. T-25-43 stays accepted: these tests prove process-crash behavior, not power-loss durability.

## Next Phase Readiness: What Plan 25-07 Needs to Know

- **Gates.** Workspace clippy and `cargo fmt --check` are clean at `1b3e8d1`. The `assertions_on_constants` line in `deferred-items.md` no longer fails clippy.
- **Suite size.** `test(migration::)` now runs 33 tests on macOS, about 75 s under load 30. Each kill test spawns one child of the test binary. The full gate's four-at-a-time run will include them.
- **Linux.** The per-run `GATE_LINUX_TARGET_DIR` built cold in 2m 14s. The default shared target directory is the faster choice for the full `--linux` gate.
- **Leftovers.** Killed children write only inside the parent's `FixtureRoot`, so `scripts/assert-no-test-leftovers.sh` should stay clean. No `baude-migration-*` directory was left in `$TMPDIR` after these runs.
- **Seams.** `park_save_for_test`, `park_backup_for_test` and `stop_migration_for_test` are reachable through `test-support` if a binary-level kill test is ever wanted.

## Self-Check: PASSED

- `baude-core/src/migration.rs` and `baude-core/src/persist.rs` exist.
- All 7 commits are ancestors of HEAD: `5095b42`, `9e32daa`, `ba6a979`, `85f8e40`, `e123ba0`, `0051adc` and `1b3e8d1`.
- `git rev-list --count 2bd9895..1b3e8d1` is 7.
