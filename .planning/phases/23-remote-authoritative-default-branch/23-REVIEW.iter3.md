---
phase: 23-remote-authoritative-default-branch
reviewed: 2026-11-30T23:07:33Z
depth: standard
files_reviewed: 8
files_reviewed_list:
  - baude-core/src/git.rs
  - baude-core/src/testing.rs
  - baude/src/app.rs
  - baude/src/hierarchy.rs
  - baude/src/ui.rs
  - bauded/src/api.rs
  - bauded/src/manager.rs
  - README.md
findings:
  critical: 0
  warning: 3
  info: 6
  total: 9
  necessity: 2
status: issues_found
---

# Phase 23: Code Review Report (re-review after fix iteration 1)

**Reviewed:** 2026-11-30T23:07:33Z
**Depth:** standard
**Files Reviewed:** 8
**Status:** issues_found

## Summary

This re-review covered the six fix commits `9d6d99f`, `bbb3dab`, `3603312`, `e765610`, `601e8fd` and `266d6a3` against the prior review (`23-REVIEW.iter2.md`) and the fix report (`23-REVIEW-FIX.md`). It also rechecked the earlier Info and necessity findings against the code at `266d6a3`.

Status of the prior findings:

- **CR-01: resolved for the case it named.** The Err arm of `complete_refresh` (`baude/src/app.rs:7504-7516`) no longer writes a refusal onto an `Available` repository or a removed-primary one. The Ok arm's removed-primary branch (`7421-7446`) clears a saved `Unavailable(Other)`. That clear is narrower than the comment above it claims. A removed-primary repository can carry other causes too, and the new WR-04 text sends the user to `r` for them (WR-02 below).
- **WR-01: resolved.** `derive_primary_row` reports `created` as soon as the worktree exists (`2932`). On the `SaveOnly` path every error goes through `abandon_save_only_derivation` (`2890-2892`, `3003-3021`), which restores `state_before` and compensates the worktree. The earlier `?` exits in `admit_with` cannot be reached on the refresh path, for three reasons. `complete_refresh` always passes `DefaultChoice::Resolved`, calls only when `primary` is `None`, and checks `removed_primary` first. One gap remains inside `ensure_default_worktree` itself (IN-06).
- **WR-02: resolved for drop and unwind.** `QueryGroup`'s `Drop` (`baude-core/src/git.rs:2248-2255`) and `QueryWorker`'s `Drop` (`baude/src/app.rs:570-577`) are correct. Field drop order closes the pipes before the group is killed. The mpsc channel is unbounded, so the worker cannot block on send while Drop joins it. `main.rs` holds `app` as a local and the panic hook only restores the terminal, so an unwind does drop the `App`. The skipped SIGHUP/SIGTERM half is listed as IN-01. Its reasoning holds: an `alarm()` in `pre_exec` would kill only the leader.
- **WR-03: resolved in `record_remote_head`.** On a failed `update-ref`, the HEAD is now read again, and `ProposalStale` is returned only when it changed (`git.rs:2598-2603`). On EPIPE the child is killed and reaped (`2582-2589`). The text the user sees afterwards is now wrong in a different way (WR-01 below).
- **WR-04: resolved.** `recheck_refreshed_primary` (`app.rs:7550-7596`) runs on both arms when a default row exists. Enter's refusal names `r` (`1582-1585`). The doc comment on `RefreshDefault` is accurate.
- **WR-06: resolved.** `DefaultBranchUnavailable::public_message` (`git.rs:1116-1131`) matches every variant. Every TUI site that persists or shows a default-branch refusal uses it (`app.rs:86, 2798, 7168, 7229, 7244, 7400, 7493, 7514, 7527`), and so does the daemon (`bauded/src/api.rs:374-388`). A grep finds no remaining `{error}` formatting of a `DefaultBranchUnavailable` in `baude/src` or `bauded/src`.

No Critical issues remain. Two new Warnings come from how the fixes interact, and one necessity Warning carries over: a fixer under `critical_warning` scope deliberately leaves those for a human.

Necessity was assessed with `necessity-review.md` (read successfully).

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: A stale `HEAD.lock` or other failed `update-ref` now reads "installed Git cannot perform record remote HEAD", and on a failed add that text is saved

**File:** `baude-core/src/git.rs:2598-2603`, `baude-core/src/git.rs:1116-1120`; shown at `baude/src/app.rs:7166-7169` (add) and `baude/src/app.rs:7398-7401` (refresh)
**Issue:** WR-03 stopped reporting non-race `update-ref` failures as `ProposalStale`. It now returns `unsupported_from_output(OPERATION, &output)`, an `UnsupportedCommand` that carries Git's stderr as `detail`. WR-06 then made every front end show `public_message()`, which drops `detail` and renders `"installed Git cannot perform {operation}"`.

