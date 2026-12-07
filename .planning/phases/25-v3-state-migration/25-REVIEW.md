---
phase: 25-v3-state-migration
reviewed: 2026-12-07T05:49:57Z
depth: standard
files_reviewed: 16
files_reviewed_list:
  - baude-core/src/lib.rs
  - baude-core/src/migration.rs
  - baude-core/src/persist.rs
  - baude-core/src/testing.rs
  - baude-core/src/worktree_scan.rs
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
findings:
  critical: 1
  warning: 3
  info: 5
  total: 9
  necessity: 1
status: issues_found
---

# Phase 25: Code Review Report

**Reviewed:** 2026-12-07T05:49:57Z
**Depth:** standard, with cross-file tracing between baude-core, the TUI and the daemon
**Files Reviewed:** 16
**Status:** issues_found

## Summary

Scope is `9dca657..HEAD` with `.planning/` excluded: 16 files. Locked decisions came from `25-CONTEXT.md`. `./CLAUDE.md` was applied too, mainly its fixture-realism rule.

The core is sound. Backup publication only ever makes the backup name appear whole: a `create_new` temp is synced, then published with `hard_link` or with `renamex_np`/`renameat2` using the no-replace flag, then the directory is fsynced. The schema 4 write goes through the atomic writer in its own `schema4.` temp namespace and is read back afterwards. Leftovers are swept only by `write_schema3_backup`, `save_migrated` and the schema 4 arm of `load_for_workspace_strict_at`, and each runs under the workspace lock. Per-repository rollback is correct: `apply_default_transition` and `record_reverified_rows` each work on a clone and pass `validate_for_save`, and `validate_for_save` is exactly `validate()` plus `validate_lifecycle_views()`, so the final save cannot refuse a state that every stage accepted. The scanner reads backups through `read_schema3_backup`, which takes no lock and writes nothing. A backup that was listed and then disappeared counts as uncertainty, and hidden temps fall into the Ambiguous class. In the PWA, `migrationLine` passes the reason through `escapeHtml`, which escapes `& < > " '`, and the test covers a hostile reason. On the daemon side, every path that can save is gated on `persistence_blocked`: `save_checked`, `begin_removal`, `admit`, `reopen_checkout`, `restart` and `poll_default_rows`.

The blocker is in the TUI. This phase is the first to leave populated rows in memory while persistence is blocked, and the `D` remove-project path never checks the block. After a failed migration, its direct save closure stamps schema 4 over the unmigrated file. Without a backup, the only way back to v2 is gone. Two warnings are new failure paths into the same "schema 4 without migration or announcement" outcome or into a silent degraded state. The third is a golden fixture that models a friendlier world than real v2 files.

Pre-existing versus phase-added is stated on each finding.

## Narrative Findings (AI reviewer)

## Critical Issues

### CR-01: TUI `D` removal writes schema 4 over an unmigrated file while persistence is blocked

**File:** `baude/src/app.rs:2101-2124`, `baude/src/app.rs:6978-6990`, `baude/src/app.rs:7001`, `baude/src/app.rs:5257-5273`, and `baude-core/src/removal.rs:1278-1281`
**Issue:** When the migration fails, the new error arm sets `self.repository_state = source.file().state.clone()` and `persistence_blocked = true`, then returns. The only place that honours the block is `save_durable_status` at `app.rs:2695`. The sidebar gate at `app.rs:6978` refuses `Branch | Close | RetryReopen | Remove | RefreshDefault` while blocked, but it does not refuse `SidebarAction::RemoveProject`, which is the `D` key. That key calls `open_remove_project_modal` at `app.rs:7001` with no check. Confirming with `y` or Enter runs `confirm_remove_project`. That function's save closure calls `persist::save_for_workspace_status` directly, which bypasses `persistence_blocked`, and `removal::persist_stage` stamps `schema_version: SCHEMA_VERSION`, which is 4.

Failure scenario: the backup cannot be secured, for example `BackupErrorKind::Unusable` because a stray file sits at the backup name, or an I/O error. The TUI reports "persistence is blocked ... still at schema 3 and the next start retries". The user presses `D` on any repository row and confirms. For a `RemovalTarget::Repository` no default transition runs first, and for a checkout whose transition changes nothing no blocked save is attempted either. The closure then atomically replaces `state-<ws>.json` with schema 4 bytes holding every other repository's drifted `PrimaryDefault` rows. Results:
- No `.schema3.bak` exists, so the v2 downgrade path is gone. That violates D-BACKUP, the one-way decision.
- The next start loads `Current`, so the migration never runs and no announcement is ever made. That violates D-ANNOUNCE.
- v2.x now refuses the file.

