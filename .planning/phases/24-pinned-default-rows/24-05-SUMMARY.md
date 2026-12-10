---
phase: 24-pinned-default-rows
plan: "05"
subsystem: baude TUI pending default row
status: complete
tags: [rust, tui, ratatui, git-worktree, default-branch, persistence, compensation, tdd]

requires:
  - phase: 24-pinned-default-rows
    provides: "24-01 describe_default and the shared render rule; 24-02 reverify pair; 24-03 open_default_worktree, CreatedDefault, compensate_created_default_worktree; 24-04 the default_rows cache, publish_default and the tick transition"
provides:
  - "LocalRow::PendingDefault, LocalRowId::PendingDefault, ActionKind::PendingDefault, ActionSelection::PendingDefault { creatable }, LocalPendingDefaultRow"
  - "project_local_with_standalones takes the App's DefaultRow cache and projects each repository through describe_default"
  - "LocalCheckoutRow::default_detail and at_main_path; DefaultDetail { branch, reason }"
  - "SelId::PendingDefault and SidebarRefusal::PendingDefaultRemove"
  - "App::open_pending_default: the persistence gate, open_default_worktree under the reservation, live-branch sync, the verified re-check, one save, both sides of the replacement boundary"
  - "App::default_description and default_checkout reading describe_default with no Main fallback"
  - "open_local_target dispatches a repository parent or pending row on DefaultState before any runtime focus"
  - "pending_default_row renderer, pending-row status hints, the default line in the repository info modal"
affects: [24-07, 24-08]

plan_head_before: fe7dcbdc37b6a384c2fd2a369ac0b70512fe4970
plan_head_after: 17dc355a2dca7dfccaa40a1411cc16e332ad256c
actuals:
  tokens: 33010
  tasks: 3
  commits: 5

tech-stack:
  added: []
  patterns:
    - "Dispatch a default slot on DefaultState first; only a usable Checkout reaches the ordinary reopen path"
    - "One save per Enter, rolled back for every outcome before replacement; compensate only what this call created, and keep the row when compensation fails"
    - "The described checkout alone is labelled default; a retained default shows the description's branch and reason"

key-files:
  created: []
  modified:
    - baude/src/hierarchy.rs
    - baude/src/ui.rs
    - baude/src/app.rs

key-decisions:
  - "The pending row's reason keeps its head when it truncates, through the existing wrap_text helper; truncate keeps the tail, which for a reason starting with a path shows only the path's end. i shows the whole reason in the repository info modal"
  - "The sidebar shows the description's branch only on a default row that has a reason, a retained Held or Unresolved default; a usable default's branch is its own and stays on the status line, which now shows the description's branch for the selected default row"
  - "A default row with a reason and a live session shows the reason in place of the session chips"
  - "Enter on a repository parent with no cached default runs the transition first, so the dispatch never guesses"
  - "open_pending_default also refuses while restore defers its saves, since a deferred save would publish before the durable write"
  - "A pre-replacement save failure that rolled back cleanly leaves persistence_dirty false, because memory equals the file again; only a kept row after a failed compensation, or a failure after replacement, marks it dirty"

