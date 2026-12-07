---
phase: 25-v3-state-migration
plan: "03"
subsystem: worktree-scan
tags: [state-migration, schema-3-backup, leak-scanner, fail-closed, tdd]
status: complete

requires:
  - phase: 25-v3-state-migration
    provides: "plan 25-01: persist::read_schema3_backup, persist::backup_path_for, NamedLoad, testing::write_schema3_state"
provides:
  - "ConfigEntry::Backup { workspace } for an exact derived state filename plus .schema3.bak, legacy un-suffixed names included"
  - "const BACKUP_SUFFIX and backup_references: every derived backup judged by persist::read_schema3_backup, the writer's rule"
  - "listed_backups in state_inventory: a backup the listing showed that has no entry at read time is StateUnreadable"
  - "#[cfg(test)] after_config_listing_for_test, a thread-local hook run once between the config listing and the reads"
  - "11 new worktree_scan tests and an extended the_state_cross_reference_writes_nothing"
affects: [25-04, 25-05, 25-06, 25-07]

actuals:
  tokens: 6500
  tasks: 2
  commits: 4
plan_head_before: b00bafbdbfc75ea45da98d0e8d2f1bbe579f6b11
plan_head_after: 18489ba6a06b8060eaa04a0433e43534d6d48ed6

tech-stack:
  added: []
  patterns:
    - "The scanner calls the backup writer's own usable-backup rule, so the two cannot disagree on what a backup is"
    - "A name the listing showed is remembered, so its disappearance before the read is uncertainty, never a checked absence"

key-files:
  created: []
  modified:
    - baude-core/src/worktree_scan.rs

key-decisions:
  - "A backup name classifies as Backup only when the name without .schema3.bak classifies as State; any other name falls through to the existing rules unchanged, so look-alikes stay Ambiguous and unrelated names stay Irrelevant"
  - "A usable backup's rows are references for the backup's own workspace, with the backup path as the source"
  - "A derived backup name that was never listed and has no entry is recorded nowhere, neither in files_checked nor files_absent"

requirements-completed: [MIGR-01, MIGR-02]

coverage:
  - id: D1
    description: "A config directory with a migrated state file and its schema 3 backup scans complete, and a worktree only the backup names stays Live"
    requirement: MIGR-02
    verification:
      - kind: unit
        ref: "cargo nextest run -p baude-core -E 'test(worktree_scan::tests::state::a_schema3_backup_)'"
        status: pass
    human_judgment: false
  - id: D2
    description: "Unusable backups, look-alike names and orphaned temps withhold clearance; backup-only, daemon and legacy backups are read; unmigrated schema 3 files read; the scan writes nothing"
    requirement: MIGR-01
    verification:
      - kind: unit
        ref: "cargo nextest run -p baude-core -E 'test(worktree_scan::)'"
        status: pass
    human_judgment: false

duration: "87 min"
completed: 2026-12-07
---

# Phase 25 Plan 03: Leak Scanner Reads Schema 3 Backups Summary

**The leak scanner now treats `<state file>.schema3.bak` as a reference source. It judges each backup with the backup writer's own `read_schema3_backup` rule. A usable backup protects the worktrees it names, so a downgrade can bring those rows back. A symlink, directory, wrong-schema, malformed or invalid backup withholds clearance, and so does a listed backup that vanishes before it is read. Look-alike names and orphaned temps still make the inventory incomplete.**

## Performance

- **Duration:** 87 min, from 2026-12-06T23:23:11Z to 2026-12-07T00:50:17Z. Load averages ran from 13 to 31. One nextest run of a single test took over 3 minutes of wall clock, waiting on a build.
- **Tasks:** 2 of 2, each as TDD RED then GREEN.
- **Files modified:** 1.

## Accomplishments

