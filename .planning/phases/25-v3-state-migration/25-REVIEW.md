---
phase: 25-v3-state-migration
reviewed: 2026-12-07T07:30:00Z
iteration: 2
depth: standard
files_reviewed: 4
files_reviewed_list:
  - baude/src/app.rs
  - baude/src/main.rs
  - baude-core/src/persist.rs
  - baude-core/testdata/schema3-golden-v2.9.0.json
findings:
  critical: 0
  warning: 1
  info: 3
  total: 4
  necessity: 0
status: issues_found
---

# Phase 25: Code Review Report, iteration 2

**Reviewed:** 2026-12-07T07:30:00Z
**Depth:** standard, with call-path tracing into `bauded/src/manager.rs`, `baude-core/src/persist.rs` and `baude-core/src/worktree_scan.rs`
**Files Reviewed:** 4
**Status:** issues_found

## Summary

Scope is `git diff 5fbd86b..06ae079 -- . ':!.planning'`, the four fix commits 75d5afb, e0f9afd, d2f7ff6 and 06ae079. The iteration-1 findings were read from this file at 5fbd86b, and the fixer's open decisions from `25-REVIEW-FIX.md`. Repo rules from `CLAUDE.md` were applied: fixture realism, and unpiped exit codes for every test run.

All four iteration-1 findings are fixed in the code. Each fix was confirmed by tracing the code paths, not by reading the fix report. Targeted tests were run with `cargo nextest run --workspace -E 'test(/migration_failure_refuses_d_removal_and_leaves_schema_3|migration_failure_after_replacement_is_a_degraded_success|migration_failure_degraded_with_a_reopened_row_draws_the_failure|migration_first_draw_failure_saves_nothing_on_exit|schema3_golden_bytes_are_what_v2_|restore_save_failure_kills_paused_children/)'`. The exit code was 0, with 7 of 7 passed. No regression was found in the fixes themselves.

One Warning remains. It is the fixer's open decision 2, which is pre-existing and was not introduced by these commits. The Info items cover the missing persistence backstop (open decision 1), the WR-01 text sharing the single restore-error slot, and golden coverage that is still partial.

### Iteration-1 findings: status

| ID | Status | Evidence |
|----|--------|----------|
| CR-01 | **Fixed** | See the enumeration below. Both direct state writers in the TUI now refuse while persistence is blocked. |
| WR-01 | **Fixed** | `app.rs:2104-2114`. `report.degraded` goes through `note_restore_error` with `source.state_path()`, which is the primary path the migration wrote, including for a legacy-source load. `queue_restore_notices` at `app.rs:5938-5951` pushes `restore_error` ahead of `migration_message`. Both tests now drive the loop without calling `app.save()` by hand. One residual is IN-07: the text shares the single restore-error slot. |
| WR-02 | **Fixed** | `main.rs:811-813`. `await_restore()` runs as the first statement of `step_with`, before any fallible call, and `run` calls nothing fallible before `step`. `save_durable_status` refuses while `awaiting_restore` is set (`app.rs:2725-2729`). `restore()` clears the flag only after a load arm has installed state (`app.rs:2175`). The `Err` arms return earlier with `persistence_blocked` set, which is checked first. `shut_down` keeps the original order: save first, then `kill_all`. |
| WR-03 | **Fixed** | Every shape the finding asked for is in `schema3_realistic_golden_state`: protected rows with causes, `RepositoryHealth::Unavailable`, `archived_by_user`, `resume_id`, `shell_open: true`, `ever_launched: true`, and owned runtimes. The test names v2.9.0, and `git log -1 v2.9.0` is b0d65d9, which matches the report. `git diff v2.9.0 06ae079 -- baude-core/src/repository.rs` is empty. The golden is deterministic: every value is a fixed literal, keys come from the state's own counters, and `repository.rs` uses `HashMap`/`HashSet` only in validation locals, never in serialized fields. One residual is IN-08: some variants are still not covered. |

### CR-01: every TUI path to a state write, traced

Two code sites in non-test code write the state file. Grepping `persist::` in `baude/src/*.rs` outside the test module finds only these two:

1. `save_durable_status` (`app.rs:2717-2805`) refuses first on `persistence_blocked` (`app.rs:2718`). Everything else that saves reaches the file through this function:
   - `App::save`, including the folder-context flush. That flush writes the breadcrumbs file, not the state file.
   - The exit save in `shut_down`.
   - `AppLifecycleEffects::persist_lifecycle`, used by `w`, `x`, `X`, close and branch (`app.rs:1277`).
   - Activation and teardown recovery, `persist_standalone_change` and `reopen_checkout`.
   - Daemon-less admission and clone completion (`app.rs:10309`, `10697`, `10715`).
   - Default-row refresh and transitions (`app.rs:8545`, `8919`).
   - The auto-archive save in `tick` (`app.rs:6261`).
   - The Phase A final write and its isolated retry (`app.rs:2277`, `2292`).
   - `save_removal_revocation`.
