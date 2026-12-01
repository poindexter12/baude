---
phase: 23-remote-authoritative-default-branch
plan: "06"
subsystem: tui
status: complete
tags: [tui, refresh, default-branch, background-worker, reservation, persistence, compensation, tdd]

requires:
  - phase: 23-01
    provides: "RepositoryIdentity, repository_identity, apply_default_branch_proposal, DefaultBranch::summary, the unfetched-with-recorded-HEAD outcome"
  - phase: 23-02
    provides: "DefaultLocalRefMissing naming git branch --track"
  - phase: 23-03
    provides: "the bounded, cancellable query and the ssh command double"
  - phase: 23-04
    provides: "PendingPurpose, spawn_default_resolution, poll_default_resolutions, admit_with, DefaultChoice, pinned_in_context, default_unavailable_message, drain_default_resolutions"
provides:
  - "SidebarAction::RefreshDefault: r on any repository parent row"
  - "ActionView.repository_parent"
  - "PendingPurpose::Refresh { repository, identity }, default_resolution_pending"
  - "refresh_selected_repository_default and complete_refresh: ownership, persistence, one reservation, identity, apply, then health from reconcile_primary"
  - "PrimaryOpen { Reopen, SaveOnly } as admit_with's third parameter; save_admission_only"
  - "git::compensate_created_default_worktree and RepositoryIdentity::common_dir"
  - "repository_row resolving indicator; pending refreshes kept in the folder context"
  - "refusal suffix: fix it, then press r on the repository row"
affects: [23-07, 24]

actuals:
  tokens: 19271
  tasks: 3
  commits: 6
plan_head_before: ecb28243c6c8e804bfede696f43fa7a653b6a916
plan_head_after: 84a118863529adbd5c1d9ae4d8bcf33176a0529a

tech-stack:
  added: []
  patterns:
    - "One reservation per completion: complete_refresh holds reserve() through apply, reconciliation or derivation and the save, and calls nothing that asks for a second one"
    - "Save-only admission: a derived row is saved Inactive with the checked convention and started by the user's Enter, never by the background answer"
    - "Compensate before rollback: a failed save that created a managed worktree removes it with plain git worktree remove before memory rolls back, and keeps the row if removal fails"
    - "Git writes stay, state rolls back: the corrected origin/HEAD is committed to Git before the save, so only the state change rolls back on a failed save"

key-files:
  created: []
  modified:
    - baude/src/app.rs
    - baude/src/hierarchy.rs
    - baude/src/ui.rs
    - baude-core/src/git.rs

key-decisions:
  - "RepositoryIdentity gains a public common_dir accessor, so PendingPurpose::Refresh carries exactly repository and identity and the completion matches the saved row through the identity itself"
  - "A refresh's reconciliation observes an external branch switch of the default checkout exactly as startup and reopen do; Phase 24 pins default rows for every path at once"
  - "A refresh that repairs a failed add derives and saves the default row Inactive and starts no session; Enter opens it, and a restart leaves it closed"
  - "A refresh's error message keeps the proposal summary in front of the error, so a failed save still says what Git recorded"

patterns-established:
  - "Refresh refusals are discards: removal, unsafe persistence, a busy repository and a moved repository each record nothing and ask the user to press r again"

requirements-completed: [DEFR-05, DEFR-04, DEFR-02]

