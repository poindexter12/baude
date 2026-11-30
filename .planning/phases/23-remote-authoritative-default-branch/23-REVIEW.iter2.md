---
phase: 23-remote-authoritative-default-branch
reviewed: 2026-11-30T22:26:17Z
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
  critical: 1
  warning: 6
  info: 4
  total: 11
  necessity: 2
status: issues_found
---

# Phase 23: Code Review Report

**Reviewed:** 2026-11-30T22:26:17Z
**Depth:** standard
**Files Reviewed:** 8
**Status:** issues_found

## Summary

The review covered the diff from `3a673c1` to HEAD across the listed files: the bounded `ls-remote --symref` query and its process-group handling, the propose/apply split and its stale rechecks, `record_remote_head`, the TUI add/refresh worker and its UI-thread completion, the daemon `refresh-default` endpoint and its slot/reservation handling, and the README.

The core git layer holds up. The group kill only fires while the leader is unreaped (`waitid WNOWAIT`), so `-pgid` cannot reach a reused group. Nothing else in the workspace calls `waitpid(-1)`; `pty.rs` reaps only its own pid. Remote-supplied branch names pass `check-ref-format` before they reach the `update-ref --stdin` line. Apply rechecks identity, the immediate HEAD, the relied target and the tracking commit. No path formats ls-remote stderr (`RemoteSilence::Unreachable.detail`) for the user.

The defects are in the TUI refresh completion and the edges around it:

- A failed refresh writes durable `Unavailable` health onto a healthy repository whose default checkout was removed with `D`, and a later successful refresh never clears it (CR-01).
- The save-only repair path leaves in-memory state half-mutated when it fails, and the next unrelated save persists it.
- The `setsid` query outlives the TUI on SIGHUP, SIGTERM or a panic.
- `record_remote_head` reports every `update-ref` failure as "metadata changed".
- `r` on an unavailable parent no longer offers the reopen retry it used to.

Necessity was assessed with `necessity-review.md` (read successfully).

## Narrative Findings (AI reviewer)

## Critical Issues

### CR-01: Failed refresh persists `Unavailable` on a healthy repository whose default checkout was removed, and a successful refresh never clears it

**File:** `baude/src/app.rs:7348-7371` (Err arm), `baude/src/app.rs:7277-7294` (Ok arm)
**Issue:** The Err arm of `complete_refresh` treats "no `PrimaryDefault` row" as "this is a failed add". It writes `RepositoryHealth::Unavailable(Other(error))` and saves. But a repository whose default checkout the user removed with `D` also has no primary row. The README section "After removing the default checkout" describes that state: the repository stays `Available` with its other rows. The Ok arm checks `suppression::removed_primary` for this case. The Err arm skips that check.

Several errors are online-only, so the offline path never hits them:
- `UnfetchedRemoteDefault`: the remote renamed its default, nothing is recorded, and offline would fall back to `origin/main`.
- `DirectRemoteHead`.
- A transient `UnsupportedCommand`.

One `r` press that hits any of these flips the repository to `Unavailable` on disk. While it is unavailable, `w` on the parent is refused (`ActionKind::Unavailable`, then `Refuse(UnavailableBranch)`) and so is Enter.

The repair does not work either. After `git fetch`, the next `r` succeeds and reaches the Ok arm's `removed_primary` branch, which returns without touching health. Health is only ever reset by `admit_with` (line 2722) or `reconcile_primary` (line 3533), and a repository with no primary reaches neither. The repository stays unavailable until the user reopens the removed folder or, if the folder was deleted, removes the whole repository row with `D`.

This contradicts the stated invariant in the same function ("Health comes only from reconciling the default checkout, never from the refresh").
**Fix:** Gate the Err arm on the same suppression check, and never downgrade a repository that is currently `Available`:
```rust
Err(error) => {
    if primary.is_some()
        || suppression::removed_primary(&persist::config_dir(), &fresh.common_dir).is_some()
        || matches!(
            self.repository_state.repositories.iter().find(|s| s.key == repository).map(|s| &s.health),
            Some(RepositoryHealth::Available)
        )
    {
        self.set_message(format!("{name}: {error}"));
        return;
    }
    // failed-add repair state only from here
    ...
}
```
Add a regression test: remove the default checkout with `D`, make the remote name an unfetched branch, press `r`, and assert the persisted health is still `Available`.

## Warnings

### WR-01: Save-only repair leaves in-memory state half-mutated on any `?` failure, and the next save persists it