- **Classification.** `classify_config_entry` strips `.schema3.bak` from a name that is not hidden. If the rest is a derived state name, the entry is `ConfigEntry::Backup { workspace }`. Otherwise the existing rules apply unchanged. So `state-claude.json.schema3.bak.old`, `state-claude.json.bak` and `state-claude.json.schema2.bak` stay Ambiguous. The hidden `.…schema3.bak.tmp-*` and `.…schema4.tmp-*` temps stay Ambiguous through the existing hidden-name branch.
- **Inventory.** The `Backup` listing arm adds the backup's workspace to the union and records the exact name in `listed_backups`. For every derived filename, `backup_references` judges `persist::backup_path_for` of it with `persist::read_schema3_backup`:
  - `Ok(None)`, not listed: normal, recorded nowhere.
  - `Ok(None)`, listed: in `files_checked`, plus `StateUnreadable` naming the backup with the planned detail.
  - `Ok(Some(file))`: in `files_checked`, and `file.state` goes through `collect_references` for the workspace, with the backup as the source.
  - `Err`: in `files_checked`, plus `StateUnreadable` with the writer's Display as the detail.
- **Seam.** `after_config_listing_for_test` stores a `Box<dyn FnOnce()>` in a thread-local. `state_inventory` takes it and runs it once, after the listing loop and before the worktree-base loop and the reads. Outside tests, `after_config_listing` compiles to nothing.
- **Docs.** `ConfigEntry::Backup` says why a backup is a reference source. `backup_references` says why it shares the writer's rule (review L74@82942f6, L80@82942f6).

## Task Commits

| Task | RED | GREEN |
|------|-----|-------|
| 1 Tracer: a backup protects a worktree only it names | `9338977` | `376f4e2` |
| 2 Unmigrated, unusable, look-alike, backup-only, legacy and vanished backups | `6712d1a` | `18489ba` |

No REFACTOR commits. Nothing needed one.

## TDD Gate Compliance

Both RED records are under `.gsd/tdd-evidence/25-03/`, which is gitignored, so this section is the durable record. Each RED run wrote nextest JUnit output, and `gsd_run check tdd-red-evidence` returned `RED_EVIDENCE_OK`, reason `target_test_failed`, for both.

- **Task 1 RED, `t1`:** 1 of 1 failed, exit 100, at worktree_scan.rs:3151, the `complete` assertion. The report showed `StateUnreadable` naming `state-claude.json.schema3.bak` with the ambiguous-entry detail, `files_checked` without the backup, and the candidate Indeterminate.
- **Tracer feedback gate:** the Task 1 verify command re-ran at `376f4e2`, exit 0, 1 passed. Tracer verified end-to-end, then expanded.
- **Task 2 RED, `t2`:** 1 of 11 failed, exit 100, at worktree_scan.rs:3656, the detail assertion of `a_backup_removed_between_listing_and_reading_withholds_clearance`. The detail list was empty, because the RED seam only stored the hook. The backup was still present, was read as usable, and made `claude/repository-9` Live by key 9.
  - An earlier RED run is not counted. It failed on the hook-ran precondition assertion instead of the planned one. That assertion was moved after the behavior assertions and the RED re-ran.
  - The other 10 passed at RED, as the plan allows. Task 1 already judges backups with `read_schema3_backup` and classifies only exact derived names as Backup. The guard mutations below prove each one can fail.

## Tests Added, Before and After

| Test | RED | GREEN |
|------|-----|-------|
| `state::a_schema3_backup_protects_a_worktree_only_it_names` | FAIL | PASS |
| `state::a_backup_removed_between_listing_and_reading_withholds_clearance` | FAIL | PASS |
| `state::a_schema3_state_file_of_an_unopened_workspace_is_read` | PASS, a pin | PASS |
| `state::a_backup_lookalike_makes_the_inventory_incomplete` | PASS, after Task 1 | PASS |
| `state::an_orphaned_backup_temp_makes_the_inventory_incomplete` | PASS, a pin | PASS |
| `state::an_orphaned_migration_temp_makes_the_inventory_incomplete` | PASS, a pin | PASS |
| `state::an_unusable_backup_withholds_clearance` | PASS, after Task 1 | PASS |
| `state::a_daemon_state_backup_is_attributed_to_its_workspace` | PASS, after Task 1 | PASS |
| `state::a_backup_only_workspace_is_read` | PASS, after Task 1 | PASS |
| `state::a_backup_only_workspace_with_no_worktree_directory_is_checked` | PASS, after Task 1 | PASS |
| `state::a_legacy_unsuffixed_backup_is_read` | PASS, after Task 1 | PASS |
| `state::the_state_cross_reference_writes_nothing`, extended | PASS | PASS |

The test names here are under `worktree_scan::tests::`. Fixture notes:

