---
phase: "25"
slug: "v3-state-migration"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: validated
nyquist_compliant: true
wave_0_complete: true
created: "2026-12-03"
---

# Phase 25 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `#[test]` under cargo-nextest 0.9.150, the CI pin; doctests under `cargo test --doc`; the PWA's node:test suites through `scripts/check-web-suites.sh` |
| **Config file** | `scripts/gate.sh`, `.github/workflows/ci.yml` |
| **Quick run command** | the touched crate only: `cargo nextest run -p <crate> -E '<filter>'`, for example `cargo nextest run -p baude-core -E 'test(migration::)'`; `bash scripts/check-web-suites.sh` for the PWA |
| **Full suite command** | `scripts/gate.sh`, then `scripts/gate.sh --linux`, run in order with exit codes captured directly, in plan 25-07 only |
| **Estimated runtime** | about 60 seconds for a filtered run over real clones; the full gates take several minutes |

---

## Sampling Rate

- **After every task commit:** run that task's crate-scoped filter from the map below.
- **After every plan wave:** waves 1 to 3 run crate-scoped filters, the PWA suites and `scripts/gate.sh --linux-tests '<filter>'` only, the wave-gate lesson Phase 24 recorded; the full gates cannot be judged until every caller is migrated.
- **Before `/gsd-verify-work`:** `scripts/gate.sh` and `scripts/gate.sh --linux` must both be green on one commit, which plan 25-07 runs; a fix that changes the commit reruns the focused workspace filter and both gates.
- **Max feedback latency:** about 60 seconds for a task's filter.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 25-01-01 | 01 | 1 | MIGR-01, MIGR-02, MIGR-04 | T-25-03, T-25-04, T-25-05, T-25-37, T-25-45 | schema 3 loads as NeedsDefaultMigration with a `Schema3Source` only the locked loader can build; the scanner gets the read-only `NamedLoad`; one backup, the Phase 24 rule and one write of the exact staged file at schema 4 by the core, read back before the report, in the core, TUI and daemon; porcelain and refs unchanged; no crate added | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::tracer_)'`, `cargo nextest run -p baude -E 'test(migration_tracer_)'`, `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | ✅ created by 25-01 | ✅ green |
| 25-01-02 | 01 | 1 | MIGR-02 | T-25-01, T-25-02, T-25-08, T-25-36 | only a regular, no-follow, validated schema 3 file counts as the backup; nothing opens the backup name for writing; a synced temp is published by `hard_link`, else an exclusive rename, `renamex_np` or `renameat2`, else the migration refuses before the name exists; a racing entry is never replaced; owned temps are swept at the start of every call, Kept path included; the directory is synced on every success | unit, fault injection, real exclusive-rename syscalls | `cargo nextest run -p baude-core -E 'test(persist::)'`, at least 29 tests | ✅ extend persist tests | ✅ green |
| 25-01-03 | 01 | 1 | MIGR-02, MIGR-04 | T-25-04, T-25-06, T-25-08, T-25-46, T-25-47, T-25-54, T-25-55 | a newer schema refused with path and version and the file unchanged; non-integer versions Malformed; every migration temp attempt stays in the `.schema4.tmp-` namespace and only those are swept; migration-owned leftovers are swept after a committed write and by the locked load of a schema 4 file, never by the scanner's reader; the `NoAtomicPublish` instruction names `source_path()`, proven with only an un-suffixed `state.json` present; a read-back failure after replacement is `Unconfirmed`, never "still schema 3"; GATE_LINUX_TARGET_DIR reaches the container, proven with a fresh directory | unit, Linux gate image | `cargo nextest run -p baude-core -E 'test(persist::) \| test(migration::)'`, at least 40 tests; `P="override-proof-$(date +%s)-$$"; test ! -e "target/linux-gate/$P" && GATE_LINUX_TARGET_DIR="/work/target/linux-gate/$P" scripts/gate.sh --linux-tests 'test(persist::tests::backup_) \| test(persist::tests::schema_) \| test(persist::tests::migrated_save_)' && test -d "target/linux-gate/$P/debug"`, at least 16 tests | ✅ extend persist tests | ✅ green |
| 25-02-01 | 02 | 2 | MIGR-03 | T-25-09, T-25-13 | a failing repository stays byte-equal, the next one moves, the one message names the left repository with a public reason | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::isolation_)'` | ✅ module from 25-01 | ✅ green |
| 25-02-02 | 02 | 2 | MIGR-01, MIGR-03 | T-25-10, T-25-11, T-25-12, T-25-13, T-25-14 | audit shapes b to h, held, unresolved, empty, ordering and parity end per the Phase 24 rule; an allocation refusal at `u64::MAX - 1` is left byte-equal; a record-stage refusal on the protected-row shape, after the seam saw real reverify evidence, rolls back; no worktree created | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::)'`, at least 18 tests, `cargo nextest run -p baude-core -E 'test(default_row::)'` | ✅ module from 25-01 | ✅ green |
| 25-02-03 | 02 | 2 | MIGR-01 | T-25-38 | the schema 3 bytes the v2.8.1 tag writes, for a main and a linked checkout, are pinned by a golden file that tag produced | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::schema3_golden)'` | ✅ produced at v2.8.1; v2.9.0 golden added by WR-03 | ✅ green |
| 25-03-01 | 03 | 2 | MIGR-02 | T-25-15, T-25-48 | a worktree only the backup names is never removable; backups are judged by the writer's own rule; a listed backup gone at read time is uncertainty; the inventory stays complete | unit, scanner fixture | `cargo nextest run -p baude-core -E 'test(worktree_scan::tests::state::a_schema3_backup_)'` | ✅ extend scanner tests | ✅ green |
| 25-03-02 | 03 | 2 | MIGR-01, MIGR-02 | T-25-16, T-25-17, T-25-18, T-25-39, T-25-48 | unmigrated schema 3 files read; dangling or followed symlinks, a directory, schema 4 or an invalid file at a backup name, look-alikes, crashed backup or migration temps and a backup removed between listing and reading withhold clearance; backup-only workspaces, one with no worktree directory over the fixture's existing empty base and kept apart from the backup-reference test, and legacy-named backups read; the scan writes nothing | unit, scanner fixture | `cargo nextest run -p baude-core -E 'test(worktree_scan::)'`, at least 87 tests | ✅ extend scanner tests | ✅ green |
| 25-04-01 | 04 | 3 | MIGR-01 | T-25-20, T-25-22 | the TUI shows the migrated default with no tick; the one message lives in its own status-notice slot, drawn ahead of the message slot and held from the first frame `step_with` drew, asserted on frames drawn after a viewport-synced `sync_sizes` write the test proves fired and an event-style write injected after it | integration, App over a real clone, rendered frames | `cargo nextest run -p baude -E 'test(migration_restore_)'` | ✅ app tests | ✅ green |
| 25-04-02 | 04 | 3 | MIGR-01, MIGR-03 | T-25-21, T-25-23, T-25-40 | baude-made default becomes removable; held reason on the default line; every left repository's reason readable in the info modal on a 120-column frame; daemon file untouched | integration, App over real clones, rendered frames | `cargo nextest run -p baude -E 'test(migration_shapes_) \| test(migration_own_file_)'` | ✅ app tests | ✅ green |
| 25-04-03 | 04 | 3 | MIGR-02, MIGR-03 | T-25-19, T-25-20, T-25-22, T-25-46, T-25-49, T-25-55 | a failed migration or an unusable backup keeps the v2 file ahead of a real pending recovery, raw schema 3 with the backup temp created first, and blocks persistence with the schema 3 retry hint naming `source_path()`; an unconfirmed write gets the on-disk hint; every restore error goes through `note_restore_error`, and Phase A's, an early release's and a standalone recovery error with no gated release are drawn before the announcement and never hidden by progress or the queue; a degraded write is cleared by the next save; a migrated file is not migrated again | integration, App with failure injection, rendered frames | `cargo nextest run -p baude -E 'test(migration_)'`, at least 16 tests, `cargo nextest run -p baude --no-fail-fast` | ✅ app tests | ✅ green |
| 25-05-01 | 05 | 3 | MIGR-01 | T-25-25, T-25-26 | the daemon's first GET /rows serves the migrated default with no poll; the next poll makes no repeat gather for the freshly seeded, unchanged repository and gathers it again after a fingerprint change, counted by the `Gathering` hook; one log line | integration, HTTP over a real clone | `cargo nextest run -p bauded -E 'test(migration_rows_)'` | ✅ api tests | ✅ green |
| 25-05-02 | 05 | 3 | MIGR-01, MIGR-03 | T-25-26, T-25-27, T-25-41, T-25-50, T-25-53 | daemon-made default becomes removable; held reason served without stderr; an active missing checkout byte-equal at the migration boundary and preserved after reopen; every repository left with no default row, active or inactive, carries a `migration` note on the first GET /rows until a default is published, and the PWA draws it escaped; the healthy session runs; TUI file untouched | integration, HTTP over real clones; PWA node:test | `cargo nextest run -p bauded -E 'test(migration_shapes_) \| test(migration_own_file_) \| test(migration_rows_left_)'`, `bash scripts/check-web-suites.sh` | ✅ api tests, PWA suite | ✅ green |
| 25-05-03 | 05 | 3 | MIGR-02, MIGR-03 | T-25-24, T-25-25, T-25-46, T-25-55 | a failed migration, injected with the migration-only `migration_failure_for_test`, keeps the v2 file ahead of a real pending recovery, raw schema 3 with the backup temp created first, and blocks persistence with the schema 3 retry hint naming `source_path()`; an unconfirmed write gets the on-disk hint; a degraded write is dirty at the migration boundary and clean after the closing save; a migrated file is not migrated again | integration, Manager with failure injection | `cargo nextest run -p bauded -E 'test(migration_)'`, at least 11 tests, `cargo nextest run -p bauded --no-fail-fast` | ✅ api tests | ✅ green |
| 25-06-01 | 06 | 3 | MIGR-02 | T-25-29, T-25-31 | a stop after the backup relaunches to the uninterrupted result | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::crash_after_backup)'` | ✅ module from 25-01 | ✅ green |
| 25-06-02 | 06 | 3 | MIGR-02 | T-25-29, T-25-30, T-25-31, T-25-32 | every in-process stop, a torn backup temp and the Kept path after a stop after the link included, an adoption replay with equal key and counters, a degraded write, a relaunch and a downgrade then re-upgrade end as an uninterrupted run with no temp left; the first backup is kept | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::crash_) \| test(migration::tests::relaunch_) \| test(migration::tests::downgrade_)'`, at least 7 tests | ✅ module from 25-01 | ✅ green |
| 25-06-03 | 06 | 3 | MIGR-02 | T-25-29, T-25-33, T-25-42, T-25-43, T-25-51, T-25-54 | a real SIGKILL before the write, inside the writer before and after its rename, mid backup temp write and after a forced temp-name collision on both sides of the retry's rename relaunches to the same end state with no manual step; every orphan is the migration's own, fail-closed in the scanner and cleared by the relaunch, a collision entry left after the rename by a `Current` load that leaves primary and backup bytes unchanged | integration, child process, Linux gate image | `cargo nextest run -p baude-core -E 'test(migration::)'`, at least 33 tests, `scripts/gate.sh --linux-tests 'test(migration::) \| test(persist::tests::backup_)'`, at least 44 tests | ✅ module from 25-01 | ✅ green |
| 25-07-01 | 07 | 4 | MIGR-01, MIGR-02, MIGR-03, MIGR-04 | T-25-34, T-25-35, T-25-44, T-25-52 | the released-binary run is Phase 26 criterion 5, naming the isolation with `BAUDE_WORKSPACE` matching the copied filenames and separate observations per binary: the TUI's `n` admission failure with its retained schema error, the daemon's startup `save state:` refusal, `POST /sessions` as a separate 503 admission check, and a byte comparison after both; every migration and default-row test passes in one workspace run; the macOS gate passes | roadmap check, workspace run, full gate | `sed -n '/^### Phase 26:/,/^## Progress/p' .planning/ROADMAP.md \| grep -c 'Released v2.8.1'`, `cargo nextest run --workspace -E 'test(migration) \| test(default_row) \| test(pending_default_) \| test(persist::) \| test(worktree_scan::)'`, `scripts/gate.sh` | ✅ | ✅ green |
| 25-07-02 | 07 | 4 | MIGR-01, MIGR-02, MIGR-03, MIGR-04 | T-25-35, T-25-52 | the Linux gate passes on the same commit, its BL-15 rerun through `GATE_LINUX_TARGET_DIR`; a commit changed by a fix reruns the workspace filter and both gates; host OS, Docker version and commit recorded | full gate, Linux image | `scripts/gate.sh --linux` | ✅ | ✅ green |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [x] `baude-core/src/migration.rs` with its test module: MIGR-01 to MIGR-03 in the core, created by 25-01 Task 1
- [x] `baude-core/src/testing.rs` v2 fixture helpers `followed_by_v2`, `drift_like_v2`, `head_ref`, `write_schema3_state` and `raw_schema_version`, which apply v2.9.0's follow rule to real `git switch` results: 25-01 Task 1
- [x] `migration::migrate_default_rows_for_test` and the TUI's `migration_failure_for_test`, which fail only the migration write: 25-01 Task 1
- [x] `persist::read_schema3_backup`, the one usable-backup rule the writer and the scanner share, and `persist::fault_backups_for_test` with `backup_directory_syncs_for_test`, the backup fault injection baude and bauded tests use, including `TornTemp`, `LinkUnsupported`, `RaceBeforeExclusiveRename` and `NoExclusiveRename`: 25-01 Task 2
- [x] `persist::collide_first_temp_for_test` and `persist::created_temps_for_test`, which force and observe a temp-name retry and list the backup writer's temp too, in creation order, and `migration::fail_read_back_for_test`, which fails the read-back after replacement: 25-01 Task 3
- [x] `GATE_LINUX_TARGET_DIR` in `scripts/gate.sh`, so the BL-15 fallback reaches the container: 25-01 Task 3
- [x] `migration::refuse_record_for_test` with `RecordRefusalGuard::evidence_seen`, the record-stage refusal seam: 25-02 Task 2
- [x] `baude-core/testdata/schema3-golden.json`, the schema 3 shape pin produced at the v2.8.1 tag: 25-02 Task 3
- [x] `worktree_scan::after_config_listing_for_test`, which removes a backup between the listing and the reads: 25-03 Task 2
- [x] The TUI's `age_status_notice_for_test` and `fail_release_for_test`: 25-04 Tasks 1 and 3
- [x] The daemon's test-only `last_migration_for_test` boundary record: 25-05 Task 1; its migration-only `migration_failure_for_test`: 25-05 Task 3
- [x] `migration::stop_migration_for_test`, `persist::park_save_for_test` inside the atomic writer, `persist::park_backup_for_test` inside the backup writer, and the re-executed SIGKILL child entry with six parks: 25-06

