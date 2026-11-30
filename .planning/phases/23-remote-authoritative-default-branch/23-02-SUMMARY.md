---
phase: 23-remote-authoritative-default-branch
plan: "02"
subsystem: git
tags: [git, default-branch, name-fallback, branch-activation, tdd]

requires:
  - phase: 23-01
    provides: "resolve_with with Contact, Resolution, recorded_head, observe_head, exact_tracking_ref, tracking_commit, refuse_direct_head, propose_remote_default_branch, apply_default_branch_proposal, DefaultBranchSource::NameFallback, RemoteSilence, GitFixture::pushed, ask_and_apply, and the ratified precedence contract"
provides:
  - "name_fallback: after the remote loop and the dangling check, refs/remotes/<r>/main then master, remote by remote; proposed for recording online, never written offline"
  - "RemoteOutcome: each remote's silence and observed HEAD reach the fallback, so its write is rechecked against the remote it records for"
  - "The #73 adoption rule removed: adopt_tracked_remote_head, TrackedUpstream, tracked_upstream, adopt and DefaultBranchUnavailable::AmbiguousTrackedDefault are gone"
  - "NoCandidate text names what was tried and `git remote set-head <first> -a`, with origin when the list is empty"
  - "BranchActivationError::DefaultLocalRefMissing { local_ref, remote_ref, local_branch } naming `git branch --track` and the `--no-track` form"
  - "BranchActivationError::DefaultLocalRefUnverifiable { local_ref, remote_ref, local_branch } naming `git branch -f --track` and the `--no-track` form"
  - "default_branch_precedence_follows_the_contract_table: ten rows, independent online and offline fixtures, convergence"
affects: [23-03, 23-04, 23-05, 23-06, 24]

actuals:
  tokens: 18209
  tasks: 3
  commits: 5
plan_head_before: cb63872cf6b630583a3d132f0e79e11a33b2db37
plan_head_after: c974f13b02bd1ed66b43344c9214b434ed205389

tech-stack:
  added: []
  patterns:
    - "Two-tier resolve: evidence remote by remote, then names remote by remote; the fallback reuses the loop's observed HEAD as its write baseline"
    - "Activation refusals separate an absent ref from one that exists but fails the commit check, using the same exact for-each-ref line as tracking refs"
    - "Repair hints are proven by running the failing control command first, then the named repair, then retrying"
    - "Precedence table test builds each row twice, once per contact, in separate fixture directories"

key-files:
  created: []
  modified:
    - baude-core/src/git.rs
    - baude/src/app.rs

key-decisions:
  - "The fallback carries each remote's observed HEAD from the loop, not a second read, so apply rechecks exactly the baseline the decision used"
  - "An online name fallback onto a direct remote HEAD fails with DirectRemoteHead; offline the same shape still returns the branch by name and writes nothing"
  - "Activation hints name both the --track command and the --no-track form with a condition, instead of re-implementing Git's refspec tracking rule"
  - "exact_tracking_ref also classifies the local default branch: Missing gives DefaultLocalRefMissing, Present or Symbolic gives DefaultLocalRefUnverifiable, a for-each-ref error gives DefaultUnavailable"

patterns-established:
  - "A table test row names itself in every assertion message, so a failure points at the contract row"

requirements-completed: [DEFR-03, DEFR-04, DEFR-01]