- **How fixtures are written.** State bytes come from `write_state` for schema 4 and from `testing::write_schema3_state` for schema 3. Symlinks come from `std::os::unix::fs::symlink`. The only hand-typed bytes are the deliberate `{truncated` cases.
- **The invalid schema 3 case** is a real `external_repository` state with its repository pushed twice. It fails `validate()` with `DuplicateRepositoryKey`, and the test asserts that failure first.
- **The mid-write kill case** has the shape a kill leaves: a schema 3 state file, its backup with the same bytes, and a schema 4 hidden temp.
- **`an_unusable_backup_withholds_clearance` collects its failures** across all six cases, so one mutant run reports every case it breaks. For each case it also asserts that the scanner's detail equals the writer's own refusal, the `read_schema3_backup` Display. That pins the "one rule" property word for word.
- **`a_backup_only_workspace_with_no_worktree_directory_is_checked`** asserts the worktrees base exists and has no entries before scanning, so `scan_at` reaches the inventory.

## Verify Commands Run

Every exit code was captured directly. No test command was piped into tail or grep.

| Command | Exit | Result |
|---------|------|--------|
| `cargo nextest run -p baude-core -E 'test(worktree_scan::tests::state::a_schema3_backup_)'`, Task 1 at `376f4e2` | 0 | 1 run, 1 passed |
| The same filter, tracer feedback gate at `376f4e2` | 0 | 1 passed |
| `cargo nextest run -p baude-core -E 'test(worktree_scan::)'`, Task 2 and plan verification at `18489ba`, the final tree | 0 | 87 run, 87 passed, which meets the 87 minimum |
| `cargo build -p baude-core --tests` and `cargo build -p baude-core` at `18489ba` | 0, 0 | no warnings from baude-core |

## Acceptance Greps

- `grep -c "ConfigEntry::Backup" baude-core/src/worktree_scan.rs`: 2, which meets the 2 minimum.
- `grep -c "read_schema3_backup" baude-core/src/worktree_scan.rs`: 2 after Task 1, which meets the 1 minimum.
- `grep -c "listed_backups" baude-core/src/worktree_scan.rs`: 5, which meets the 2 minimum.

## Guard Mutations

Each mutation was applied by `mut-0253.sh`, which refuses unless its anchor matches exactly once. The script then ran the guarding test and restored the file with a per-file `git checkout`. Every guarding test failed with exit 100, and the file ended clean each time.

| Mutation | Guarding test | Failed on |
|----------|---------------|-----------|
| Every name ending in `.bak` classified as the Backup of the `.json` name inside it | `a_backup_lookalike_makes_the_inventory_incomplete` | the `state-claude.json.bak` case: the inventory was complete and `claude/repository-9` came out **Removable** |
| Backups read with `load_named_at` instead of `read_schema3_backup` | `an_unusable_backup_withholds_clearance` | all six cases, including the dangling-link case. See the note below |
| `Ok(None)` for a listed backup treated as absence | `a_backup_removed_between_listing_and_reading_withholds_clearance` | the detail assertion: no `StateUnreadable`, and the candidate came out **Removable** |
| The `Backup` listing arm no longer adds its workspace | `a_backup_only_workspace_with_no_worktree_directory_is_checked` | `workspaces_checked` was `["claude"]` and `files_checked` did not hold the codex backup |

**The `load_named_at` mutant, case by case:**

- **Schema 4 and the symlink to a valid schema 3 file** failed hardest. The inventory came out complete, and the backup protected the worktree.
- **Truncated, invalid schema 3 and directory** failed on the detail: the scanner's message no longer matched the writer's refusal.
- **Dangling link** failed on the detail too. `load_named_at` maps it to Missing, and Missing for a listed name is the "listed but had no entry" uncertainty, not the writer's "it is a symlink" refusal. So under this mutant the `listed_backups` backstop still keeps a dangling backup from counting as absent. The test catches the mutant on the dangling case only because it pins the writer's own refusal text. The plan expected this case to fail, and it does, on the detail, not on `complete`.

## Decisions Made

