---
phase: 24-pinned-default-rows
fixed_at: 2026-12-03T11:42:07Z
review_path: .planning/phases/24-pinned-default-rows/24-REVIEW.md
iteration: 3
findings_in_scope: 2
fixed: 2
skipped: 0
status: all_fixed
---

# Phase 24: Code Review Fix Report

**Fixed at:** 2026-12-03T10:43:24Z
**Source review:** .planning/phases/24-pinned-default-rows/24-REVIEW.md
**Iteration:** 1

**Summary:**
- Findings in scope: 6, WR-01 to WR-06. The review has no Critical findings. IN-01 to IN-04 are out of scope and none was covered as a side effect.
- Fixed: 6
- Skipped: 0

Each finding was checked against the source first, and every one was real. Each fix landed with a test in the shape a real user produces: real clones, real `git switch` and `git worktree` commands, and the real TUI keys or daemon endpoints. The test failed before the fix on the cause the finding names and passes after it. Test and fix share one commit per finding. Fixes ran in the main checkout, because `workflow.use_worktrees` is false.

WR-01, WR-02 and WR-06 change state handling. A person should still confirm the logic, even though tests guard it.

## Fixed Issues

### WR-05: Default-row Git work ran on the daemon's metadata and push thread with no timeout

**Files modified:** `bauded/src/main.rs`, `bauded/src/manager.rs`, `bauded/src/api.rs`
**Commit:** da0fb80
**Applied fix:** I took the reviewer's preferred option and added no Git timeouts. The metadata loop is now `meta_poll_loop` and runs no Git. The default-row pass has its own loop and thread, `default_row_poll_loop`. Git still runs with the manager lock released, and publication still happens only after the single save.
**Test:** `default_row_parked_pass_leaves_the_metadata_loop_running` runs the two production loop functions on separate threads. A default-row pass parks after its gather, the way a hung `git` would hold it. The test then requires two more metadata passes.
- Before the fix the metadata loop stalled at 1 pass.

A test-only counter of `Manager::poll` calls makes those passes observable.

### WR-03: The daemon poll held the repository reservation across unlocked Git work

**Files modified:** `baude-core/src/lifecycle.rs`, `bauded/src/manager.rs`, `bauded/src/api.rs`
**Commit:** 501c2e9
**Applied fix:** The poll no longer holds the reservation while it gathers or verifies. Before the gather it reads the repository's reservation generation. Core's `RepositoryReservations` now counts the grants for each repository, and `reserve_unchanged_since` reserves only when nobody has reserved the repository since that read.
- If a user action reserved the repository in between, the pass discards its facts, applies nothing and leaves the entry due.
- Facts gathered before a removal or an admission therefore cannot undo it.
- A repository that is reserved when the pass reaches it is still skipped, with its cache unchanged.

**Tests:**
- `default_row_paused_poll_lets_a_new_session_in` parks the poll at `Gathered`. `POST /sessions` for that repository then answers 201, the pass applies 0, and the next pass serves the switch.
- `default_row_paused_poll_lets_a_removal_through_and_discards_its_facts` replaces `default_row_paused_poll_blocks_a_removal_until_apply`, which asserted the busy refusal this finding removes. A removal during the parked pass now answers 200, the pass applies 0, and the next pass serves `removed`.
- Before the fix both tests got 503 `repository busy`.
- The core unit test `reserve_unchanged_since_refuses_a_reservation_granted_in_between` covers the generation rule.

### WR-02: A dropped cache entry fell back to roles and advertised a retained PrimaryDefault as usable

**Files modified:** `baude-core/src/default_row.rs`, `baude/src/app.rs`, `bauded/src/manager.rs`, `baude/src/hierarchy.rs`, `baude/src/ui.rs`, `bauded/src/api.rs`
**Commit:** 71d12d6
**Applied fix:** Both parts of the suggested fix are in.
- `forget_default_row`, in the TUI and in the daemon, now keeps the decided row and only marks the entry due. It drops an entry only when its repository is gone. The TUI's suppression lift marks every entry due.
- `describe_default` with no decided row now returns `None`, so no row is labelled default before a transition has run.

