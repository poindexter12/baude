---
phase: 25-v3-state-migration
reviewed: 2026-12-07T07:35:14Z
iteration: 3
depth: standard
files_reviewed: 1
files_reviewed_list:
  - baude/src/app.rs
findings:
  critical: 0
  warning: 0
  info: 1
  total: 1
  necessity: 0
status: issues_found
---

# Phase 25: Code Review Report, iteration 3

**Reviewed:** 2026-12-07T07:35:14Z
**Depth:** standard, with call-path tracing into `baude-core/src/persist.rs` (`atomic_save_current`, `save_migrated`, `Schema3Source`), `baude-core/src/migration.rs` (`migrate`) and `bauded/src/manager.rs` (the daemon's equivalent dirt rule)
**Files Reviewed:** 1
**Status:** issues_found (Info only)

## Summary

The scope is fix commit dcf04f8 (`git diff 9576c37..dcf04f8 -- . ':!.planning'`). It changes one file, `baude/src/app.rs`. The change is about 8 lines in `finish_restore_phase_a`, plus one strengthened assertion and two new loop-driven tests. The iteration-2 finding came from this file at 9576c37. The fixer's open decision came from the iteration 2 section of `25-REVIEW-FIX.md` at 8dede58. Repo rules from `CLAUDE.md` were applied: fixture realism, and exit codes captured without piping.

WR-04 is fixed. Every restore exit path was traced and is listed below. The fixer's rule, that a successful Phase A write clears a degraded migration's dirt, is safe. The later write fsyncs both the file and its directory before it returns `Ok`, so the unconfirmed state really is superseded. No regression was found.

Targeted tests were run at HEAD 8dede58 with `cargo nextest run -p baude -E 'test(/restore_save_failure|migration_failure_degraded|migration_degraded_dirt|migration_failure_after_replacement|refused_row|restore_single_durable_save|default_row_restore_failed_write/)'`. The exit code, captured directly, was 0, with 11 of 11 passed. The log is at `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/iter3-tests.log`.

One Info item: the new clear on the isolated-retry success arm is not pinned by any test.

### Iteration-2 finding: status

| ID | Status | Evidence |
|----|--------|----------|
| WR-04 | **Fixed** | `app.rs:2281-2282` sets `persistence_dirty = saved.is_err()` from the one real write. `app.rs:2298-2302` clears it again only when the isolated retry writes. The enumeration below covers every exit path. |

### WR-04: every restore exit path, traced

The facts the enumeration rests on:

- **Phase A saves cannot fail.** Phase A is the stretch from `deferring_saves = true` (`app.rs:2177`) to `finish_restore_phase_a`. `save_durable_status` (`app.rs:2725-2743`) checks `persistence_blocked` and `awaiting_restore` before the deferral. Both are false by `app.rs:2175`, because the blocked arms return earlier. So every Phase A save takes the deferral branch: it sets `deferred_save_pending` and returns `Ok`. Validation runs after the deferral, so it cannot refuse in Phase A either.
- **Every clear rides on that `Ok`.** Outside `#[cfg(test)]` (`app.rs:10926`), each site that writes `persistence_dirty = false` sits on the `Ok` of a `save_durable_status` call. The sites are `1286`, `2715`, `2854`, `3584`, `3624`, `3655`, `3686`, `3727`, `3739`, `3751`, `3774`, `3837`, `3958`, `3973`, `4585`, `5635`, `5694`, `5874`, `8351`, `8561`, `8936`, `10319` and `10724`. The other two writes are not plain clears: `3818` takes `recovery_save.is_err()`, and `5355` takes the removal report's outcome and is not reachable from restore. So any Phase A clear implies `deferred_save_pending == true`.
- **No Phase A dirt is lost.** Every non-test write of `persistence_dirty = true` sits on a save `Err` or after one. The exceptions are `2108`, the degraded migration, which runs before Phase A; `10347`, in `open_pending_default`, which refuses on `deferring_saves` at `app.rs:10248`; and `10592`, `revert_deferred_defaults`, which runs only in the all-stop arm, after the new assignment. So the overwrite at `app.rs:2282` drops no dirt that Phase A raised for another reason.
- **Phase A always reaches the write.** Between `app.rs:2177` and the call at `app.rs:2264` there is no `return` and no `?`. Every error goes to `note_restore_error`. The only `assert!` is behind the test-only `contradiction_for_test` seam.

The exit paths:

| Path | Flag after restore | Correct? |
|------|--------------------|----------|
| A write is owed and lands | `false` (`2282`) | Yes. Disk holds memory, and the write is fsynced. See the next section. |
| A write is owed and fails with an error naming one row, and the isolated retry lands | `true` at `2282`, then `false` at `2301` | Yes. The retry wrote the isolated state. |
| The same, and the retry fails | stays `true`. `isolated = None` sends it to the all-stop arm, which can only add dirt (`10592`). | Yes. |
| A write is owed and fails with an error naming no row, or with `replacement_committed()`, so `isolate_refused_restore_row` returns `None` (`app.rs:2367-2370`) | `true` | Yes. The new test `restore_save_failure_leaves_persistence_dirty_and_refuses_lifecycle_actions` covers it, and `restore_save_failure_kills_paused_children_and_records_no_unpaused_child` now asserts it. |
| No write was owed | unchanged from before Phase A. That is the degraded `true` from `2108`, or the `false` from `App::new`. | Yes. A clear needs the deferral `Ok`, and that would have set `deferred_save_pending`, so nothing cleared the flag. `migration_failure_after_replacement_is_a_degraded_success` pins the degraded case. |
| `persistence_blocked` early return (`app.rs:2139-2147`, `2162-2170`) | unchanged, `false` | Yes. Phase A never ran, and the bar shows `⚠ state blocked` (`ui.rs:1653-1654`) ahead of the dirt branch. |

The question asked about a restore path that returns without reaching the write after a Phase A caller has already cleared the flag. No such path exists. The only returns that skip `finish_restore_phase_a` are the two blocked arms, and both come before `deferring_saves` is set. Inside `finish_restore_phase_a`, the only early `return` is the all-stop arm (`app.rs:2341`), and it runs after `2282` has set the flag to `true`.

The fixer also reasoned about Phase A readers of the flag between a deferred clear and the end. That holds, and is narrower than stated. `begin_online_add` is not reachable from restore at all: launch-directory admission routes `LocalAdmissionRoute::LaunchDirectory`, and the guard at `app.rs:7566-7574` sends only `Open` and `CloneCompletion` to the online add.

### Open decision: a successful Phase A write clears a degraded migration's dirt

This is safe. No path leaves the on-disk state unconfirmed while the flag reads clean.

- **What "degraded" means.** `migrate` (`migration.rs:286-289`) reports `degraded` only for a `save_migrated` error with `replacement_committed() == true`. In `atomic_save_current` (`persist.rs:847-944`), that flag is set only after the `rename`. So the only failures that count are the parent-directory `open` or `sync_all` (`persist.rs:924-936`), plus the `parent()` `None` case. The file's own data was fsynced before the rename (`persist.rs:913`). The read-back then confirms the bytes (`migration.rs:298-306`). What is unconfirmed is only the directory entry. A backup failure is a hard `MigrationError::Backup`, never `degraded`.
- **The Phase A write goes to the same file in the same directory.** The TUI saves through `save_for_workspace_status`, which calls `save_current_at_status(&config_base(), &ws.state_file("state"), …)`, which calls `atomic_save_current` with infix `""`. The migration writes `source.state_path()`. That is `primary_path` from `load_for_workspace_strict_at` under the same `config_base()` and workspace file, and `state_parts` splits it into the same root and name (`persist.rs:586-591`, `666-671`, `1019-1033`). Under test, both use `persistence_root_for_test`.
- **The successful write confirms what the degraded one could not.** It writes a fresh temp, calls `sync_all` on it, renames it over the same destination, and then calls `sync_all` on the destination's parent directory. It returns `Ok` only after that directory fsync (`persist.rs:905-938`). After that, the directory entry durably names the newer, fully synced file. The migration's unconfirmed rename can no longer resurface, because the directory's current state has been fsynced.
- **Every failure fails closed.** If the directory still cannot be synced, the Phase A write fails with `replacement_committed()`. `isolate_refused_restore_row` returns `None`, and the flag stays `true`. On non-Unix targets the directory fsync is skipped by design, but then `DirectorySync` cannot occur in production, so no degraded dirt exists to clear.
- **The daemon uses the same rule.** It clears `persistence_error` on a successful save (`manager.rs:1871`, `1914`), so the TUI and the daemon now agree.

`migration_failure_degraded_with_a_reopened_row_draws_the_failure` (`!dirty_after_restore`) pins the chosen behaviour, and `migration_degraded_dirt_survives_a_failed_restore_write` pins the failure counterpart. Both pass.

### Regressions from dcf04f8

None found.
- The new assignment runs only when a write was owed. The no-write path is unchanged from 9576c37.
- The all-stop arm still kills gated sessions, reverts deferred defaults and returns as before. Its `revert_deferred_defaults` can only add dirt.
- The isolated arm's publish path, which falls through to `publish_deferred_defaults`, is unchanged.
- The two new helpers are test-only. `status_bar_after_message_expires` ages the message through the real `tick` expiry, not by clearing it. `press_branch_on_repository` presses `w` and waits past the settle gate. Both new tests call `kill_all_and_reap` before asserting, so a failed assertion leaks no children.
- The `w` refusal message is shared with `persistence_blocked`, but both fixtures leave `persistence_blocked` false. The paired `⚠ state unsaved` bar assertion separates dirt from a block (`ui.rs:1653-1656`).

## Narrative Findings (AI reviewer)

## Info

### IN-09: The isolated-retry clear at `app.rs:2300-2302` is not pinned by any test

**File:** `baude/src/app.rs:2298-2302`
**Issue:** dcf04f8 sets the flag `true` on every failed Phase A write, then clears it in the new `else` arm when the isolated retry succeeds. No test checks the flag on that path. The isolated-retry tests are `restore_save_failure_stops_only_the_row_it_names` (`app.rs:23461`), `migration_failure_isolated_phase_a_error_is_drawn_before_the_announcement` (`app.rs:25931`) and `default_row_restore_isolated_retry_publishes_after_the_retry_write` (`app.rs:26539`). None of them reads `persistence_dirty` or the status bar. No test anywhere in `app::tests` asserts on the flag after a `RefusedRow` injection.

So deleting the `else` arm fails nothing. That would be a likely mistake in a later refactor of this block. The effect would be that every partial restore, where one row is stopped and the rest restored, ends with `⚠ state unsaved` and refuses `w`, `x`, `X`, close, remove and refresh, even though the retry wrote the state durably. The code is correct today, so this is Info.
**Fix:** Add one assertion to `restore_save_failure_stops_only_the_row_it_names`, after `saved.app.restore()`:
```rust
assert!(
    !saved.app.persistence_dirty,
    "the isolated retry wrote the state, so disk holds memory"
);
```
Or put it in a loop-driven variant beside the new WR-04 tests, which also checks that the bar does not show `⚠ state unsaved`.

---

_Reviewed: 2026-12-07T07:35:14Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
_Iteration: 3_
