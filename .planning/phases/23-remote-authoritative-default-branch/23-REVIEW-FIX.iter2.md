---
phase: 23-remote-authoritative-default-branch
fixed_at: 2026-11-30T22:53:40Z
review_path: .planning/phases/23-remote-authoritative-default-branch/23-REVIEW.md
iteration: 1
findings_in_scope: 6
fixed: 6
skipped: 0
status: all_fixed
---

# Phase 23: Code Review Fix Report

**Fixed at:** 2026-11-30T22:53:40Z
**Source review:** .planning/phases/23-remote-authoritative-default-branch/23-REVIEW.md
**Iteration:** 1

**Summary:**
- Findings in scope: 6 (CR-01, WR-01, WR-02, WR-03, WR-04, WR-06)
- Fixed: 6 (WR-02 only in part; its signal half is skipped, see below)
- Skipped: 0
- Out of scope under `critical_warning`: WR-05 (a necessity finding), IN-01 to IN-04. They stay in REVIEW.md.

`workflow.use_worktrees` is `false`, so every fix was edited and committed in the main checkout on `gsd/v3.0-default-branch-fidelity`. No worktree was made. Each behavioral fix has a regression test built from real git fixtures. Each new test was run against the code with its fix reverted and failed there, then passed with the fix back in place.

## Fixed Issues

### CR-01: Failed refresh persists `Unavailable` on a healthy repository whose default checkout was removed

**Files modified:** `baude/src/app.rs`
**Commit:** 9d6d99f
**Status:** fixed: requires human verification
**Applied fix:** The Err arm of `complete_refresh` now writes the refusal as the repository's state only when the repository is already refused (a failed add). It shows a message and leaves health alone when the repository is `Available` or has a removed-primary entry. The Ok arm's removed-primary branch also clears a saved `Unavailable(Other)` back to `Available`, the way admission's own removed-primary path saves it. That repairs a state file written before this fix, and it is the "successful refresh never clears it" half of the finding.
**Tests:** `refresh_default_refusal_leaves_a_removed_primary_repository_available` covers `D` on the default, a remote renamed to an unfetched branch with nothing recorded, then `r`. It asserts health is `Available` in memory and in the state file, that the parent keeps `ActionKind::Repository`, and that after `git fetch` the next `r` succeeds and the checkout stays removed. `refresh_default_clears_a_saved_refusal_on_a_removed_primary_repository` covers the repair half.

### WR-01: Save-only repair leaves in-memory state half-mutated on a `?` failure

**Files modified:** `baude/src/app.rs`
**Commit:** bbb3dab
**Status:** fixed: requires human verification
**Applied fix:** The derivation half of `admit_with` moved into `derive_primary_row`, which reports a created managed worktree through an out-parameter as soon as one exists. On the `SaveOnly` path, any error from it goes to `abandon_save_only_derivation`. That function restores `state_before`, which holds the saved health, and removes a worktree this admission created, the same compensation a failed save runs. If that removal fails too, memory still rolls back, and the error names the worktree left behind. The `Reopen` path behaves as before.
**Tests:** `refresh_default_repair_failure_before_its_save_rolls_memory_back` covers a failed add, then the user's repair, then a leftover folder at the managed default path, so `ensure_default_worktree` fails with `PathCollision`. After `r` and an unrelated `app.save()`, the state file still holds the refusal and no default row, the folder is untouched, and only the main worktree is registered. The "created, then topology check fails" compensation branch has no direct test: no realistic fixture makes `discover_repository` fail right after a successful `git worktree add`.

### WR-02: The `setsid`-detached remote query outlives the TUI on any exit except a clean quit