I also tried making Enter on a parent transition a due repository first, then reverted it. It broke `pending_default_save_failure_after_adoption_rolls_back`, and `open_pending_default` and `reopen_checkout` already regather on their own.

**Tests:**
- `default_row_removal_elsewhere_keeps_describing_a_retained_default_as_held` (TUI) and `default_row_removal_elsewhere_keeps_serving_a_retained_default_as_held` (daemon) start from a locked, retained default. They remove another worktree of the same repository with D or `POST /removals`.
- Before the next check the default must still be `held` with its reason. Before the fix it read `checkout` on the stale saved branch.
- The core test `parity_describe_default_from_roles_before_first_transition` was inverted as `parity_describe_default_names_nothing_before_first_transition`.
- `local_hierarchy_orders_parents_and_children_by_durable_identity` and `hierarchy_tracer_renders_real_app_parent_and_child` built their projection without any decided default. They now supply one through the new `App::set_default_row_for_test`.

**Behavior note:** At TUI startup, a repository with no active row has no `default` label until its first check. Enter on its parent already runs the transition first.

### WR-01: A role change made by the tick or poll between preview and confirm bypassed the removal recheck

**Files modified:** `baude-core/src/removal.rs`, `baude/src/app.rs`, `bauded/src/manager.rs`, `baude/src/remote.rs`, `baude/src/ui.rs`, `bauded/src/api.rs`
**Commit:** eda938d
**Applied fix:** `RemovalReport` has a new field, `primary_suppressed`, listing the removed checkout rows whose parent survives and whose removal will record a removed primary. Both the preview and the committed report fill it. The field is `#[serde(default)]`, so a report from an older version reads as none.
- The new `RemovalReport::same_action` compares rows, runtimes, deleted paths and removed primaries.
- The TUI's `confirm_remove_project` and the daemon's `begin_removal` both confirm through `same_action`, so the two clients share one rule.

**Tests:**
- `default_row_d_after_a_tick_made_the_row_the_default_again_asks_again` (TUI) and `default_row_removal_after_a_poll_made_the_row_the_default_again_rechecks` (daemon) follow the reviewer's sequence:
  1. The baude-made default is switched to `other` and demoted.
  2. D or a preview runs against the ordinary row.
  3. An agent runs `git switch main` in it, and a tick or poll promotes it back.
  4. The first confirm asks again, or answers 409, and writes nothing.
  5. Only the fresh confirm records the removed primary.
- Before the fix the first confirm removed the row and wrote `suppress_primary`.
- The core test `preview_names_the_removed_primary_and_confirm_compares_it` covers the field, the comparison and the older wire shape.

### WR-04: Fingerprints were taken after the facts they describe

**Files modified:** `baude/src/app.rs`
**Commit:** 6d71e17
**Applied fix:**
- `open_pending_default`, the online add and `complete_refresh` now stat `head_fingerprint` before they gather or discover.
- `admit_with` takes the caller's pre-discovery fingerprint.
- Offline `admit_repository` cannot know the common directory before it discovers. It publishes its entry already due, with `checked_at_ms` 0, so the next check or reopen gathers once more.

**Tests:** Each of these tests lands a real `git switch` right after the facts were read, through a test seam on admission and refresh and the existing created-worktree seam on Enter. The next tick must apply it.
- `default_row_switch_after_admission_read_its_facts_is_seen_on_the_next_tick`
- `default_row_switch_after_refresh_read_its_facts_is_seen_on_the_next_tick`
- `pending_default_switch_after_enter_read_its_facts_is_seen_on_the_next_tick`

Before the fix:
- Admission failed with `BranchChanged`, the symptom the review describes.
- The other two kept a stale `PrimaryDefault`, the Enter case protected as `BranchChanged`.

The admission seam sits right before the original stat, after the offline resolver. A switch placed any earlier is already refused by the resolver's HEAD check.

### WR-06: A failed restore write reverted roles and branches but kept the protection lifts

**Files modified:** `baude-core/src/default_row.rs`, `baude/src/app.rs`
**Commit:** b70b655
**Applied fix:** `StagedRowFields` now keeps the row as it was before the transition and as it was right after the verified re-check. `staged_default_fields` also stages rows whose lifecycle, active intent or health changed, which covers rows that only `record_reverified_rows` touched.
- The new core `revert_reverified_lifecycle` puts those three values back, but only while the row still holds what the re-check left. A runtime attached since then is kept.
- `revert_deferred_defaults` calls it.