**File:** `baude/src/app.rs:2703-2722`, `baude/src/app.rs:2814-2842` (called from `complete_refresh`, `baude/src/app.rs:7300-7309`)
**Issue:** `admit_with` first sets `repository.health = RepositoryHealth::Available` (line 2722) and may allocate checkout keys. Only after that does it reach several `?` exits:
- `git::ensure_default_worktree(...)?`, which can fail with `PathCollision`, `HeldByOtherWorkspace` or `GitCommand`.
- `git::discover_repository(&record.path)?`.
- The `bail!("fresh Git topology did not verify ...")`.
- `require_same_checkout_path(...)?` and `validate()?`.

`state_before` is restored only inside `save_admission_only`, so none of these exits roll back. On the refresh repair path the repository is durably `Unavailable` but becomes `Available` in memory, with no default row and `persistence_dirty` still false. The next unrelated save (closing a session, for example) writes `Available` to disk.

There is a second problem when `ensure_default_worktree` returned `CreatedManaged` and the later `discover_repository`/topology check fails. The managed worktree is then left registered and uncompensated, which is the exact `ExistingLinked` misclassification `compensate_created_default_worktree` exists to prevent.
**Fix:** In the `SaveOnly` mode, wrap the derivation in a closure and on any `Err` restore `self.repository_state = state_before` (compensating `created` when set) before propagating. Alternatively, move the `health = Available` write so it happens only after derivation succeeds.

### WR-02: The `setsid`-detached remote query outlives the TUI and daemon on any exit except a clean quit

**File:** `baude-core/src/git.rs:2219-2229` (setsid), `baude/src/app.rs:7404-7415` (`cancel_default_resolutions`, reached only from `kill_all`), `baude/src/main.rs:621-622`
**Issue:** `setsid` deliberately gives `git ls-remote` and its `ssh` their own session with no controlling terminal, so they never receive the terminal's SIGHUP. The deadline is enforced only by the worker's poll loop, and the cancel runs only from `kill_all` on a normal `run()` return. The TUI installs no SIGHUP/SIGTERM handler; `main.rs` only sets a panic hook. If the terminal window closes, the process is sent SIGTERM, or the TUI panics, the worker thread dies but the git/ssh group keeps running with no bound. The README calls out one case: an ssh waiting on an unapproved 1Password sign request "never answers". The same applies to `bauded` on SIGTERM, which has no cancel handle at all (`RemoteQuery::within(target.bound)` in `run_refresh_default`). This undoes the "bounded" guarantee the phase advertises exactly in the abnormal-exit cases.
**Fix:** Track live query pgids in a process-wide registry and kill them from the panic hook and from a SIGHUP/SIGTERM handler. Alternatively, have the child arm a watchdog: run git under a tiny wrapper that `alarm(bound)`s, or `prctl(PR_SET_PDEATHSIG)` on Linux, combined with a kqueue `NOTE_EXIT` watcher on macOS. At minimum, document that an abnormal exit can orphan the query.

### WR-03: `record_remote_head` maps every `update-ref` failure to `ProposalStale`, and leaks the child on a stdin write error

**File:** `baude-core/src/git.rs:2502-2519`
**Issue:**
1. Any non-zero exit of `git update-ref --no-deref --stdin` is reported as `ProposalStale { "recorded remote HEAD changed while recording" }`. A stale `refs/remotes/origin/HEAD.lock` left by a crashed git, a permission error or a full disk all produce the same message ("repository metadata changed while the remote was being asked ... nothing was recorded"). The user is pointed at a race that never happened. The lock-file case is persistent, so every refresh fails with the misleading text forever.
2. If `stdin.write_all` fails (EPIPE when git exits early), the `?` returns without waiting on `child`, leaving a zombie. In the long-lived `bauded` these accumulate.
**Fix:** Distinguish a CAS failure from other failures. Parse stderr for git's "expected symref"/"is at ... but expected" text, or recheck `observe_head` after the failure and return `ProposalStale` only if the observed state differs from `expected`. Otherwise return `unsupported_from_output(OPERATION, &output)`. On a write error, call `let _ = child.kill(); let _ = child.wait();` before returning.

### WR-04: `r` on an unavailable repository parent silently lost its reopen retry; the doc comment claims Enter still reopens, but Enter is refused

**File:** `baude/src/app.rs:350-355`, `baude/src/app.rs:431-438`
**Issue:** Before this phase, `r` on a repository parent used the parent's `default_capability`. For `RetryReopen` that dispatched `SidebarAction::RetryReopen`, then `open_local_target`, which reopens the default checkout. The new `_ if view.repository_parent => SidebarAction::RefreshDefault` arm comes before the capability match, so that retry is no longer reachable from the parent. The doc comment says "Enter on the parent still reopens". For an unavailable parent, though, Enter maps to `Refuse(SidebarRefusal::UnavailableReopen)` (line 400-405), whose text says the state "is not retryable from the TUI". That message is now wrong whenever the default child has `RetryReopen`. A refresh does not substitute: when the remote errors and a primary exists, `complete_refresh` returns before `reconcile_primary` (line 7348-7351), so nothing is retried.
**Fix:** Either keep the retry on the parent with `RetryReopen` (refresh first, then fall through to `open_local_target` on success), or update the `UnavailableReopen` refusal text for repository parents to send the user to the default child row's `r`. Then correct the doc comment.