coverage:
  - id: D1
    description: "With no remote evidence, refs/remotes/<r>/main then master is used: proposed and recorded on apply online, returned with nothing written offline"
    requirement: DEFR-03
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#git::tests::default_branch::online_resolve_falls_back_to_main_and_records_it_when_the_remote_is_unreachable"
        status: pass
      - kind: integration
        ref: "baude-core/src/git.rs#git::tests::default_branch::offline_resolve_falls_back_to_main_without_writing"
        status: pass
      - kind: integration
        ref: "baude-core/src/git.rs#fallback_prefers_main_over_master, fallback_uses_master_when_main_is_absent, reachable_remote_without_a_head_symref_falls_back_by_name"
        status: pass
    human_judgment: false
  - id: D2
    description: "A checkout's or linked worktree's branch is never the default; with no evidence and no main or master the repository is refused naming git remote set-head origin -a, and nothing is written"
    requirement: DEFR-04
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#pushed_repo_tracking_a_feature_branch_is_never_adopted, default_branch_in_a_linked_worktree_is_not_adopted, linked_worktrees_tracking_branches_still_fail_closed, no_configured_remote_is_refused_naming_set_head_origin, origin_is_asked_once_when_it_is_also_the_upstream"
        status: pass
    human_judgment: false
  - id: D3
    description: "A verified recorded HEAD is never downgraded to a name guess; dangling and malformed recorded HEADs still fail closed and are not rewritten"
    requirement: DEFR-01
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#unreachable_remote_keeps_a_verified_recorded_head, malformed_recorded_head_fails_closed_when_the_remote_is_silent, silent_remote_never_rewrites_a_dangling_remote_head"
        status: pass
    human_judgment: false
  - id: D4
    description: "The two-remote precedence contract is one table with one test, online and offline on independent fixtures, with online-then-offline convergence"
    requirement: DEFR-01
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#git::tests::default_branch::default_branch_precedence_follows_the_contract_table"
        status: pass
    human_judgment: false
  - id: D5
    description: "Activation refusals name the Git command that repairs each shape: missing local branch, unmapped tracking ref, unreadable local branch; each command is run and the activation then succeeds"
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#activation_on_a_tracking_ref_only_shape_names_the_local_branch_repair, activation_with_an_unmapped_default_tracking_ref_names_the_no_track_command, activation_with_an_unreadable_local_default_branch_names_the_reset_command"
        status: pass
    human_judgment: false
  - id: D6
    description: "The name fallback never writes over a direct refs/remotes/<r>/HEAD"
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#git::tests::default_branch::online_fallback_refuses_to_replace_a_direct_remote_head"
        status: pass
    human_judgment: false
  - id: D7
    description: "No baude or bauded test relied on adoption: the workspace suite passes on macOS and Linux"
    verification:
      - kind: other
        ref: "cargo nextest run --workspace: 1254 passed; scripts/gate.sh --linux on git 2.39.5: 1255 passed, all steps"
        status: pass
    human_judgment: false

duration: 21min
completed: 2026-11-30
status: complete
---

# Phase 23 Plan 02: Name Fallback and Removal of the #73 Adoption Rule Summary

**When no remote has evidence, baude now uses `<remote>/main` then `<remote>/master`, remote by remote. Online the choice is proposed and recorded through apply, and offline it is returned with nothing written. The rule that adopted a checkout's tracked branch is gone. Branch activation names the exact Git command that repairs a missing or unreadable local default branch.**

## Performance

- **Duration:** 21 min
- **Started:** 2026-11-30T18:21:51Z
- **Completed:** 2026-11-30T18:43:28Z
- **Tasks:** 3
- **Files modified:** 2

## Accomplishments

- `name_fallback` runs after the remote loop and the remembered-dangling check. Each remote's silence and observed HEAD reach it through `RemoteOutcome::NoEvidence`. Online it sets `record_target` and calls `refuse_direct_head` first. Offline it reports `NameFallback { silence: NotAsked, recorded: false }`.
- The #73 rule is deleted. The offline order is now exactly: recorded HEAD per remote, remembered dangling, name fallback, `NoCandidate`. `upstream_field` remains, and it only chooses which remote is asked first.
- `NoCandidate` now reads "no default branch found for <remotes>: no verified remote HEAD is recorded, the remote did not name one, and neither <first>/main nor <first>/master exists; run `git remote set-head <first> -a`".
- Activation tells `DefaultLocalRefMissing` from the new `DefaultLocalRefUnverifiable`. Both hints include the `--no-track` form. Each named command is run in a test on a real shape, after a control command that cannot repair that shape.
- The table test covers rows P1 to P10 of the ratified contract. Mutating the fallback to walk remotes in reverse fails it on P7, with the row named in the message.

## Task Commits

1. **Task 1: Unreachable remote falls back to origin/main (tracer)**: RED `645f496`, GREEN `897e062`
2. **Task 2: Delete the #73 rule; pin non-adoption, fallback edges, refusal text and activation hints**: RED `b811084`, GREEN `10b9d1f`
3. **Task 3: Two-remote precedence table**: `c974f13` (test only; every row passed at once, see below)

No REFACTOR commits were needed.

## TDD Gate Compliance

Each task's tests were committed before its implementation. RED evidence came from nextest JUnit reports and was checked with `gsd_run check tdd-red-evidence`.

