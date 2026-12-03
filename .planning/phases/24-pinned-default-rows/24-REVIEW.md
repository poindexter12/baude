---
phase: 24-pinned-default-rows
reviewed: 2026-12-03T09:47:48Z
depth: standard
files_reviewed: 21
files_reviewed_list:
  - README.md
  - baude-core/src/default_row.rs
  - baude-core/src/git.rs
  - baude-core/src/lib.rs
  - baude-core/src/lifecycle.rs
  - baude-core/src/suppression.rs
  - baude-core/src/testing.rs
  - baude/src/app.rs
  - baude/src/hierarchy.rs
  - baude/src/main.rs
  - baude/src/remote.rs
  - baude/src/ui.rs
  - bauded/src/api.rs
  - bauded/src/main.rs
  - bauded/src/manager.rs
  - bauded/src/web.rs
  - bauded/web/removal-controller.js
  - bauded/web/style.css
  - bauded/web/sw.js
  - bauded/web/tests/removal-controller.test.js
  - scripts/gate.sh
findings:
  critical: 0
  warning: 6
  info: 4
  total: 10
  necessity: 0
status: issues_found
---

# Phase 24: Code Review Report

**Reviewed:** 2026-12-03T09:47:48Z
**Depth:** standard
**Files Reviewed:** 21
**Status:** issues_found

## Summary

Scope was `git diff origin/main...HEAD` on `gsd/v3.0-pinned-default-rows`, restricted to the 21 listed files, read against 24-CONTEXT.md, the eight plan summaries and the three Review Response sections of 24-REVIEWS.md.

The core of the phase holds up. `plan_default_transition` is pure, `apply_default_transition` stages on a clone and validates before it commits, and both clients follow the single-final-save rule. The TUI rolls state and live branches back on a pre-replacement save failure, and the daemon stages, verifies with the lock released and commits once under the lock. No transition runs a Git command that changes a checkout. The PWA escapes every new string, and the toast writes through `textContent`. No test asserts on Git stderr.

The defects sit at the edges of that contract:

- The confirm-time removal recheck only notices a role change that the confirm itself makes. When the background tick or poll changes the role between preview and confirm, the recheck misses it and `suppress_primary` can still be written (WR-01).
- Each surface treats a dropped cache entry as "derive from roles". That fallback advertises a retained, unusable `PrimaryDefault` as a usable default with its stale branch, which reopens review concern C2-1 for the length of the cache gap (WR-02).
- The daemon poll now holds the repository reservation during its Git work, so user requests for that repository can be refused as busy for no reason (WR-03).
- Several fingerprints are taken after the facts they describe (WR-04).
- The poll's Git work runs on the metadata and push thread with no timeout (WR-05).
- The restore revert path rolls back roles but not the lifecycle lifts it made (WR-06).

No structural (fallow) findings were provided. The necessity rubric was read; no finding met its evidence rule.

## Warnings

### WR-01: A role change made by the tick or poll between preview and confirm bypasses the removal recheck and writes `suppress_primary`

**File:** `baude/src/app.rs:4956-4977` (TUI `confirm_remove_project`), `bauded/src/manager.rs:1890-1925` (daemon `begin_removal`)
**Issue:** The C2-7/C3-05 fix runs the transition under the removal guard and returns `Recheck` only when *that call* changed state (`Some(true)`). The background check is not blocked by an open confirm modal: `App::tick` calls `check_default_rows` unconditionally (`app.rs:5819`), and the daemon's `poll_default_rows` runs every second between `POST /removals/preview` and `POST /removals`. Suppose the tick or poll already applied the role change. The confirm-time transition is then a no-op, and the D-08 comparison checks only `rows_removed`, `runtimes_killed` and `paths_deleted`, which, as the code comment itself says, are identical for `PrimaryDefault` and `ManagedBranch` on a baude-made worktree. Concrete sequence: the user previews `D` on an ordinary managed worktree, the ex-default switched to `topic`. While the modal is open, an agent runs `git switch main` in it, which Git allows because the default is NotCreated. The tick promotes the row back to `PrimaryDefault`. Confirm then removes it with `suppress_primary` (`removal.rs:927-931`), and the repository's default reads `Removed` until the repository row is removed and re-added. The user confirmed an ordinary worktree removal. `default_row_d_after_a_switch_without_a_tick_rechecks_and_keeps_the_replacement_default` covers only the no-tick ordering, so it passes with this hole present.
**Fix:** Make the previewed report carry the suppression kind and compare it at confirm time. One option is a field on `RemovalReport`:
```rust
// removal.rs, in preview_removal: record which removed rows are the default
pub primary_suppressed: Vec<RowKey>,
// confirm (both clients):
let action_changed = fresh.rows_removed != previewed.rows_removed
    || fresh.runtimes_killed != previewed.runtimes_killed
    || fresh.paths_deleted != previewed.paths_deleted
    || fresh.primary_suppressed != previewed.primary_suppressed;
```
Add a test that previews, ticks after a switch back to the default, then confirms and expects `Recheck`.