### WR-05: Impossible-state guard: redundant `HEAD` comparison in `valid_remote_branch`

**File:** `baude-core/src/git.rs:2323-2326`
**Category:** necessity
**Issue:** `full_ref` is built as `format!("refs/remotes/{remote}/{branch}")` on line 2323, so `full_ref == format!("refs/remotes/{remote}/HEAD")` is true exactly when `branch == "HEAD"`. The preceding disjunct already checks that. The third clause guards nothing and allocates a second string on every call.
**Fix:** Drop the third disjunct:
```rust
if branch.is_empty() || branch == "HEAD" {
    return Ok(false);
}
```

### WR-06: Daemon and TUI disagree on whether `UnsupportedCommand.detail` (Git stderr) may reach the user; the TUI persists it to state

**File:** `baude/src/app.rs:7118`, `baude/src/app.rs:7363`, `baude/src/app.rs:81-83` vs `bauded/src/api.rs` (`public_refresh_refusal`)
**Issue:** The daemon deliberately never formats `UnsupportedCommand.detail`, on the grounds that Git stderr "can carry a credential-bearing URL". The TUI's `refuse_add` and `complete_refresh` take the opposite line. They store `error.to_string()` in `UnavailableCause::Other`, which is written to the state file, and show it through `default_unavailable_message`. For `UnsupportedCommand` that Display string includes the full local-git stderr. ls-remote stderr itself never reaches this path; only local probes do. Even so, the two front-ends now apply opposite sensitivity rules to the same value, and the TUI writes it to disk.
**Fix:** Add a `DefaultBranchUnavailable::public_message()` (or equivalent) in baude-core that omits `detail`, and use it in both the TUI and the daemon. Keep `detail` only for debug logging.

## Info

### IN-01: Impossible-state guard: `remote_observed_head` is always `Some` on the online path

**File:** `baude-core/src/git.rs:1265-1271`
**Category:** necessity
**Issue:** Every `Resolution` produced under `Contact::Online` sets `remote_observed_head: Some(observed)`: every return in `decide_online` (lines 1567-1660) and the online arm of `name_fallback` (line 1546). The `let Some(observed_head) = ... else { UnsupportedCommand }` in `propose_remote_default_branch` cannot fire. The invariant is a judgment about future edits, so this is Info.
**Fix:** Encode it in the type, for example separate `OfflineResolution`/`OnlineResolution` structs, or keep the guard as a `debug_assert!` plus `expect`.

### IN-02: `pinned_in_context` is never pruned

**File:** `baude/src/app.rs:877`, `baude/src/app.rs:2020-2022`, inserts at `7064`, `7129`, `7188`
**Issue:** Keys stay pinned after their repository is removed. `next_repository_key` is monotonic, but a failed save restores `repository_state = before`, which also rewinds that counter. A key pinned in `complete_add` after a rolled-back admission could therefore be reallocated and pin an unrelated repository into the folder context.
**Fix:** Remove the key from `pinned_in_context` when a repository row is removed, and pin only after a successful save.

### IN-03: The daemon refresh has no cancellation, so shutdown waits on it

**File:** `bauded/src/api.rs` (`run_refresh_default`, `git::RemoteQuery::within(target.bound)`)
**Issue:** The daemon never takes a `cancel_handle()`. A Tokio runtime shutdown blocks on in-flight `spawn_blocking` refreshes for up to the bound plus the local git time. This is bounded, but it is unlike the TUI, which cancels on quit.
**Fix:** Keep the `RemoteQueryCancel` handles in `DefaultRefreshSlots` and cancel them on shutdown.

### IN-04: `compensate_created_default_worktree` runs unscoped git

**File:** `baude-core/src/git.rs:5162-5195`
**Issue:** The new compensation goes through the existing `remove_added_worktree`, which uses a bare `Command::new("git")`. It does not use `scoped_git`, so an inherited `GIT_DIR`/`GIT_WORK_TREE` (for example, baude launched from a git hook) still redirects it. This phase introduced `scoped_git` precisely to close that hole for the default-branch path.
**Fix:** Build the command with `local_git(main_worktree)`.

---

_Reviewed: 2026-11-30T22:26:17Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
