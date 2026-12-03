---
phase: 24-pinned-default-rows
fixed_at: 2026-12-03T10:43:24Z
review_path: .planning/phases/24-pinned-default-rows/24-REVIEW.md
iteration: 1
findings_in_scope: 6
fixed: 6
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