requirements-completed: []
# The TUI half of PIN-01, PIN-02, PIN-04 and PIN-05 lands here; the PWA is
# 24-07 and the gates 24-08, so the requirements stay Pending, as in 24-01
# to 24-04 and 24-06.
requirements-advanced: [PIN-01, PIN-02, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "A not-created default is a selectable default row on main after the parent; Enter creates it at the managed path, saves it baude-made and opens it"
    requirement: PIN-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(pending_default_enter_)'"
        status: pass
  - id: D2
    description: "Held and unresolved defaults show their reason, D and X are refused, parent Enter never opens the Main row or a retained checkout"
    requirement: PIN-04
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(pending_default) | test(hierarchy_action_matrix) | test(sidebar_action_d_yields)'"
        status: pass
  - id: D3
    description: "Every DefaultRow variant through Enter, the main checkout returning, save failures on both sides of replacement, the persistence gate, and the App matching a daemon-shaped description"
    requirement: PIN-05
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(pending_default)'"
        status: pass

duration: 46min
completed: 2026-12-03
---

# Phase 24 Plan 05: The Pending Default Row in the TUI Summary

**The TUI now draws a repository's not-created default as a selectable `default · main · not created` row right after its parent, projected from the same `describe_default` value `/rows` serves, and Enter creates the default worktree at the managed path through core's `open_default_worktree`, saves it once and opens it. Held and unresolved defaults say why, D and X are refused on a pending row, and no surface falls back to the Main row: a parent Enter dispatches on the default's state before any checkout or runtime is touched.**

## Performance

- **Duration:** about 46 min
- **Started:** 2026-12-03T08:23:45Z
- **Completed:** 2026-12-03T09:09:18Z
- **Tasks:** 3
- **Files modified:** 3

## Accomplishments

- `hierarchy.rs`: `project_local_with_standalones` gains a `defaults` map and calls `describe_default` per repository. A pending row is pushed right after the parent only when the description names no checkout and its state is NotCreated, Held or Unresolved. It is always selectable, never makes its parent selectable, survives folder scoping while its repository renders, and reconciles as a child of its repository. `default_capability` reads only the checkout a Checkout description names. `default_detail` is set only on the checkout the description names.
- `app.rs`: `open_pending_default` refuses with `PERSISTENCE_ACTION_REFUSAL` before any Git while persistence is blocked or dirty, restore is deferring saves or an activation is pending. Under the repository reservation it gathers the facts, opens through `open_default_worktree`, sets each live session branch from `outcome.reobserved`, runs `reverify_transitioned_rows` and `record_reverified_rows`, and saves once. Before replacement it rolls memory and live branches back for every outcome and compensates only a worktree it created. A failed compensation keeps the row and marks persistence dirty. After replacement it keeps memory, marks persistence dirty, publishes and starts no session. The reservation is dropped before `ensure_primary`.
- `default_checkout` returns a key only for a Checkout description. `open_local_target` sends a repository parent or pending row through `open_default_slot` before any runtime focus: Checkout continues, NotCreated creates, Held and Unresolved set the reason, and Removed sets the removed message. An unavailable parent keeps its existing refusal in `sidebar_action`.
- `ui.rs`: `pending_default_row` draws `default`, the branch, then `not created · enter to create` or the reason. The checkout row labels `default` only from `default_detail`, so a PrimaryDefault row the description does not name reads `main` at the main path and `worktree` elsewhere. The pending row has its own hints, and the repository info modal shows the default state and its whole reason.

## Task Commits

1. **Task 1, tracer: the not-created default row appears and Enter creates and opens it**
   - RED `fce62ad` test(24-05): add the failing tracer for a not-created default row that Enter creates and opens
   - GREEN `fb8e159` feat(24-05): draw the not-created default row and create and open it on Enter
2. **Task 2: held and unresolved explain themselves, D is refused, no Main fallback**
   - RED `0749cfe` test(24-05): add held, unresolved, D refusal, parent Enter, retained branch and navigation tests for the pending default
   - GREEN `cd6cdb4` feat(24-05): explain held and unresolved defaults, refuse D on a pending default and drop the Main fallback
3. **Task 3: every variant through Enter, the main checkout returning, both sides of a failed save**
   - `17dc355` test(24-05): guard every default variant through Enter, the main checkout returning, save failures on both sides of replacement and the persistence gate

## TDD Gate Compliance

- **Task 1 RED:** `cargo nextest run -p baude --profile red -E 'test(pending_default_enter_)'`, exit 100, 1 of 1 failed, JUnit report. The fixture's own check that the cached default is NotCreated on main passed after admission and the tick. The first planned assertion, a PendingDefault row directly after the parent, failed because the next row was the Main checkout row. Classifier `RED_EVIDENCE_OK`. The RED commit holds compile-only shapes: the new variants, the `defaults` parameter and the D and X refusal arms with their message.
- **Tracer feedback gate:** auto mode is on. After GREEN the Task 1 verify was re-run, exit 0, 1 test, and the full baude suite ran at 444 of 444 before expanding.
- **Task 2 RED:** filter `test(pending_default) | test(hierarchy_action_matrix) | test(sidebar_action_d_yields)`, exit 100, 14 run, 4 failed on planned assertions. Target `pending_default_parent_enter_never_opens_the_main_row`: `default_checkout` returned the Main row, the old fallback. The retained-reason test got the old unavailable-default refusal, the live-runtime test got no message because Enter focused the retained runtime, and the retained-branch test drew `default · closed` with no release and no reason. Classifier `RED_EVIDENCE_OK`. The other 10 tests passed as guards over Task 1 code. Two expectations in the first RED draft were fixture faults and were fixed before the recorded run: the truncated held line ends at a word boundary, and an unavailable parent's existing refusal reads `Cannot open`.
- **Task 3:** all 20 `pending_default` tests passed on Task 2 code. Classifier `INVALID_RED / unexpected_green`. Investigation: Task 1's action builds the whole `open_pending_default`, with the gate, compensation, rollback for every outcome, live-branch sync and the post-replacement branch, and Task 2 built the state dispatch. Every Task 3 behavior therefore already held. The tests are guards committed as `test(24-05)`, with no Task 3 `feat` commit, the 24-02 Task 2 precedent. Each guard is proven by a mutation below.
- Evidence records live under `.gsd/tdd-evidence/24-05/`, which is ignored; this section is the durable record.

### Guard mutations, each applied alone and reverted

| Mutation | Test that failed | Result |
|---|---|---|
| Retained row's session branch instead of `default_detail.branch` | pending_default_retained_default_shows_the_description_branch_and_reason | 1 failed, exit 100 |
| State dispatch moved below the runtime-focus branch | pending_default_parent_enter_on_a_retained_default_shows_the_reason | 1 failed, exit 100 |
| D on a pending row maps to RemoveProject | pending_default_d_is_refused, sidebar_action_d_yields_remove_project_on_every_local_kind | 2 failed, exit 100 |
| A pending row counts as an available checkout | pending_default_navigation_reaches_the_pending_row | 1 failed, exit 100 |
| Enter on an unavailable parent opens | pending_default_unavailable_repository_parent_keeps_the_existing_refusal | 1 failed, exit 100 |
| Pending line drops the held or unresolved reason | pending_default_held_by_another_workspace_renders_its_reason, pending_default_unresolved_without_a_default_checkout_renders_its_reason | 2 failed, exit 100 |
| Held and Unresolved Enter message drops the reason | pending_default_suppressed_worktree_renders_removed_from_baude, pending_default_parent_enter_does_not_focus_a_retained_live_runtime | 2 failed, exit 100 |
| Compensation call in `open_pending_default` skipped | pending_default_save_failure_removes_the_worktree_it_created | 1 failed, exit 100 |
| Persistence gate removed from `open_pending_default` | pending_default_enter_is_refused_while_persistence_is_dirty | 1 failed, exit 100 |
| Rollback limited to `created: Some` | pending_default_save_failure_after_adoption_rolls_back | 1 failed, exit 100 |
| No live-branch sync from `outcome.reobserved` | pending_default_enter_after_the_main_checkout_returned_saves_the_live_branch | 1 failed, exit 100 |
| Launch after a failure after replacement | pending_default_save_failure_after_replacement_keeps_the_row | 1 failed, exit 100 |
| Roll back after a failed compensation | pending_default_compensation_failure_keeps_ownership | 1 failed, exit 100 |
| Removed falls through to the ordinary path | pending_default_every_variant_round_trips_through_enter | 1 failed, exit 100 |
| Opened default published with the stale cache row | pending_default_matches_the_daemon_shaped_description | 1 failed, exit 100 |
| `publish_default` keeps the old entry | pending_default_disappears_when_the_main_checkout_returns | 1 failed, exit 100 |

Two first attempts survived and were fixed before recording:
- The launch-after-replacement mutation passed at first, because the still-set DirectorySync failure made the launch's own save fail, so no session started anyway. The test now also asserts exactly one save attempt and the durability message, and the mutation then failed.
- A first pending-row mutation for the main-return test was a no-op, because the state filter already excludes Checkout. It was replaced by the `publish_default` mutation above.

## Tests restated, none deleted

Each encoded the Main or retained-row fallback this plan removes:
- `refresh_default_repairs_a_failed_add_without_creating_the_default`: Enter on the parent now creates the default on main and opens it, and the Main row gains no runtime. The refresh half is unchanged.
- `refresh_default_repair_is_not_launched_on_restart`: after the restart, Enter on the repaired row itself opens it. Enter on the parent would create the default instead.
- `refresh_default_is_the_retry_for_an_unavailable_parent`: after the retry the default is still unresolved offline, so Enter on the parent shows that reason and opens nothing, and Enter on the retained default row reopens it.
- `hierarchy_action_matrix_dispatches_only_authorized_local_actions` and `sidebar_action_d_yields_remove_project_on_every_local_kind` gain the PendingDefault column.

## Verification

- `cargo nextest run -p baude -E 'test(pending_default_enter_)'`: exit 0, 1 test.
- `cargo nextest run -p baude -E 'test(pending_default) | test(hierarchy_action_matrix) | test(sidebar_action_d_yields)'`: exit 0, 14 tests after Task 2.
- `cargo nextest run -p baude -E 'test(pending_default)'`: exit 0, 20 tests.
- `cargo nextest run -p baude --no-fail-fast`: exit 0, 463 passed, up from 443 after 24-04. No timing flakes.
- `cargo fmt --check`: exit 0. `cargo clippy --all-targets -- -D warnings`: exit 0. Every exit was captured unpiped.
- bauded was not run: only the baude crate changed, and bauded does not depend on it.
- `scripts/gate.sh` and `--linux` were not run, per the orchestrator; 24-08 runs both.
- Acceptance greps: `PendingDefault` in hierarchy.rs 20 or more, `open_default_worktree` in app.rs 1 or more, `describe_default` in hierarchy.rs 1 or more, `not created` in ui.rs 1 or more, `CheckoutRole::Main` in the `default_checkout` region 0, in the `default_capability` region 0, `PendingDefaultRemove` in app.rs 8, `fn pending_default_every_variant_round_trips_through_enter` 1, `compensate_created_default_worktree` 1.
- No test prints the environment or asserts on Git stderr. Each test reads `worktree_porcelain` and `branch_heads` right before and right after the key it presses.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] A default row's branch label pushed session chips off the sidebar**
- **Found during:** Task 2 full suite, `manual_archive_applies_idle_child_policy_and_unarchive_resumes`
- **Issue:** drawing `default · main · ` on every default row with a live session cut the `· suspended` chip off a 42-column sidebar.
- **Fix:** the sidebar shows the description's branch only on a default row with a reason, where the saved branch can be stale. The status line shows the description's branch for the selected default row, the place a session branch is shown today. The ui tracer's `default · closed` assertion is unchanged.
- **Commit:** cd6cdb4