**Files modified:** `baude-core/src/git.rs`, `baude/src/app.rs`, `README.md`
**Commit:** 3603312
**Status:** fixed in part. The drop and unwinding paths are fixed. The SIGHUP and SIGTERM half is skipped, with the reason below.
**Applied fix:**
- In `query_remote_head`, the spawned child is now held by a `QueryGroup` guard. Every existing exit still ends through `QueryGroup::end`, the same `cleanup_query_group` order as before: SIGKILL the group while the leader is unreaped, then reap. A guard dropped without being ended, when the worker unwinds, ends the group the same way.
- In the TUI, `PendingDefaultResolution` holds a `QueryWorker`. When one is dropped with its worker still unjoined, it cancels the query and joins the worker. So any path that drops the `App` ends its queries: a quit, an error out of `run()`, or a UI-thread panic unwinding out of `main`, which goes through the panic hook and then the drop. `kill_all` and `poll_default_resolutions` use the same type.
- The README and the `QueryWorker` doc comment now say plainly what is still uncovered.

**Skipped part, with reason:** The TUI still has no SIGHUP or SIGTERM handler. A signal that ends the process without unwinding runs no destructor, so a query's `git` and `ssh` keep running until they exit on their own. Fixing that properly means turning SIGHUP and SIGTERM into a clean quit, which saves state and tears down every session. That changes the TUI's whole process lifecycle, well beyond this finding, and it needs its own design and tests. An `alarm()` watchdog in `pre_exec` was considered and rejected: it would kill only the git leader, never the `ssh` or `git-remote-https` under it.
The daemon half of the finding does not hold for SIGTERM. `bauded` already shuts down gracefully on SIGTERM and Ctrl-C, and dropping the Tokio runtime waits for in-flight `spawn_blocking` refreshes, so each query still ends at its own deadline. Cancelling those on shutdown is IN-03, which is out of scope here.
**Tests:** `remote_query_unwinding_out_of_the_loop_kills_its_group` (baude-core) uses a new test-only `AFTER_QUERY_SPAWN` seam. It panics once the hanging ssh double is running, then asserts the double is gone. `unwinding_with_an_add_pending_reaps_the_query` (baude) unwinds a panic through a closure that owns an `App` with an add pending against a hanging ssh double, never calling `kill_all`, and asserts the double is gone. Both failed with their guard's `Drop` disabled.

### WR-03: `record_remote_head` maps every `update-ref` failure to `ProposalStale` and leaks the child on a stdin write error

**Files modified:** `baude-core/src/git.rs`
**Commit:** e765610
**Status:** fixed: requires human verification
**Applied fix:** On a non-zero exit from `update-ref --stdin`, the HEAD is read again with `observe_head`. The error is `ProposalStale` only when the HEAD no longer equals `expected`. Otherwise it is `unsupported_from_output(OPERATION, &output)`, which carries Git's real failure. If the stdin write fails, stdin is dropped and the child is killed and waited on before returning.
**Tests:** `record_remote_head_reports_a_stale_lock_as_a_git_failure` leaves a stale `refs/remotes/origin/HEAD.lock`, as a crashed git would. It asserts `UnsupportedCommand { operation: "record remote HEAD", .. }` with the lock in its detail, and an unchanged HEAD. It has no version gate, since the symref transaction and the older `symbolic-ref` path both refuse a held lock. The existing `symref_transaction_refuses_a_stale_expected_value` now asserts `ProposalStale` for all three of its real races, where it only asserted `is_err()` before. The EPIPE reap path has no test, because nothing reliably makes git exit before reading one line.

### WR-04: `r` on an unavailable repository parent lost its reopen retry