2. The save closure in `confirm_remove_project` (`app.rs:5302-5317`). Its caller now refuses on `persistence_blocked` at `app.rs:5253-5262`, before the reservation, the transition and the preview. The only opener for a local `Modal::ConfirmRemove` is `open_remove_project_modal` (`app.rs:4851`). It refuses at `app.rs:4829-4832`. The other opener, `install_remote_confirmation` (`app.rs:5029`), only builds `RemovalOrigin::Remote`, which goes to the daemon.

Restore saves cannot run while blocked either. Both arms that set `persistence_blocked` (`app.rs:2145`, `2168`) `return` before Phase A, so no recovery, reopen, admission or `finish_restore_phase_a` runs. `persistence_blocked` is set nowhere else. The only production caller of `restore()` is `step_with` (`main.rs:840`), and it runs synchronously before the first event is drained. A modal therefore cannot be opened before the block is set.

## Narrative Findings (AI reviewer)

## Warnings

### WR-04: A failed Phase A write can leave `persistence_dirty` false, so "state unsaved" is never shown and the dirty gates stay open (open decision 2)

**File:** `baude/src/app.rs:2274-2332`, `baude/src/app.rs:3569-3576`, `baude/src/app.rs:2836-2846`, `baude/src/app.rs:10583-10585`, `baude/src/ui.rs:1655`, `baude/src/app.rs:7022`
**Issue:** This is pre-existing and was not introduced by the fix commits. The concrete consequence was confirmed by tracing:

1. While `deferring_saves` is set, `save_durable_status` returns `Ok(())` without writing (`app.rs:2730-2735`).
2. Every Phase A caller treats that `Ok` as a landed write and sets `persistence_dirty = false`. Examples are `reopen_checkout`, the recovery reconcilers at `app.rs:3569-3576` and `persist_standalone_change` at `app.rs:2836-2846`.
3. If the one real write in `finish_restore_phase_a` then fails, and the failure names no row (an atomic write error such as `ENOSPC`, or any `replacement_committed()` error, because `isolate_refused_restore_row` returns `None` for those), the all-stop branch kills the gated children and notes the error. It sets only the redraw flag `self.dirty = true`, never `persistence_dirty`.
4. The one place that does raise dirt is `revert_deferred_defaults` (`app.rs:10583-10585`), and it only does so when a default transition had to be kept. That is why `default_row_restore_failed_write_keeps_*` see `dirty == true`. The generic case of reopened rows plus a failed write ends with `persistence_dirty == false`, and `restore_save_failure_kills_paused_children_and_records_no_unpaused_child` does not assert on it.

What the user then sees and can do:
- The status bar does not show "⚠ state unsaved" (`ui.rs:1655`), even though memory holds the reopened rows' lifecycle and the runtimes of children that were just killed, and disk does not.
- The gate at `app.rs:7022` (Branch, Close, Remove, RefreshDefault) does not refuse. Neither do `open_pending_default` (`app.rs:10239`), `begin_online_add` (`app.rs:7634`) or the close check at `app.rs:5777`. All of these exist to refuse lifecycle work while disk lags memory.
- With a degraded migration, the dirt that WR-01 relies on is cleared the same way by the Phase A deferral, before the write that would justify clearing it.

Each later action's own save still rolls back on failure, so this is not data loss. It is a wrong persistence status that disables the guards designed for exactly this state.
**Fix:** Make the Phase A outcome authoritative for dirt instead of the deferred `Ok`:
```rust
// finish_restore_phase_a
if self.deferred_save_pending.replace(false) {
    match self.save_durable_status() {
        Ok(()) => self.persistence_dirty = false,
        Err(error) => {
            self.persistence_dirty = true; // before isolation; the retry clears it on Ok
            // ... existing isolation / all-stop handling ...
            // in the isolated arm, after a successful retry:
            // self.persistence_dirty = false;
        }
    }
}
```
Do not clear dirt on a deferred `Ok`, so that a degraded migration's dirt survives until the write lands. Add an assertion that `persistence_dirty` is true to `restore_save_failure_kills_paused_children_and_records_no_unpaused_child`, and add a degraded-migration variant whose Phase A write fails.

## Info