**Tests:**
- `default_row_restore_failed_write_reverts_the_lifted_protection` restores a protected, switched default checkout with a failing write. The row in memory must then match the file on role, branch, lifecycle, health and active intent. Before the fix the lifecycle was `Inactive` against the stored `Protected(BranchChanged)`.
- The core test `revert_reverified_lifecycle_puts_back_only_an_unchanged_lift` covers the guard.

## Verification

Both gates ran in the main checkout, on HEAD b70b655, one after the other. Every exit code was captured directly.

- `scripts/gate.sh`: exit 0. 1486 nextest tests passed and 1 was skipped. The PWA node suites ran 94 tests and all passed. Doctests passed, and the real-roots and leftovers checks passed.
- `scripts/gate.sh --linux`: exit 0, in `rust:1-bookworm` as uid 1000. 1486 nextest tests passed and 1 was skipped. The PWA node suites ran 94 tests and all passed. The real-roots check passed.

Two timing tests failed once each during full suite runs between fixes, and each passed when rerun alone: `pty::tests::group_extinction_after_leader_exit`, and `removals_admission_in_another_repository_survives_the_commit` at 2.33 s against its pin. Neither failed in the gate runs.

---

_Fixed: 2026-12-03T10:43:24Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_

---

# Iteration 2

**Fixed at:** 2026-12-03T11:20:47Z
**Source review:** .planning/phases/24-pinned-default-rows/24-REVIEW.md, the re-review at 57713f5
**Iteration:** 2

**Summary:**
- Findings in scope: 5. These are WR-01 to WR-04, plus IN-01 because the orchestrator asked for it: it sits in code WR-04 touches. IN-02 to IN-04 are left alone.
- Fixed: 5
- Skipped: 0

I checked each finding against the code at 57713f5 and every one was real. For each, I wrote the test first and watched it fail on the cause the finding names. Then I fixed it, and test and fix went into one commit. Fixes ran in the main checkout, because `workflow.use_worktrees` is false.

WR-02, WR-03 and IN-01 change state handling. A person should confirm that logic, even though tests guard it.

## Fixed Issues

### WR-01: The recheck redrew a confirmation that never showed the default being removed

**Files modified:** `baude-core/src/removal.rs`, `baude/src/ui.rs`, `baude/src/app.rs`, `bauded/src/api.rs`, `bauded/src/web.rs`, `bauded/web/removal.js`, `bauded/web/removal-controller.js`, `bauded/web/sw.js`, `bauded/web/tests/removal.test.js`, `bauded/web/tests/removal-controller.test.js`
**Commit:** 503ba6f
**Applied fix:**
- Core now owns the wording:
  - `PRIMARY_SUPPRESSED_HEADING` reads "default checkout removed".
  - `PRIMARY_SUPPRESSED_NOTE` reads "baude will not recreate it until its folder is opened again".
  - There are three recheck notices.
- `RemovalReport::recheck_notice` picks the notice:
  - "this row is now the repository's default" when the fresh report removes a default the preview did not.
  - "this row is no longer the repository's default" for the opposite change.
  - Otherwise the old "rows changed since the preview" text.
- `remove_project_confirmation_lines` shows the removed default in its own section right after the rows dropped. The local and remote TUI confirmations share that builder.
- The local recheck and the remote 409 both set the notice through `recheck_notice`. The duplicated literal and the app-level constant are gone.
- PWA:
  - `confirmationView` adds the same section.
  - The new `recheckNotice` mirrors core's rule.
  - The controller's 409 path calls `notify` with the notice once the fresh report is drawn.
  - Section text still goes through `escapeHtml` in `renderConfirmation`, and the toast sets `textContent`.
  - `sw.js` CACHE is now `baude-v10`.

