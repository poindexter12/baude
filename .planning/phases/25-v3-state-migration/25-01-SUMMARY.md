---
phase: 25-v3-state-migration
plan: "01"
subsystem: persistence
tags: [state-migration, schema-4, backup, hard-link, renamex_np, renameat2, tdd]
status: complete

requires:
  - phase: 24-pinned-default-rows
    provides: "gather_default_facts, apply_default_transition, reverify_transitioned_rows, record_reverified_rows, head_fingerprint"
provides:
  - "SCHEMA_VERSION 4 and LAST_V2_SCHEMA_VERSION 3"
  - "LoadOutcome::NeedsDefaultMigration(Schema3Source), built only by the locked loader; the Legacy outcome is gone"
  - "NamedLoad for the scanner's non-locking reader; load_current_at refuses schema 3"
  - "migration::migrate_default_rows: usable backup first, Phase 24 rule on a clone, one write of the staged file, read-back"
  - "persist::read_schema3_backup, the one usable-backup rule, and write_schema3_backup published by hard_link or an exclusive rename"
  - "save_migrated with the schema4 temp namespace on every attempt and sweep_migration_leftovers after a commit and on every locked schema 4 load"
  - "TUI App::restore and daemon Manager::restore_loaded migrate before anything can save"
  - "test seams: BackupFault, fault_backups_for_test, backup_directory_syncs_for_test, collide_first_temp_for_test, created_temps_for_test, migrate_default_rows_for_test, fail_read_back_for_test, App::migration_failure_for_test"
  - "v2 fixture helpers: followed_by_v2, head_ref, drift_like_v2, write_schema3_state, raw_schema_version"
  - "GATE_LINUX_TARGET_DIR forwarded into the Linux gate container"
affects: [25-02, 25-03, 25-04, 25-05, 25-06, 25-07, 26]

actuals:
  tokens: 30342
  tasks: 3
  commits: 6
plan_head_before: 9dca6579cd56292ec01f2199391be4d50e3e1ab2
plan_head_after: 6eed333ca1fec799e88af34b483a37f34a5d9107

tech-stack:
  added: []
  patterns:
    - "A new LoadOutcome variant with no wildcard arms, so every match site is forced to handle a schema 3 file"
    - "Backup published only whole: create_new temp, fsync, hard_link, else renamex_np RENAME_EXCL or renameat2 RENAME_NOREPLACE, else refuse"
    - "Per-writer temp namespaces, .{file}.tmp- for ordinary saves and .{file}.schema4.tmp- for the migration, swept only under the workspace lock"

key-files:
  created:
    - baude-core/src/migration.rs
  modified:
    - baude-core/src/persist.rs
    - baude-core/src/lib.rs
    - baude-core/src/testing.rs
    - baude-core/src/worktree_scan.rs
    - baude/src/app.rs
    - bauded/src/manager.rs
    - bauded/src/api.rs
    - scripts/gate.sh

key-decisions:
  - "v1, v2 and unversioned legacy conversions save at schema 3 and return NeedsDefaultMigration with source_path equal to the primary path they just wrote"
  - "migrate_default_rows touches only repositories that hold a PrimaryDefault row, in first_seen_order then key order"
  - "Moved means a RoleChange from PrimaryDefault with a resulting Checkout or NotCreated default; everything else that applied is Unchanged; any gather, apply or record refusal restores the snapshot and is Left with the error's Display"
  - "The backup temp prefix is derived from the state file name and shared with sweep_migration_leftovers, so the writer's own sweep and the post-commit and load sweeps match the same names"
  - "created_temps_for_test records only temps the writers themselves created with create_new, not the collision seam's entry; the retry test proves the retry from the NEXT_TEMP sequence"

requirements-completed: [MIGR-01, MIGR-02, MIGR-04]

duration: "23h 2m wall clock, interrupted by two API stops and a host sleep"
completed: 2026-12-06
---

# Phase 25 Plan 01: v3 State Migration Core Summary