### WR-02: A dropped cache entry falls back to roles and advertises a retained, unusable PrimaryDefault as a usable default with its stale branch

**File:** `baude-core/src/default_row.rs:1566`; callers `baude/src/app.rs:2875`, `bauded/src/manager.rs:2232`, `bauded/src/manager.rs:2777`, `bauded/src/manager.rs:2791`, `bauded/src/manager.rs:5685`, `bauded/src/api.rs:511`
**Issue:** `describe_default(state, repo, None)` returns `checkout_description(primary)`, which has state `Checkout` and the row's own `observed_branch`. The transition deliberately keeps a `PrimaryDefault` role on a locked, prunable or missing holder (`Held { retained: Some }`, and Case G), and a retained row under `Unresolved`. C2-1 exists so that such a row is never described as a usable Checkout with its saved branch. Whenever the cache entry is absent, that guarantee is lost:
- TUI startup. Repositories without an active row get no entry until `check_default_rows` reaches them, at one per completed check.
- TUI `lift_suppression`. `Ok(true)` clears every repository's entry (`app.rs:2875`).
- Daemon. Refresh (`api.rs:511`), committed removal (`manager.rs:2232`), and the `create` hook before and after a failed or busy transition (`manager.rs:2777`, `2791`, `5685`) each drop the entry until the next poll.

During the gap, the sidebar and `GET /rows` label the locked worktree `default`, show a branch it may no longer hold, and omit the reason. `default_checkout` (`app.rs:6339-6344`) also hands that key to parent actions. The same fallback makes NotCreated or Held pending lines vanish until the repository is gathered again.
**Fix:** Do not remove entries to force a recheck. Mark them due and keep the last decided row:
```rust
pub fn forget_default_row(&mut self, repository: RepositoryKey) {
    if let Some(entry) = self.default_rows.get_mut(&repository) {
        entry.checked_at_ms = 0; // due on the next check, row kept
    }
}
```
Also make the `None` arm of `describe_default` refuse to call an unverified role `Checkout`. For example, return `None` there, or return a description with no `checkout` so no row is labelled default until a transition has run.

### WR-03: The daemon poll holds the repository reservation across unlocked Git work, so concurrent user requests are refused as busy

**File:** `bauded/src/manager.rs:701-748` (`poll_default_rows`); refusals at `bauded/src/manager.rs:2960-2963` (admission), `bauded/src/manager.rs:1866-1874` (removal), `bauded/src/manager.rs:3036-3039` (activation), `bauded/src/manager.rs:4683-4684` (reopen)
**Issue:** Each poll pass reserves every due repository, then runs discovery, the offline resolver (several `git` processes), the holder `reconcile_checkout`, and possibly `reverify_transitioned_rows`, all without the lock and while holding the reservation. Every repository is due at least every `DEFAULT_RECHECK_MS`, and also shortly after any fingerprint change, such as a worktree the user just created. During that window, `POST /sessions`, `POST /removals`, activation and restart for the same repository take `repository_reservations.reserve` and fail at once with `repository busy`. Before this phase only user-initiated work and refresh held the reservation, so a background housekeeping task can now produce user-visible refusals that no user action caused. No test runs a request concurrently with a parked poll and asserts that it succeeds. `default_row_paused_poll_blocks_a_removal_until_apply` asserts the opposite.
**Fix:** Do not hold the reservation across the Git gather. Record a per-repository mutation generation under the lock before the gather, and in `commit_default_facts` discard the facts and leave the entry due when the generation moved. Alternatively, have user paths wait briefly for a poll-held reservation instead of failing. Add a test that parks the poll at `Gathered` and asserts that `POST /sessions` for that repository succeeds.

### WR-04: Fingerprints are taken after the facts they describe, so a switch in that window is cached as already seen

**File:** `baude/src/app.rs:9937` (`publish_opened_default`), `baude/src/app.rs:3032` (`admit_with`), `baude/src/app.rs` `complete_refresh` (fingerprint after `discover_repository`)
**Issue:** The cache rule is that an entry's fingerprint must predate the facts it decided, so that any later change makes the entry due. `poll_default_rows`, `transition_default` and `transition_default_locked` follow it. Three TUI paths do not:
- `publish_opened_default` stats `head_fingerprint` after `open_default_worktree`, the verified re-check and the save have all run.
- `admit_with` stats it after the caller discovered `snapshot`.
- `complete_refresh` stats it after `discover_repository(&main_worktree)`.

A `git switch` landing after the gather but before the stat is stored as the entry's fingerprint, together with a row decided before the switch. `default_row_due` then reports the entry fresh for up to `DEFAULT_RECHECK_MS`. During that time Enter opens the stale `Checkout`, and `transition_default_for_reopen` skips because the entry is not due, so reconcile protects the row as `BranchChanged` instead of transitioning it.
**Fix:** Take the fingerprint before the facts are gathered. For `open_pending_default`, either capture it before `gather_default_facts` and let `open_default_worktree` return the pre-gather fingerprint of its final gather, or publish with `checked_at_ms: 0` so the next check regathers once. In `admit_with` and `complete_refresh`, stat before `discover_repository`.