**Files modified:** `baude/src/app.rs`, `README.md`
**Commit:** 601e8fd
**Status:** fixed: requires human verification
**Applied fix:** As directed, the repository-row `r` binding still refreshes. Both arms of `complete_refresh` now go through a new `recheck_refreshed_primary`, which reconciles the default checkout and saves it. When the remote refuses and a default row exists, the checkout is still checked again. Before, that arm returned with only a message. So `r` is the working retry for an unavailable parent, whatever the remote answers. When health comes back, the message appends "the default checkout is available again, press enter to open it", but only if the row now has `RetryReopen`. Some protections, `Missing` for one, outlive a clean reconcile and need the recovery shown in details. `Enter` on an unavailable repository parent now says "Repair it, then press r on this row to check it again", with the repository's own cause, in place of "not retryable from the TUI". The `SidebarAction::RefreshDefault` doc comment no longer claims Enter reopens an unavailable parent. The README has a bullet saying `r` is the retry.
**Tests:** `refresh_default_is_the_retry_for_an_unavailable_parent` sets up a closed, healthy default checkout. Re-admitting the folder offline with no recorded HEAD and no `origin/main` makes the parent `Unavailable(Other)` while the child has `RetryReopen`, the state the old parent `r` used to reopen. It asserts that Enter's refusal names `r`, that `r` with the remote also refusing (an unfetched default) leaves health `Available` in memory and on disk with "available again" in the message, and that Enter then opens the checkout. The test failed with the Err-arm recheck reverted.

### WR-06: Daemon and TUI disagree on whether `UnsupportedCommand.detail` may reach the user

**Files modified:** `baude-core/src/git.rs`, `baude/src/app.rs`, `bauded/src/api.rs`
**Commit:** 266d6a3
**Status:** fixed
**Applied fix:** Added `DefaultBranchUnavailable::public_message()` in baude-core, with an exhaustive match. It drops `UnsupportedCommand.detail` and uses the Display text for every other variant. The daemon's `public_refresh_refusal` now uses it for every resolve body, and its match still lists every variant, now for the status. In the TUI, `default_unavailable_message`, the three persisted `UnavailableCause::Other` writes in `admit_with`, `refuse_add` and `complete_refresh`, and every transient add or refresh refusal message use it as well.
**Trade-off for review:** The TUI no longer shows local Git stderr for these failures. For WR-03's stale lock the user now sees "installed Git cannot perform record remote HEAD; press n to add it again", where before they saw Git's own "Unable to create ... HEAD.lock: File exists" hint. That is the sensitivity rule the review asked for, and the "installed Git cannot perform" wording is the daemon's existing text. If the lock case needs a clearer hint, that is a follow-up.
**Tests:** `public_message_never_carries_command_detail` (baude-core) and `online_add_shows_no_git_stderr_when_recording_fails` (baude). The second is an online add over a stale `HEAD.lock`. It asserts the message names the operation and contains no `.lock` text, and that nothing was recorded. It failed with the raw error shown. The existing daemon test `public_refresh_refusal_never_formats_command_detail` still passes.

## Out of scope

### WR-05: Impossible-state guard: redundant `HEAD` comparison in `valid_remote_branch`

**File:** `baude-core/src/git.rs:2323-2326`
**Reason:** It is a necessity finding (`**Category:** necessity`). `fix_scope: critical_warning` leaves those out, because removing code is a scope decision for a human. No edit was made.
**Original issue:** `full_ref == format!("refs/remotes/{remote}/HEAD")` is true exactly when `branch == "HEAD"`, which the preceding disjunct already checks.

## Verification

Both gates ran in the main checkout at `266d6a3`, which is the last fix commit. No worktree was used. Each exit code was captured straight from `scripts/gate.sh`, not through a pipe.

- `scripts/gate.sh` (macOS host): exit 0, `gate: all steps passed`, 1335 tests passed and 1 skipped.
- `scripts/gate.sh --linux` (`rust:1-bookworm`, uid 1000): exit 0, `gate: all steps passed`, 1335 tests passed and 1 skipped. This covers the older-git `symbolic-ref` path in WR-03 and the Linux process-group behavior in WR-02.

Per fix, each one also passed `cargo fmt --check` and `cargo clippy --workspace --all-targets -D warnings`, and the new tests were run with their fix reverted to confirm they fail. No test uses a retry. Timing waits are generous upper bounds on ordering, such as "the ssh double is gone within 5 s".

---

_Fixed: 2026-11-30T22:53:40Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