**The first v3 load of a v2 state file now migrates it. The locked loader hands a schema 3 `Schema3Source` to `migrate_default_rows`. That function secures a usable `.schema3.bak` that only ever appears whole, moves drifted default rows by the Phase 24 rule on a clone, and writes the staged file once at schema 4, read back before it reports. Both binaries call it before anything else can save.**

## Performance

- **Duration:** 23h 2m wall clock, from 2026-12-05T22:35:05Z to 2026-12-06T21:37:15Z. Most of that time was interruptions: two API stops and a host sleep. The host also ran at load averages of 21 to 63 throughout.
- **Tasks:** 3 of 3, each as TDD RED then GREEN.
- **Files modified:** 9, one of them new.

## Accomplishments

- **Loader.** `SCHEMA_VERSION` is 4. A schema 3 file loads as `NeedsDefaultMigration` after the same strict parse and both validations a current file gets. Every other version is refused before anything is written. The v1, v2 and legacy arms stamp schema 3, never 4.
- **Scanner.** The scanner reads through `NamedLoad`, which cannot start a migration.
- **Migration.** `migrate_default_rows` takes no closure. It secures the backup first, runs the Phase 24 rule per repository with snapshot rollback, makes one `save_migrated` write, and returns a report only when the bytes on disk equal the staged bytes. A read-back failure after replacement is `Unconfirmed`, and `still_schema3()` is false for it.
- **Backup.** Only a regular, no-follow, strictly parsed, validated schema 3 file counts as the backup. A differing usable one is kept. A directory, a symlink, a malformed or wrong-schema file, or an invalid one is refused and left untouched. Publication never replaces an entry, every path sweeps its own temps first, and every success path fsyncs the directory.
- **Leftovers.** No migration-owned leftover outlives a committed write or the next locked schema 4 load, and the scanner's reader never sweeps.
- **Binaries.** The TUI migrates before `deferring_saves` is set and the daemon before its recoveries. On any migration error, both keep the loaded rows in memory and block persistence for the session.
- **Gate.** `GATE_LINUX_TARGET_DIR` now reaches the Linux gate container, proven with a fresh directory.

## Task Commits

| Task | RED | GREEN |
|------|-----|-------|
| 1 Tracer: schema 3 to schema 4 through the core, TUI and daemon | `22fa8f8` | `e0bc311` |
| 2 Usable-backup rule and whole-name publication | `90bf50f` | `15c3a47` |
| 3 Loader edges, migration temps, read-back, Linux proof | `8235db4` | `6eed333` |

No REFACTOR commits; nothing needed one.

## TDD Gate Compliance

All three RED records are under `.gsd/tdd-evidence/25-01/`, which is gitignored, so this section is the durable record. Each was produced with nextest JUnit output, and `gsd_run check tdd-red-evidence` returned `RED_EVIDENCE_OK` for every one.

- **Task 1 RED, `t1-core`, `t1-tui` and `t1-daemon`:** 3 of 3 failed with exit 100, each on its first planned assertion.
  - **Core:** the loader returned `Current` for the schema 3 file instead of `NeedsDefaultMigration`. The panic shows the fixture row as `PrimaryDefault` on `refs/heads/claude/deps-sweep-in-range`, the shape v2.9.0 recorded.
  - **TUI and daemon:** `raw_schema_version` was 3 where 4 was expected.
  - No build or fixture fault.
- **Task 2 RED, `t2`:** 11 of 11 failed, exit 100, against the tracer writer.
  - The directory case was refused without naming a directory.
  - A usable differing backup was refused instead of kept.
  - The reader was the `Ok(None)` stub.
  - Every `BackupFault` was ignored.
  - The sync counter stayed 0.
- **Task 3 RED, `t3`:** 4 of 10 failed on their planned assertions, exit 100.
  - The stale schema4 temp was not swept.
  - No retry happened, because the seams were compile-only.
  - The schema 4 load did not sweep.
  - The read-back fault was compile-only.
  - The other six are pins that were green by design. Tasks 1 and 2 had already built the loader refusal, the Malformed dispatch, `NamedLoad`, the `load_current_at` refusal, the degraded read-back and the `source_path` copy instruction, and plan step 2 says these tests pin that dispatch.

