---
phase: 25-v3-state-migration
verified: 2026-12-07T07:42:16Z
status: passed
score: 3/4 must-haves verified
covered_files:
  - .planning/phases/25-v3-state-migration/25-01-PLAN.md
  - .planning/phases/25-v3-state-migration/25-01-SUMMARY.md
  - .planning/phases/25-v3-state-migration/25-02-PLAN.md
  - .planning/phases/25-v3-state-migration/25-02-SUMMARY.md
  - .planning/phases/25-v3-state-migration/25-03-PLAN.md
  - .planning/phases/25-v3-state-migration/25-03-SUMMARY.md
  - .planning/phases/25-v3-state-migration/25-04-PLAN.md
  - .planning/phases/25-v3-state-migration/25-04-SUMMARY.md
  - .planning/phases/25-v3-state-migration/25-05-PLAN.md
  - .planning/phases/25-v3-state-migration/25-05-SUMMARY.md
  - .planning/phases/25-v3-state-migration/25-06-PLAN.md
  - .planning/phases/25-v3-state-migration/25-06-SUMMARY.md
  - .planning/phases/25-v3-state-migration/25-07-PLAN.md
  - .planning/phases/25-v3-state-migration/25-07-SUMMARY.md
  - baude-core/src/lib.rs
  - baude-core/src/migration.rs
  - baude-core/src/persist.rs
  - baude-core/src/testing.rs
  - baude-core/src/worktree_scan.rs
  - baude-core/testdata/schema3-golden-v2.9.0.json
  - baude-core/testdata/schema3-golden.json
  - baude/src/app.rs
  - baude/src/main.rs
  - baude/src/ui.rs
  - bauded/src/api.rs
  - bauded/src/manager.rs
  - bauded/src/web.rs
  - bauded/web/removal-controller.js
  - bauded/web/sw.js
  - bauded/web/tests/removal-controller.test.js
  - scripts/gate.sh
covered_digest: "v4:sha256:214fb38abee1d2391a8c576904337fabb317585ddc64ec24aa836fafd4f321f9"
behavior_unverified: 0
overrides_applied: 1
overrides:
  - must_have: "A default row that cannot be transitioned (default branch unresolvable, branch held elsewhere, repository folder missing) stays as it was with the reason shown, and every other row loads and works"
    reason: "CONTEXT D-HELD, 2026-12-03: a held default follows the Phase 24 rule, so the row is demoted and the default line shows held with its reason; unresolvable and missing repositories stay byte-equal. The 'left as it was' wording for held and removed rows, IN-01, is a Phase 26 follow-up"
    accepted_by: "owner"
    accepted_at: "2026-12-07T18:39:40Z"
deferred:
  - truth: "Released v2.8.1 binary, run for real against migrated state, stops naming the file and schema 4 and leaves the file unchanged"
    addressed_in: "Phase 26"
    evidence: "Phase 26 success criterion 5: Released v2.8.1's TUI and its daemon each refuse a state file Phase 25 migrated, checked separately against writable copies ... After both checks each copy's bytes equal its bytes before them"
  - truth: "The downgrade path, copying <state file>.schema3.bak back, is documented for users"
    addressed_in: "Phase 26"
    evidence: "Phase 26 success criterion 3: README and the v3.0.0 release notes state ... the state schema, older binaries refuse it, and where the v2 backup is kept"
  - truth: "First 3.0 launch on the owner's live state migrates each audited drifted default row"
    addressed_in: "Phase 26"
    evidence: "Phase 26 success criterion 2: On the owner's machine, the first launch of the 3.0 build migrates live state ... and the v2 backup is present"
