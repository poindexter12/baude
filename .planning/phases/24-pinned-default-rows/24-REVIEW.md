---
phase: 24-pinned-default-rows
reviewed: 2026-12-03T10:52:24Z
depth: standard
iteration: 2
scope: 09dd149..b70b655 (fix commits for WR-01..WR-06), planning files excluded
files_reviewed: 10
files_reviewed_list:
  - baude-core/src/default_row.rs
  - baude-core/src/lifecycle.rs
  - baude-core/src/removal.rs
  - baude/src/app.rs
  - baude/src/hierarchy.rs
  - baude/src/remote.rs
  - baude/src/ui.rs
  - bauded/src/api.rs
  - bauded/src/main.rs
  - bauded/src/manager.rs
findings:
  critical: 0
  warning: 4
  info: 4
  total: 8
  necessity: 0
status: issues_found
---

# Phase 24: Code Review Report (re-review, iteration 2)

**Reviewed:** 2026-12-03T10:52:24Z
**Depth:** standard
**Files Reviewed:** 10
**Status:** issues_found

## Summary

Scope was `git diff 09dd149..HEAD -- . ':!.planning'`, the six fix commits da0fb80, 501c2e9, 71d12d6, eda938d, 6d71e17 and b70b655. I read them against the iteration 1 review, 24-REVIEW-FIX.md and the repo CLAUDE.md. Every finding below traces to code those commits changed, or to code whose meaning they changed. Info items IN-01..IN-04 from iteration 1 are not repeated. None of the fixes made them worse.

### Status of iteration 1 findings

| ID | Fixed in code? | Notes |
|----|----------------|-------|
| WR-01 | Yes, the silent write is gone | `RemovalReport::same_action` compares `primary_suppressed` in both clients (`app.rs:5041`, `manager.rs:1946`). The modal the user is sent back to never shows the difference, so the second confirm is just as uninformed as before. See WR-01 below. |
| WR-02 | Yes | `describe_default(.., None)` returns `None`, and both `forget_default_row`s keep the row and mark it due. Keeping a stale row opens a new gap, see WR-02 below. It also made an existing test vacuous, see WR-04 below. |
| WR-03 | Yes | The poll reserves only to commit, through `reserve_unchanged_since`. Grant and bump are atomic under `held` (`lifecycle.rs:2894-2898`). Our own grant is the only bump possible between `reserve` and the `generation + 1` read, because the guard is held. Every daemon reserve call runs under the manager lock (all 15 sites in `manager.rs` go through `self.`/`manager.`), so the `is_reserved` + `generation` read at `manager.rs:706-719` is atomic with respect to grants. **A poll cannot commit over a reserving user action.** **Starvation:** the poll starves only if a grant lands inside every gather window. No daemon path reserves periodically: the recovery reconcilers run at load, and refresh reserves only at commit, under the lock. So the poll cannot starve in practice. The failure-memo paths skip the generation check, see WR-03 below. |
| WR-04 | Yes | Enter, the online add and refresh stat before discovery or gather. Offline admission publishes with `checked_at_ms: 0`. |
| WR-05 | Yes | `meta_poll_loop` runs no Git, and `default_row_poll_loop` has its own thread. **Lock order:** the default pass takes manager, then `held`, then `generations`. The metadata loop takes manager and push one after the other, never nested. Guard drops take only `held`. I found no inversion. `Manager::poll` touches only `sessions` (and `poll_meta` does not write `branch`), so its new concurrency with the unlocked gather changes no default-row input. Shutdown: `running` is never cleared in production and the threads are detached, which is fine for a process-lifetime daemon. |
| WR-06 | Yes, for the case the test covers | `StagedRowFields` carries `before`/`after`, and `revert_reverified_lifecycle` restores lifecycle, intent and health. Restore Phase A is synchronous, and `active_restore_checkouts` excludes a `Protected` row because its health is `Unavailable` (`repository.rs:441`). So the "unless something changed the row since" guard does not trip during restore today. When it does trip, it leaves a half-reverted row, see IN-01 below. |