The framework, nextest, node and the Linux gate image already exist; no install is needed.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| none in this phase | — | — | — |

All phase behaviors have automated verification. Two checks are deliberately Phase 26 work, not gaps here: starting the released v2.8.1 TUI and daemon against isolated copies of migrated state for MIGR-04, per CONTEXT "Decided autonomously" [Old binaries], which plan 25-07 Task 1 writes into ROADMAP as Phase 26 success criterion 5, and the first 3.0 launch on the owner's live state, ROADMAP Phase 26 criterion 2. Criterion 5 isolates the run with `XDG_CONFIG_HOME` over writable copies and `BAUDE_WORKSPACE` matching their filenames, and observes each binary separately: the TUI, attached to no daemon, refuses `n` with `repository admission failed: ` carrying its retained schema error; the daemon's startup save is refused with `save state: persistence is blocked after a state load failure`, the save-guard proof, and `POST /sessions` is a separate admission check returning 503; each copy's bytes are compared after both checks. The captured refusals are the evidence, never an unchanged file alone. "Stops" in Phase 25 criterion 4 means the released binary refuses the load, names the file and version, restores no session and refuses every save while the process keeps running.

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references
- [x] No watch-mode flags
- [x] Feedback latency under about 60 s for a task's filter
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** approved 2026-12-07

