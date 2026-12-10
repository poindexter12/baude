---
phase: 24-pinned-default-rows
reviewed: 2026-12-03T11:25:23Z
depth: standard
iteration: 3
scope: 57713f5..HEAD (fix commits 503ba6f, 2fd4bbf, dd9d679, ccb09ac, d2a419a), planning files excluded
files_reviewed: 12
files_reviewed_list:
  - baude-core/src/default_row.rs
  - baude-core/src/removal.rs
  - baude/src/app.rs
  - baude/src/ui.rs
  - bauded/src/api.rs
  - bauded/src/manager.rs
  - bauded/src/web.rs
  - bauded/web/removal-controller.js
  - bauded/web/removal.js
  - bauded/web/sw.js
  - bauded/web/tests/removal-controller.test.js
  - bauded/web/tests/removal.test.js
findings:
  critical: 0
  warning: 1
  info: 1
  total: 2
  necessity: 0
status: issues_found
---

# Phase 24: Code Review Report (re-review, iteration 3, final)

**Reviewed:** 2026-12-03T11:25:23Z
**Depth:** standard
**Files Reviewed:** 12
**Status:** issues_found

## Summary

The scope was `git diff 57713f5..HEAD -- . ':!.planning'`, the five fix commits for WR-01..WR-04 and IN-01. I read them against the iteration 2 review, the iteration 2 section of 24-REVIEW-FIX.md and the repo CLAUDE.md. Every finding below traces to code those commits changed. IN-02..IN-04 from iteration 2 were left alone on purpose, and none of the fixes made them worse. IN-01's change actually brings the IN-02 case closer to the file.

### Status of iteration 2 findings

| ID | Fixed in code? | Notes |
|----|----------------|-------|
| WR-01 | Yes | `remove_project_confirmation_lines` (`ui.rs:3038-3052`) renders a "default checkout removed (N)" section plus the note. The local and remote TUI share it, and `remove_project_modal_max_rows` measures it through the generator, so the legend is not clipped. `RemovalReport::recheck_notice` (`removal.rs:236-253`) drives both the local `Recheck` footer (`app.rs` ConfirmRemove arm) and the remote `Drift` footer, with `previewed` being the report actually on screen in both cases. The PWA `confirmationView` adds the same section, and `recheckNotice` mirrors the Rust rule, including an absent field reading as `[]` like `#[serde(default)]`. The controller captures `previewed = modal.report` before overwriting it and calls `say` only while the same `seq` is open. The text is passed through `userText` (no key tokens in it) and then `textContent`. The toast sits above the modal (`#toast` z-index 20 against 10). `sw.js` is on `baude-v10`, no `baude-v9` remains, and the parity test pins all five strings into the served `/removal.js`. A `primary_suppressed` entry cannot come from a repository target (`primary_suppressions` excludes removed repositories), so the "this row" wording is always about the target checkout. One parity nit is below (IN-01). |
| WR-02 | Yes | `open_default_slot` runs the transition when there is no entry or when `names_a_missing_row` is true (`app.rs:9844-9851`). That covers `Checkout(K)` and `Held { retained: Some(K) }`, checking both existence and repository. Any other due entry is still trusted, which keeps `pending_default_save_failure_after_adoption_rolls_back` valid. `describe_default`'s `Held` arm now drops a retained key that is missing or belongs to another repository, so `GET /rows` and the sidebar cannot serve a dangling key or path. If the transition fails on Enter, `refuse_default` keeps the stale row with a fresh `checked_at`. That path is no worse than the pre-existing no-entry path, and the next Enter rechecks because `names_a_missing_row` stays true. |
| WR-03 | Yes | Both failure arms go through `refuse_default_unless_moved`. That function reads `is_reserved` and `generation` under the one manager lock it was called with, so a grant cannot land between the two reads. The stage arm now holds one lock across stage and refuse, where it used to take two. The commit path's moved branch calls `forget_default_row`. `refuse_default` returns early and drops the entry for a repository no longer in state. A moved repository with no entry records nothing, which is correct, because a missing entry is due anyway. |
| WR-04 | Yes | The test compares the main and linked rows with the file on role, branch, lifecycle, health and intent. It also runs `plan_default_transition` over memory and the file from one fact set, and asserts the decision is `Some(not_created("main"))`, so it cannot pass as `None == None`. Test-only change. |
| IN-01 | Yes per row, but see WR-01 | `revert_deferred_defaults` (`app.rs:10206-10240`) calls `revert_reverified_lifecycle` first and reverts role, branch and live session branch only when it returns true. Otherwise it keeps the row and sets `persistence_dirty`. A single row can no longer end up as the old default's role with the protection lifted. The decision is per row, though, and the transition it undoes is per repository. That gap is the new WR-01. |