human_verification:
  - test: "Decide the held-default deviation from SC3 and MIGR-03. Roadmap SC3 says a default row whose branch is held elsewhere stays as it was. Per CONTEXT research follow-up D-HELD, migration instead demotes it to Main and shows the default as held with the reason, and the announcement still counts it as 'left 1 as it was', review IN-01."
    expected: "Either accept the deviation by adding an override for SC3 to this file's frontmatter, and optionally reword the held and removed clauses, or reopen the phase to keep held rows byte-equal."
    why_human: "A contract change made in discussion after the roadmap was written. The code matches CONTEXT, not the roadmap wording, and only the owner can say which one governs."
  - test: "Copy a real schema 3 state-<ws>.json and daemon-state-<ws>.json into a scratch XDG_CONFIG_HOME/baude/, set BAUDE_WORKSPACE to match, and start the 3.0 TUI and then bauded against the copies, with no daemon attached to the TUI."
    expected: "TUI: the first frame after restore shows one status notice, 'moved N default rows ...; backup at <path>.schema3.bak' plus a '; left <name>: <reason>' clause per left repository. Drifted defaults sit on their default branch or show not-created or held. 'i' on a left repository shows 'migration · left as it was' and the why line. bauded: one stderr line starting 'state migration: ' with the same text. Both files read raw schema_version 4, each .schema3.bak is byte-equal to its pre-run copy, and no .tmp- entry is left."
    why_human: "Every automated fixture builds its schema 3 file through v3 types with drift_like_v2. Only a live run proves the real accumulated v2 state, including adopted worktrees and protected rows, migrates as the fixtures predict."
  - test: "On a phone with the PWA already installed from a pre-v12 build, reload after bauded 3.0 is running against a migrated daemon state that left at least one repository."
    expected: "The service worker activates cache baude-v12 and drops the older cache. The left repository shows a 'migration · left as it was' line with its reason under the heading, HTML-escaped. A repository later given a default drops the line."
    why_human: "Service-worker cache replacement and the rendered layout on a real mobile browser cannot be observed from node:test."
  - test: "Downgrade: stop baude 3.0, copy state-<ws>.json.schema3.bak over state-<ws>.json and the daemon backup over daemon-state-<ws>.json, then start the released v2.9.0 TUI and daemon."
    expected: "v2.9.0 loads both files with no persistence-blocked message and restores the sessions it had before the upgrade. A later 3.0 start migrates again and keeps the first backup byte-for-byte."
    why_human: "downgrade_and_reupgrade_keeps_the_first_backup and the two goldens prove the bytes are what v2 wrote and that re-upgrade keeps the first backup, but no test runs the released v2.9.0 binary."
  - test: "Run the Phase 26 criterion 5 procedure early against released v2.8.1 and v2.9.0, with copies of migrated files: the TUI 'n' admission refusal, the daemon's startup save refusal and POST /sessions returning 503, then compare bytes."
    expected: "Each binary prints 'unsupported state schema version 4 in <path>', restores no session, refuses every save, and leaves each copy byte-equal."
    why_human: "Released binaries are not built or run by this phase's tests. The verdict here rests on the tag source, git show v2.8.1 and v2.9.0 persist.rs."
  - test: "Confirm the two review-fix design choices REVIEW-FIX lists for a human: WR-04's rule that a successful Phase A write clears a degraded migration's dirt, and CR-01's guard at the TUI's two removal entry points without the proposed core 'unmigrated path' backstop in atomic_save_current."
    expected: "Accept both, or open a follow-up for the core backstop."
    why_human: "Both are design decisions the fixer flagged as needing the owner. They are not defects found by tests."
---

# Phase 25: v3 State Migration Verification Report

**Phase Goal:** The first load under baude 3.0 moves every drifted default row in existing TUI and daemon state onto the default branch without user action, survives a crash part-way, keeps the v2 file as a backup, and leaves older binaries refusing the new state rather than misreading it.
**Verified:** 2026-12-07T07:42:16Z, at HEAD 276bb2d on gsd/v3.0-pinned-default-rows
**Status:** human_needed
**Re-verification:** No, initial verification

## Goal Achievement

### Observable Truths

