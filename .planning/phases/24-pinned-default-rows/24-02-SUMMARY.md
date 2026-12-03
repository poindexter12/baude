---
phase: 24-pinned-default-rows
plan: "02"
subsystem: baude-core default-row rule and reconciliation binding
status: complete
tags: [rust, git-worktree, default-branch, reconciliation, tdd]

requires:
  - phase: 24-pinned-default-rows
    provides: "24-01 default_row module: plan_default_transition, apply_default_transition, DefaultNotice shape, gather_default_facts"
provides:
  - "Case E demotion: a PrimaryDefault at a linked path Git still lists that no longer fills the slot becomes a ManagedBranch row on the branch Git reports"
  - "DefaultNotice emission for a demoted baude-made row whose own HEAD moved, and DefaultNotice::message, the one wording"
  - "DefaultRow::state"
  - "BranchBinding::Transitions for PrimaryDefault"
  - "consistent detached reconcile for rows recorded detached, in record_checkout_reconciliation and plan_reopen"
  - "record_checkout_reconciliation never writes Protected beside a live runtime"
  - "default_row::reverify_transitioned_rows and default_row::record_reverified_rows"
  - "the commit-once contract documented on apply_default_transition"
affects: [24-03, 24-04, 24-05, 24-06, 24-07, 24-08]

plan_head_before: de63c9e20cb3a54d5db4d119f708477d35d764de
plan_head_after: c638ec5d5a50aac3b5b87f532b5b7eaa76826e93
actuals:
  tokens: 17179
  tasks: 3
  commits: 5

tech-stack:
  added: []
  patterns:
    - "Case E re-observes a demoted row from its own inventory record; the notice compares that record against the recorded branch before any write"
    - "Verified re-check after a transition: select only rows whose stored protection lifts_on_reconcile can lift, reconcile them, record on a clone, commit once"

key-files:
  created: []
  modified:
    - baude-core/src/default_row.rs
    - baude-core/src/lifecycle.rs

key-decisions:
  - "Notices are computed in the pure plan as DefaultTransition.notify and filled in by the apply, because the resulting default, an adopted key included, is known only after the apply"
  - "Case E excludes suppressed paths and paths Git no longer lists; those keep the 24-01 ManagedBranch arm with no re-observation and no notice"
  - "lifecycle::lifts_on_reconcile is pub(crate) so reverify_transitioned_rows selects exactly the causes a verified reconcile can lift"
  - "record_reverified_rows takes the results as a slice and returns how many lifecycles changed"
  - "Detached main is out of scope here: resolve_default_branch still refuses it until plan 24-03, so the transition leaves a detached main row unchanged and the Main binding follows"