**Tests:**
- TUI: `default_row_d_after_a_tick_made_the_row_the_default_again_asks_again` now renders the refreshed modal. It asserts the notice and the "default checkout removed (1)" section with its note.
- TUI: `default_row_d_after_a_switch_without_a_tick_rechecks_and_keeps_the_replacement_default` asserts that the stale preview showed the section, and that the refresh drops it with the "no longer" notice.
- Remote TUI: the new `remote_remove_drift_to_the_default_says_so_and_shows_it` uses a scripted daemon. It answers 409 with the preview plus the removed default.
- Daemon: `default_row_removal_after_a_poll_made_the_row_the_default_again_rechecks` asserts that the 409 body names the removed default.
- PWA:
  - `confirmation_view_names_a_removed_default_checkout`
  - `recheck_notice_says_when_the_row_became_or_stopped_being_the_default`
  - `drift_to_the_default_names_it_and_says_so`
  - In `conflict_refetches_rows_before_rerender_and_names_new_child`, a 409 now produces the generic recheck notice where there was none, which matches the TUI.
- Parity: `removal_script_carries_the_shared_default_wording` fetches the served `/removal.js` and requires each core string in it. `service_worker_shell_matches_served_assets` expects `baude-v10`.
- Before the fix, every TUI case showed "rows changed since the preview", and no surface rendered the section.

### WR-02: A kept entry could name a removed row, and Enter on the parent trusted it

**Files modified:** `baude-core/src/default_row.rs`, `baude/src/app.rs`, `bauded/src/api.rs`
**Commit:** 2fd4bbf
**Applied fix:**
- The new core `names_a_missing_row` reports when an entry names a checkout of the repository that state no longer holds. That covers `Checkout(K)`, and `Held` with `retained: Some(K)`.
- `open_default_slot` runs the transition first when there is no entry or the entry names a missing row. Every other due entry is still trusted, so `pending_default_save_failure_after_adoption_rolls_back` stays green. Iteration 1 broke that test by transitioning every due entry.
- `describe_default` now names a held default's retained row only while that row exists in the repository. GET /rows and the sidebar can no longer serve a dangling checkout key or path.

**Tests:**
- `default_row_enter_on_the_parent_right_after_removing_the_default_says_removed` covers the reviewer's sequence. It presses D and confirms on the baude-made default, then presses Enter on the parent with no tick in between.
  - Before the fix: "its default checkout is unavailable ... repair the reported Git topology".
  - After the fix: the Removed message, with the entry now `Removed`.
- `default_row_held_default_whose_retained_row_was_removed_names_no_checkout` starts from a retained, locked default and removes its row with D.
  - Before the fix the description still named `CheckoutKey(2)`.
  - After the fix it names no key and no path, and Enter says Removed instead of repeating the lock.
- Daemon: `default_row_rows_never_serve_a_removed_retained_checkout` makes the same removal through `POST /removals`. GET /rows must then serve a null `checkout_key` and `path`, then `removed` after the next pass. Before the fix it served key 1.

### WR-03: The poll's failure paths bypassed the generation rule

**Files modified:** `bauded/src/manager.rs`, `bauded/src/api.rs`
**Commit:** dd9d679
**Applied fix:**
- Both the gather-error arm and the stage-error arm go through the new `refuse_default_unless_moved`. When the repository is reserved now, or its generation moved since the pass read it, the entry is forgotten instead of memoized. `forget_default_row` keeps a known repository's entry due and drops the entry of a repository that is gone.
- The commit path's moved branch now calls `forget_default_row` too, so all three outcomes follow one rule.
- `refuse_default` itself records nothing for a repository no longer in state.
- A test-only `DefaultPollPoint::Gathering` parks a pass before its gather.

**Tests:**
- `default_row_paused_poll_leaves_no_entry_for_a_repository_removed_after_its_gather` parks at `Gathered` and removes the repository through `POST /removals`. Staging then fails.
- `default_row_paused_poll_leaves_no_entry_for_a_repository_removed_during_its_gather` parks at `Gathering`, removes the repository and deletes its folder. The gather then fails.
- `default_row_paused_poll_failure_keeps_the_due_mark_of_a_removal_during_its_gather` covers the reviewer's first case. A worktree removal commits while the pass is parked, and the gather then fails because the user moved the repository folder at that moment. The entry must stay due, with `checked_at` 0.
- Before the fix:
  - The first two left a fresh cache entry for the removed repository.
  - The third overwrote the due mark with `now`. That last result came from neutering only the generation check.