| # | Truth, roadmap success criterion | Status | Evidence |
|---|---|---|---|
| 1 | Loading a schema 3 `state-<ws>.json` or `daemon-state-<ws>.json` that holds default rows on feature branches transitions each one by the Phase 24 rules with no user action and saves at schema 4 | ✓ VERIFIED | `persist::load_for_workspace_strict_at` (persist.rs:584) returns `NeedsDefaultMigration(Schema3Source)` for schema 3, and v1, v2 and legacy files are converted to 3 and then routed the same way (persist.rs:651). `migration::migrate` (migration.rs:232) runs `gather_default_facts`, `apply_default_transition`, `reverify_transitioned_rows` and `record_reverified_rows` per repository on a clone, then writes `SCHEMA_VERSION = 4` once and reads it back. Wired at TUI `App::restore` (app.rs:2093) before `deferring_saves`, and at daemon `Manager::restore_loaded` (manager.rs:1607) before recoveries. Tests: `migration::tests::tracer_followed_main_checkout_moves_and_saves_at_schema_4` uses a real clone and a real `git switch`, and asserts raw schema 4, exact staged bytes, backup equal to the original bytes, worktree porcelain and branch heads unchanged. Also `shape_*` with 6 tests, `parity_tui_and_daemon_shaped_files_migrate_to_the_same_default`, `app::tests::migration_tracer_tui_restore_saves_schema_4` and `api::tests::migration_api::migration_tracer_daemon_restore_saves_schema_4`. |
| 2 | A copy of the schema 3 file is kept beside the migrated one, and killing baude at any point then relaunching ends as an uninterrupted run, with no duplicate rows or worktrees | ✓ VERIFIED | `write_schema3_backup` (persist.rs:1430): `create_new` temp, fsync, then publish only by `hard_link`, else `renamex_np RENAME_EXCL` or `renameat2 RENAME_NOREPLACE`, else `NoAtomicPublish` before the name exists. It never replaces an entry, keeps a usable existing backup, and judges entries with the shared `read_schema3_backup` rule. Crash tests use a real child process and `Child::kill` SIGKILL (migration.rs:2515, 2655): `crash_killed_mid_backup_temp_write_relaunches_unattended`, `crash_killed_between_transitions_and_write_relaunches_to_the_same_result`, `crash_killed_inside_the_write_before_rename_relaunches_to_the_same_result`, `crash_killed_after_rename_before_directory_sync_relaunches_as_current`, and both `crash_killed_after_a_temp_collision_*`. Each asserts against an uninterrupted reference run. In-process stops: `crash_at_every_step_then_relaunch_matches_an_uninterrupted_run` and `crash_after_transitions_with_an_adoption_replays_to_the_same_keys`, which checks equal keys and counters, so there is no duplicate adoption. Also `crash_two_loaders_of_one_workspace_cannot_both_migrate`, `downgrade_and_reupgrade_keeps_the_first_backup`, the 11 `persist::tests::backup_*` tests, and `backup_without_any_atomic_publish_refuses_before_the_name_exists`. |
| 3 | A default row that cannot be transitioned (default branch unresolvable, branch held elsewhere, repository folder missing) stays as it was with the reason shown, and every other row loads and works | ? UNCERTAIN | **Unresolvable and missing:** verified byte-equal by `shape_unresolvable_default_is_left_byte_equal`, `shape_missing_main_folder_is_left_byte_equal`, the 3 `isolation_*` tests with snapshot rollback (migration.rs:322) and `count_every_repository_left_still_saves_schema_4`. **Reason shown:** in the announcement clause `; left <name>: <reason>` (migration.rs:131). TUI `i` modal `migration · left as it was` plus a why line (ui.rs:2266), tested by `migration_shapes_a_left_reason_is_readable_on_its_row` on a rendered 120-column frame. Daemon `GET /rows` `migration` note (manager.rs:6073) and PWA `migrationLine` (removal-controller.js:608), tested by `migration_rows_left_inactive_repository_shows_its_reason_until_a_default_is_published` and the node test `migration_left_repository_shows_its_reason_line`. **Other rows work:** `migration_shapes_left_repositories_are_named_and_the_healthy_one_works`, in both TUI and daemon. **Held:** does NOT stay as it was. Per CONTEXT D-HELD, the row is demoted to Main and the default shows held, tested by `shape_default_held_by_another_workspace_is_demoted_and_left`, yet the announcement counts it as 'left as it was', review IN-01. This is an intentional contract change against the roadmap wording, so it is routed for a human override decision. |
| 4 | Starting the released v2.8.1 binary against migrated state stops with a message naming the state file and its schema version, and leaves the file unchanged | ✓ VERIFIED, static; live run deferred to Phase 26 SC5 | The migrated file carries `schema_version: 4`, asserted raw by every tracer. The released loaders at `git show v2.8.1` and `v2.9.0` persist.rs:416 return `UnsupportedVersion` for any version other than 1 to 3 before any write, Display `unsupported state schema version {version} in {path}`. Both released binaries then set `persistence_blocked` (v2.9.0 app.rs:1761, manager.rs:1166) and refuse saves. The v3 loader's identical refusal shape is pinned by `persist::tests::schema_newer_than_supported_is_refused_unchanged`, which asserts the file byte-equal with no backup and no temp. Released-TUI `D` bypass, the same shape as CR-01: unreachable after a blocked load, because state is empty and every refused v2.9.0 save reverts the in-memory change (v2.9.0 app.rs:2378), so no local row exists to remove. Recorded as Info. |