- **Fall-through classification.** A name ending in `.schema3.bak` whose prefix is not a derived state name goes through the existing rules unchanged, instead of always becoming Ambiguous. State-like names, such as `state-x.y.json.schema3.bak`, still end as Ambiguous. A name with no state base, such as `config.toml.schema3.bak`, stays Irrelevant as it was before this plan.
- **One helper for the backup read.** `backup_references` is called once per derived filename, after that file's own read, so the state file and its backup are judged side by side and neither excuses the other.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Edition 2021 has no let chains**
- **Found during:** Task 1 GREEN, the first build.
- **Issue:** The workspace is on edition 2021, which refuses `if let … && let …`.
- **Fix:** Nested `if let`s in `classify_config_entry`.
- **Files modified:** `baude-core/src/worktree_scan.rs`.
- **Commit:** `376f4e2`.

**2. [Rule 3 - Blocking] `files_absent.push(file)` moved the name the backup read needs**
- **Found during:** Task 1 GREEN, the second build.
- **Fix:** `files_absent.push(file.clone())`.
- **Commit:** `376f4e2`.

**3. [Plan detail] The RED seam was compile-only**
- **Issue:** The Task 2 tests call `after_config_listing_for_test`, so the RED commit has to compile with it. The plan adds the seam in step 2, after RED.
- **Fix:** RED added the thread-local and the setter, but nothing ran the hook. GREEN added the call in `state_inventory`. This is the same pattern 25-02 used for its record seam.
- **Commits:** `6712d1a`, `18489ba`.

**4. [Plan detail] The removal test's precondition assertion moved last**
- **Issue:** The first Task 2 RED run failed on `!path.exists()`, the check that the hook ran, before reaching the planned detail assertion.
- **Fix:** That check moved after the behavior assertions, and the RED re-ran. It now fails on the planned assertion at RED and under the `listed_absent_as_absence` mutant. This run is the recorded RED.
- **Commit:** `6712d1a`.

**Total deviations:** 2 build fixes and 2 test-ordering details. **Impact:** none on scope or behaviour.

## Issues Encountered

- **Host load.** Load averages of 13 to 31. No wall-clock-bound test outside this plan's files was run, so `deferred-items.md` has nothing new.
- **Clippy not run.** No full gate ran, as directed. `cargo fmt -p baude-core` ran before every commit.
- **Observation, not changed.** Under the `no_backup_workspace_insert` mutant, a listed backup is never judged and nothing notices. A safety net that turns every listed but unjudged backup into uncertainty would catch that whole class. In correct code it cannot fire, because every `Backup { workspace }` name is `<derived name>.schema3.bak` for a name the inventory reads. It was left out as unreachable code. `backup_references`'s doc comment records the invariant.

## Known Stubs

None.

## Threat Flags

None beyond the plan's threat model. The new seam is `#[cfg(test)]` only. The scanner gained one read path, `read_schema3_backup`, which takes no lock, follows no symlink and writes nothing. The extended `the_state_cross_reference_writes_nothing` confirms that with a usable backup, an unusable backup, a dangling backup symlink and an unmigrated schema 3 file all present.

## Next Phase Readiness: What Plans 25-04 to 25-07 Need to Know

- **25-04 and 25-05.**
  - `--scan-worktrees` stays complete once a migration has left its backup.
  - An unusable entry at a backup name shows in the report as `StateUnreadable` with the writer's own text, `the schema 3 backup … is not usable: …; move it aside, then restart`. Neither surface should re-word it.
- **25-06.**
  - A kill mid-write leaves the schema 3 file, its backup and `.state-<ws>.json.schema4.tmp-*`. `an_orphaned_migration_temp_makes_the_inventory_incomplete` pins that the scan of that state is incomplete and clears nothing, until the next migration or locked schema 4 load sweeps the temp.
  - The scanner never sweeps.
- **25-07.**
  - Run clippy and the fmt check over `worktree_scan.rs`, which grew by about 580 lines, mostly tests.
  - `an_unusable_backup_withholds_clearance` registers its two symlink cases under `#[cfg(unix)]`, which needs `let mut cases`. A non-unix build would warn that the `mut` is unused. Linux and macOS, the only gate targets, are both unix.
  - The thread-local seam is `!Send` by design, like the other seams.

## Self-Check: PASSED

- `baude-core/src/worktree_scan.rs` and this SUMMARY exist on disk.
- All 4 commits are ancestors of HEAD: `9338977`, `376f4e2`, `6712d1a` and `18489ba`.
- `git rev-list --count b00bafb..18489ba` is 4.