### WR-04: The restore test's memory-equals-disk assertion had become `None == None`

**Files modified:** `baude/src/app.rs`
**Commit:** ccb09ac
**Applied fix:** `default_row_restore_two_active_rows_publish_nothing_until_the_write` no longer describes an undecided default.
- It compares the main and linked rows with the file on role, branch, lifecycle, health and active intent.
- It gathers the facts Git gives after the failed restore, then runs `plan_default_transition` over memory and over the saved state. The whole transitions must be equal, and so must `describe_default` of each decided row.
- It also asserts that the decision is real: `Some(not_created("main"))` with a `Some` description.

**Mutation check:** I removed the role and branch revert from `revert_deferred_defaults`, and the test failed on `CheckoutKey(1)`, `Main` against `PrimaryDefault`. Skipping the lifecycle revert does not fail this test, because this fixture lifts no protection. `default_row_restore_failed_write_reverts_the_lifted_protection` covers that case.

### IN-01: A tripped WR-06 guard left the revert half applied

**Files modified:** `baude/src/app.rs`
**Commit:** d2a419a
**Applied fix:** `revert_deferred_defaults` is now all or nothing per row. It calls `revert_reverified_lifecycle` first.
- When the row still holds what the re-check left, the role, branch and live session branch are reverted with it.
- When the row has changed since, it keeps everything the transition gave it, and `persistence_dirty` is set so the next save records the row deliberately.

The doc comment records which option applies. A test-only `RestoreRevertHook` runs on the state right before the revert.

**Test:** `default_row_restore_failed_write_keeps_a_row_changed_since_whole` restores the WR-06 fixture with a failing write. The hook marks the lifted row active through `lifecycle::mark_checkout_active`, the way a runtime attaching would.
- The row must then be `Main` on `refs/heads/topic` with an `Active` lifecycle, and persistence must be dirty.
- Before the fix the row was `PrimaryDefault`, the old default's role, with the protection gone.

## Verification

Both gates ran in the main checkout, on HEAD d2a419a, one after the other. Each exit code was captured directly, with no pipe.

- `scripts/gate.sh`: exit 0, log `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/gate-fix2.log`.
  - 1495 nextest tests passed and 1 was skipped.
  - The PWA node suites ran 97 tests and all passed.
  - The real-roots check passed.
- `scripts/gate.sh --linux`: exit 0, log `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/gate-fix2-linux.log`.
  - Ran in `rust:1-bookworm` as uid 1000.
  - 1495 nextest tests passed and 1 was skipped.
  - The PWA node suites ran 97 tests and all passed.
  - The real-roots check passed.

---

_Fixed: 2026-12-03T11:20:47Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 2_

---

# Iteration 3

**Fixed at:** 2026-12-03T11:42:07Z
**Source review:** .planning/phases/24-pinned-default-rows/24-REVIEW.md, the final re-review at 9d934b9
**Iteration:** 3, the last one

**Summary:**
- Findings in scope: 2. These are WR-01 and IN-01. The orchestrator asked for IN-01 too.
- Fixed: 2
- Skipped: 0

I checked both findings against the code at 9d934b9 and both were real. For each one I wrote the test first and watched it fail on the cause the finding names. Then I fixed it, and the test and fix went into one commit. Fixes ran in the main checkout, because `workflow.use_worktrees` is false.

WR-01 changes how restore handles state. A person should confirm that logic, even though tests guard it. Status: fixed, requires human verification.

## Fixed Issues

### WR-01: The all-or-nothing revert is per row, so a split decision can leave two `PrimaryDefault` rows in one repository

**Files modified:** `baude/src/app.rs`
**Commit:** 138f5a1
**Applied fix:** `revert_deferred_defaults` now decides once for each memo, which means once for each repository's staged default change, instead of once per row.
- It works the revert out on a clone of the state. It walks every staged row in reverse order through a new helper, `revert_staged_row`, and swaps the clone in only when every row reverts.
- `revert_staged_row` sorts what a staging changed into three field groups: the role, the branch (observed branch and session branch), and the lift (lifecycle, active intent and health). It checks only the groups that staging actually changed (`before != after`), and puts only those back. The lift group still goes through `default_row::revert_reverified_lifecycle`. A group the staging did not change keeps whatever the row holds now, so a role-only row no longer blocks on an unrelated lifecycle change.
- When any row fails the check, or is gone, the whole change stays as it is and `persistence_dirty` is set.
- The live session branch is reverted only for rows whose branch group was reverted. The transition moves the live branch and the row's `session.branch` together, so the two stay in step.