**Score:** 3/4 truths verified, 0 present but behavior-unverified, 1 uncertain and routed to a human decision.

### Deferred Items

| # | Item | Addressed In | Evidence |
|---|---|---|---|
| 1 | Real released v2.8.1 TUI and daemon run against migrated copies | Phase 26 | SC5 gives the exact isolation and the refusal captures |
| 2 | README and release-notes downgrade instructions naming `.schema3.bak` | Phase 26 | SC3, "where the v2 backup is kept" |
| 3 | First 3.0 launch on the owner's live state | Phase 26 | SC2 |

### Required Artifacts

`gsd-tools verify.artifacts` checked every plan, and all 20 declared artifacts passed: 6/6, 3/3, 1/1, 3/3, 4/4, 2/2 and 1/1.

| Artifact | Expected | Status | Details |
|---|---|---|---|
| `baude-core/src/migration.rs` | One core migration: backup, Phase 24 rule on a clone, one write at 4, read-back | ✓ VERIFIED | 3007 lines, about 600 non-test. Called from app.rs:2100 and manager.rs:1617 |
| `baude-core/src/persist.rs` | Schema 4 constant, schema 3 dispatch, backup writer, exclusive publish, sweeps | ✓ VERIFIED | `SCHEMA_VERSION = 4`, `LAST_V2_SCHEMA_VERSION = 3`, `write_schema3_backup`, `read_schema3_backup`, `save_migrated`, `sweep_migration_leftovers` |
| `baude-core/src/worktree_scan.rs` | Leak scanner treats backups and unmigrated files as reference sources and fails closed on orphans | ✓ VERIFIED | `a_schema3_backup_protects_a_worktree_only_it_names`, `an_orphaned_migration_temp_makes_the_inventory_incomplete` and the rest of `worktree_scan::tests::state::` pass |
| `baude-core/testdata/schema3-golden{,-v2.9.0}.json` | Schema 3 bytes produced by the released tags | ✓ VERIFIED | Provenance from REVIEW-FIX WR-03: produced in detached tag worktrees, and v2.8.1 and v2.9.0 output byte-identical. Not reproduced here |
| `baude/src/app.rs`, `ui.rs`, `main.rs` | TUI migration, status-notice slot, `i` reason, failure block, `shut_down` | ✓ VERIFIED | See key links |
| `bauded/src/manager.rs`, `api.rs` | Daemon migration, seed, one log line, `migration` note, failure block | ✓ VERIFIED | See key links |
| `bauded/web/removal-controller.js`, `sw.js` | PWA reason line and cache bump | ✓ VERIFIED | `migrationLine` escapes `note.reason`. `CACHE = "baude-v12"`, commit 2bd9895, was v11 |
| `scripts/gate.sh` | `GATE_LINUX_TARGET_DIR` forwarded | ✓ VERIFIED | Per 25-01 artifact check |

### Key Link Verification

`gsd-tools verify.key-links` returned 17/17 for plans 01 to 06. Plan 07 declares no links, exit 66. Manual traces:

| From | To | Via | Status | Details |
|---|---|---|---|---|
| `App::restore` | `migrate_default_rows` | `LoadOutcome::NeedsDefaultMigration` arm, before `deferring_saves = true` | ✓ WIRED | app.rs:2093-2148 |
| `Manager::restore_loaded` | `migrate_default_rows` | same arm, before `reconcile_teardown_recoveries` | ✓ WIRED | manager.rs:1607-1667 |
| Migration error | every TUI save | `persistence_blocked` checked first in `save_durable_status` (app.rs:2726) and in `confirm_remove_project` (app.rs:5263, CR-01) | ✓ WIRED | Every other state writer in app.rs goes through `save_durable_status`, except a `#[cfg(test)]` helper at 13537 |
| Migration error | every daemon save | `save_checked` (manager.rs:1851), `begin_removal` (manager.rs:2039), admission and session paths at 3038, 4852 and 4988 | ✓ WIRED | |
| `MigrationReport::message` | TUI status row | `migration_message` → `status_notices` queued after restore (app.rs:5947-5954) | ✓ WIRED | `migration_restore_seeds_the_default_and_announces_after_restore` |
| `MigrationReport::message` | daemon log | `migration_log_line`, `eprintln!("state migration: …")` (manager.rs:914, 1635) | ✓ WIRED | `migration_rows_are_right_on_the_first_request` asserts the exact line |
| `migration_left` | `GET /rows` → PWA | `migration_note_view` → `repository.migration` → `migrationLine` | ✓ WIRED | Cleared by `publish_default` (manager.rs:6095) |
| `migration_left` | TUI `i` modal | `migration_left_reason` (app.rs:5987) → ui.rs:2266 | ✓ WIRED | |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|---|---|---|---|---|
| TUI status notice | announcement text | `report.message()` built from per-repository outcomes of a real gather | Yes | ✓ FLOWING |
| `GET /rows` `migration` | left reason | `report.repositories[*].outcome` → `seed_migrated_defaults` → `migration_left` | Yes | ✓ FLOWING |
| PWA migration line | `repository.migration.reason` | `GET /rows` JSON | Yes | ✓ FLOWING |
| Default rows after restore | default cache | seeded from the report under the fingerprint taken before the gather | Yes | ✓ FLOWING |

### Behavioral Spot-Checks

All commands ran on macOS at HEAD 276bb2d, with exit codes captured directly and never piped.

| Behavior | Command | Result | Status |
|---|---|---|---|
| Every migration, backup, schema, scanner-state, crash, relaunch and downgrade test across the workspace | `cargo nextest run --workspace --no-fail-fast -j 4 -E 'test(migration) \| test(persist::tests::backup_) \| test(persist::tests::schema) \| test(persist::tests::migrated_save_) \| test(persist::tests::current_load_sweeps) \| test(persist::tests::named_reader) \| test(persist::tests::load_current_at_refuses) \| test(worktree_scan::tests::state::) \| test(/crash_\|relaunch_\|downgrade_/)'` | EXIT=0, 126 passed, 0 failed, load average 7.8 | ✓ PASS |
| IN-09 assertion added at HEAD | `cargo nextest run -p baude -E 'test(restore_save_failure_stops_only_the_row_it_names)'` | EXIT=0, 1 passed | ✓ PASS |
| PWA suites, including the migration line | `bash scripts/check-web-suites.sh` | EXIT=0, 99/99 | ✓ PASS |
| Formatting | `cargo fmt --all -- --check` | EXIT=0 | ✓ PASS |
| No nested parentheses in branch commits | `scripts/check-commit-message.sh --range origin/main..HEAD` | EXIT=0 | ✓ PASS |
| HEAD delta since the last full gates | `git diff --stat dcf04f8..276bb2d -- . ':!.planning'` | `baude/src/app.rs`, 4 insertions inside `mod tests` | ✓ test-only |

The full `scripts/gate.sh` and `scripts/gate.sh --linux` were not rerun. REVIEW-FIX iteration 2 records both at dcf04f8 with exit 0 and 1593/1593. The only later code change is the test assertion above, which passes.

### Probe Execution