---

## Validation Audit

| Field | Value |
|-------|-------|
| Date | 2026-12-07 |
| HEAD | 06cf296, code equal to 276bb2d |
| Gaps found | 0 |
| Resolved | 0 |
| Escalated | 0 |

Every task's automated command was run, exit codes captured directly:
- macOS, the 25-07-01 union filter `test(migration) | test(default_row) | test(pending_default_) | test(persist::) | test(worktree_scan::)`: 332 of 332 passed, exit 0. Per-task minimums met: persist:: 38 of at least 29; backup, schema and migrated_save 16 of at least 16; migration:: 33 of at least 18; worktree_scan:: 87 of at least 87; TUI migration_ 20 of at least 16; daemon migration_ 11 of at least 11; crash, relaunch and downgrade 14 of at least 7; migration:: plus backup_ 44 of at least 44; tracer, isolation, golden, a_schema3_backup_, crash_after_backup, restore, shapes, own_file and rows filters all green.
- `bash scripts/check-web-suites.sh`: passed, exit 0.
- `scripts/gate.sh --linux-tests` over migration::, backup_, schema_ and migrated_save_: 49 of 49 passed, exit 0.
- Package-wide `--no-fail-fast` runs and both full gates, 25-04-03, 25-05-03, 25-07-01 and 25-07-02: `scripts/gate.sh` and `scripts/gate.sh --linux` each 1593 of 1593 at dcf04f8, exit 0. The only later code change, 276bb2d, adds one assertion to a test that passed alone and in this audit.
