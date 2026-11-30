---
phase: 23-remote-authoritative-default-branch
reviewed: 2026-11-30T23:33:23Z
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
  warning: 2
  info: 9
  total: 11
  necessity: 2
status: issues_found
---

# Phase 23: Code Review Report (re-review after fix iteration 2)

**Reviewed:** 2026-11-30T23:33:23Z
**Depth:** standard
**Files Reviewed:** 8
**Status:** issues_found

## Summary

This re-review covered the two iteration-2 fix commits, `1a66a76` (WR-01) and `7933860` (WR-02), against the prior review (`23-REVIEW.iter3.md`) and the fix report (`23-REVIEW-FIX.md`). It also rechecked the carried Info and necessity findings against the code at `7933860`. The working tree has no source changes past that commit. The 13 `removed_primary` TUI tests, the two new WR-02 regression tests among them, pass locally (`cargo test -p baude --bin baude removed_primary`, exit 0).

Status of the prior findings:

- **WR-01: resolved.** `record_remote_head` now returns `RecordFailed` through `record_failed` (`baude-core/src/git.rs:2666-2688`) on both write paths. These are the symref transaction (`2640`) and the older-git `symbolic-ref` (`2657`). Before it does, the transaction path rechecks the HEAD to rule out a race. `public_message()` (`1141-1143`, `1161-1171`) gives fixed text with no stderr, and it no longer says "cannot perform". It names the lock when `<common_dir>/refs/remotes/<remote>/HEAD.lock` exists. The daemon's `public_refresh_refusal` handles the variant and returns 409 (`bauded/src/api.rs:387`). The `public_message` match still lists every variant. No TUI site matches on the variant, so none needed a change. Spawn and stdin I/O failures still return `UnsupportedCommand`, which is accurate there. Two narrow gaps remain in the new text (IN-07, IN-08).
- **WR-02: resolved for the paths it named.** `clear_removed_primary_health` (`baude/src/app.rs:7588-7611`) resets any `Unavailable` cause and saves through `save_refresh_change`, which rolls back when the save fails. It runs from the Ok arm's removed-primary branch (`7416`) and from the Err arm when no default row exists (`7479-7486`). The Err arm checks for a default row (`7458`) before it checks the removed-primary branch, so a repository that still has a default row is never cleared blindly. One sub-path of the Ok arm, a proposal whose local apply fails, still skips both the clear and the default-checkout recheck (WR-01 below). The helper's doc comment states an invariant the code does not hold (IN-09).

One new Warning comes from the gap between the two fixes and the documented refresh contract. The necessity Warning carries over unchanged.

Necessity was assessed with `necessity-review.md`, carried forward from the prior pass. No new necessity findings came up.

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: When the local apply of a refresh proposal fails, `r` skips the default-checkout recheck and the removed-primary clear, so it is not the retry Enter and the README promise

**File:** `baude/src/app.rs:7394-7404` (early return), compared with `7455` and `7463` (`recheck_refreshed_primary`) and `7416` (`clear_removed_primary_health`). The contract is stated at `app.rs:353-361`, `app.rs:1581-1584` and `README.md:438-440`.
**Issue:** In `complete_refresh`, a remote answer that resolves takes the Ok arm, and `git::apply_default_branch_proposal` runs first. If the apply fails, the arm sets `"{name}: {refusal}; press r to ask again"` and returns at once. It never reaches `recheck_refreshed_primary` (when a default row exists) or `clear_removed_primary_health` (when it was removed). The `RefreshDefault` doc says `r` "check[s] the default checkout again whatever the remote answered". The README says "A refresh checks the default checkout again whatever the remote answers, so `r` is the retry for an unavailable repository row". The fix report says the removed-primary clear runs from "both arms". This sub-path breaks all three claims.

Since `1a66a76` this failure can persist. `apply_default_branch_proposal` calls `record_remote_head` whenever `record_target` is `Some`, that is, whenever the remote names a default other than the recorded one or nothing is recorded yet. A stale `refs/remotes/<remote>/HEAD.lock` then fails every such apply with `RecordFailed { lock_held: true }`. A concrete sequence:

1. The default checkout goes `Missing`, and the repository is saved `Unavailable(Missing)`.
2. The user restores the folder. Enter on the parent is refused: "Repair it, then press r on this row to check it again".
3. The remote's default has moved, so the proposal carries a `record_target`. A stale `HEAD.lock` from a crashed git makes the apply fail.
4. `r` shows the lock text and returns. The repaired checkout is never reconciled, the repository stays `Unavailable(Missing)`, and Enter stays refused. The same holds for a removed-primary repository: the saved cause survives, which is the WR-02 symptom on a path the WR-02 fix did not cover.