## Tests Added, Before and After

| Test | RED | GREEN |
|------|-----|-------|
| `migration::tests::tracer_followed_main_checkout_moves_and_saves_at_schema_4` | FAIL | PASS |
| `app::tests::migration_tracer_tui_restore_saves_schema_4` | FAIL | PASS |
| `api::tests::migration_api::migration_tracer_daemon_restore_saves_schema_4` | FAIL | PASS |
| `persist::tests::backup_*`, 11 tests | 11 FAIL | 11 PASS |
| `persist::tests::migrated_save_sweeps_its_own_stale_temps_and_no_other` | FAIL | PASS |
| `persist::tests::migrated_save_retries_inside_its_namespace` | FAIL | PASS |
| `persist::tests::current_load_sweeps_migration_leftovers_and_nothing_else` | FAIL | PASS |
| `migration::tests::a_read_back_failure_after_replacement_is_unconfirmed` | FAIL | PASS |
| `persist::tests::schema_newer_than_supported_is_refused_unchanged` | PASS, a pin | PASS |
| `persist::tests::schema_version_that_is_not_an_unsigned_integer_is_malformed` | PASS, a pin | PASS |
| `persist::tests::named_reader_reports_schema3_and_reads_schema4` | PASS, a pin | PASS |
| `persist::tests::load_current_at_refuses_an_unmigrated_schema3_file` | PASS, a pin | PASS |
| `migration::tests::a_save_failing_after_rename_is_read_back_and_degraded` | PASS, a pin | PASS |
| `migration::tests::no_atomic_publish_names_the_unsuffixed_source_to_copy` | PASS, a pin | PASS |

Three existing persist tests were updated to the new outcomes: `assert_legacy_migration`, `lifecycle_schema_v1_migrates_protected_states_to_v3` and `schema_v2_migrates_strictly_to_v3`. Each now asserts the raw on-disk schema 3 and `NeedsDefaultMigration` on reload, and the v1 test asserts `LAST_V2_SCHEMA_VERSION == 3` and `SCHEMA_VERSION == 4`.

## Verify Commands Run

Every exit code below was captured directly. No command was piped into tail or grep.