### New issues

- The WR-01 recheck sends the user back to a modal identical to the one they just confirmed (WR-01).
- WR-02's kept-but-due entries can name a row a removal just deleted. Enter on the parent trusts the entry without rechecking and shows a wrong refusal (WR-02).
- The poll's failure-memo paths bypass the new generation rule (WR-03).
- WR-02 silently turned an existing restore assertion into `None == None` (WR-04).

No structural (fallow) findings were provided. I read the necessity rubric, and no finding met its evidence rule.

## Warnings

### WR-01: The WR-01 recheck redraws a confirmation that never shows the default being suppressed, so the second confirm writes `suppress_primary` just as blind

**File:** `baude/src/app.rs:6886-6897`, `baude/src/ui.rs:3005` (`remove_project_confirmation_lines`), `baude/src/ui.rs:2870` (`remote_removal_confirmation_lines`), `bauded/web/removal.js:177` (`confirmationView`)
**Issue:** `same_action` now refuses when `primary_suppressed` differs. On `Recheck` the TUI installs the fresh report and says "rows changed since the preview; review the refreshed confirmation". No surface renders `primary_suppressed`, though: `grep primary_suppressed` finds no non-test use in `ui.rs`, `remote.rs` or `bauded/web/`. Planned clearings use one `SuppressionAdded` kind for both `suppress` and `suppress_primary`, so the rows, runtimes, paths and cleared lines are byte-identical. The user sees the same modal under a message claiming the rows changed. As `default_row_d_after_a_tick_made_the_row_the_default_again_asks_again` shows, a second Enter then writes `suppress_primary`. That is the outcome WR-01 described ("the user confirmed an ordinary worktree removal"), with one extra keypress. D-05 says the confirmation must never promise less than the run performs. The promise is still not on screen. The PWA has the same gap: its 409 path redraws `confirmationView(report)`, which does not read the field.
**Fix:** Render the field in both confirmations and use a specific recheck message, for example:
```rust
// ui.rs, remove_project_confirmation_lines / remote_removal_confirmation_lines
if !report.primary_suppressed.is_empty() {
    lines.push(String::new());
    lines.push(truncate("Removes the repository's default checkout; baude will not recreate it until its folder is opened again:", width));
    for key in &report.primary_suppressed {
        lines.push(entry(&row_name(key)));
    }
}
```
Do the same in `removal.js` `confirmationView`. In `app.rs:6894`, say "this row is now the repository's default" when only `primary_suppressed` differs. Extend the WR-01 tests to assert the refreshed modal's lines contain that text.

### WR-02: A kept-but-due entry can name a removed row, and Enter on the parent trusts it without rechecking

**File:** `baude/src/app.rs:9828-9837` (`open_default_slot`), `baude/src/app.rs:5098-5106` (removal `forget_default_row`), `baude-core/src/default_row.rs:1609-1620` (`Held` arm of `describe_default`)
**Issue:** Before 71d12d6, a committed removal dropped the entry. `open_default_slot` then saw `default_row(repository).is_none()` and ran `transition_default` first, which its doc comment promises: "so the answer is never a guess". Now the entry is kept with `checked_at_ms = 0`, and `open_default_slot` tests only for absence, so it acts on the stale row. Concrete sequence in the TUI:
1. D on the repository's default checkout `K`, then confirm. The row is dropped, `forget_default_row` keeps `Checkout(K)`, and `select_after_removal` selects the parent (`SelId::Repository`).
2. Enter on the parent before `check_default_rows` reaches this repository. That can happen within the same loop iteration, or up to N completed checks later when other repositories are due first, for example after a suppression lift marked every entry due. `default_row` is `Some(Checkout(K))`, so no transition runs.
3. `describe_default` returns `None` because `row_of(K)` is gone, so `open_default_slot` returns `true`. `action_checkout()` is then `None`, and the user is told "its default checkout is unavailable. Open details with i, repair the reported Git topology". The real state is `Removed`, and nothing needs repair.