### WR-05: Default-row Git work now runs on the daemon's metadata and push thread with no timeout

**File:** `bauded/src/main.rs:249-254`
**Issue:** `poll_default_rows` was added to the loop that drives `m.poll()` and the waiting-session push notifier. Before this phase that loop did file I/O only. Every pass now gathers every due repository: at startup all of them, then each one at least every 30 s. Each gather spawns several `git` processes through `git_probe` and `discover_repository`, neither of which has a deadline (`git.rs:1168-1179`). A slow or hung local Git, for example on a stalled network mount or with an fsmonitor hook, stops session status polling and push notifications for every session, not only for that repository. Many repositories stretch the 1 s cadence by the same mechanism.
**Fix:** Run `poll_default_rows` on its own thread with its own sleep, so the metadata loop and the notifier never wait on Git:
```rust
{
    let state = Arc::clone(&state);
    std::thread::spawn(move || loop {
        manager::poll_default_rows(&state);
        std::thread::sleep(Duration::from_millis(META_POLL_MS));
    });
}
```

### WR-06: A failed restore write reverts roles and branches but keeps the protection lifts the staged transitions made

**File:** `baude/src/app.rs:10080-10105` (`revert_deferred_defaults`), `baude/src/app.rs:10186-10203` (deferred branch of `commit_default_transition`)
**Issue:** While restore defers saves, `commit_default_transition` still runs `record_reverified_rows`, which can lift a demoted row from `Protected(BranchChanged)` to `Inactive` after reconciling it against its new branch. If Phase A's write then fails for good, `revert_deferred_defaults` restores `role`, `observed_branch` and `session.branch` and drops adopted rows, but its comment says "Lifecycles are left to the existing failure path". That path in `finish_restore_phase_a` (`app.rs:2063-2079`) only kills gated sessions and restores no state. Memory then holds a row that is `PrimaryDefault` on its old branch with its protection removed. That combination never existed on disk, and the next unrelated save persists it. This is the "rollback-on-failed-save gap" the cycle 3 response says C3-04 closed.
**Fix:** Record the pre-transition lifecycle in `StagedRowFields` and restore it in `revert_deferred_defaults`. Also cover rows that only `record_reverified_rows` touched, by diffing `lifecycle()` between `baseline` and the post-record state in `staged_default_fields`. Add a test that restores with a protected, switched default worktree and a failing write, then asserts the row's lifecycle equals the on-disk one.

## Info

### IN-01: The Enter failure message says a worktree was created when an existing holder was adopted

**File:** `baude/src/app.rs:9755-9759`
**Issue:** `open_default_slot` reports every `Err` from `open_pending_default` as "the default worktree was created but its session did not start". That `Err` comes only from `ensure_primary`, which also runs when `open_default_worktree` adopted the main checkout or another actor's worktree (`created: None`).
**Fix:** Return whether a worktree was created alongside the error, and word the message from that.

### IN-02: The PIN-03 notice is overwritten by the admission or refresh message set right after it

**File:** `baude/src/app.rs` `complete_refresh` (the `has_rows` branch, then `set_message(...)` in every arm), `admit_with` (the `match &applied.outcome.default_row` messages)
**Issue:** `commit_default_transition` publishes notices through `set_message`, and both callers then call `set_message` again unconditionally. The TUI has a single message line, so a demotion the refresh or admission transition detected is never shown. The daemon still emits the event, so the two surfaces differ.
**Fix:** Append the notice text to the caller's message, or skip the caller's message when `outcome.notices` is non-empty.

### IN-03: The daemon duplicates core's `lifts_on_reconcile` rule

**File:** `bauded/src/manager.rs:860-869`
**Issue:** `stage_default_facts` selects the rows to verify with a local copy of `lifecycle::lifts_on_reconcile`, while `reverify_transitioned_rows` filters with the core one, which this phase made `pub(crate)`. If the two drift, the daemon skips verification for a row core would lift, or runs it for nothing.
**Fix:** Make `baude_core::lifecycle::lifts_on_reconcile` `pub` and call it, or have `reverify_transitioned_rows` report whether it ran anything.

### IN-04: When compensation fails, the new row stays in memory while the cache still says NotCreated

**File:** `baude/src/app.rs` `open_pending_default` (the `compensate_created_default_worktree(...).is_err()` arm)
**Issue:** The row is kept so baude keeps owning the worktree, but nothing is published. The sidebar then shows the pending `not created · enter to create` line beside an unlabelled `PrimaryDefault` row at the managed path, and Enter on the pending line is refused because `persistence_dirty` is set.
**Fix:** Publish a `Checkout(key)` entry for the kept row in that arm, or record a failure memo with `checked_at_ms: 0` so the next check regathers.

---

_Reviewed: 2026-12-03T09:47:48Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