The two fixes together still send the user to the wrong cause, now a Git-version problem instead of a race. Git can perform the write. What stops it is a stale `refs/remotes/<remote>/HEAD.lock` from a crashed git, a permission error, or a full disk. The fix report's own test, `online_add_shows_no_git_stderr_when_recording_fails`, confirms it: the user sees "installed Git cannot perform record remote HEAD; press n to add it again".

The lock case is persistent, so pressing `n` or `r` again fails the same way forever, which is the outcome WR-03 set out to prevent. The same text reaches daemon clients as a 409. The fix report flags this as a trade-off. It is a regression in what the user is told, not just a hint that could be clearer.

The `UnsupportedCommand` variant means "this Git lacks the feature". Reusing it for runtime write failures puts a false statement into durable state.
**Fix:** Give a runtime write failure its own variant with a fixed, non-sensitive public text. The lock path is local and carries no credentials, so it can be named:
```rust
// in DefaultBranchUnavailable
RecordFailed { remote: String, lock_held: bool },

// in record_remote_head, non-race failure:
let lock = snapshot.common_dir.join(format!("refs/remotes/{remote}/HEAD.lock"));
_ => DefaultBranchUnavailable::RecordFailed {
    remote: remote.to_owned(),
    lock_held: lock.exists(),
},

// public_message / Display:
Self::RecordFailed { remote, lock_held: true } => format!(
    "refs/remotes/{remote}/HEAD.lock exists; if no git command is running, remove it, then refresh"),
Self::RecordFailed { remote, .. } => format!(
    "Git could not write refs/remotes/{remote}/HEAD; check the repository's permissions and free space, then refresh"),
```
Keep the stderr for debug logging only. Map the new variant to 409 in `public_refresh_refusal`. Extend `record_remote_head_reports_a_stale_lock_as_a_git_failure` to assert the public text names the lock.

### WR-02: On a removed-primary repository, a refresh clears only `Unavailable(Other)`; any other cause survives every `r`, while Enter now tells the user to press `r`

**File:** `baude/src/app.rs:7414-7446` (Ok arm), `baude/src/app.rs:7504-7516` (Err arm), `baude/src/app.rs:1582-1585` (Enter refusal text)
**Issue:** Repository health is written only by admission (`2781`, `2797`), by `reconcile_primary` (`3656`), and by the two refresh arms. `removal::remove` never touches repository health; the only `RepositoryHealth` writes in `baude-core/src/removal.rs` are test fixtures. `confirm_remove_project` (`app.rs:4830-4912`) does not touch it either. That allows this sequence:

1. The default checkout becomes unavailable (folder deleted → `Missing`, or `Detached`, `BranchChanged`, ...). `reconcile_primary` sets the repository to `Unavailable(Missing)`.
2. The user presses `D` on that default checkout. The row is removed and `removed_primary` is recorded (`removal.rs:930`). The repository stays `Unavailable(Missing)` with no primary row.
3. Enter on the parent is refused with the new WR-04 text: "its default checkout is unavailable (missing). Repair it, then press r on this row to check it again".
4. `r`, Ok arm: the removed-primary branch clears only `UnavailableCause::Other(_)` (`7426-7430`), so `Missing` stays. `r`, Err arm: `available` is false, so the `removed_primary` short-circuit returns with a message (`7510-7515`). Health never changes, and `w` on the parent stays refused.

The comment at `7414-7420` says "the only health such a repository can carry is a default-branch refusal". The steps above show that is false. The comment also says "Admission's own removed-primary path saves it Available the same way". It does not: admission sets `Available` unconditionally (`2781`) before its removed-primary branch, whatever the prior cause. The refresh therefore repairs less than the admission it says it mirrors, and the Enter text now promises a retry that cannot help.

The root (removal leaving repository health stale) predates this phase. The narrow `Other` match and the new instruction are new in `9d6d99f` and `601e8fd`.
**Fix:** With no default row there is no checkout to be unavailable, so a removed-primary repository should be `Available` whatever its saved cause. Do it in one place and call it from both arms:
```rust
fn clear_removed_primary_health(&mut self, repository: RepositoryKey) -> Result<(), String> {
    let stale = self.repository_state.repositories.iter()
        .find(|s| s.key == repository)
        .is_some_and(|s| matches!(s.health, RepositoryHealth::Unavailable(_)));
    if !stale { return Ok(()); }
    let before = self.repository_state.clone();
    if let Some(s) = self.repository_state.repositories.iter_mut().find(|s| s.key == repository) {
        s.health = RepositoryHealth::Available;
    }
    self.save_refresh_change(before)
}
```
Call it in the Ok arm in place of the `Other`-only block. In the Err arm, call it when `removed_primary` is `Some`, before the message. Correct the comment. Add a regression test: make the primary `Missing`, `D` it, press `r` (both a resolving remote and an unfetched one), and assert the saved health is `Available`. Separately, consider resetting repository health in removal when the removed row is the primary, so the state never arises.

### WR-03: Impossible-state guard: redundant `HEAD` comparison in `valid_remote_branch` (carried forward, prior WR-05)