The fix report records that making Enter transition a due repository was tried and reverted because it broke `pending_default_save_failure_after_adoption_rolls_back`. The gap above is what that revert left. A kept `Held { retained: Some(K) }` whose `K` was removed has the same root. `describe_default` copies `retained` into `checkout` without checking the row exists, so `GET /rows` and the sidebar serve a dangling checkout key, with `path: None`, until the next pass.
**Fix:** In `open_default_slot`, run the transition when the entry is due, not only when it is absent, or at least when the description does not resolve:
```rust
let fingerprint = self.repository_paths(repository)
    .map(|(_, common)| default_row::head_fingerprint(&common));
let stale = self.default_row(repository).is_none()
    || self.default_description(repository).is_none()
    || fingerprint.is_some_and(|f| self.default_row_due(repository, &f));
if stale { let _ = self.transition_default(repository); }
```
Then fix the test that broke instead of reverting. In `describe_default`, filter `retained` by existence, `retained.filter(|key| row_of(state, *key).is_some())`. Add a test that confirms D on the default and immediately presses Enter on the selected parent, then expects the `Removed` message.

### WR-03: The poll's failure-memo paths bypass the generation rule that WR-03 introduced

**File:** `bauded/src/manager.rs:720-739` (`poll_default_rows`, the gather-error and stage-error arms)
**Issue:** WR-03 replaced "hold the reservation across the gather" with "discard the facts if the generation moved". Only the success path at `manager.rs:749-763` checks the generation. The two error arms call `lock(shared).refuse_default(candidate.repository, fingerprint, &error)` with no reservation and no generation check. Before 501c2e9 these arms ran under the reservation, so no reserving user action could have committed in between. Now one can. `refuse_default` (`manager.rs` near 5468) then overwrites the entry. It writes the poll's step-1 `fingerprint`, taken before the user action, and `checked_at_ms: now`. That undoes the `mark_default_due` the user action's `forget_default_row` just set. Two cases:
- **Gather error during a removal.** A removal reserves after step 2 and commits while the gather runs, and the gather then errors. The repository is no longer due. If the removal changed no file that `head_fingerprint` stats, the stale entry stays "fresh" for `DEFAULT_RECHECK_MS` (30 s). Example: a row dropped with `suppress_primary` while its path is kept, since suppression lives in the config dir, outside the fingerprint. For that window `GET /rows` describes `Checkout(K)` for the removed `K`, which reads as no default, instead of `Removed`.
- **Stage error after a repository removal.** A `POST /removals` on the parent commits during the gather. `stage_default_facts` then fails on the missing repository row, and `refuse_default` inserts a cache entry for a repository that no longer exists. That breaks the "A repository no longer in state loses its entry" rule `forget_default_row` now documents. The entry is also logged as a default-row failure.
**Fix:** Apply the same rule before recording a failure:
```rust
Err(error) => {
    let mut manager = lock(shared);
    if manager.repository_reservations.is_reserved(candidate.repository)
        || manager.repository_reservations.generation(candidate.repository) != generation
    {
        manager.mark_default_due(candidate.repository);
    } else {
        manager.refuse_default(candidate.repository, fingerprint, &error);
    }
    continue;
}
```
Use it in both arms. Add a test that parks at `Gathered`, removes the repository through `POST /removals`, makes the gather or stage fail, and asserts no cache entry remains.

### WR-04: WR-02 made the memory-equals-disk assertion in an existing restore test vacuous

**File:** `baude/src/app.rs:24206-24233` (`default_row_restore_two_active_rows_publish_nothing_until_the_write`)
**Issue:** The test computes `described = describe_default(&failing.repository_state, repository, failing.default_row(repository))` and `on_disk = describe_default(&saved, repository, None)`. It then asserts `described == on_disk, "memory describes what the file holds"`. The same test also asserts `default == None`, so both calls now take the `cached?` early return that 71d12d6 added, and the assertion is always `None == None`. Before WR-02, both sides derived from the `PrimaryDefault` role, so the assertion caught a memory-vs-disk role or branch divergence after a failed restore write, the cycle 3 HIGH this test guards. It now passes whatever memory holds. The test was not touched in the fix range, so the regression is silent.
**Fix:** Compare the rows directly, as the new WR-06 test does:
```rust
let in_memory = checkout_row_by_key(&failing, main).clone();
let on_disk_row = saved.checkouts.iter().find(|c| c.key == main).unwrap();
assert_eq!(in_memory.role, on_disk_row.role);
assert_eq!(in_memory.observed_branch, on_disk_row.observed_branch);
assert_eq!(in_memory.lifecycle(), on_disk_row.lifecycle());
```
Do this for `linked` too, and drop the two `describe_default` calls.