The same applies after `Save` and `Unconfirmed` failures, though a backup exists in those cases. This is phase-added. Before this phase the load-error arm returned with `RepositoryState::default()`, so no row could be removed while blocked. The daemon is not affected because `begin_removal` checks the block at `manager.rs:2039`. No test covers `D` after a migration failure.
**Fix:** Refuse at both the gate and the closure, and add a core backstop so no future closure can repeat this:
```rust
// app.rs sidebar gate: include RemoveProject
| SidebarAction::Remove
| SidebarAction::RemoveProject
| SidebarAction::RefreshDefault

// app.rs confirm_remove_project, first lines
if self.persistence_blocked {
    return Err(RemoveProjectError::Persistence(
        self.persistence_block_reason.clone().unwrap_or_default(),
    ));
}
```
Backstop in `persist`: when `load_for_workspace_strict_at` returns `NeedsDefaultMigration` for a path, record that path in a process-wide "unmigrated" set kept beside `HELD_STATE_LOCKS`. `atomic_save_current` with `temp_infix == ""` then refuses `schema_version == SCHEMA_VERSION` for that path with `SaveError::before_replacement`, and `save_migrated` clears the entry once its write commits. Add a TUI test: inject a `BackupFault::Write` migration failure, press `D` on a repository, confirm, and assert that `raw_schema_version` is still 3 and the file bytes are unchanged.

## Warnings

### WR-01: A degraded TUI migration drops its error and leaves actions refused with no reason

**File:** `baude/src/app.rs:2091-2093`
**Issue:** On `Ok(report)` with `report.degraded == Some(text)`, which means the rename committed and the directory fsync failed, the TUI sets `persistence_dirty = true` and throws `text` away. Nothing stores it, nothing shows it, and the announcement reads as a clean success. While dirty, every lifecycle action is refused with `PERSISTENCE_ACTION_REFUSAL`: "Repair the named state file, save, then retry". No file is named and no cause is given. `finish_restore_phase_a` never clears `persistence_dirty` either, even when its deferred write succeeds, because only `App::save()` at `app.rs:2684` does. The daemon handles the same case correctly by storing `persistence_error = Some(degraded.clone())` at `manager.rs:1628-1631`. The TUI test `migration_failure_after_replacement_is_a_degraded_success` at `app.rs:25463` passes only because it calls `app.save()` by hand, which a real user never does. That fixture models a friendlier world.
**Fix:** Route the text through the restore-error channel so it is drawn before the announcement, and clear dirty when Phase A's write lands:
```rust
if let Some(degraded) = &report.degraded {
    self.persistence_dirty = true;
    self.note_restore_error(format!(
        "state migration wrote {} but could not confirm it is durable: {degraded}",
        source.state_path().display()
    ));
}
```
In `finish_restore_phase_a`, set `self.persistence_dirty = false` after a successful `save_durable_status()`. Change the test so it drives the loop without `app.save()` and asserts that the degraded text is drawn.

### WR-02: The exit-path `app.save()` can stamp an empty schema 4 file before `restore()` ever ran

**File:** `baude/src/main.rs:619-621` and `baude/src/main.rs:810`
**Issue:** `restore()` runs only after the first `terminal.draw(...)?` in `step_with` succeeds. If that draw fails, for example when the tty is already gone on an ssh drop during startup, `run` returns `Err`. `main` then calls `app.save()` unconditionally. `persistence_blocked` is false and `repository_state` is still `RepositoryState::default()`, so `save_durable_status` writes `StateFile::new(empty)` at schema 4 over the user's schema 3 file. The root cause is pre-existing: before this phase the same path wrote an empty schema 3 file, which already lost data. The phase adds a worse consequence. The file is now stamped schema 4 with no migration, no backup and no announcement, so v2.x refuses it and there is nothing to copy back. This is a "save at schema 4 before the migration commits" path.
**Fix:** Refuse every save until `restore()` has installed loaded state. Add a `state_loaded: bool` field that `restore()` sets on its `Missing`, `Current` and successful-migration arms, check it first in `save_durable_status`, and skip the exit save in `main` when it is false:
```rust
if !self.state_loaded {
    return Err(persist::SaveError::before_replacement(anyhow::anyhow!(
        "state was never loaded; nothing to save"
    )));
}
```

### WR-03: The schema 3 golden pins only a friendly state, and it names v2.8.1 rather than the latest v2 release