**File:** `baude-core/src/git.rs:2394-2395`
**Category:** necessity
**Issue:** Unchanged since the prior review; it was left out of the fix scope on purpose. `full_ref` is `format!("refs/remotes/{remote}/{branch}")` (line 2394), so `full_ref == format!("refs/remotes/{remote}/HEAD")` holds exactly when `branch == "HEAD"`, which the second disjunct on the same line already tests. The third clause can never change the result. The impossibility follows from the `format!` on line 2394.
**Fix:**
```rust
if branch.is_empty() || branch == "HEAD" {
    return Ok(false);
}
```

## Info

### IN-01: A query started before SIGHUP or SIGTERM is still unbounded (WR-02's knowingly skipped half)

**File:** `baude/src/app.rs:542-550` (documented in `QueryWorker`), `README.md:453-457`
**Issue:** The TUI installs no SIGHUP/SIGTERM handler, so a signal that ends the process runs no destructor. Because of `setsid`, the query's `git` and `ssh` never get the terminal's SIGHUP, and they run until they exit on their own. The fix report gives its reason for skipping this: turning signals into a clean quit is a lifecycle change, and a `pre_exec` `alarm()` would reach only the leader, not `ssh`. That reasoning is correct. The README and the doc comment now state the gap plainly.
**Fix:** Follow-up: route SIGHUP/SIGTERM through a flag the run loop checks, and leave through the normal `save` → `kill_all` path. Alternatively, keep a process-wide registry of live query pgids that a signal handler can `kill(-pgid, SIGKILL)`.

### IN-02: Impossible-state guard: `remote_observed_head` is always `Some` on the online path (carried forward)

**File:** `baude-core/src/git.rs:1293-1298`
**Category:** necessity
**Issue:** Every online `Resolution` sets `remote_observed_head: Some(observed)` (`1581`, `1640`, `1662`, `1676`); only the offline paths set `None` (`1462`, `1559`). The `else { UnsupportedCommand }` in `propose_remote_default_branch` cannot fire today. This is Info because whether the invariant holds after future edits is a judgment call.
**Fix:** Encode it in the type (separate online/offline resolution structs), or replace the branch with `debug_assert!` and `expect`.

### IN-03: `pinned_in_context` is never pruned (carried forward)

**File:** `baude/src/app.rs:920`, read at `2079`, inserts at `7190`, `7255`, `7314`
**Issue:** No code ever removes a key. A repository removed with `D` stays pinned, and the folder context keeps carrying a key that no longer names a row. The refresh pin at `7314` is inserted at dispatch, before any completion has validated anything.
**Fix:** Remove the key when its repository row is removed in `confirm_remove_project`, and when a refresh completes with "the repository was removed".

### IN-04: The daemon refresh has no cancellation, so shutdown waits on it (carried forward)

**File:** `bauded/src/api.rs:468`
**Issue:** `git::RemoteQuery::within(target.bound)` is built inline, and no `cancel_handle()` is ever kept. After SIGTERM, the runtime drop waits for each in-flight `spawn_blocking` refresh to reach its own deadline. This is bounded, but unlike the TUI, which cancels on quit.
**Fix:** Store each refresh's `RemoteQueryCancel` next to its slot in `DefaultRefreshSlots` and cancel them all in the shutdown path.

### IN-05: Default-worktree creation and compensation run unscoped git (carried forward)

**File:** `baude-core/src/git.rs:5266-5281` (`remove_added_worktree`, reached from `compensate_created_default_worktree` at `5248` and now also from `abandon_save_only_derivation`), `baude-core/src/git.rs:2731-2776` (`ensure_default_worktree`)
**Issue:** Both use a bare `Command::new("git")`, not `local_git`/`scoped_git`. An inherited `GIT_DIR`/`GIT_WORK_TREE`, for example when baude is launched from a git hook, can redirect them. The WR-01 fix sends one more path through this compensation.
**Fix:** Build these commands with `local_git(main_worktree)`.

### IN-06: `ensure_default_worktree` leaves a worktree it created behind when its own post-add verification fails

**File:** `baude-core/src/git.rs:2778-2804`
**Issue:** WR-01's compensation covers a worktree that `ensure_default_worktree` reported as `CreatedManaged`. When `git worktree add` succeeds but that function's own follow-up checks fail, it returns `Err` with the worktree registered and nothing removed. The checks are `discover_repository(managed_path)`, `canonicalize`, and the three `Verification` comparisons. `derive_primary_row` never sees `CreatedManaged`, so `created` stays `None`. `abandon_save_only_derivation` then restores memory but leaves the worktree. A later `r` finds it as `ExistingLinked` and saves it as not baude-managed, the misclassification WR-01 meant to rule out. This predates the phase and needs a rare failure right after a successful add, so it is Info.
**Fix:** In `ensure_default_worktree`, call `compensate_created_default_worktree(&snapshot.main_worktree, managed_path)` before returning any error from after the `worktree add` succeeded. Or return the created path inside the error, so `derive_primary_row` can set `created`.

---

_Reviewed: 2026-11-30T23:07:33Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
