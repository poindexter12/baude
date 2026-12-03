---
phase: 24-pinned-default-rows
plan: "01"
subsystem: baude-core default-row rule
status: complete
tags: [rust, git-worktree, default-branch, reconciliation, tdd]

requires:
  - phase: 23-remote-authoritative-default-branch
    provides: resolve_default_branch offline resolver, DefaultBranchUnavailable::public_message
provides:
  - default_row module - DefaultRow, HeldReason, DefaultFacts, gather_default_facts, plan_default_transition, apply_default_transition, DefaultOutcome, DefaultNotice shape, DefaultDescription, describe_default
  - git::DefaultHolder and git::find_default_holder, shared by ensure_default_worktree
  - EnsureDefaultWorktreeError::HolderUnavailable for a locked or prunable holder
  - suppression::paths_for
  - testing fixtures default_row_clone, default_row_pushed, managed_worktree_dir, worktree_porcelain, branch_heads
affects: [24-02, 24-03, 24-04, 24-05, 24-06, 24-07, 24-08, 25]

plan_head_before: 4f1cee9c89ea950c842cedec0671fdbca72805b3
plan_head_after: ecb9511dd6578c8cb2af8eb7a8668e6232bb74cb
actuals:
  tokens: 28855
  tasks: 3
  commits: 6

tech-stack:
  added: []
  patterns:
    - "Pure plan over one snapshot, then apply on a clone committed only after validate_for_save"
    - "Holder arm order: suppression, then verified usability, then retention"
    - "A linked holder is usable only on an Ok git::reconcile_checkout of its path, stored in DefaultFacts.holder_check"

key-files:
  created:
    - baude-core/src/default_row.rs
  modified:
    - baude-core/src/git.rs
    - baude-core/src/suppression.rs
    - baude-core/src/testing.rs
    - baude-core/src/lib.rs

key-decisions:
  - "DefaultTransition.default_row is None exactly when the plan adopts a row, because only the apply allocates the adopted key"
  - "A Main row at the main path follows Git on every transition, so reobserved also reports a main-checkout branch change with no role change"
  - "Re-observation is emitted only when the observed or session branch actually differs, so a second apply reports nothing"
  - "describe_default was implemented in Task 2 rather than Task 3, because Task 2 behaviors assert on it"
  - "Demoting a PrimaryDefault at a linked path Git still lists but off the default branch is left to plan 24-02, as the plan directs"

