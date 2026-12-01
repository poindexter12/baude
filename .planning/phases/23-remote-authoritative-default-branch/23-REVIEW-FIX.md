---
phase: 23-remote-authoritative-default-branch
fixed_at: 2026-11-30T23:58:00Z
review_path: .planning/phases/23-remote-authoritative-default-branch/23-REVIEW.md
iteration: 3
findings_in_scope: 1
fixed: 1
skipped: 0
status: all_fixed
---

# Phase 23: Code Review Fix Report

**Fixed at:** 2026-11-30T23:58:00Z
**Source review:** .planning/phases/23-remote-authoritative-default-branch/23-REVIEW.md
**Iteration:** 3

**Summary:**
- Findings in scope: 1 (WR-01)
- Fixed: 1
- Skipped: 0
- Also fixed on request, outside `critical_warning`: IN-09 (doc comment) and IN-07 (the "then refresh" wording only).
- Out of scope under `critical_warning`: WR-02, a necessity finding, and IN-01 to IN-06 and IN-08. They stay in REVIEW.md, as does the README half of IN-07.

`workflow.use_worktrees` is `false`, so all fixes were edited and committed in the main checkout on `gsd/v3.0-default-branch-fidelity`. No worktree was made. Each behavioral change has regression tests built from real git fixtures with a real stale `refs/remotes/origin/HEAD.lock`, and each new or changed test was run against the code without its fix and failed there.

## Fixed Issues

### WR-01: When the local apply of a refresh proposal fails, `r` skips the default-checkout recheck and the removed-primary clear

**Files modified:** `baude/src/app.rs`
**Commit:** 31d0617
**Status:** fixed: requires human verification
**Applied fix:** `complete_refresh` now folds the apply into the result before it branches: `result.and_then(|proposal| git::apply_default_branch_proposal(&fresh, &proposal))`. The Ok arm now receives the applied `DefaultBranch` and is otherwise unchanged. An apply refusal, whether `RecordFailed` from a held lock, `ProposalStale`, or `UnsupportedCommand` on a spawn failure, now takes the Err arm exactly as a resolve refusal does:
- With a default row, `recheck_refreshed_primary` runs, so `r` is the retry that Enter's refusal and the README name.
- On a removed-primary repository, `clear_removed_primary_health` runs, so the saved cause is cleared.
- On a failed-add repository, which is already `Unavailable`, the apply refusal is saved as its cause with the checked convention, and the message ends "fix it, then press r on the repository row". This matches what that branch already did for a resolve refusal. The review asked to confirm this choice; the reasoning is that the repository is already refused and the newest cause is the one the user has to fix. A new test pins it.

The old apply-failure message suffix "; press r to ask again" is gone with the early return. The refusal text now goes through the same message paths as every other refusal. No existing test asserted the old suffix. Comments in the Err arm and on `complete_refresh` now say the apply refusal takes this arm.

**Tests**, all in `baude/src/app.rs`, sharing a new `plant_stale_origin_head_lock` helper that writes an empty `refs/remotes/origin/HEAD.lock` into the repository's Git directory:
- `refresh_default_rechecks_the_default_checkout_when_recording_fails`: a managed linked default checkout. Its folder is renamed away, and `r` saves the repository `Unavailable(Missing)`, in memory and on disk; the test asserts both. The folder is renamed back, the origin's HEAD moves to a fetched `release`, and the lock is planted. `r` must leave the repository `Available` in memory and on disk, keep the default row, name `refs/remotes/origin/HEAD.lock exists`, and record nothing, so `origin/HEAD` stays `main`.
- `refresh_default_clears_a_removed_primary_repository_when_recording_fails`: the existing `removed_primary_with_a_reconcile_cause` fixture, then the same remote move and lock. `r` must make the repository `Available` in memory and on disk, keep the removed default removed, name the lock, and record nothing.
- `refresh_default_saves_a_recording_failure_on_a_failed_add`: a failed add, its remote repaired, and the lock planted. `r` must save `Unavailable(Other)` naming the lock in memory and on disk, end the message with the row's repair, derive no default row, and record nothing. After the lock is deleted, the next `r` must derive the default row and leave the repository `Available`.