**2. [Rule 1 - Bug] A retained default's reason was hidden behind its session chips**
- **Found during:** Task 2 GREEN, the Unresolved half of the retained-branch test
- **Issue:** the chips line fills the row, so a reason inserted into it got no room.
- **Fix:** a default row with a reason draws the reason line in place of the chips.
- **Commit:** cd6cdb4

**3. [Rule 2 - Missing critical] Enter also refused while restore defers saves**
- **Issue:** under `deferring_saves`, `save_durable_status` returns Ok without writing, so Enter would publish and launch before the durable write, against the publication rule.
- **Fix:** `deferring_saves` joins the persistence gate.
- **Commit:** fb8e159

**4. [Rule 3 - Blocking] Clippy `type_complexity` on the test seam**
- **Fix:** `type CreatedDefaultHook = Box<dyn FnOnce(&Path)>`, test-only.
- **Commit:** fb8e159

### Scope adjustments

- **Reason truncation keeps the head.** The plan names `truncate` and `cell_width`. `truncate` keeps the tail, which for a locked or removed reason shows only the end of a path. The pending line and the retained row use the existing `wrap_text` cut to one line, which keeps the head. The held test therefore asserts the line's head, `branch main is`, and checks `workspace smoke` on the projected reason and the Enter message. `i` shows the whole reason.
- **The unresolved fixture** removes `origin/HEAD` and `origin/main` after admission instead of starting from a pushed origin with neither main nor master. Admitting that shape refuses the repository as unavailable, so the parent would never reach the dispatch. The resolver gives the same NoCandidate reason.
- **Protected fixture rows** are rebuilt with `SavedCheckout::new` and a Protected lifecycle, in memory only. Core's `persisted_protection` is private to its test module and also marks the repository unavailable, which would route the parent to the unavailable refusal.
- **A parent with no cached default** runs the transition before dispatching, so Enter never answers from a guess.
- **Task 3 has no `feat` commit**, recorded under TDD Gate Compliance.
- **Requirements left Pending:** PIN-01, PIN-02, PIN-04 and PIN-05 also promise PWA behavior and gates, plans 24-07 and 24-08, so `requirements.mark-complete` was not run.

## Gaps handed to later plans

- **24-07:** the PWA should draw the same pending line and labels from `RepositoryRowView.default`. The TUI keeps the reason's head on a narrow line and shows the whole reason on `i`.
- **24-08:** README should describe the pending default row, Enter to create, the D refusal, and that a parent Enter never opens the main checkout in place of the default.
- **Behavior note:** after a compensation failure the cache keeps NotCreated while memory holds the kept row, so the sidebar shows the pending line and a `worktree` row until the next tick's transition saves. That is the publication rule working as specified.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. No endpoint, file format or auth path was added. Row text and messages use only `HeldReason` Display, `public_message`, `OpenDefaultError` Display and `SaveError` Display, none of which carries Git stderr or the environment.

## Issues Encountered

None beyond the deviations. Every full suite run passed on its first attempt once the restated tests were in.

## Next Phase Readiness

24-07 can render the PWA from the same description. 24-08 can run the gates and update the README.

## Self-Check: PASSED
