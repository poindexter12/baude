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
| 25-01-01 | 01 | 1 | MIGR-01, MIGR-02, MIGR-04 | T-25-03, T-25-04, T-25-05 | schema 3 loads as NeedsDefaultMigration; one backup, the Phase 24 rule and one save at schema 4 in the core, TUI and daemon; porcelain and refs unchanged | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::tracer_)'`, `cargo nextest run -p baude -E 'test(migration_tracer_)'`, `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | ❌ W0, created by the task | ⬜ pending |
| 25-01-02 | 01 | 1 | MIGR-02, MIGR-04 | T-25-01, T-25-02, T-25-06, T-25-08 | backup never overwritten or torn; a newer schema refused with path and version and the file unchanged; non-integer versions Malformed | unit, Linux gate image | `cargo nextest run -p baude-core -E 'test(persist::)'`, `scripts/gate.sh --linux-tests 'test(persist::tests::backup_) \| test(persist::tests::schema_)'` | ✅ extend persist tests | ⬜ pending |
| 25-02-01 | 02 | 2 | MIGR-03 | T-25-09, T-25-13 | a failing repository stays byte-equal, the next one moves, the one message names the left repository with a public reason | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::isolation_)'` | ✅ module from 25-01 | ⬜ pending |
| 25-02-02 | 02 | 2 | MIGR-01, MIGR-03 | T-25-10, T-25-11, T-25-12, T-25-14 | audit shapes b to h, held, unresolved, empty, ordering and parity end per the Phase 24 rule; no worktree created | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::)'`, `cargo nextest run -p baude-core -E 'test(default_row::)'` | ✅ module from 25-01 | ⬜ pending |
| 25-02-03 | 02 | 2 | MIGR-01 | — | the schema 3 bytes v2.8.x wrote are pinned by a committed golden file | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::schema3_golden)'` | ❌ W0, golden file created by the task | ⬜ pending |
| 25-03-01 | 03 | 2 | MIGR-02 | T-25-15 | a worktree only the backup names is never removable; the inventory stays complete | unit, scanner fixture | `cargo nextest run -p baude-core -E 'test(worktree_scan::tests::state::a_schema3_backup_)'` | ✅ extend scanner tests | ⬜ pending |
| 25-03-02 | 03 | 2 | MIGR-01, MIGR-02 | T-25-16, T-25-17, T-25-18 | unmigrated schema 3 files read; look-alikes, a crashed backup temp and an unreadable backup withhold clearance; the scan writes nothing | unit, scanner fixture | `cargo nextest run -p baude-core -E 'test(worktree_scan::)'` | ✅ extend scanner tests | ⬜ pending |
| 25-04-01 | 04 | 3 | MIGR-01 | T-25-20, T-25-22 | the TUI shows the migrated default with no tick and one message after Phase A | integration, App over a real clone | `cargo nextest run -p baude -E 'test(migration_restore_)'` | ✅ app tests | ⬜ pending |
| 25-04-02 | 04 | 3 | MIGR-01, MIGR-03 | T-25-21, T-25-23 | baude-made default becomes removable; held reason on the row; left repositories named; daemon file untouched | integration, App over real clones | `cargo nextest run -p baude -E 'test(migration_shapes_) \| test(migration_own_file_)'` | ✅ app tests | ⬜ pending |
| 25-04-03 | 04 | 3 | MIGR-02, MIGR-03 | T-25-19, T-25-20 | a failed migration keeps the v2 file and blocks persistence with a retry hint; the next launch finishes; a migrated file is not migrated again | integration, App with failure injection | `cargo nextest run -p baude -E 'test(migration_)'`, `cargo nextest run -p baude --no-fail-fast` | ✅ app tests | ⬜ pending |
| 25-05-01 | 05 | 3 | MIGR-01 | T-25-25, T-25-26 | the daemon's first GET /rows serves the migrated default with no poll; one log line | integration, HTTP over a real clone | `cargo nextest run -p bauded -E 'test(migration_rows_)'` | ✅ api tests | ⬜ pending |
| 25-05-02 | 05 | 3 | MIGR-01, MIGR-03 | T-25-26, T-25-27 | daemon-made default becomes removable; held reason served without stderr; left repositories named; TUI file untouched | integration, HTTP over real clones | `cargo nextest run -p bauded -E 'test(migration_shapes_) \| test(migration_own_file_)'` | ✅ api tests | ⬜ pending |
| 25-05-03 | 05 | 3 | MIGR-02, MIGR-03 | T-25-24, T-25-25 | a failed migration keeps the v2 file and blocks persistence with a retry hint; the next start finishes; a migrated file is not migrated again | integration, Manager with failure injection | `cargo nextest run -p bauded -E 'test(migration_)'`, `cargo nextest run -p bauded --no-fail-fast` | ✅ api tests | ⬜ pending |
| 25-06-01 | 06 | 3 | MIGR-02 | T-25-29, T-25-31 | a stop after the backup relaunches to the uninterrupted result | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::crash_after_backup)'` | ✅ module from 25-01 | ⬜ pending |
| 25-06-02 | 06 | 3 | MIGR-02 | T-25-29, T-25-30, T-25-31, T-25-32 | every stop point, a degraded save, a relaunch and a downgrade then re-upgrade end as an uninterrupted run; the first backup is kept | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::crash_) \| test(migration::tests::relaunch_) \| test(migration::tests::downgrade_)'` | ✅ module from 25-01 | ⬜ pending |
| 25-06-03 | 06 | 3 | MIGR-02 | T-25-29, T-25-33 | a real SIGKILL before and after the save relaunches to the same end state | integration, child process, Linux gate image | `cargo nextest run -p baude-core -E 'test(migration::)'`, `scripts/gate.sh --linux-tests 'test(migration::) \| test(persist::tests::backup_)'` | ✅ module from 25-01 | ⬜ pending |
| 25-07-01 | 07 | 4 | MIGR-01, MIGR-02, MIGR-03, MIGR-04 | T-25-34, T-25-35 | every migration and default-row test passes in one workspace run; the macOS gate passes | workspace run, full gate | `cargo nextest run --workspace -E 'test(migration) \| test(default_row) \| test(pending_default_) \| test(persist::) \| test(worktree_scan::)'`, `scripts/gate.sh` | ✅ | ⬜ pending |
| 25-07-02 | 07 | 4 | MIGR-01, MIGR-02, MIGR-03, MIGR-04 | T-25-35 | the Linux gate passes on the same commit | full gate, Linux image | `scripts/gate.sh --linux` | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `baude-core/src/migration.rs` with its test module: MIGR-01 to MIGR-03 in the core, created by 25-01 Task 1
- [ ] `baude-core/src/testing.rs` v2 fixture helpers `followed_by_v2`, `drift_like_v2`, `head_ref`, `write_schema3_state` and `raw_schema_version`, which apply v2.9.0's follow rule to real `git switch` results: 25-01 Task 1
- [ ] `persist::fault_backups_for_test`, the backup fault injection baude and bauded tests use: 25-01 Task 2
- [ ] `baude-core/testdata/schema3-golden.json`, the schema 3 shape pin: 25-02 Task 3
- [ ] `migration::stop_migration_for_test`, the crash-point hooks, and the re-executed SIGKILL child entry: 25-06

The framework, nextest and the Linux gate image already exist; no install is needed.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| none in this phase | — | — | — |

All phase behaviors have automated verification. Two checks are deliberately Phase 26 work, not gaps here: starting the released v2.8.1 binary against migrated state for MIGR-04, per CONTEXT "Decided autonomously" [Old binaries], and the first 3.0 launch on the owner's live state, ROADMAP Phase 26 criterion 2.

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency under about 60 s for a task's filter
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** {pending / approved YYYY-MM-DD}