The message does name the lock, so the user can get out. But the documented retry does not do what the refusal says it does, and nothing in the message says the checkout was not rechecked. The same skip applies to the transient apply-time refusals, `ProposalStale` and `UnsupportedCommand` on spawn failure.
**Fix:** Fold the apply into the result before branching, so an apply refusal takes exactly the Err arm's path. That arm rechecks when a default row exists and clears a removed-primary repository:
```rust
let result = result.and_then(|proposal| git::apply_default_branch_proposal(&fresh, &proposal));
match result {
    Ok(default) => { /* existing Ok arm, minus the apply */ }
    Err(error) => { /* existing Err arm, unchanged */ }
}
```
Check that the Err arm's last branch should also save an apply refusal onto a failed-add repository. It already does that for a resolve refusal, so the two would match. Add a regression test with a real fixture. Make the default checkout `Missing` so `r` reconciles it, restore it, plant `refs/remotes/origin/HEAD.lock`, and have the origin's HEAD name a different branch. Then press `r` and assert the repository is `Available` again, in memory and on disk. Add the same test for a removed-primary repository.

### WR-02: Impossible-state guard: redundant `HEAD` comparison in `valid_remote_branch` (carried forward, prior WR-03)

**File:** `baude-core/src/git.rs:2431-2432`
**Category:** necessity
**Issue:** This has not changed. It was left out of the iteration-2 fix scope on purpose (`fix_scope: critical_warning`). `full_ref` is `format!("refs/remotes/{remote}/{branch}")` (line 2431), so `full_ref == format!("refs/remotes/{remote}/HEAD")` holds exactly when `branch == "HEAD"`. The second condition on line 2432 already tests that, so the third can never change the result. The `format!` on line 2431 is what makes it impossible.
**Fix:**
```rust
if branch.is_empty() || branch == "HEAD" {
    return Ok(false);
}
```

## Info

### IN-01: A query started before SIGHUP or SIGTERM is still unbounded (carried forward)

**File:** `baude/src/app.rs:542-550` (documented on `QueryWorker`), `README.md:457-460`
**Issue:** This has not changed. The TUI installs no SIGHUP/SIGTERM handler, so a signal that ends the process runs no destructor. Because of `setsid`, the query's `git` and `ssh` do not get the terminal's SIGHUP, so they run until they exit on their own. The README and the doc comment state the gap plainly.
**Fix:** Follow-up: route SIGHUP/SIGTERM through a flag the run loop checks, and leave through the normal cancel-and-join path. Alternatively, keep a process-wide registry of live query pgids that a signal handler can `kill(-pgid, SIGKILL)`.

### IN-02: Impossible-state guard: `remote_observed_head` is always `Some` on the online path (carried forward)

**File:** `baude-core/src/git.rs:1331-1336`
**Category:** necessity
**Issue:** Every online `Resolution` sets `remote_observed_head: Some(observed)` (`1619`, `1678`, `1700`, `1714`). Only the offline paths set `None` (`1500`, `1597`). So the `else { UnsupportedCommand }` in `propose_remote_default_branch` cannot fire today. This is Info because whether the invariant survives future edits is a judgment call.
**Fix:** Encode the invariant in the type, with separate online and offline resolution structs. Or replace the branch with `expect` behind a `debug_assert!`.

### IN-03: `pinned_in_context` is never pruned (carried forward)

**File:** `baude/src/app.rs:920`, read at `2079`, inserts at `7190`, `7255`, `7314`
**Issue:** No code ever removes a key. A repository removed with `D` stays pinned, and the folder context keeps a key that no longer names a row. The refresh pin at `7314` is inserted at dispatch, before any completion has validated anything.
**Fix:** Remove the key in `confirm_remove_project` when its repository row is removed, and when a refresh completes with "the repository was removed".

### IN-04: The daemon refresh cannot be cancelled, so shutdown waits for it (carried forward)

**File:** `bauded/src/api.rs:469`
**Issue:** `git::RemoteQuery::within(target.bound)` is built inline, and nothing keeps its `cancel_handle()`. After SIGTERM, the runtime drop waits for each in-flight `spawn_blocking` refresh to reach its own deadline. The wait is bounded, but the TUI cancels its queries on quit and the daemon does not.
**Fix:** Store each refresh's `RemoteQueryCancel` next to its slot in `DefaultRefreshSlots`, and cancel them all on shutdown.