requirements-completed: []
# Core rule only: PIN-01, PIN-02, PIN-04 and PIN-05 promise TUI, /rows and PWA
# behavior and creation on open, which plans 24-03 to 24-08 deliver. Left
# Pending in REQUIREMENTS.md, as 08-05 left TISO-04 partial.
requirements-advanced: [PIN-01, PIN-02, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "Main checkout leaving and returning to the default branch moves the default row on the same key and creates nothing, on a real clone and on the pushed shape"
    requirement: PIN-01
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(default_row::tests::tracer_)'"
        status: pass
  - id: D2
    description: "Every holder of the default branch gives a tested DefaultRow: linked reuse and adoption, another workspace, suppressed, removed, locked, prunable, missing, unverified, unresolved, refused"
    requirement: PIN-04
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(default_row::tests::holder_)'"
        status: pass
  - id: D3
    description: "TUI-shaped and daemon-shaped states describe the same default; the transition is idempotent and crash-safe"
    requirement: PIN-05
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(default_row::tests::parity_)'"
        status: pass

duration: 16min
completed: 2026-12-03
---

# Phase 24 Plan 01: Shared Default-Row Rule Summary

**One pure decision in baude-core picks a repository's default row from one Git snapshot, covering a main checkout that leaves and returns and every holder of the default branch: linked, foreign, suppressed, locked, prunable, missing, unverified or none. A clone-validated apply commits it without touching Git or any lifecycle, and `describe_default` produces the single description every surface will render.**

## Performance

- **Duration:** about 16 min
- **Started:** 2026-12-03T05:39:43Z
- **Completed:** 2026-12-03T05:55:46Z
- **Tasks:** 3
- **Files modified:** 5, one created

## Accomplishments

- `default_row.rs`: `plan_default_transition` is pure over `DefaultFacts`. `apply_default_transition` mutates a clone, allocates adoption keys on it, and commits only after `validate_for_save`. A refused transition leaves the state byte-for-byte unchanged.
- `gather_default_facts(main_worktree, common_dir)` refuses a main folder whose discovered common directory or main worktree differs from the saved row (`GatherDefaultError::IdentityChanged`). It also verifies a linked holder with `git::reconcile_checkout` into `holder_check`.
- `git::find_default_holder` is now the one reuse check. `ensure_default_worktree` calls it and refuses a locked or prunable holder as `HolderUnavailable`.
- Suppression is read for every store path of the repository through the new `suppression::paths_for` and is checked before retention. A row this client kept at a path the other client removed is never promoted or retained.
- `describe_default` and the documented render rule: a retained or unresolved default names its checkout with the resolved branch, or no branch, plus the reason, never the row's saved branch.

## Task Commits

1. **Task 1, tracer: main checkout leaves and returns**
   - RED `30414fc` test(24-01): add failing tracer for the main checkout moving the default row
   - GREEN `8ac8495` feat(24-01): move the default row with the main checkout through one shared transition
2. **Task 2: every holder of the default branch**
   - RED `d86ac3b` test(24-01): add failing tests for every holder of the default branch
   - GREEN `fb9f36a` feat(24-01): decide the default row for every holder of the default branch
3. **Task 3: one description, idempotence**
   - `9a9c423` test(24-01): guard one default description across TUI and daemon state shapes
   - `ecb9511` docs(24-01): document the shared render rule and the transition concurrency guarantee

## TDD Gate Compliance

- **Task 1 RED:** `cargo nextest run -p baude-core --profile red -E 'test(default_row::tests::tracer_)'` exited 100. Both tracers failed on their first planned assertion: the stub returned `Unresolved { reason: "" }` where `Checkout(CheckoutKey(1))` was expected. The fixtures, gather and the pushed shape's NameFallback assertion had already passed. Classifier: `RED_EVIDENCE_OK` on JUnit. Semantic assessment: intentional RED.
- **Tracer feedback gate:** auto mode was on, so `<verify>` was re-run end-to-end after GREEN and exited 0 with 2 tests before expanding.
- **Task 2 RED:** 17 holder tests ran. 14 failed on their first planned DefaultRow or role assertion, showing the Task 1 planner's `NotCreated`. Classifier: `RED_EVIDENCE_OK`. Three passed as guards over Task 1 code, which built the identity check, the clone-validated refusal and the Unresolved arm: `holder_unresolved_default_changes_no_roles`, `holder_refused_transition_leaves_state_unchanged` and `holder_gather_refuses_a_main_folder_from_another_repository`.
- **Task 3:** all 6 parity tests passed on first run. Classifier: `INVALID_RED / unexpected_green`. Investigation: `describe_default` was implemented in Task 2 GREEN `fb9f36a`, because four Task 2 behaviors assert on it. The parity tests are therefore guards and were committed as `test(24-01)`. The only remaining Task 3 step was documentation, committed as `docs(24-01)`, so no behavior was added without RED. Recorded as a deviation below.
- Evidence records live under `.gsd/tdd-evidence/24-01/`, which is ignored; this section is the durable record.

### Guard mutations, each applied alone and reverted

| Mutation | Test that failed | Result |
|---|---|---|
| Retained Unusable row returned as `Checkout(key)` | holder_locked_retained_default_with_a_stale_branch_names_the_resolved_branch | 1 failed, exit 100 |
| Suppression guard dropped for a Linked holder | holder_other_client_suppression_keeps_a_local_row_from_the_default | 1 failed, exit 100 |
| Identity comparison skipped in gather | holder_gather_refuses_a_main_folder_from_another_repository | 1 failed, exit 100 |
| Linked holder promoted without an Ok holder_check | holder_unverified_linked_worktree_is_held_not_promoted | 1 failed, exit 100 |
| Unusable retention checked before suppression | holder_suppressed_locked_retained_row_is_not_retained | 1 failed, exit 100 |
| Unusable holder treated like Linked | holder_locked_worktree_on_default_is_held_not_promoted | 1 failed, exit 100 |
| Adopted row managed_by_baude set true | holder_unrowed_linked_worktree_is_adopted_as_the_default_row | 1 failed, exit 100 |

## Verification

- `cargo nextest run -p baude-core --no-fail-fast`: exit 0, 698 passed, 1 skipped.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. `cargo fmt --check`: exit 0. `cargo check --workspace --all-targets`: exit 0, so baude and bauded still compile against the new error variant.
- `scripts/gate.sh` was not run, per C3-03.
- `sed '/mod tests/,$d' baude-core/src/default_row.rs | grep -c "managed_by_baude: true"` is 0.
- No test asserts on Git stderr. Every Git fact is read back through state, porcelain or ref snapshots.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The linked fixture branch was renamed from `feature/kept` to `topic/kept`**
- **Found during:** Task 1 GREEN
- **Issue:** Git cannot create `refs/heads/feature` while `refs/heads/feature/kept` exists, so the plan's `git switch -c feature` beside a `feature/kept` worktree exits 128.
- **Fix:** the linked worktree uses `topic/kept`. Every `feature` assertion from the plan is kept verbatim.
- **Files modified:** baude-core/src/default_row.rs tests
- **Commit:** 8ac8495

**2. [Rule 3 - Blocking] describe_default was implemented in Task 2, not Task 3**
- **Found during:** Task 2 RED
- **Issue:** the Task 2 behaviors `holder_missing_default_worktree_is_retained_with_its_reason`, `holder_missing_former_default_after_the_remote_default_changes`, `holder_locked_retained_default_with_a_stale_branch_names_the_resolved_branch` and `holder_owned_default_removed_by_one_client_reads_removed_in_both` assert on `describe_default`.
- **Fix:** a stub in the Task 2 RED commit, implemented in Task 2 GREEN. As a result, Task 3's parity tests are guards with an `unexpected_green` RED verdict, recorded above.
- **Commit:** d86ac3b, fb9f36a

**3. [Protocol] Requirements left Pending rather than marked complete**
- **Issue:** the executor protocol marks a plan's requirements complete, but PIN-01, PIN-02, PIN-04 and PIN-05 promise surface behavior, creation on open and cross-surface agreement that plans 24-03 to 24-08 deliver, and each later plan lists the same IDs.
- **Fix:** `requirements.mark-complete` was not run; this SUMMARY records them under `requirements-advanced`. Plan 24-08, the last plan for all five, is the natural place to mark them.

### Additions within scope

- `DefaultFacts::is_suppressed` and `DefaultFacts::is_removed_primary` compare paths through `folder_key`, so the planner and the tests share one comparison.
- `Reobservation` and `Adoption` structs carry the pure plan's writes to the apply.

## Known Stubs

| Item | File | Reason | Resolved by |
|---|---|---|---|
| `DefaultNotice` is defined but never emitted; `notices` is always empty | baude-core/src/default_row.rs | The plan defines the shape only | Plan 24-02 |
| A PrimaryDefault at a linked path Git still lists, but off the default branch, is left unchanged | baude-core/src/default_row.rs, the role loop of plan_default_transition | The plan assigns that demotion to 24-02; until it lands, such a row together with a new default holder makes the apply refuse with DuplicateRole | Plan 24-02 |

## Threat Flags

None. No new endpoint, auth path or file write was added. The only new read is the existing suppression store, through `paths_for`.

## Issues Encountered

None beyond the deviations. No timing flakes: the full suite passed on its first run.

## Next Phase Readiness

Plan 24-02 can build demotion and notices on `plan_default_transition`'s role loop and the defined `DefaultNotice`. Plans 24-03 to 24-07 can call `gather_default_facts`, `apply_default_transition` and `describe_default` as specified.

## Self-Check: PASSED