Working on a clone keeps a memo that `defer_default` merged from two transitions correct. Walking in reverse order puts the later staging's `before` back before the earlier staging's `after` is compared.

**Where I departed from the review's snippet:** when the change is kept, its adopted rows are kept too. The review's sketch drops them in both branches. Dropping them would keep part of a transition that the guard has just decided to keep whole. Validation does not refuse either result. Keeping them is what "keep the whole transition" says, and it is what the next save writes. In the revert branch, adopted rows are dropped as before.

**Tests:** I added a fixture, `relaunch_with_a_default_swap`. In it the main checkout moves from `main` to `topic` and the linked worktree switches onto `main`, so restore's single transition demotes the main row and promotes the linked one.
- `default_row_restore_failed_write_keeps_a_swap_whole_when_the_promoted_row_changed`: the linked row's drift is stored as a protection, so the transition's re-check lifts it. The hook marks the promoted row active, which changes a group the transition touched. The assertions are that `validate_for_save` is `Ok`, main stays `Main` on `topic`, linked stays `PrimaryDefault` on `main` and `Active`, and persistence is dirty.
- `default_row_restore_failed_write_reverts_a_swap_past_an_untouched_change`: there is no stored protection, so the transition touches only role and branch. The hook marks the promoted row active. The assertions are that `validate_for_save` is `Ok`, both rows get back their on-disk role and branch, which are `PrimaryDefault` and `ManagedBranch`, and the linked row keeps its newer `Active` lifecycle.
- Before the fix, both tests failed with `Err(DuplicateRole { repository_key: RepositoryKey(1), role: PrimaryDefault })`. The existing restore tests still pass, including `..._keeps_a_row_changed_since_whole` and `..._reverts_the_lifted_protection`.

### IN-01: The PWA names the removed default without its branch, unlike the row above it and the remote TUI

**Files modified:** `bauded/web/removal.js`, `bauded/web/sw.js`, `bauded/src/web.rs`, `bauded/web/tests/removal.test.js`
**Commit:** e07b668
**Applied fix:** `confirmationView` now names rows through one `withBranch` mapping, label then `⎇` then branch. "rows dropped" and "default checkout removed" both use it. The lines are still raw text, and `renderConfirmation` escapes each one through `escapeHtml`. A row the index cannot resolve keeps its bare label. `sw.js` CACHE is now `baude-v11`, and the parity test in `bauded/src/web.rs` pins `baude-v11` and checks that `baude-v10` is gone.

**Tests:**
- `confirmation_view_names_a_removed_default_checkout` now expects `repo:topic ⎇ refs/heads/topic`, the same line "rows dropped" shows, and expects that line in the rendered HTML.
- The new test `confirmation_view_escapes_the_removed_default_branch` gives the row a hostile branch. The view must keep the branch as raw text, and the HTML must hold only its `escapeHtml` form, with no `<img`. A row the index cannot name must render as `checkout 99`.
- Before the fix, both tests failed on the missing branch.

## Verification

Both gates ran in the main checkout, on HEAD e07b668, one after the other. Each exit code was captured directly, with no pipe.

- `scripts/gate.sh`: exit 0, log `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/gate-fix3.log`.
  - 1497 nextest tests passed and 1 was skipped.
  - The PWA node suites ran 98 tests and all passed.
  - The real-roots check passed.
- `scripts/gate.sh --linux`: exit 0, log `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/gate-fix3-linux.log`.
  - Ran in `rust:1-bookworm` as uid 1000.
  - 1497 nextest tests passed and 1 was skipped.
  - The PWA node suites ran 98 tests and all passed.
  - The real-roots check passed.

---

_Fixed: 2026-12-03T11:42:07Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 3_