- **Task 1 RED (RED_EVIDENCE_OK):** the target `online_resolve_falls_back_to_main_and_records_it_when_the_remote_is_unreachable` failed at its first `unwrap` on `NoCandidate { remotes: ["origin"] }`. The offline sibling failed the same way. Semantic assessment: both failed on the planned missing behavior, with no build or fixture fault.
- **Task 2 RED (RED_EVIDENCE_OK, 16 run, 6 failed):** the target `pushed_repo_tracking_a_feature_branch_is_never_adopted` failed at `unwrap_err` on an adopted `origin/trunk`. `default_branch_in_a_linked_worktree_is_not_adopted` also got an adopted value, and `linked_worktrees_tracking_branches_still_fail_closed` got `AmbiguousTrackedDefault`. The three activation tests failed on the old reopen hint and on the missing unverifiable variant. Each failure was on its planned assertion. The other ten tests passed as guards, because Task 1 GREEN had already built the fallback they pin. The RED commit carried compile-only variant shapes, the same practice as 23-01, so the hint assertions could fail on their text.
- **Task 3 (no RED):** the table test passed on its first run. As the plan anticipated, every row pins behavior that 23-01 and Tasks 1 and 2 already built: P1, P3, P5 and P8 come from the 23-01 online decision table, P4 and P6 from 23-01's keep-recorded rule, P2 and P9 from the offline fail-closed rules, and P7 and P10 from this plan's name fallback tier. No row needed a `fix(23-02)` commit. To show the test is not vacuous, a throwaway mutant that reversed the fallback's remote order failed it on P7. The mutant was reverted before the commit.

## Files Created/Modified

- `baude-core/src/git.rs`: `RemoteOutcome`, `name_fallback`, `unusable_default_local_ref`; the adoption functions and `AmbiguousTrackedDefault` removed; the `NoCandidate`, `DefaultLocalRefMissing` and `DefaultLocalRefUnverifiable` Displays; the `record_remote_head` and `exact_tracking_ref` doc comments; 19 new or rewritten tests plus the table test.
- `baude/src/app.rs`: one comment that still described resolve-level adoption.

## Decisions Made

- The fallback's observed HEAD comes from the loop's own read, so apply compares against the same baseline the decision used. `relied_target` is `None`, because the fallback is reached only when every remote's recorded HEAD was missing or direct.
- Direct remote HEAD: online the fallback refuses with `DirectRemoteHead`, and offline it still answers by name. The two contacts differ only in whether they write, which matches the contract.
- `exact_tracking_ref` now also classifies the local default ref. Its doc comment says so. A `for-each-ref` error maps to `BranchActivationError::DefaultUnavailable`, as the plan specified.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Stale comment] baude/src/app.rs described resolve-level adoption**
- **Found during:** Task 2 step 6
- **Issue:** the comment above `removal_app` said adoption, including a default branch in a linked worktree, is pinned in the default_branch tests. That is no longer true.
- **Fix:** it now says the resolve order, the name fallback and the refusal to take a checkout's or linked worktree's branch are pinned there. Comment only, no test changed, and no baude or bauded test relied on adoption.
- **Files modified:** baude/src/app.rs
- **Commit:** `10b9d1f`

---

**Total deviations:** 1 auto-fixed (a stale comment)
**Impact on plan:** none on behavior or scope.

## Issues Encountered

None.

## Verification

- `cargo nextest run -p baude-core -E 'test(falls_back_to_main)'`: 2 passed
- `cargo nextest run -p baude-core -E 'test(default_branch::)'`: 56 passed
- The Task 2 four-test activation and direct-HEAD filter: 4 passed, within the 16-test RED and GREEN set
- `cargo nextest run --workspace`: 1254 passed, exit 0
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: exit 0 after each task
- `scripts/gate.sh --linux` (rust:1-bookworm, git 2.39.5) on the final tree: all steps passed, 1255 tests. The `cannot set up tracking information` and `already exists` controls held on 2.39.5 as well as on 2.54.0.
- Grep criteria: `adopt_tracked_remote_head`, `AmbiguousTrackedDefault`, `TrackedUpstream`, `tracks no verified remote branch` and `reopen the repository primary first` each count 0 outside comments. `NameFallback` counts 8, `git branch --track` 4, `DefaultLocalRefUnverifiable` 4, `no-track` 5 and `branch -f --track` 2.
- Every assertion reads git output back from the repository; no test greps source.

## User Setup Required

None. No external service configuration is required.

## Next Phase Readiness

- Plan 23-03 replaces the wait inside `query_remote_head`. The fallback reads each remote's silence from the loop, so `TimedOut` flows into `NameFallback { silence: TimedOut, .. }` with no further change.
- Plan 23-06 can test the real `r`, `w` and repair sequence against the `git branch --track` hint pinned here.
- Phase 24 owns baude creating the local default branch itself when the default row moves. Until then, activation names the command.

---
*Phase: 23-remote-authoritative-default-branch*
*Completed: 2026-11-30*

## Self-Check: PASSED

- Commits found on this branch: 645f496, 897e062, b811084, 10b9d1f, c974f13, 0ee1c28
- Files found: baude-core/src/git.rs, baude/src/app.rs, 23-02-SUMMARY.md
- evaluation-scope resolved the plan commits on this branch
- Every task acceptance criterion re-run and passing; plan verification: workspace suite, fmt, clippy and the Linux gate all exit 0