### New issues

- IN-01's per-row decision can split one repository's transition, leaving two `PrimaryDefault` rows that `validate_for_save` rejects. It also keeps a role change that had nothing to do with the lifecycle that moved (WR-01).
- The PWA names the removed default without its branch, while the same row in "rows dropped" just above shows one, and the remote TUI shows it in both places (IN-01).

No structural (fallow) findings were provided. I read the necessity rubric, and no finding met its evidence rule.

## Warnings

### WR-01: The all-or-nothing revert is per row, so a split decision can leave two `PrimaryDefault` rows in one repository

**File:** `baude/src/app.rs:10206-10240` (`revert_deferred_defaults`), `baude/src/app.rs:701-727` (`staged_default_fields`), `baude-core/src/repository.rs:1019-1027` (`DuplicateRole`)
**Issue:** One default transition can change the roles of two rows in a repository. `apply_default_transition` applies every `plan.changes` entry (`default_row.rs:846-855`), so a demotion and a promotion can come from one decision. For example, row A goes `PrimaryDefault -> Main` when the main checkout leaves the default branch, and row B goes `ManagedBranch -> PrimaryDefault` when a linked worktree moves onto it. `staged_default_fields` records both rows. After d2a419a, `revert_deferred_defaults` decides for each staged row on its own:
- If B's lifecycle, intent or health changed since the re-check (the guard's own example, a runtime attaching), B keeps `PrimaryDefault`.
- If A did not change, A is reverted to `PrimaryDefault`.

Memory then holds two `PrimaryDefault` rows for one repository. `validate` rejects that as `ValidationError::DuplicateRole`, and the `persistence_dirty` this commit sets schedules exactly the save that will be refused. Before d2a419a, roles were always reverted together, so this state could not arise.

The guard is also wider than the problem it addresses. It compares lifecycle, intent and health for every staged row, including rows whose staging changed only role or branch. For such a row (`before.lifecycle == after.lifecycle`), any later lifecycle change now keeps the unsaved role and branch, where the old code reverted them correctly.

As the iteration 2 review noted, Phase A is synchronous and nothing in production trips the guard today (the IN-01 test needs `before_restore_revert_hook_for_test`). This is therefore latent, but the fix's purpose is to define what happens when the guard does trip.
**Fix:** Decide per memo, meaning per repository transition, not per row. Check every staged row's guard first, then revert all of them or none:
```rust
for memo in deferred.into_iter().rev() {
    let all_unchanged = memo.staged.iter().all(|staged| {
        self.repository_state.checkouts.iter().find(|row| row.key == staged.key)
            .is_some_and(|row| row.lifecycle == staged.after.lifecycle
                && row.active_intent == staged.after.active_intent
                && row.health == staged.after.health)
    });
    if !all_unchanged {
        self.persistence_dirty = true;
        // keep the whole transition; still drop adopted rows as today
        self.repository_state.checkouts.retain(|row| !memo.adopted.contains(&row.key));
        continue;
    }
    for staged in memo.staged.into_iter().rev() { /* revert lifecycle, role, branch, session branch */ }
    self.repository_state.checkouts.retain(|row| !memo.adopted.contains(&row.key));
}
```
Better still, compare only the fields the staging actually changed (`before != after`), so a role-only row does not block on an unrelated lifecycle change. Extend `default_row_restore_failed_write_keeps_a_row_changed_since_whole` with a two-row swap fixture: move the main checkout off `main` and a linked worktree onto it, trip the hook on the promoted row only, and assert `repository_state.validate()` is `Ok`.

## Info

### IN-01: The PWA names the removed default without its branch, unlike the row above it and the remote TUI

**File:** `bauded/web/removal.js:211-219` (`confirmationView`)
**Issue:** "rows dropped" renders a row as `` `${label} ⎇ ${branch}` ``, but the new "default checkout removed" section uses `rowName(rowKey, index).label` alone. In one PWA modal, the same checkout appears with its branch and then without it. The remote TUI uses one `row_label` for both sections (`app.rs:818-838`, `name (branch)`), so the two clients word this section differently. The parity test only checks the heading and the note.
**Fix:** Use the same mapping as rows dropped:
```js
...primaries.map((rowKey) => {
  const row = rowName(rowKey, index);
  return row.branch ? `${row.label} ⎇ ${row.branch}` : row.label;
}),
```
Then assert the branch in `confirmation_view_names_a_removed_default_checkout`.

---

_Reviewed: 2026-12-03T11:25:23Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