coverage:
  - id: D1
    description: "r on a repository parent asks the remote in the background and corrects a stale recorded origin/HEAD from main to release, leaving the default row in place and Available through reconciliation"
    requirement: DEFR-05
    verification:
      - kind: integration
        ref: "baude/src/app.rs#app::tests::refresh_default_corrects_a_stale_recorded_head"
        status: pass
    human_judgment: false
  - id: D2
    description: "The binding: r on any repository parent is RefreshDefault, a checkout child keeps RetryReopen, RetryRecovery or the refusal, a remote row keeps restart"
    verification:
      - kind: unit
        ref: "baude/src/app.rs#sidebar_r_on_a_repository_parent_refreshes_the_default, hierarchy_action_matrix_dispatches_only_authorized_local_actions"
        status: pass
    human_judgment: false
  - id: D3
    description: "Persistence refusal at dispatch and at completion, a failed save that rolls memory back while the Git write stays, one query per repository, and D during a refresh leaving no row in memory or on disk"
    verification:
      - kind: integration
        ref: "baude/src/app.rs#refresh_default_is_refused_while_persistence_is_blocked, refresh_default_discards_its_answer_when_persistence_blocks_meanwhile, refresh_default_rolls_back_memory_when_its_save_fails, refresh_default_while_pending_starts_no_second_query, refresh_default_discards_its_answer_after_the_repository_is_removed"
        status: pass
    human_judgment: false
  - id: D4
    description: "The repository row shows resolving… while its refresh is pending, also when folder scoping would hide it, and not after"
    verification:
      - kind: integration
        ref: "baude/src/app.rs#repository_row_shows_resolving_while_a_refresh_is_pending"
        status: pass
    human_judgment: false
  - id: D5
    description: "Unfetched remote default keeps the recorded HEAD and names git fetch origin; a missing primary stays Unavailable in place after a correction; an external switch is observed like any reconcile"
    verification:
      - kind: integration
        ref: "baude/src/app.rs#refresh_default_keeps_the_recorded_head_and_names_git_fetch_when_unfetched, refresh_default_leaves_a_missing_primary_unavailable_and_in_place, refresh_default_observes_an_external_switch_like_any_reconcile"
        status: pass
    human_judgment: false
  - id: D6
    description: "Failed-add repair: the default row is derived and saved Inactive and Available in the state file, no session starts, Enter opens it, a restart launches nothing, and a failed save removes the worktree it created so a retry saves it baude-managed"
    requirement: DEFR-04
    verification:
      - kind: integration
        ref: "baude/src/app.rs#refresh_default_derives_the_default_row_after_a_failed_add, refresh_default_repair_is_not_launched_on_restart, refresh_default_repair_save_failure_removes_the_worktree_it_created"
        status: pass
    human_judgment: false
  - id: D7
    description: "A removed primary stays removed after r; an unrepaired failed add refuses again; refusals end with fix it, then press r on the repository row"
    requirement: DEFR-04
    verification:
      - kind: integration
        ref: "baude/src/app.rs#refresh_default_leaves_a_deliberately_removed_primary_removed, refresh_default_refusal_updates_a_failed_add, online_add_refuses_a_repository_with_no_resolvable_default"
        status: pass
    human_judgment: false
  - id: D8
    description: "After r moves origin/HEAD to a branch with no local branch, w names git branch --track release refs/remotes/origin/release, and after the user runs it the same w creates topic at release"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude/src/app.rs#refresh_default_then_activation_names_the_local_branch_repair"
        status: pass
    human_judgment: false
  - id: D9
    description: "In a real terminal against a 1Password-backed SSH remote: r shows resolving on the row, j and k stay responsive, and the answer lands"
    human_judgment: true
    rationale: "Needs a real SSH agent approval dialog; joins the phase-end human check plan 23-04 deferred"

duration: 26 min
completed: 2026-11-30
---

# Phase 23 Plan 06: Refresh a Repository's Default Branch Summary

**`r` on a repository parent row now asks that repository's remote again on a worker, and the row shows `resolving…` until the answer lands. The UI thread then checks that the row, persistence, the reservation and the repository identity are all unchanged before it applies the answer. Health comes only from reconciling the default checkout. A repository left unavailable by a failed add gets its default row through a save-only admission that saves it Inactive and starts nothing.**

## Performance

- **Duration:** 26 min
- **Started:** 2026-11-30T20:57:07Z
- **Completed:** 2026-11-30T21:23:14Z
- **Tasks:** 3
- **Files modified:** 4