## Info

### IN-01: When the WR-06 guard trips, the revert is half applied: role and branch restored, lifecycle left lifted

**File:** `baude/src/app.rs:10180-10213` (`revert_deferred_defaults`), `baude-core/src/default_row.rs:1049-1068` (`revert_reverified_lifecycle`)
**Issue:** `revert_deferred_defaults` restores `role`, `observed_branch` and `session.branch` unconditionally, then calls `revert_reverified_lifecycle`. That call skips the row when its lifecycle, intent or health no longer equals `after`. When it skips, memory holds `PrimaryDefault` on the old branch with the protection lifted, which is the exact combination WR-06 was about. As the WR-06 row above explains, Phase A has no path that trips the guard today, so this is latent. The guard exists for a future caller, and that caller would get the inconsistent row.
**Fix:** Make the revert all-or-nothing per row. Either skip the role and branch revert when the lifecycle guard refuses, and mark persistence dirty so the next save is a deliberate decision, or restore everything and kill any runtime attached since. Document which one applies.

### IN-02: `revert_deferred_defaults` also runs when Phase A's write failed after replacement, and WR-06 widened what it reverts

**File:** `baude/src/app.rs:2079-2128` (`finish_restore_phase_a`)
**Issue:** `isolate_refused_restore_row` returns `None` for a `replacement_committed()` error. That error falls into the all-stop arm, which now reverts roles, branches and lifecycles even though the file holds the staged state. Memory and disk then diverge the other way until the next save overwrites the file with the reverted memory. The revert of roles predates this range. b70b655 extends it to lifecycles, and its comment says "failed for good", which this case is not.
**Fix:** In `finish_restore_phase_a`, publish instead of reverting when `error.replacement_committed()`, and set `persistence_dirty`, matching every other `save_durable_status` caller.

### IN-03: An older remote client can never remove a default row from a newer daemon

**File:** `baude-core/src/removal.rs:199-204`
**Issue:** `#[serde(default)]` lets a report without `primary_suppressed` deserialize. A TUI built before eda938d drops the unknown field when it re-posts the daemon's preview, and `remote.rs` already handles daemon/client skew (`remote.rs:1228`). The daemon then reads `[]`, `same_action` fails for any removal of a `PrimaryDefault` row, and the client gets a 409 with a fresh report. That report loses the field again on re-post, so the client never gets past the 409. The PWA is served by the daemon and is unaffected.
**Fix:** Accept it as a skew limitation and note it in release notes, or have the daemon treat an absent field, `Option<Vec<RowKey>>` = `None`, as "not compared".

### IN-04: `reserve_unchanged_since` is correct only because every daemon grant runs under the manager lock, which the core API does not state

**File:** `baude-core/src/lifecycle.rs:2929-2966`, `bauded/src/manager.rs:706-719`
**Issue:** The poll reads `is_reserved` and `generation` as two separate lock acquisitions. If a grant could land between them, the generation would include a holder that is still mid-mutation. Once that holder released, `reserve_unchanged_since` would succeed and commit facts gathered during the mutation. The daemon is safe today only because all its `reserve` calls happen under the manager mutex. The core type documents the read-then-reserve pattern without that precondition.
**Fix:** Add `pub fn generation_if_free(&self, repository) -> Option<u64>` that reads both under `held`, and use it in `poll_default_rows`. Alternatively, document the external-serialization requirement on `generation`.

---

_Reviewed: 2026-12-03T10:52:24Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
