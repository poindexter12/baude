---
phase: "25"
slug: "v3-state-migration"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-03"
---

# Phase 25 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `#[test]` under cargo-nextest 0.9.150, the CI pin; doctests under `cargo test --doc` |
| **Config file** | `scripts/gate.sh`, `.github/workflows/ci.yml` |
| **Quick run command** | the touched crate only: `cargo nextest run -p <crate> -E '<filter>'`, for example `cargo nextest run -p baude-core -E 'test(migration::)'` |
| **Full suite command** | `scripts/gate.sh`, then `scripts/gate.sh --linux`, run in order with exit codes captured directly, in plan 25-07 only |
| **Estimated runtime** | about 60 seconds for a filtered run over real clones; the full gates take several minutes |

---

## Sampling Rate

- **After every task commit:** run that task's crate-scoped filter from the map below.
- **After every plan wave:** waves 1 to 3 run crate-scoped filters and `scripts/gate.sh --linux-tests '<filter>'` only, the wave-gate lesson Phase 24 recorded; the full gates cannot be judged until every caller is migrated.
- **Before `/gsd-verify-work`:** `scripts/gate.sh` and `scripts/gate.sh --linux` must both be green, which plan 25-07 runs.
- **Max feedback latency:** about 60 seconds for a task's filter.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 25-01-01 | 01 | 1 | MIGR-01, MIGR-02, MIGR-04 | T-25-03, T-25-04, T-25-05, T-25-37 | schema 3 loads as NeedsDefaultMigration; one backup, the Phase 24 rule and one write of the exact staged file at schema 4 by the core, read back before the report, in the core, TUI and daemon; porcelain and refs unchanged | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::tracer_)'`, `cargo nextest run -p baude -E 'test(migration_tracer_)'`, `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | ❌ W0, created by the task | ⬜ pending |
| 25-01-02 | 01 | 1 | MIGR-02 | T-25-01, T-25-02, T-25-36 | only a regular, no-follow, validated schema 3 file counts as the backup; anything else refuses untouched; hard_link or create_new publication never replaces a racing entry; the directory is synced on the kept path; a torn fallback backup is refused | unit, fault injection | `cargo nextest run -p baude-core -E 'test(persist::)'`, at least 28 tests | ✅ extend persist tests | ⬜ pending |
| 25-01-03 | 01 | 1 | MIGR-02, MIGR-04 | T-25-04, T-25-06, T-25-08 | a newer schema refused with path and version and the file unchanged; non-integer versions Malformed; the migration's own stale temps swept and no other; a degraded write read back; GATE_LINUX_TARGET_DIR reaches the container | unit, Linux gate image | `cargo nextest run -p baude-core -E 'test(persist::) \| test(migration::)'`, `GATE_LINUX_TARGET_DIR=/work/target/linux-gate/override-proof scripts/gate.sh --linux-tests 'test(persist::tests::backup_) \| test(persist::tests::schema_) \| test(persist::tests::migrated_save_)'`, `test -d target/linux-gate/override-proof/debug` | ✅ extend persist tests | ⬜ pending |
| 25-02-01 | 02 | 2 | MIGR-03 | T-25-09, T-25-13 | a failing repository stays byte-equal, the next one moves, the one message names the left repository with a public reason | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::isolation_)'` | ✅ module from 25-01 | ⬜ pending |
| 25-02-02 | 02 | 2 | MIGR-01, MIGR-03 | T-25-10, T-25-11, T-25-12, T-25-13, T-25-14 | audit shapes b to h, held, unresolved, empty, ordering and parity end per the Phase 24 rule; an allocation refusal at `u64::MAX - 1` is left byte-equal; a record-stage refusal after a real apply rolls back; no worktree created | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::)'`, at least 17 tests, `cargo nextest run -p baude-core -E 'test(default_row::)'` | ✅ module from 25-01 | ⬜ pending |
| 25-02-03 | 02 | 2 | MIGR-01 | T-25-38 | the schema 3 bytes the v2.8.1 tag writes, for a main and a linked checkout, are pinned by a golden file that tag produced | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::schema3_golden)'` | ❌ W0, golden file produced at v2.8.1 by the task | ⬜ pending |
| 25-03-01 | 03 | 2 | MIGR-02 | T-25-15 | a worktree only the backup names is never removable; backups are judged by the writer's own rule; the inventory stays complete | unit, scanner fixture | `cargo nextest run -p baude-core -E 'test(worktree_scan::tests::state::a_schema3_backup_)'` | ✅ extend scanner tests | ⬜ pending |
| 25-03-02 | 03 | 2 | MIGR-01, MIGR-02 | T-25-16, T-25-17, T-25-18, T-25-39 | unmigrated schema 3 files read; dangling or followed symlinks, a directory, schema 4 or an invalid file at a backup name, look-alikes and crashed backup or migration temps withhold clearance; backup-only and legacy-named backups read; the scan writes nothing | unit, scanner fixture | `cargo nextest run -p baude-core -E 'test(worktree_scan::)'`, at least 85 tests | ✅ extend scanner tests | ⬜ pending |
| 25-04-01 | 04 | 3 | MIGR-01 | T-25-20, T-25-22 | the TUI shows the migrated default with no tick and draws one message after restore, asserted on frames from `crate::step_with` | integration, App over a real clone, rendered frames | `cargo nextest run -p baude -E 'test(migration_restore_)'` | ✅ app tests | ⬜ pending |
| 25-04-02 | 04 | 3 | MIGR-01, MIGR-03 | T-25-21, T-25-23, T-25-40 | baude-made default becomes removable; held reason on the default line; every left repository's reason readable in the info modal on a 120-column frame; daemon file untouched | integration, App over real clones, rendered frames | `cargo nextest run -p baude -E 'test(migration_shapes_) \| test(migration_own_file_)'` | ✅ app tests | ⬜ pending |
| 25-04-03 | 04 | 3 | MIGR-02, MIGR-03 | T-25-19, T-25-20, T-25-22 | a failed migration or an unusable backup keeps the v2 file and blocks persistence with a retry hint; a Phase A failure after a committed migration still announces it; a degraded write is cleared by the next save; a migrated file is not migrated again | integration, App with failure injection | `cargo nextest run -p baude -E 'test(migration_)'`, at least 12 tests, `cargo nextest run -p baude --no-fail-fast` | ✅ app tests | ⬜ pending |
| 25-05-01 | 05 | 3 | MIGR-01 | T-25-25, T-25-26 | the daemon's first GET /rows serves the migrated default with no poll; the next poll's `Gathering` hook counts zero gathers; one log line | integration, HTTP over a real clone | `cargo nextest run -p bauded -E 'test(migration_rows_)'` | ✅ api tests | ⬜ pending |
| 25-05-02 | 05 | 3 | MIGR-01, MIGR-03 | T-25-26, T-25-27, T-25-41 | daemon-made default becomes removable; held reason served without stderr; an active missing checkout byte-equal at the migration boundary and preserved after reopen; the healthy session runs; TUI file untouched | integration, HTTP over real clones | `cargo nextest run -p bauded -E 'test(migration_shapes_) \| test(migration_own_file_)'` | ✅ api tests | ⬜ pending |
| 25-05-03 | 05 | 3 | MIGR-02, MIGR-03 | T-25-24, T-25-25 | a failed migration keeps the v2 file and blocks persistence with a retry hint; a degraded write is dirty at the migration boundary and clean after the closing save; a migrated file is not migrated again | integration, Manager with failure injection | `cargo nextest run -p bauded -E 'test(migration_)'`, at least 9 tests, `cargo nextest run -p bauded --no-fail-fast` | ✅ api tests | ⬜ pending |
| 25-06-01 | 06 | 3 | MIGR-02 | T-25-29, T-25-31 | a stop after the backup relaunches to the uninterrupted result | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::crash_after_backup)'` | ✅ module from 25-01 | ⬜ pending |
| 25-06-02 | 06 | 3 | MIGR-02 | T-25-29, T-25-30, T-25-31, T-25-32 | every in-process stop, an adoption replay with equal key and counters, a degraded write, a relaunch and a downgrade then re-upgrade end as an uninterrupted run; the first backup is kept | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::crash_) \| test(migration::tests::relaunch_) \| test(migration::tests::downgrade_)'`, at least 7 tests | ✅ module from 25-01 | ⬜ pending |
| 25-06-03 | 06 | 3 | MIGR-02 | T-25-29, T-25-33, T-25-42, T-25-43 | a real SIGKILL before the write, inside the writer before its rename and after it relaunches to the same end state; the mid-write orphan is fail-closed in the scanner and cleared by the relaunch | integration, child process, Linux gate image | `cargo nextest run -p baude-core -E 'test(migration::)'`, at least 28 tests, `scripts/gate.sh --linux-tests 'test(migration::) \| test(persist::tests::backup_)'` | ✅ module from 25-01 | ⬜ pending |
| 25-07-01 | 07 | 4 | MIGR-01, MIGR-02, MIGR-03, MIGR-04 | T-25-34, T-25-35, T-25-44 | the released-binary run is Phase 26 criterion 5; every migration and default-row test passes in one workspace run; the macOS gate passes | roadmap check, workspace run, full gate | `sed -n '/^### Phase 26:/,/^## Progress/p' .planning/ROADMAP.md \| grep -c 'Released v2.8.1'`, `cargo nextest run --workspace -E 'test(migration) \| test(default_row) \| test(pending_default_) \| test(persist::) \| test(worktree_scan::)'`, `scripts/gate.sh` | ✅ | ⬜ pending |
| 25-07-02 | 07 | 4 | MIGR-01, MIGR-02, MIGR-03, MIGR-04 | T-25-35 | the Linux gate passes on the same commit, its BL-15 rerun through `GATE_LINUX_TARGET_DIR`; host OS, Docker version and commit recorded | full gate, Linux image | `scripts/gate.sh --linux` | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `baude-core/src/migration.rs` with its test module: MIGR-01 to MIGR-03 in the core, created by 25-01 Task 1
- [ ] `baude-core/src/testing.rs` v2 fixture helpers `followed_by_v2`, `drift_like_v2`, `head_ref`, `write_schema3_state` and `raw_schema_version`, which apply v2.9.0's follow rule to real `git switch` results: 25-01 Task 1
- [ ] `migration::migrate_default_rows_for_test` and the TUI's `migration_failure_for_test`, which fail only the migration write: 25-01 Task 1
- [ ] `persist::read_schema3_backup`, the one usable-backup rule the writer and the scanner share, and `persist::fault_backups_for_test` with `backup_directory_syncs_for_test`, the backup fault injection baude and bauded tests use: 25-01 Task 2
- [ ] `GATE_LINUX_TARGET_DIR` in `scripts/gate.sh`, so the BL-15 fallback reaches the container: 25-01 Task 3
- [ ] `migration::refuse_record_for_test`, the record-stage refusal seam: 25-02 Task 2
- [ ] `baude-core/testdata/schema3-golden.json`, the schema 3 shape pin produced at the v2.8.1 tag: 25-02 Task 3
- [ ] The daemon's test-only `last_migration_for_test` boundary record: 25-05 Task 1
- [ ] `migration::stop_migration_for_test`, `persist::park_save_for_test` inside the atomic writer, and the re-executed SIGKILL child entry: 25-06

The framework, nextest and the Linux gate image already exist; no install is needed.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| none in this phase | — | — | — |

All phase behaviors have automated verification. Two checks are deliberately Phase 26 work, not gaps here: starting the released v2.8.1 TUI and daemon against isolated copies of migrated state for MIGR-04, per CONTEXT "Decided autonomously" [Old binaries], which plan 25-07 Task 1 writes into ROADMAP as Phase 26 success criterion 5, and the first 3.0 launch on the owner's live state, ROADMAP Phase 26 criterion 2. "Stops" in Phase 25 criterion 4 means the released binary refuses the load, names the file and version, restores no session and refuses every save while the process keeps running.

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency under about 60 s for a task's filter
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** {pending / approved YYYY-MM-DD}