## Accomplishments

- `ActionView.repository_parent` marks every repository parent row, available or not. `sidebar_action` maps `r` there to `SidebarAction::RefreshDefault`, after the remote-row restart and before the checkout capability match.
- `refresh_selected_repository_default` refuses a second query with `still asking …`. It rediscovers the saved main worktree, requires the saved common dir and captures the identity. It then spawns the plan 23-04 worker with `PendingPurpose::Refresh { repository, identity }` and pins the row in the folder context.
- `complete_refresh` runs its steps in a fixed order:
  - It checks ownership: the row still exists with the identity's common dir.
  - It checks persistence and pending activation.
  - It takes one `reserve()` guard and holds it to the end.
  - It checks the identity and applies the proposal.
  - With a default row, it calls `reconcile_primary` and saves with the checked convention. The message adds `still unavailable: <cause>` when reconciliation says so.
  - Without a default row, a removed primary stays removed. Otherwise it repairs the failed add through `admit_with(…, PrimaryOpen::SaveOnly)`.
  - An `Err` answer with no default row is saved as the repository's Unavailable health, with the refusal message.
- `PrimaryOpen::SaveOnly` saves with the checked convention instead of calling `ensure_primary`, in both places `admit_with` used to reopen. It pushes a new default row `Inactive`. If the save fails before the replacement after `ensure_default_worktree` created a managed worktree, `git::compensate_created_default_worktree` removes that worktree before memory rolls back.
- `RefreshDefault` joins the dispatch persistence refusal. `context_row_ids_raw` keeps every repository with a pending refresh, and `repository_row` shows `resolving…` ahead of every other aggregate.
- `default_unavailable_message` now ends with `fix it, then press r on the repository row`.

## Task Commits

1. **Task 1: r refreshes, tracer**: RED `3546e6b`, GREEN `8dfb760`
2. **Task 2: guards and the resolving row**: RED `ff50015`, GREEN `0947a55`
3. **Task 3: every refresh outcome**: RED `3ceb378`, GREEN `84a1188`

No REFACTOR commits. Tracer feedback gate (auto mode): Task 1's verify was re-run after the GREEN commit and passed 3 of 3, plus the action matrix. ⚡ Tracer verified end-to-end, so expansion went ahead.

## TDD Gate Compliance

Each RED run was recorded from a nextest JUnit report under `.gsd/tdd-evidence/23-06/` and classified with `gsd_run check tdd-red-evidence`. All three returned `RED_EVIDENCE_OK`.

- **Task 1 RED (1 run, 1 failed):** the tracer failed its first assertion, that `r` starts a background query. The message showed `r` still on the checkout retry path: `Cannot retry “clone”: this state has no lifecycle-authorized manual retry`. The fixture, the offline admission and the remote move all succeeded. The RED commit carried one compile-only stub, `default_resolution_pending` returning false.
- **Task 2 RED (9 run, 3 failed):**
  - The target `refresh_default_discards_its_answer_when_persistence_blocks_meanwhile` failed on its message: the Task 1 completion applied the answer, `clone: origin/HEAD corrected from main to release`.
  - The dispatch test got the moved-repository message instead of the persistence refusal.
  - The resolving test found no `resolving…` on the row.
  - Six tests passed as guards on Task 1 code: the keymap, the matrix, the tracer, one query per repository, the save rollback (its checked save was already in Task 1) and the removal discard (the ownership check was already in Task 1).
- **Task 3 RED (21 run, 6 failed):**
  - The target `refresh_default_leaves_a_deliberately_removed_primary_removed` failed on its planned message assertion, after `D` had removed the primary and the refresh had corrected origin/HEAD.
  - The four failed-add tests and the plan 23-04 refusal test failed on the planned refusal suffix, which their shared fixture step asserts.
  - The unfetched warning, the missing primary left unavailable, the external switch and the `r` then `w` sequence passed as guards on Task 1 and 2 code. A first run also failed the switch test in its own fixture. That was fixed before the RED commit and the run recorded again.