requirements-completed: []
# Core rule only, as in 24-01: PIN-03, PIN-04 and PIN-05 promise TUI,
# daemon and PWA behavior that plans 24-04 to 24-08 deliver.
requirements-advanced: [PIN-03, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "A baude-made default worktree switched away or detached becomes an available ManagedBranch row with one notice; the default row is re-established"
    requirement: PIN-03
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(default_row::tests::demote_)'"
        status: pass
  - id: D2
    description: "No transition changes any ref, worktree inventory or HEAD over main switch, adoption, linked switch, detach, held-elsewhere and switch back"
    requirement: PIN-04
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(default_row::tests::invariant_)'"
        status: pass
  - id: D3
    description: "Reconciliation no longer drags a default row; the transition moves it, lifts nothing, and the verified re-check lifts what evidence allows"
    requirement: PIN-05
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(not_dragged) | test(recorded_detached) | test(never_protects_a_row_with_a_runtime) | test(managed_branch_worktree_recovers_on_switch_back) | test(default_row::tests::reverify_)'"
        status: pass

duration: 27min
completed: 2026-12-03
---

# Phase 24 Plan 02: Linked Default Demotion and the Transitions Binding Summary

**A baude-made default worktree switched to another branch or detached now becomes an ordinary, removable ManagedBranch row on the branch Git reports, the default row is re-established in the same clone-validated apply, and exactly one PIN-03 notice with one shared wording says so. Reconciliation no longer drags a PrimaryDefault row along with a `git switch`: `BranchBinding::Transitions` leaves that to the transition, and a verified re-check lifts a stale protection afterward.**

## Performance

- **Duration:** about 27 min
- **Started:** 2026-12-03T05:59:54Z
- **Completed:** 2026-12-03T06:27Z
- **Tasks:** 3
- **Files modified:** 2

## Accomplishments

- Case E in `plan_default_transition` replaces the 24-01 placeholder: a PrimaryDefault at a linked path Git still lists, not filling the slot, becomes ManagedBranch. Its `managed_by_baude` and lifecycle are untouched, and its branch is re-observed from its own record, `None` when detached. The demotion and any promotion land on one clone, so validation never sees two default rows.
- `DefaultNotice` is emitted only for a demoted row with `managed_by_baude` true whose record's branch differs from its recorded branch. A main-checkout switch, a user's own worktree and a resolved-default change emit nothing.
- `DefaultNotice::message(repo)` is the single wording: `{repo}: the default worktree is now on {branch}` or `is now detached`, then `, so it is an ordinary worktree you can remove with D;` and a closing clause that follows `resulting`. It never says `back` and contains no parentheses of its own.
- `lifecycle.rs`: `BranchBinding::Transitions` for PrimaryDefault, `consistent_detached` in both `record_checkout_reconciliation` and `plan_reopen`, and an explicit arm that reports a cause beside a live runtime without writing Protected. The `BranchBinding` doc comment is rewritten in place and keeps the SQ-5 and SQ-14 history, the path-bound runtime guarantee and activation by path.
- `reverify_transitioned_rows` reconciles only rows the outcome touched whose stored protection can lift, so an ordinary tick runs no Git. `record_reverified_rows` records the results on a clone and commits only after `validate_for_save`. The stage, verify, record, commit-once contract is documented on `apply_default_transition` and both functions.

## Task Commits

1. **Task 1, tracer: a switched-away baude-made default is demoted with one notice**
   - RED `e2b0bc8` test(24-02): add failing tests for demoting a switched-away default worktree
   - GREEN `cedb5d3` feat(24-02): demote a switched-away default worktree and emit the PIN-03 notice
2. **Task 2: every demotion shape and the no-Git-mutation invariant**
   - `62da025` test(24-02): guard every demotion shape and the no-Git-mutation invariant
3. **Task 3: reconciliation stops dragging the default row**
   - RED `f86b02d` test(24-02): invert the default follow tests and add failing reconcile tests
   - GREEN `c638ec5` feat(24-02): stop reconciliation dragging the default row and re-check demoted rows

## TDD Gate Compliance

- **Task 1 RED:** `cargo nextest run -p baude-core --profile red -E 'test(default_row::tests::demote_)'` exited 100 with 3 of 3 failing. The target, `demote_baude_made_default_switched_away_becomes_a_managed_branch_row`, failed on its `changes` assertion: the 24-01 placeholder left the row PrimaryDefault. The no-switch case failed the same way and the message case on the empty stub. `linked_default` had already proved the worktree was the default before the switch. Classifier: `RED_EVIDENCE_OK`. Semantic assessment: intentional RED.
- **Tracer feedback gate:** auto mode was on, so `<verify>` was re-run end-to-end after GREEN, exit 0 with 3 tests, before expanding.
- **Task 2:** all 10 tests passed on Task 1 code. Classifier: `INVALID_RED / unexpected_green`. Investigation: case E writes no lifecycle and never touches `managed_by_baude` by construction, so the detached, user-owned, runtime and protection behaviors already held. The tests are guards, committed as `test(24-02)`, and no Task 2 `feat` commit exists because there was nothing to implement. Each guard is proven by a mutation below.
- **Task 3 RED:** 9 tests ran, 6 failed on their planned assertions. Both inverted tests failed on `branch_binding` returning Follows, the reopen test because `plan_reopen` still adopted the drift, the detached managed row because Detached still protected it, and both reverify tests on the empty stub. The target, `unmanaged_primary_is_not_dragged_by_a_git_switch`, had first asserted the clone resolves its default to `main`. Classifier: `RED_EVIDENCE_OK`. `reconciliation_never_protects_a_row_with_a_runtime` passed in RED because `is_protected` already counts Running. It is a guard, and GREEN made the rule an explicit arm. `managed_branch_worktree_recovers_on_switch_back_and_relabels_stale_identity` and `reverify_skips_rows_that_are_not_protected` are guards by design.
- Evidence records live under `.gsd/tdd-evidence/24-02/`, which is ignored; this section is the durable record.

### Guard mutations, each applied alone and reverted

| Mutation | Test that failed | Result |
|---|---|---|
| A demotion sets `managed_by_baude` true | demote_user_owned_default_worktree_gives_no_notice | 1 failed, exit 100 |
| A notice is emitted whatever the ownership | demote_user_owned_default_worktree_gives_no_notice | 1 failed, exit 100 |
| The transition lifts IdentityChanged and BranchChanged on a re-roled row | demote_keeps_protection_until_a_verified_reconcile, demote_never_lifts_identity_on_inventory_alone | 2 failed, exit 100 |
| The transition resets a Running re-roled row to Inactive and drops its runtime | demote_running_default_keeps_its_runtime | 1 failed, exit 100 |
| Case E skips re-observing a detached worktree | demote_detached_default_worktree_is_a_detached_managed_row, invariant_no_transition_moves_any_branch_or_head | 2 failed, exit 100 |
| A main-path demotion also emits a notice | demote_main_switch_gives_no_notice | 1 failed, exit 100 |
| The apply runs `git switch --detach` in each re-roled row's folder | invariant_no_transition_moves_any_branch_or_head and 2 others | 3 failed, exit 100 |
| The runtime arm removed and the Protected guard narrowed to `Protected` only | reconciliation_never_protects_a_row_with_a_runtime | 1 failed, exit 100 |
| `reverify_transitioned_rows` selects every touched row, protected or not | reverify_skips_rows_that_are_not_protected | 1 failed, exit 100 |

The first attempt at the runtime mutation gated on `!is_protected()`, which is true for Running, so it was a no-op and every test passed. It was rerun gated on Running and failed as shown.

## Tests inverted, never deleted

- `unmanaged_primary_follows_a_real_git_switch_and_stays_available` became `unmanaged_primary_is_not_dragged_by_a_git_switch`, moved to a real clone. Order asserted: reconciliation protects with BranchChanged and keeps `refs/heads/main`, the transition makes it Main on `refs/heads/other` with Protected(BranchChanged) still stored, and only the following reconcile lifts it. The detach and switch-back halves run transition first, then reconcile.
- `baude_made_default_worktree_follows_and_stale_protection_lifts` became `baude_made_default_worktree_is_not_dragged_and_stale_protection_lifts`, on a real clone with the default worktree at the managed default path. Reconciliation alone protects, the transition makes it ManagedBranch with one notice and the protection still stored, and the verified reconcile lifts it. IdentityChanged, BranchChanged and Detached rows with intact folders lift after transition then reconcile, through admission and reopen.
- `managed_branch_worktree_whose_branch_changed_reports_a_branch_cause`: the SQ-14 segment that asserted a baude-made PrimaryDefault follows now asserts reconciliation protects it, the transition makes it Main with the protection kept, and the reconcile lifts it. The test moved to the real-clone fixture.
- `rows_stuck_at_identity_changed_by_a_branch_switch_recover_on_reconcile`: the admission and reopen segments for a stuck PrimaryDefault now run the transition first and assert the protection is still stored before the reconcile lifts it. Moved to the real-clone fixture; the pinned-row segments are unchanged.

## Verification

- `cargo nextest run -p baude-core --no-fail-fast`: exit 0, 714 passed, 1 skipped.
- Task 1 verify: 3 tests, exit 0. Task 2 verify: 10 tests, exit 0. Task 3 verify: 9 tests, exit 0.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. `cargo fmt --check`: exit 0. Each exit was captured unpiped.
- `scripts/gate.sh` was not run, per C3-03.
- Acceptance greps: `Transitions` 4 in lifecycle.rs, the old `Main | PrimaryDefault => Follows` arm 0, the old test names 0, the new names 1 each, `pub fn reverify_transitioned_rows` 1, `pub fn message` 1, `remove with D` 4.
- No test asserts on Git stderr. The invariant test compares `git for-each-ref`, `git worktree list --porcelain` and `git rev-parse HEAD` in every listed worktree.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Unused `mut` on two test closures**
- **Found during:** Task 3 verification, `cargo clippy --workspace --all-targets -- -D warnings`
- **Issue:** the Task 2 guard commit declared `let mut apply` and `let mut step` closures that do not need to be mutable, which fails clippy under `-D warnings`.
- **Fix:** removed both `mut`s in the Task 3 GREEN commit.
- **Commit:** c638ec5

### Scope adjustments

**2. [Scope] Detached main checkout left to plan 24-03**
- **Found during:** Task 2, the first draft of `demote_main_switch_gives_no_notice`
- **Issue:** a draft step detached the main checkout and expected the Main row to re-observe `None`. `resolve_default_branch` still refuses a detached main, so the transition resolves Unresolved and changes nothing. Plan 24-03 owns that, per CONTEXT [Detached-main].
- **Fix:** the step was dropped. The test keeps the 24-01 tracer sequence the plan names. The inverted `unmanaged_primary_is_not_dragged_by_a_git_switch` detach half still runs transition first and then lets the Main binding follow.

**3. [Protocol] Task 2 has no `feat` commit**
- Every Task 2 behavior already held after Task 1 GREEN, recorded as `unexpected_green` above. There was nothing to implement, so the task is one guard commit, each guard proven by a mutation.

**4. [Protocol] Requirements left Pending rather than marked complete**
- As in 24-01, PIN-03, PIN-04 and PIN-05 promise surface behavior that plans 24-04 to 24-08 deliver. `requirements.mark-complete` was not run; they are recorded under `requirements-advanced`.

### Additions within scope

- `DefaultRow::state()` names a default row's `DefaultState`. The apply uses it for `DefaultNotice::resulting`, and surfaces can use it too.
- `DefaultTransition.notify` carries the pure plan's notice candidates to the apply.
- The `message` test also covers the Held and Removed closing clauses, beyond the NotCreated and Checkout results the plan names.

## Gaps handed to later plans

- **24-04:** `baude` crate tests `app::tests::admit_repository_follows_a_git_switch_in_the_unmanaged_primary` and `app::tests::refresh_default_observes_an_external_switch_like_any_reconcile` now fail, 635 of 637 passing across baude and bauded. Both encode a default that follows its branch, and 24-04 names both for inversion. `baude/src/app.rs` near line 2837 still tests `branch_binding(existing) == Follows`, which is now false for a PrimaryDefault, so the TUI reconcile path needs the transition-first wiring 24-04 adds.
- **24-04 and 24-06:** call `apply_default_transition`, then `reverify_transitioned_rows` and `record_reverified_rows`, then save once, under one reservation, as documented on `apply_default_transition`.
- **24-03:** a detached main checkout still resolves Unresolved, so the default row does not move when the main checkout detaches.

## Known Stubs

None. Both 24-01 stubs this plan resolved, DefaultNotice never emitted and the linked PrimaryDefault left unchanged, are marked fixed in `.planning/WINDOWS.md` as entries 16 and 17.

## Threat Flags

None. No endpoint, auth path or file write was added. `reverify_transitioned_rows` runs only the read-only `git::reconcile_checkout`.

## Issues Encountered

No timing flakes. The full baude-core suite passed on its first full run after the two inversions.

## Next Phase Readiness

Plans 24-04 and 24-06 can wire the transition, the verified re-check and one save into the TUI tick and the daemon poll, and render `DefaultNotice::message`. Plan 24-03 can make a detached main checkout resolve.

## Self-Check: PASSED

All three files exist and all five commits are ancestors of HEAD.