### IN-06: No persistence-layer backstop; the schema 4 refusal lives in three call-site checks, and the removal closure ignores `awaiting_restore` (open decisions 1 and 3)

**File:** `baude/src/app.rs:2717-2729`, `baude/src/app.rs:4829-4832`, `baude/src/app.rs:5253-5262`, `baude/src/app.rs:5302-5317`, `baude/src/app.rs:1503`
**Issue:** No current caller reaches a schema 4 write over a file that still needs migration. The evidence:
- **TUI:** the CR-01 enumeration above. The `confirm_remove_project` closure checks `persistence_blocked` but not `awaiting_restore`. That is unreachable today, because `App::new` sets `dirty: true`, so the first step always draws and runs `restore()` before any event is drained.
- **Daemon:** `Manager::restore` runs synchronously in `bauded/src/main.rs:277`, before the poll threads and the listener exist. `persistence_blocked` is set only in `restore_loaded`'s two error arms (`manager.rs:1653`, `1671`). `save_checked` refuses on it, and `begin_removal` refuses before any `commit_removal` closure (`manager.rs:2316-2341`) can run.
- **Scanner:** `worktree_scan` reads through `load_named_at` and `read_schema3_backup` only, and writes no state.
- **Core:** the only schema 4 writes are `save_migrated` (`persist.rs:977`, inside the migration) and `save_current_at_status` callers. `save_converted_schema3` writes schema 3 only.

The guard is still convention, not structure. There are three hand-placed `persistence_blocked` checks, and `awaiting_restore` defaults to false in `App::new` and is armed only by the main loop. A future direct-write closure, or a new entry point that skips `step_with`, repeats CR-01 or WR-02 with no test failing. This is Info because no current path exists.
**Fix:** Pick one of these:
- Add the core backstop iteration 1 proposed: record `NeedsDefaultMigration` paths beside `HELD_STATE_LOCKS`, and refuse `atomic_save_current` with infix `""` at `SCHEMA_VERSION` for them until `save_migrated` commits.
- At minimum, route the removal closure's refusal through one `App::persistence_refusal() -> Option<SaveError>` helper that checks both `persistence_blocked` and `awaiting_restore`, and have `save_durable_status`, `open_remove_project_modal` and `confirm_remove_project` all call it.

### IN-07: The WR-01 degraded text uses the single `restore_error` slot, so a later Phase A note erases it

**File:** `baude/src/app.rs:2104-2114`, `baude/src/app.rs:5928-5931`
**Issue:** This updates iteration-1 IN-02, because the WR-01 fix now depends on that slot. `note_restore_error` overwrites `restore_error`.

One concrete sequence:
1. A degraded migration, where the directory fsync fails.
2. No Phase A path saves, because no row is active.
3. A later note, for example `restore primary: …`, a corrupt-breadcrumbs `take_load_note`, or `standalone recovery: …`.

The result is that `persistence_dirty` stays true and "⚠ state unsaved" is shown. Lifecycle actions are refused with "Repair the named state file…", and the state file named by the WR-01 text is never drawn, which is the original WR-01 symptom on a narrower path. It needs two independent failures in one restore, so this is Info.
**Fix:** Apply iteration-1 IN-02's fix: make `restore_error` a `Vec<String>` and queue every entry ahead of the announcement. Alternatively, keep the degraded text in a dedicated field that `queue_restore_notices` always pushes first.

### IN-08: The realistic golden still leaves several persisted variants unpinned

**File:** `baude-core/src/persist.rs:3813-4077`, `baude-core/testdata/schema3-golden-v2.9.0.json`
**Issue:** WR-03 is fixed as specified. Some variants still never appear in either golden:
- `CheckoutLifecycle::{Active, Activating, Launching, Stopping, RemovalCommitted}`
- `StandaloneLifecycle::{Active, Launching, Stopping, ProtectedTeardown, Io}`
- The struct variants `UnavailableCause::{PendingActivation, ActivationRecovery, RemovalTombstone, PathChanged, IdentityChanged, Detached, NotRepository, LockedOrPrunable}`

`Active` and the activation and removal tombstones are written by v2.9.0 during normal use and crash recovery, so a downgrade copies them back. A serde change to any of them still passes both golden tests. This is Info because `repository.rs` is byte-identical to v2.9.0 today, so nothing is broken now.
**Fix:** Add one row per missing variant to `schema3_realistic_golden_state`, valid under both validators. Regenerate from the v2.9.0 tag with the same scratch-worktree method. Alternatively, add a third golden that pins only enum encodings, with one serialized value per variant, without needing a state that validates.

---

_Reviewed: 2026-12-07T07:30:00Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
_Iteration: 2_