## Files Created/Modified

- `baude/src/app.rs`: the action, the dispatch, the purpose, the completion, `PrimaryOpen`, `save_admission_only`, `save_refresh_change`, `unavailable_cause_text`, the persistence gate entry, the context pins and the suffix. Also 17 new tests and their helpers (`refresh_app`, `managed_primary_app`, `failed_add`, `repair_remote`, `press_on_repository`, `answer_after_double`, `close_primary`, `submit_modal_text`, `saved_state_at`, `rev_parse`, …). It also updates the matrix cell, the `ActionView` literal and the plan 23-04 refusal test.
- `baude/src/hierarchy.rs`: `ActionView.repository_parent`.
- `baude/src/ui.rs`: the `resolving` parameter and a shared `RESOLVING` constant.
- `baude-core/src/git.rs`: `RepositoryIdentity::common_dir` and `compensate_created_default_worktree`.

## Decisions Made

See `key-decisions` in the frontmatter.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The matrix's repository `r` cell moved to Task 1**
- **Found during:** Task 1
- **Issue:** Task 1 changes what `r` means on a repository row, so its GREEN commit failed `hierarchy_action_matrix_dispatches_only_authorized_local_actions`, which Task 2 was to update.
- **Fix:** the one cell became `SidebarAction::RefreshDefault` in `8dfb760`. Task 2's RED run kept it as a guard. No other cell changed.
- **Commit:** `8dfb760`

**2. [Rule 3 - Blocking] RepositoryIdentity exposes its common dir**
- **Found during:** Task 1
- **Issue:** ownership step (a) compares the saved row with "the identity's common dir", but the field is private to baude-core.
- **Fix:** I added a read-only `RepositoryIdentity::common_dir()` instead of carrying a second copy in the purpose, as plan 23-04 had to. `PendingPurpose::Refresh` is exactly `{ repository, identity }`.
- **Commit:** `8dfb760`

**3. [Rule 1 - Test design] The resolving test lives in the app tests and matches the truncated name**
- **Found during:** Task 2
- **Issue:** the fixtures it needs, `admission_repo`, `scope_to` and `hang_double`, are private to `app::tests`. The 24-cell sidebar of a 60-column frame truncates `hidden-sibling` to `…en-sibling`.
- **Fix:** the test sits beside the plan 23-04 render tests and uses `render_frame(&app, 60, 12)`. It matches `en-sibling` together with `resolving…` on the same line.
- **Commit:** `ff50015`, `0947a55`

**4. [Rule 1 - Test design] The external-switch test closes the primary first**
- **Found during:** Task 3
- **Issue:** with a live runtime, `save_durable_status` writes the runtime's `session.branch`. That value is set at spawn and never refreshed, so the state file would show `main` as the retained session branch even though reconciliation recorded `feature`.
- **Fix:** the test closes the primary with `x` and `y` before the switch. That is the shape startup reconciles, and what the plan compares against. The plan's assertions are unchanged.
- **Commit:** `3ceb378`

**5. [Rule 1 - Test design] Wider margins on the removal-race test**
- **Found during:** Task 2
- **Issue:** the plan's `AnswerAfter` delay of 1 s leaves little room for a `D` removal that kills a runtime on a host at load 14 to 24. 23-05 needed the same change.
- **Fix:** a 2 s delay and an 8 s bound. The test asserts that the refresh was still pending when the removal returned, so the ordering is checked, not assumed. The persistence-meanwhile test keeps the planned 1 s and 5 s.
- **Commit:** `ff50015`

**6. [Rule 2 - Correctness] Refresh error messages keep the proposal summary**
- **Found during:** Task 3
- **Issue:** by then Git already holds the corrected origin/HEAD. A bare `<name>: <error>` after a failed repair or reconcile save would hide that.
- **Fix:** those two messages read `<name>: <summary>; <error>`. They still contain `state not saved`.
- **Commit:** `84a1188`

