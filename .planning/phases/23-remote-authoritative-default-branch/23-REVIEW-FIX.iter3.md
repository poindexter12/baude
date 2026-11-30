---
phase: 23-remote-authoritative-default-branch
fixed_at: 2026-11-30T23:26:35Z
review_path: .planning/phases/23-remote-authoritative-default-branch/23-REVIEW.md
iteration: 2
findings_in_scope: 2
fixed: 2
skipped: 0
status: all_fixed
---

# Phase 23: Code Review Fix Report

**Fixed at:** 2026-11-30T23:26:35Z
**Source review:** .planning/phases/23-remote-authoritative-default-branch/23-REVIEW.md
**Iteration:** 2

**Summary:**
- Findings in scope: 2 (WR-01, WR-02)
- Fixed: 2
- Skipped: 0
- Out of scope under `critical_warning`: WR-03, a necessity finding, and IN-01 to IN-06. They stay in REVIEW.md.

`workflow.use_worktrees` is `false`, so both fixes were edited and committed in the main checkout on `gsd/v3.0-default-branch-fidelity`. No worktree was made. Each fix has regression tests built from real git fixtures. Each new or changed test was run against the code without its fix and failed there, then passed with the fix in place.

## Fixed Issues

### WR-01: A stale `HEAD.lock` or other failed `update-ref` now reads "installed Git cannot perform record remote HEAD", and on a failed add that text is saved

**Files modified:** `baude-core/src/git.rs`, `baude/src/app.rs`, `bauded/src/api.rs`
**Commit:** 1a66a76
**Status:** fixed
**Applied fix:** Added a `DefaultBranchUnavailable::RecordFailed { remote, lock_held, detail }` variant. `record_remote_head` now returns it through a new `record_failed` helper on both write paths when Git refuses and the HEAD did not change: the symref transaction on git 2.46 and later, and `symbolic-ref` on older git. `lock_held` is whether `<common_dir>/refs/remotes/<remote>/HEAD.lock` exists. `detail` keeps Git's stderr, and only Display shows it. `public_message()` gives fixed text. With a held lock it names `refs/remotes/<remote>/HEAD.lock` and says to delete it if no git command is running, then refresh. Otherwise it says to check the repository's permissions and free disk space, then refresh. Neither text says the installed Git lacks the feature. The daemon's `public_refresh_refusal` answers the variant with 409. The TUI already routes every refusal through `public_message()`, so it needed no code change. Spawn and stdin I/O failures still return `UnsupportedCommand`, because there Git never got as far as refusing the write.
**Tests:**
- `record_remote_head_reports_a_stale_lock_as_a_git_failure` now asserts `RecordFailed { remote: "origin", lock_held: true }` with the lock in `detail`. It also asserts the public text names `refs/remotes/origin/HEAD.lock exists`, does not contain "cannot perform", and carries no local path.
- New: `record_remote_head_reports_an_unwritable_ref_directory_without_a_lock` makes `refs/remotes/origin` mode 0555, so Git refuses the write with no lock held. It asserts `lock_held: false` and a permissions text with no `.lock` and no "cannot perform". It first checks that the mode actually stops a write, so it does not run as root, where directory modes do not apply. The check found the mode in force on macOS and on the Linux gate, git 2.39.5, so the assertions ran on both.
- `online_add_shows_no_git_stderr_when_recording_fails`: the old assertion, which wanted "cannot perform" and no `.lock`, is replaced. The message must now name the lock and must not contain "cannot perform", Git's "File exists", or the lock's absolute path.
- `public_message_never_carries_command_detail` adds a `RecordFailed` case.
- New daemon test: `public_refresh_refusal_names_a_held_lock_without_git_stderr`, which checks for a 409 that names the lock and contains no stderr or path.
- Reverting only the two `record_failed` call sites back to `unsupported_from_output` failed all three behavioral tests.

### WR-02: On a removed-primary repository, a refresh clears only `Unavailable(Other)`; any other cause survives every `r`, while Enter now tells the user to press `r`

**Files modified:** `baude/src/app.rs`
**Commit:** 7933860
**Status:** fixed: requires human verification
**Applied fix:** Added `App::clear_removed_primary_health`. When a repository is `Unavailable` for any cause, it sets it `Available` and saves through `save_refresh_change`, and it saves nothing if the repository is already Available. In `complete_refresh` it is called from both arms:
- The Ok arm calls it in place of the old block that cleared only `Other`.
- The Err arm now checks `removed_primary` first. It clears the health, then shows the refusal without saving it, and a failed save is added to that message. After that, the existing `available` short-circuit and the failed-add path run as before.

The wrong comment is gone. The helper's doc comment now says the accurate thing: admission sets a repository Available before deciding anything else, and a refresh now repairs as much. The review's optional extra, resetting health inside removal when the primary is removed, was not done. It is outside the finding's file list and it predates this phase.
**Tests:** A shared fixture, `removed_primary_with_a_reconcile_cause`, builds the review's exact sequence. The main worktree is on a `work` branch, so admission creates a managed linked default checkout for `main`. That folder is deleted outside baude, and `r` reconciles it to `Unavailable(Missing)`. The fixture asserts the cause is a real reconcile cause, not `Other`. Then `D` removes the default row, and the fixture asserts that `removed_primary` was recorded and no default row is left.
- `refresh_default_clears_a_reconcile_cause_on_a_removed_primary_repository`: `r` against a resolving remote. It asserts health is `Available` in memory and on disk, the parent is `ActionKind::Repository` again, the removed default stays removed, and the message says "stays removed".
- `refresh_default_refusal_clears_a_reconcile_cause_on_a_removed_primary_repository`: `r` against a remote that names an unfetched `renamed` default, with nothing recorded. It asserts the refusal message says `git fetch origin`, health is `Available` in memory and on disk, and nothing was recorded.

Both were written before the fix and failed there with `left: Some(Unavailable(Missing))`.

## Out of scope

### WR-03: Impossible-state guard: redundant `HEAD` comparison in `valid_remote_branch`

**File:** `baude-core/src/git.rs:2394-2395`
**Reason:** This is a necessity finding (`**Category:** necessity`). `fix_scope: critical_warning` leaves those out, because removing code is a scope decision for a human. No edit was made.
**Original issue:** `full_ref == format!("refs/remotes/{remote}/HEAD")` is true exactly when `branch == "HEAD"`, which the disjunct before it already checks.

## Verification

Both gates ran in the main checkout at `7933860`, the last fix commit, one after the other so they did not compete for the loaded host. No worktree was used. Each exit code was captured straight from `scripts/gate.sh`, with output sent to a log file and not through a pipe.

- `scripts/gate.sh` (macOS host): exit 0, `gate: all steps passed`, 1339 tests passed and 1 skipped.
- `scripts/gate.sh --linux` (`rust:1-bookworm`, uid 1000, git 2.39.5): exit 0, `gate: all steps passed`, 1339 tests passed and 1 skipped. This covers WR-01's older-git `symbolic-ref` path. A separate container run with `--no-capture` confirmed that the unwritable-directory test ran its assertions and did not take its root early return.

The 1 skipped test is the same one skipped in iteration 1. Each fix also passed `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings` before its commit. No test uses a retry or a wall-clock bound.

---

_Fixed: 2026-11-30T23:26:35Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 2_