Step 7c: no `scripts/*/tests/probe-*.sh` exists, and no plan declares a probe. SKIPPED.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|---|---|---|---|---|
| MIGR-01 | 25-01, 02, 04, 05, 07 | First v3 load transitions every drifted default row per PIN-02 and PIN-03 with no user action, saved at a new schema | ✓ SATISFIED | Truth 1 |
| MIGR-02 | 25-01, 03, 04, 05, 06, 07 | Idempotent and crash-safe; v2 file kept as backup | ✓ SATISFIED | Truth 2. Also `relaunch_after_success_writes_nothing`, and both binaries' `migration_relaunch_after_success_does_nothing_again` |
| MIGR-03 | 25-02, 04, 05, 07 | Untransitionable row left as is with reason; every other row loads | ? NEEDS HUMAN | Truth 3: held rows are demoted per D-HELD |
| MIGR-04 | 25-01, 07 | Older binary refuses v3 state with a clear message | ✓ SATISFIED, static | Truth 4. Live run is Phase 26 SC5 |

No orphaned requirements: REQUIREMENTS.md maps only MIGR-01 to 04 to Phase 25, and every plan claims at least one of them.

### Decision Coverage

`check.decision-coverage-verify`, exit 0: skipped, "No trackable decisions in CONTEXT.md". The decision bullets are not in the tracked format. A manual check found every CONTEXT decision in code:
- D-BACKUP, never overwrite: `write_schema3_backup`.
- D-SCHEMA, schema 4 even when every repository is left: `count_every_repository_left_still_saves_schema_4`.
- D-ANNOUNCE, D-ZERO and D-LEFT: `MigrationReport::message`, four forms.
- D-HELD: `classify`.
- D-KEEP-FIRST: `downgrade_and_reupgrade_keeps_the_first_backup`.
- D-NOCREATE: porcelain unchanged in the tracers.
- D-RESOLUTION, offline: `gather_default_facts` only.
- D-SHARED: one core function, plus `migration_own_file_*` in both binaries.
- D-OLDBIN: Truth 4.

### Test Quality Audit

| Test File | Linked Req | Active | Skipped | Circular | Assertion Level | Verdict |
|---|---|---|---|---|---|---|
| `baude-core/src/migration.rs` tests | MIGR-01, 02, 03 | 33 | 0 | No. Crash tests compare against an uninterrupted run, which is the property under test | Behavioral: raw bytes, porcelain, refs, keys | PASS |
| `baude-core/src/persist.rs` tests | MIGR-02, 04 | 25 in the filter | 0 | Goldens come from released tags, VALID provenance per REVIEW-FIX | Value and byte-level | PASS |
| `baude-core/src/worktree_scan.rs` `tests::state::` | MIGR-02 | all in module | 0 | No | Behavioral | PASS |
| `baude/src/app.rs` `migration_*` | MIGR-01 to 03 | 20 | 0 | No | Rendered frames, raw file schema, refused keys | PASS |
| `bauded/src/api.rs` `migration_api::` | MIGR-01 to 03 | 11 | 0 | No | HTTP JSON, log line, raw schema | PASS |
| `bauded/web/tests/removal-controller.test.js` | MIGR-03 | 99 suite-wide | 0 | No | Rendered HTML, escaping | PASS |

No `#[ignore]` or skip was added in this phase. The golden capture test existed only in the scratch tag worktrees. Disabled tests on requirements: 0. Circular patterns: 0. Insufficient assertions: 0.

Fixture caveat, recorded as Info: every migration fixture's schema 3 file is written through v3's types by `testing::write_schema3_state` after `drift_like_v2`, not by a v2 binary. The goldens pin that those types serialize byte-identically to v2.8.1 and v2.9.0 output for a realistic state, which bounds the risk. A live-state run is still listed under human verification.

### Anti-Patterns Found

Scanned the added lines of every file in `git diff 2c4a1bd..HEAD`, excluding `.planning`.

| File | Line | Pattern | Severity | Impact |
|---|---|---|---|---|
| none | | TBD, FIXME, XXX, TODO, HACK, `todo!`, `unimplemented!` | | 0 matches in added lines |
| `baude-core/src/migration.rs` | 131, `message()` | `moved 1 default row to their default branch` | ℹ️ Info | Singular count with plural "their". Cosmetic |
| `baude-core/src/migration.rs` | 358, `classify` | Held and Removed counted as `left … as it was` though demoted, review IN-01 | ⚠️ Warning | Announcement misstates what happened to a held row. Part of the SC3 human decision |
| released v2.8.1 and v2.9.0 `baude/src/app.rs` | `confirm_remove_project` | `D` writes past `persistence_blocked`, the pre-v3 shape of CR-01 | ℹ️ Info | Unreachable after a blocked load, because no local row exists and refused saves revert. Cannot be fixed in released binaries. Worth one line in the Phase 26 SC5 run |