---

**Total deviations:** 6 auto-fixed: 4 test design, 1 correctness, 1 blocking. Deviation 1 is counted as blocking.
**Impact on plan:** none on the planned behavior. Every acceptance criterion holds as written.

## Issues Encountered

- Not fixed, out of scope (deviation 4): a live runtime's retained session branch in the state file lags an external switch until the session restarts, because `Session.branch` is never refreshed. This predates the phase and affects startup, reopen and refresh alike. Phase 24's pinning is the natural place to settle it.
- `compensate_created_default_worktree` has no baude-core unit test of its own. `refresh_default_repair_save_failure_removes_the_worktree_it_created` drives it against a real created worktree. That test asserts the worktree is gone, `refs/heads/main` was kept, and the retry saves the row managed.
- The host load average was 14 to 24 throughout.

## Verification

Run on macOS with git 2.54.0. Every exit code was captured unpiped.

- `cargo nextest run -p baude --no-fail-fast`: 403 passed, exit 0.
- `cargo nextest run -p baude-core --no-fail-fast`: 669 passed, 1 skipped, exit 0.
- Task verifies:
  - Task 1: 3 passed, plus the matrix.
  - Task 2: 9 passed.
  - Task 3 `refresh_default | online_add`: 21 passed.
- `cargo fmt --check` exit 0. `cargo clippy --all-targets -- -D warnings` exit 0.
- `scripts/gate.sh --linux` exit 0: 1324 passed, 1 skipped, `gate: all steps passed`. It was run because this plan touches `baude-core/src/git.rs`.
- Grep criteria:

  | Criterion | Count |
  |---|---|
  | `repository_parent` in hierarchy.rs | 2 |
  | `RefreshDefault` in app.rs | 4 |
  | `fn refresh_selected_repository_default` | 1 |
  | `reconcile_primary` inside `complete_refresh` | 1 |
  | `persistence_dirty` inside `complete_refresh` | 1 |
  | `resolving` in ui.rs | 7 |
  | `fn compensate_created_default_worktree` | 1 |
  | `CheckoutLifecycle::Inactive` above the test module | 3 |
  | `press r on the repository row` | 4 |
  | `repair local remote HEAD metadata` | 0 |
  | `removed_primary` inside `complete_refresh` | 1 |
  | `PrimaryOpen::SaveOnly` | 4 |
  | `ensure_primary` or `reopen_checkout` inside `complete_refresh` | 0 |

- Judgment criteria:
  - `complete_refresh` never assigns an Available health. Health changes only through `reconcile_primary`, `admit_with` or the Unavailable arm.
  - Its only admission call passes `PrimaryOpen::SaveOnly`.
  - The removal test uses `D` and the confirm modal and reads the state file.
  - The repair test checks the `Inactive` lifecycle and the no-session state from the state file before Enter.
  - The save-failure test asserts `refs/heads/main` after the failed attempt.

## User Setup Required

None.

## Next Phase Readiness

- Plan 23-07 adds the hints, help, README and the phase gates. The binding to describe is `r` on a repository parent row, available or not: it refreshes the default branch. Enter still reopens from the parent, and `r` on the child row still retries.
- Owner review items carried from the plan: the binding; that discarded refreshes record nothing; that drift is observed like any reconcile; that the repair starts no session.

---
*Phase: 23-remote-authoritative-default-branch*
*Completed: 2026-11-30*

## Self-Check: PASSED

- Commits found on this branch: 3546e6b, 8dfb760, ff50015, 0947a55, 3ceb378, 84a1188
- Files found: baude/src/app.rs, baude/src/hierarchy.rs, baude/src/ui.rs, baude-core/src/git.rs
- Plan verification: the whole baude and baude-core crates, fmt, clippy and the Linux gate exit 0