### IN-05: Default-worktree creation and compensation run unscoped git (carried forward)

**File:** `baude-core/src/git.rs:5332-5338` (`remove_added_worktree`, reached from `compensate_created_default_worktree` at `5314` and from `abandon_save_only_derivation`), `baude-core/src/git.rs:2798-2810` (`ensure_default_worktree`)
**Issue:** Both build a bare `Command::new("git")`, not `local_git` or `scoped_git`. An inherited `GIT_DIR` or `GIT_WORK_TREE` can redirect them, for example when baude is launched from a git hook.
**Fix:** Build these commands with `local_git(main_worktree)`.

### IN-06: `ensure_default_worktree` leaves a worktree it created behind when its own post-add verification fails (carried forward)

**File:** `baude-core/src/git.rs:2847-2869`
**Issue:** Sometimes `git worktree add` succeeds but the checks after it fail: `discover_repository`, `canonicalize`, or one of the three `Verification` comparisons. In that case the function returns `Err` with the worktree still registered. `derive_primary_row` never sees `CreatedManaged`, so `abandon_save_only_derivation` does not compensate. A later `r` then finds the worktree as `ExistingLinked` and saves it as not managed by baude. This predates the phase and needs a rare failure right after a successful add.
**Fix:** Call `compensate_created_default_worktree(&snapshot.main_worktree, managed_path)` before returning any error that follows a successful add. Or return the created path inside the error.

### IN-07: The new `RecordFailed` text says "then refresh" where the action is `n`, and the README does not mention the case

**File:** `baude-core/src/git.rs:1161-1171`, appended to at `baude/src/app.rs:7166-7168` (add) and `7398-7400` (refresh). Also `README.md:1095` and `README.md:422-428`.
**Issue:** `record_failed_message` ends both texts with "then refresh". The add path appends "; press n to add it again". On a failed add, the apply failed before any row was saved, so there is nothing to refresh, and the message gives two different next steps. The refresh path appends "; press r to ask again" to "then refresh", which says the same thing twice. The README's daemon table lists the 409 cases without the failed HEAD write, and the "Online: asking the remote" section never mentions a held `HEAD.lock`.
**Fix:** Leave the trailing action out of `record_failed_message` and let each front end add its own ("press n to add it again", "press r to ask again", or "then retry the refresh" for the daemon). Add "Git could not write the remote HEAD, for example over a stale `HEAD.lock`" to the README's 409 list and the online section.

### IN-08: `lock_held` checks only the files-backend lock path, so a reftable repository gets the permissions text for a stale lock

**File:** `baude-core/src/git.rs:2671-2676`
**Issue:** `record_failed` probes `<common_dir>/refs/remotes/<remote>/HEAD.lock`. A repository with the reftable ref backend (`git init --ref-format=reftable`, Git 2.45 and later) locks `reftable/tables.list.lock` instead. A stale lock there fails every write the same way, but `lock_held` reads `false`, so the user is sent to "check the repository's permissions and free disk space". That is the persistent misdirection WR-01 fixed for the files backend. Reftable is opt-in and still rare, so this is Info.
**Fix:** Also check `common_dir.join("reftable/tables.list.lock")`, or read `extensions.refStorage` and probe the matching path. The public text can then name whichever lock exists.

### IN-09: `clear_removed_primary_health`'s doc comment states an invariant the code does not hold

**File:** `baude/src/app.rs:7579-7587` and `7414-7415`
**Issue:** The comments say "With no default row there is no checkout to be unavailable". They also say the saved cause is either an old refusal or the removed checkout's reconcile cause. But `lifecycle::plan_reopen` writes the repository's health from any checkout it reopens, siblings included (`baude-core/src/lifecycle.rs:1256-1259`, `1286`, `1331`). So a protected sibling can also leave the repository `Unavailable`. Clearing it is still consistent with admission (`app.rs:2781`) and with a successful reopen (`lifecycle.rs:1370-1371`), which both set `Available` whatever the prior cause. The behavior is fine. The comment repeats the kind of false claim the prior WR-02 corrected.
**Fix:** Reword the comment: repository health is the last observation written by admission, reopen or refresh, and with no default row a refresh resets it to `Available`, as admission does. A sibling's own protection stays on its row.

---

_Reviewed: 2026-11-30T23:33:23Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