Without the fix, the first two failed with `left: Some(Unavailable(Missing))`, `right: Some(Available)`. The third failed because the saved cause was still the old "no default branch found" refusal and the message read "...then refresh; press r to ask again". With the fix, all three pass alongside the 19 existing removed-primary, failed-add and WR-04 retry tests.

### IN-09: `clear_removed_primary_health`'s doc comment states an invariant the code does not hold

**Files modified:** `baude/src/app.rs`
**Commit:** 31d0617, together with WR-01, since both edits are in the same function's neighborhood
**Status:** fixed
**Applied fix:** Done on request while in that code. The doc comment no longer says that with no default row there is no checkout to be unavailable, or that the saved cause is one of only two kinds. It now says repository health is the last observation admission, reopen or refresh wrote, including a cause from reopening a sibling checkout. With no default row a refresh resets it to Available, as admission and a successful reopen do, and a sibling's own protection stays on that sibling's row. The matching inline comment in the Ok arm was reworded the same way. Comment only, so no test.

### IN-07: The `RecordFailed` text says "then refresh" where the action on a failed add is `n`

**Files modified:** `baude-core/src/git.rs`, `baude/src/app.rs`
**Commit:** c2832c9
**Status:** fixed, wording half only
**Applied fix:** Done on request as the one-line change: the two texts in `record_failed_message` now end "then try again" in place of "then refresh". Each is a single string literal in one function. On the add path the message now reads "...delete it, then try again; press n to add it again", so it no longer names a refresh of a row that was never saved. "then try again" stays accurate for the refresh path and the daemon's 409. `online_add_shows_no_git_stderr_when_recording_fails` now also asserts that the add message contains no "refresh" and ends "then try again; press n to add it again". It fails on the old wording. The core `record_remote_head` tests and the daemon's `public_refresh_refusal` tests assert on the lock text, not the ending, and still pass.
**Not done:** the README half of IN-07 adds the failed HEAD write to the daemon's 409 list and mentions a held `HEAD.lock` in the online section. That is not a one-line change and was not requested, so it stays open in REVIEW.md. The fuller restructuring the review suggested, where each front end appends its own action, was not done for the same reason.

## Out of scope

### WR-02: Impossible-state guard: redundant `HEAD` comparison in `valid_remote_branch`

**File:** `baude-core/src/git.rs:2431-2432`
**Reason:** This is a necessity finding (`**Category:** necessity`). `fix_scope: critical_warning` leaves those out, because removing code is a scope decision for a human. No edit was made.
**Original issue:** `full_ref == format!("refs/remotes/{remote}/HEAD")` is true exactly when `branch == "HEAD"`, which the disjunct before it already checks.

## Verification

Both gates ran in the main checkout at `c2832c9`, the last fix commit, one after the other so they did not compete for the loaded host. No worktree was used. Each exit code was captured straight from `scripts/gate.sh`, with output sent to a log file and not through a pipe.

- `scripts/gate.sh` (macOS host): exit 0, `gate: all steps passed`, 1342 tests run, 1342 passed and 1 skipped.
- `scripts/gate.sh --linux` (`rust:1-bookworm`, uid 1000): exit 0, `gate: all steps passed`, 1342 tests run, 1342 passed and 1 skipped. All four new or changed lock tests are listed as PASS in that run, so they ran on the image's older Git too, which writes the remote HEAD through `symbolic-ref`.

The suite grew from 1339 to 1342 tests, the three new WR-01 tests. The 1 skipped test is the same one skipped in earlier iterations. Each fix also passed `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` before its commit, and both commits went through the repository's hooks. No test uses a retry or a wall-clock bound. The tests assert on fixture state and message text only.

---

_Fixed: 2026-11-30T23:58:00Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 3_