**File:** `baude-core/src/persist.rs:3661-3782` and `baude-core/testdata/schema3-golden.json`
**Issue:** `schema3_golden_bytes_are_what_v2_8_1_wrote` is the only guard that the schema 3 bytes v3 writes are bytes v2 reads under `deny_unknown_fields`. v3 writes schema 3 in two places: the v1, v2 and legacy conversion in `save_converted_schema3`, and the backup that a downgrade copies back. The golden state has every row `CheckoutLifecycle::Inactive`, `RepositoryHealth::Available`, `archived: false`, `resume_id: None`, `ever_launched: false`, and no protected, unavailable, running, teardown or activation shapes. Real v2 files carry those shapes: the 2026-11-29 audit's live state had running sessions and resume ids. A future serde change to any variant the golden leaves out passes this test and breaks downgrade. The golden was also captured from v2.8.1, while the latest v2 tag is v2.9.0, which is what users will downgrade to. `repository.rs` and the persisted parts of `persist.rs` are byte-identical between v2.8.1, v2.9.0 and HEAD (verified with `git diff v2.9.0 HEAD -- baude-core/src/repository.rs`, which is empty), so today's bytes match. The test still pins the wrong reference and too little of the format.
**Fix:** Extend `schema3_golden_state` with at least one row of each of these: a protected lifecycle with an `UnavailableCause`, `RepositoryHealth::Unavailable`, an archived row with `archived_by_user`, a `resume_id`, `shell_open: true`, and a standalone with `ever_launched: true`. Regenerate the golden from the `v2.9.0` tag with the same scratch-worktree method, and rename the test and docs to name v2.9.0. Keep the v2.8.1 capture as a second golden if the oldest supported downgrade target matters.

## Info

### IN-01: Held and Removed repositories are announced as "left as it was" though their row was demoted

**File:** `baude-core/src/migration.rs:372-375`, `baude-core/src/migration.rs:137-141`, `baude/src/ui.rs:2266`, and `bauded/web/removal-controller.js:613`
**Issue:** `classify` returns `Left` for a demoted `Held` or `Removed` default, and the snapshot is not restored. The saved row has changed from `PrimaryDefault` to `Main` or `ManagedBranch`. The announcement still says "left 1 as it was", and the TUI `i` modal says "migration · left as it was". This follows plan 25-02, which counts held as left. The wording is still factually wrong, and it conflicts with CONTEXT D-HELD: "stops being the default".
**Fix:** For demoted Held or Removed outcomes, use a distinct clause such as `"; {name}: no longer the default, {reason}"`, and in the `i` modal say "default moved off" instead of "left as it was". Phase 26 release notes should match whichever wording is chosen.

### IN-02: `restore_error` keeps only the latest error, so earlier restore errors are never drawn

**File:** `baude/src/app.rs:5884-5887` and `baude/src/app.rs:5893-5906`
**Issue:** All `note_restore_error` calls in Phase A run synchronously inside one `restore()` step, and each one overwrites both `restore_error` and `message`. Only the last one reaches a frame. For example, an `activation recovery:` error followed by a corrupt-breadcrumbs `take_load_note` leaves only the breadcrumbs note to be queued. `queue_restore_notices` also sets `self.message = None`, which drops any non-progress message written during Phase B. The single-slot loss is pre-existing. The new field's documentation promises more than it delivers.
**Fix:** Make `restore_error` a `Vec<String>` and push each error as a separate notice, or join them with `; `.

### IN-03: The TUI and the daemon disagree on which left repositories get a migration note, and notes outlive removed repositories

**File:** `baude/src/app.rs:10484-10491`, `bauded/src/manager.rs:6053-6059`, `baude/src/app.rs:1637`, and `bauded/src/manager.rs:5592`, `bauded/src/manager.rs:5656`
**Issue:** The TUI records every `Left` outcome in `migration_left`, including Held and Unresolved, whose default line already shows the reason, so the `i` modal shows it twice. The daemon records only `Left { row: None }`. Neither binary removes the entry when `forget_default_row` or refuse-default drops a repository that is no longer in state. That is harmless today because views iterate live repositories, but it is stale state.
**Fix:** Pick one rule in both binaries, preferably the daemon's `row: None` rule, and call `migration_left.remove(&repository)` wherever `default_rows.remove(&repository)` runs.

### IN-04: `MigrationReport::message` claims "the text has no parentheses", but it embeds user-controlled text

**File:** `baude-core/src/migration.rs:113-116` and `baude-core/src/migration.rs:136-141`
**Issue:** The message includes the backup path, each repository's folder name, and `IdentityChanged` reasons that hold four absolute paths. Any of these can contain parentheses. Two repositories with the same folder name in different parents also produce identical, ambiguous `left <name>:` clauses.
**Fix:** Drop or soften the claim in the doc comment. Disambiguate duplicate names, for example by appending the parent folder when two names collide.

### IN-05: Already-defended-elsewhere — the snapshot restore after a refused apply undoes nothing

**File:** `baude-core/src/migration.rs:334-339`
**Category:** necessity
**Issue:** `apply_default_transition` at `default_row.rs:834-950` works on `state.clone()` and runs `*state = next` only after `validate_for_save` passes. On `Err` the caller's state is untouched. The module's own doc at `migration.rs:485-488` says "a refused apply leaves nothing for the snapshot to undo". The `*next = snapshot` in that arm is therefore a no-op. The snapshot itself is still required for the record-refusal arm.
**Fix:** Drop the assignment in the apply `Err` arm, or keep it with a comment marking it as belt-and-braces, so a reader does not infer that apply can partially mutate.

---

_Reviewed: 2026-12-07T05:49:57Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