| Command | Exit | Result |
|---------|------|--------|
| `cargo nextest run -p baude-core -E 'test(migration::tests::tracer_)'` | 0 | 1 run, 1 passed |
| `cargo nextest run -p baude -E 'test(migration_tracer_)'` | 0 | 1 run, 1 passed |
| `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | 0 | 1 run, 1 passed |
| `cargo nextest run -p baude-core --no-fail-fast` at e0bc311 | 100 | 733 of 735 passed. The 2 `git::tests::remote_query` wall-clock tests missed their bounds at load average 22 or more; see Issues |
| The same, at 6eed333, the final tree | 0 | 756 of 756 passed, 1 skipped |
| Tracer feedback gate: the three tracer filters re-run at e0bc311 | 0, 0, 0 | `Tracer verified end-to-end — expanding` |
| `cargo nextest run -p baude-core -E 'test(persist::)'`, Task 2 | 0 | 29 of 29 |
| `cargo nextest run -p baude-core -E 'test(persist::) \| test(migration::)'`, Task 3 | 0 | 40 of 40, after the Rule 1 test fix below |
| The `GATE_LINUX_TARGET_DIR` fresh-directory `scripts/gate.sh --linux-tests` proof | 0 | 16 of 16; the directory was absent before and present after |

**Linux proof record:**

- **Run:** the first run produced the proof; no E0463 occurred, so the fallback was never needed.
- **Override directory:** `target/linux-gate/override-proof-1796592679-53412`. It was absent before the run, held `debug/` after it, and was removed once the check passed.
- **Host:** `Darwin 27.3.0`, Docker server `29.10.1`, commit `6eed333`.
- **Coverage:** the run exercised the hard link, the Linux `renameat2` exclusive rename, `O_NOFOLLOW`, the fsyncs and the refusal on rust:1-bookworm.

## Guard Mutations

Each mutation was applied by a script that refuses to run if its anchor matches anything other than exactly once. The script then ran the guarding test and restored the file with a per-file `git checkout`. Every guarding test failed with exit 100, and both files ended clean.

| Mutation | Guarding test | Failed on |
|----------|---------------|-----------|
| A symlink at the backup name returns Kept | `backup_refuses_an_unusable_entry_without_touching_it` | `unwrap_err` on `Ok(Kept)` |
| `std::fs::rename` instead of `hard_link` | `backup_publish_never_replaces_an_entry_that_appears_after_inspection` | `Written` where `Kept` was expected; the racing file was replaced |
| `create_new` onto the backup name when both publications are unsupported | `backup_without_any_atomic_publish_refuses_before_the_name_exists` | "the backup name never appears" |
| Temp sweep moved after the inspection | `backup_after_a_stop_after_link_is_kept_and_synced_on_rerun` | the leftover `.state-claude.json.schema3.bak.tmp-*` |
| No directory sync on the Kept path | the same test | the sync counter stayed 0 |
| The migration save sweeps every `.{file}.` temp | `migrated_save_sweeps_its_own_stale_temps_and_no_other` | the ordinary temp was gone, NotFound |
| Retry candidates without the infix, first attempt kept | `migrated_save_retries_inside_its_namespace` | the retry was named `.state-claude.json.tmp-*` |
| Post-commit sweep dropped from `save_migrated` | the same test | the collision entry `.state-claude.json.schema4.tmp-*` survived |
| Schema 4 arm sweep dropped from the loader | `current_load_sweeps_migration_leftovers_and_nothing_else` | the schema4 leftover was not swept |
| `state_path` passed as the copy source | `no_atomic_publish_names_the_unsuffixed_source_to_copy` | the instruction named `state-claude.json` |
| Read-back error mapped to `Save` | `a_read_back_failure_after_replacement_is_unconfirmed` | `Save` where `Unconfirmed` was expected |

## Acceptance Greps

All criteria pass:

- `SCHEMA_VERSION` 4: 1 match. `LAST_V2_SCHEMA_VERSION` 3: 1. `pub mod migration;`: 1.
- `pub enum NamedLoad`: 1. `NamedLoad` in worktree_scan.rs: 3.
- `git grep LoadOutcome::Legacy` exits 1, so no occurrence is left.
- `migrate_default_rows`: 2 in app.rs and 2 in manager.rs.
- `hard_link`: 2 matches. `schema4\.`: 12.
- No forbidden Git call in migration.rs: 0 matches.
- `git diff --quiet fdd35d1 HEAD -- Cargo.toml Cargo.lock baude-core/Cargo.toml` exits 0, so no dependency was added.
- `read_schema3_backup`: 1. `fault_backups_for_test`: 1. `O_NOFOLLOW`: 1. `renamex_np`: 2. `renameat2`: 2.
- `GATE_LINUX_TARGET_DIR`: 2. `fn still_schema3`: 1. `Unconfirmed`: 6. `fn sweep_migration_leftovers`: 1. `copy_from`: 6.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The retry test asked the seam for something the plan's seam contract does not record**
- **Found during:** Task 3 GREEN.
- **Issue:** I first wrote `migrated_save_retries_inside_its_namespace` to expect at least two entries from `created_temps_for_test()`. The plan defines that seam as listing the temps the writers created with `create_new`, and the collision entry is made by the seam itself, not by the writer, so the list has one entry.
- **Fix:** The test now asserts exactly one writer temp, in the namespace, whose sequence is not the first candidate's. It reads `NEXT_TEMP` before the save, which proves the retry happened. The seam keeps the plan's contract.
- **Files modified:** `baude-core/src/persist.rs`, tests only.
- **Verification:** 40 of 40, and the `retry_without_infix` mutant is still caught.
- **Commit:** `6eed333`.

**2. [Plan detail] Tracer RED arms**
- **Found during:** Task 1 RED.
- **Issue:** Adding the new variant breaks every exhaustive match, so the RED commit needed compile-only arms.
- **Fix:** In RED, the app, manager and scanner arms used `source.file().state`, and the api arm panicked. GREEN replaced them with the real migration calls and `NamedLoad`. The loader never produced the variant before GREEN, so no RED arm ever ran.
- **Commits:** `22fa8f8` and `e0bc311`.

**Total deviations:** 1 auto-fixed test bug and 1 plan-sanctioned compile-only detail. **Impact:** none on scope or behaviour.

## Issues Encountered

- **Host load and interruptions.** Load averages ran from 21 to 63 for the whole run. Two API interruptions and one host sleep happened while Task 1 RED was in progress; each time, the work resumed from the on-disk state with nothing lost.
- **Timing flake outside scope.** `git::tests::remote_query::remote_query_uses_one_deadline_across_remotes` and `remote_query_does_not_wait_for_an_escaped_stderr_holder` missed their wall-clock bounds in the full run at e0bc311. Run alone, the first missed again and the second passed. Both passed in the final full run at 6eed333. git.rs is unchanged by this plan. The details are logged in `deferred-items.md` for plan 25-07's full gates.
- **Clippy not run.** No full gate ran, as this plan directs, and `cargo clippy` was not run either. The workspace builds with no new warnings beyond the RED-only dead-code warning, which GREEN removed. Plan 25-07's `scripts/gate.sh` is the first clippy and fmt-check pass over this code; `cargo fmt` was applied before every commit.

## Known Stubs

None. The RED compile-only items are all implemented, and no placeholder text appears in the added lines.

## Threat Flags

None beyond the plan's threat model. The new surface is the backup name, the exclusive rename and the temp sweeps, all covered by T-25-01, T-25-02, T-25-08, T-25-36, T-25-47 and T-25-54.

## Next Phase Readiness: What Plans 25-02 to 25-07 Need to Know

- **25-02.** `RepositoryMigration::Left` comes only from a gather error, an apply refusal or a record refusal, with the error's Display as the reason and `row: None`. Held and Unresolved outcomes come back as `Unchanged(row)`, so the remaining left categories and the full message wording belong to plan 25-02. The current `message()` is only `moved {n} default row{s} to their default branch; backup at {path}`. `write_schema3_state` is the fixture to pin against v2.8.1 bytes.
- **25-03.**
  - Call `persist::read_schema3_backup` for every listed backup; it takes no lock and writes nothing.
  - The scanner already matches `NamedLoad`, so `Unmigrated` and `Current` both collect references.
  - Backups still classify as Ambiguous until 25-03 adds the classification. Migration temps are named `.{file}.schema4.tmp-*` and `.{file}.schema3.bak.tmp-*`.
- **25-04 and 25-05.**
  - The TUI seam `App::migration_failure_for_test` fails only the migration write. In the daemon, `fail_saves_after_for_test(0, 1, failure)` does the same, because the migration consumes the first scheduled save.
  - `persist::fault_backups_for_test` and `created_temps_for_test` are reachable through `test-support`. `created_temps_for_test` lists the backup temp and every writer temp, in creation order.
  - Both error arms currently say `persistence is blocked: {error}` in the TUI and `daemon persistence blocked: {error}` in the daemon. The `still_schema3()`-dependent wording and the `source_path()` hint are still to be added.
  - No announcement is emitted yet, and `report.degraded` sets dirty only.
- **25-06.** On kill-safety, the backup name only ever appears whole. A kill leaves at most `.{file}.schema3.bak.tmp-*` or `.{file}.schema4.tmp-*` entries. Every `write_schema3_backup` call removes the backup temps first, and `save_migrated` removes the schema4 temps before it writes. Both kinds are removed after a committed write and by the next locked schema 4 load.
- **25-07.**
  - Run clippy and fmt-check through the full gates.
  - Watch the two `remote_query` timing tests on a quiet host.
  - `GATE_LINUX_TARGET_DIR=/tmp/linux-gate-target` is the BL-15 fallback if E0463 appears.

## Self-Check: PASSED

- All 9 key files exist on disk.
- All 6 commits are ancestors of HEAD: `22fa8f8`, `e0bc311`, `90bf50f`, `15c3a47`, `8235db4` and `6eed333`.
- `git rev-list --count 9dca657..6eed333` is 6.