### Human Verification Required

#### 1. Held-default deviation from SC3 and MIGR-03
**Test:** Decide whether CONTEXT D-HELD, which demotes a drifted default whose branch is held elsewhere, supersedes roadmap SC3's "stays as it was", and whether the "left … as it was" wording for held and removed rows, IN-01, is acceptable.
**Expected:** Accept, by adding the override below, or reopen.
**Why human:** A contract change made in discussion after the roadmap. Only the owner can rule.

**This looks intentional.** To accept it, add this to the frontmatter and re-run verification:

```yaml
overrides:
  - must_have: "A default row that cannot be transitioned (default branch unresolvable, branch held elsewhere, repository folder missing) stays as it was with the reason shown, and every other row loads and works"
    reason: "CONTEXT D-HELD, 2026-12-03: a held default follows the Phase 24 rule, so the row is demoted and the default line shows held with its reason; unresolvable and missing repositories stay byte-equal"
    accepted_by: "{owner}"
    accepted_at: "{ISO timestamp}"
```

#### 2. Live 3.0 run against copied real schema 3 state
**Test:** Use a scratch `XDG_CONFIG_HOME/baude/` holding copies of real `state-<ws>.json` and `daemon-state-<ws>.json`, with `BAUDE_WORKSPACE=<ws>`. Start the 3.0 TUI, attached to no daemon, then bauded.
**Expected:** One TUI status notice with counts, the backup path and the left clauses. Drifted defaults are on their default branch or show not-created or held. `i` on a left repository shows its reason. bauded prints one `state migration: …` line. Both files are raw schema 4, each `.schema3.bak` is byte-equal to its pre-run copy, and no `.tmp-` entry is left.
**Why human:** The fixtures are synthesized through v3 types. Only real accumulated state proves the shapes match.

#### 3. PWA on a phone
**Test:** Reload an installed PWA from a pre-v12 build against a 3.0 daemon whose migration left a repository.
**Expected:** Cache `baude-v12` activates and the old cache is deleted. The `migration · left as it was` line and its reason appear under the repository heading.
**Why human:** Service-worker update and mobile rendering cannot be observed from node:test.

#### 4. Downgrade to v2.9.0 through the backup
**Test:** Copy each `.schema3.bak` over its state file and start released v2.9.0.
**Expected:** v2.9.0 loads with no persistence-blocked message and restores the pre-upgrade sessions. A later 3.0 start re-migrates and keeps the first backup.
**Why human:** No test runs a released binary.

#### 5. Released binaries refuse migrated state
**Test:** Run the Phase 26 SC5 procedure against v2.8.1, and v2.9.0 if wanted.
**Expected:** `unsupported state schema version 4 in <path>`, no session restored, saves refused, copies byte-equal.
**Why human:** Static tag-source evidence only. This is formally Phase 26 SC5.

#### 6. Review-fix design choices
**Test:** Confirm WR-04, where a successful Phase A write clears a degraded migration's dirt, and CR-01, a TUI-only guard with no core unmigrated-path backstop.
**Expected:** Accept, or file a follow-up.
**Why human:** The fixer flagged both for the owner.

### Gaps Summary

There are no blocking gaps. The migration is real, wired at both binaries' first load ahead of every save-capable path, and proven against real clones. Crash safety is proven by real SIGKILLed child processes at six parks. The backup is published only whole and refused where no exclusive publish exists. A failed migration blocks every TUI and daemon save, including both removal paths. The announcement and the left reasons reach the TUI status row, the `i` modal, the daemon log, `GET /rows` and the PWA, with cache baude-v12.

One success criterion, SC3 and MIGR-03, is held for a human decision. The implementation demotes a held default by a ratified CONTEXT decision instead of leaving it as it was, as the roadmap words it. Its announcement still calls it "left as it was". Running the released binary, the downgrade docs and the live-state run belong to Phase 26 criteria 5, 3 and 2.

---

_Verified: 2026-12-07T07:42:16Z_
_Verifier: Claude (gsd-verifier)_
