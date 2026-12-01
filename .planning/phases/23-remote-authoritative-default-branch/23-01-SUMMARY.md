---
phase: 23-remote-authoritative-default-branch
plan: "01"
subsystem: git
tags: [git, ls-remote, symbolic-ref, update-ref, default-branch, tdd]

requires: []
provides:
  - "propose_remote_default_branch: read-only online resolve that asks git ls-remote --symref and returns a DefaultBranchProposal"
  - "apply_default_branch_proposal: rechecks identity, immediate HEAD, relied target and tracking ref, then records refs/remotes/<remote>/HEAD"
  - "DefaultBranchSource, RemoteSilence, DefaultBranch::source and DefaultBranch::summary"
  - "DefaultBranchUnavailable::UnfetchedRemoteDefault, ProposalStale, DirectRemoteHead"
  - "RepositoryIdentity and repository_identity (common dir plus device and inode)"
  - "scoped_git: one repository-scoped git builder for discovery, lookups, the query and the write"
  - "REMOTE_QUERY_BOUND, RemoteQuery::within"
  - "refuse_direct_head helper for plan 23-02's name-fallback write"
  - "Test helpers GitFixture::pushed, ask_and_apply, git_read, recorded_remote_head"
affects: [23-02, 23-03, 23-04, 23-05, 23-06, 24]

actuals:
  tokens: 22163
  tasks: 3
  commits: 6
plan_head_before: 3a673c11b59f1c74540873bc6831687d21b04588
plan_head_after: 898743c1d1eced5ed4a9190a3baa36be19df705d

tech-stack:
  added: []
  patterns:
    - "Propose then apply: the network answer never writes; apply rechecks every input the decision used"
    - "Immediate ref state via symbolic-ref --no-recurse plus an exact for-each-ref line, never a followed chain"
    - "Expected-old-value write through update-ref --no-deref --stdin on git 2.46+, documented best-effort fallback below"
    - "cfg(test) thread-local seam to inject a concurrent edit between two reads"
    - "Child test process re-exec with inherited GIT_DIR overrides pointing at a decoy repository"

key-files:
  created: []
  modified:
    - baude-core/src/git.rs

key-decisions:
  - "The offline adoption path, deleted by plan 23-02, reports DefaultBranchSource::NameFallback { silence: NotAsked, recorded: true }, and it now refuses to write over a direct remote HEAD"
  - "A remembered dangling recorded HEAD is now the first one across remotes, per the precedence contract; it used to be the last one"
  - "git_probe now runs with LC_ALL=C and the repository overrides stripped, since it is built on scoped_git"
  - "The non-UTF-8 fixture writes its ref into packed-refs because APFS refuses non-UTF-8 file names"

patterns-established:
  - "Online decisions read recorded_head, then observe_head, then ask; the proposal carries both relied_target and observed_head"
  - "Every refusal path asserts on git output read back from the repository, never by grepping source"

requirements-completed: [DEFR-02, DEFR-05, DEFR-01]

coverage:
  - id: D1
    description: "On the pushed shape a read-only proposal from a real ls-remote answer records origin/HEAD on apply, and offline reads it back as Recorded"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#git::tests::default_branch::online_resolve_records_the_remote_answer_on_the_pushed_shape"
        status: pass
      - kind: unit
        ref: "baude-core/src/git.rs#git::tests::remote_head_parse (parse_symref_head_*)"
        status: pass
    human_judgment: false
  - id: D2
    description: "A recorded HEAD the remote contradicts, including a dangling one, is proposed as Corrected and rewritten on apply"
    requirement: DEFR-05
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#online_resolve_corrects_a_recorded_head_the_remote_disagrees_with"
        status: pass
      - kind: integration
        ref: "baude-core/src/git.rs#online_resolve_corrects_a_dangling_recorded_head_from_the_remote_answer"
        status: pass
    human_judgment: false
  - id: D3
    description: "A verified recorded HEAD is used when its remote decides: kept on silence, kept on an unfetched answer, read back offline"
    requirement: DEFR-01
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#online_resolve_stops_at_the_first_remote_that_decides"
        status: pass
      - kind: integration
        ref: "baude-core/src/git.rs#online_resolve_keeps_a_recorded_head_when_the_remote_names_an_unfetched_branch"
        status: pass
    human_judgment: false
  - id: D4
    description: "Unfetched or non-commit remote defaults are refused naming git fetch, and nothing is written"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#online_resolve_refuses_an_unfetched_remote_default_without_a_recorded_head"
        status: pass
      - kind: integration
        ref: "baude-core/src/git.rs#online_resolve_does_not_record_a_remote_default_whose_tracking_ref_is_not_a_commit"
        status: pass
    human_judgment: false
  - id: D5
    description: "Write safety: scoped git, no self-targeting HEAD, stale proposals refused, direct HEAD never overwritten, unconfigured names never queried"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(online_resolve) | test(exact_tracking_ref) | test(remote_branch_name) | test(apply_refuses) | test(observe_head) | test(symref_transaction) | test(parse_git_version) | test(record_remote_head_never_writes) | test(proposal_ties) | test(default_branch::)'"
        status: pass
      - kind: other
        ref: "scripts/gate.sh and scripts/gate.sh --linux: 1242 tests passed on git 2.54.0 and git 2.39.5"
        status: pass
    human_judgment: false
  - id: D6
    description: "DefaultBranch::summary gives one sentence per source and never shows git stderr"
    verification:
      - kind: unit
        ref: "baude-core/src/git.rs#default_branch_summary_names_each_source"
        status: pass
    human_judgment: false

duration: 24min
completed: 2026-11-30
status: complete
---

# Phase 23 Plan 01: Remote-Authoritative Default Branch Proposal Summary

**baude-core asks the remote for its default with `git ls-remote --symref`. It returns a read-only proposal, then records `refs/remotes/<remote>/HEAD` only after rechecking repository identity, the immediate HEAD state, the target the decision relied on and the tracking ref. On git 2.46 and later the write is an expected-old-value `update-ref --no-deref --stdin` transaction.**

## Performance

- **Duration:** 24 min
- **Started:** 2026-11-30T17:54:12Z
- **Completed:** 2026-11-30T18:19:01Z
- **Tasks:** 3
- **Files modified:** 1

## Accomplishments

- `propose_remote_default_branch` and `apply_default_branch_proposal`: the network answer never writes by itself. The proposal carries the repository identity, the observed immediate HEAD, the relied-on resolved target and the target to record.
- The online decision table from the precedence contract: Remote, Corrected, KeptRecorded, RemoteMovedUnfetched, UnfetchedRemoteDefault. Remotes are consulted one at a time, and the first remote that decides ends the loop.
- Write safety. `scoped_git` strips the repository overrides. `valid_remote_branch` and `exact_tracking_ref` block a HEAD from targeting itself. `configured_remote` keeps `./origin` from being read as a remote. A direct HEAD is refused with `DirectRemoteHead`. The transaction write runs on git 2.46+, with a documented best-effort fallback on 2.39.
- `DefaultBranch::source` and `summary()` let the TUI and daemon say where an answer came from without leaking stderr.
- 49 new real-git tests: 8 parser cases, 1 version parser, 1 tracer, 10 decision-table tests and 29 others. Both the macOS gate (git 2.54.0) and the Linux gate (git 2.39.5) are green.

## Task Commits

1. **Task 1: End-to-end proposal and apply on the pushed shape (tracer)**: RED `967804d`, GREEN `48642b3`
2. **Task 2: The online decision table**: RED `ce49015`, GREEN `2e5dd52`
3. **Task 3: Write safety**: RED `72dbe71`, GREEN `898743c`

No REFACTOR commits were needed.

## TDD Gate Compliance

Every task has a `test(23-01)` commit followed by a `feat(23-01)` commit. RED evidence came from nextest JUnit reports, checked with `gsd_run check tdd-red-evidence`. Each check returned RED_EVIDENCE_OK. Rust's tests live inside `src/`, so each RED commit also carries compile-only stubs; without them the tests would not build and the RED would be invalid.

- **Task 1 RED:** the target `online_resolve_records_the_remote_answer_on_the_pushed_shape` failed when it unwrapped the stub proposal, which returned `NoCandidate`. Three `Some` parser cases failed on their assertions. The five `None` parser cases passed against the `None` stub and are guards. Semantic assessment: the target failed on the planned behavior.
- **Task 2 RED:** the target `online_resolve_refuses_an_unfetched_remote_default_without_a_recorded_head` failed with `left: NoCandidate`, because the Task 1 arm continued past an unfetched answer. The keep-recorded and non-commit tests failed the same way, and `summary` failed `!is_empty`. The correction, dangling-correction, non-bare, slash and precedence tests already passed, because Task 1 GREEN had implemented `Corrected` (see Deviations). They are guards.
- **Task 3 RED:** the target `online_resolve_ignores_inherited_git_dir_overrides` failed because the target repository had no origin/HEAD: `git_probe` followed the inherited GIT_DIR into the decoy. 16 of 21 tests failed, each on its planned assertion. The plan expected guards to pass already, and five did: `exact_tracking_ref_tells_present_symbolic_and_missing_apart`, `observe_head_tells_absent_direct_and_symbolic_apart`, `apply_refuses_a_proposal_for_another_repository` (the Task 1 common-dir check already refused it), `online_resolve_keeps_the_detached_and_unborn_main_refusals` and `online_resolve_treats_a_non_utf8_remote_answer_as_no_answer`. `apply_refuses_when_a_symbolic_head_became_a_direct_ref_at_the_same_commit` failed at RED as expected and passed once the step b reread landed.

## Files Created/Modified

- `baude-core/src/git.rs`: `scoped_git`; the default-branch resolver split into `resolve_with` with `Contact`, `decide_recorded`, `decide_online`, `recorded_head`, `observe_head`, `exact_tracking_ref`, `tracking_commit`, `query_remote_head`, `parse_symref_head`, `valid_remote_branch`, `configured_remote`, `parse_git_version`, `supports_symref_update`, `refuse_direct_head`, `RepositoryIdentity`; the generalized `record_remote_head` with its transaction write; and all tests.

## Decisions Made

- The adoption path reports `NameFallback { silence: NotAsked, recorded: true }`, which is the closest existing source. Plan 23-02 deletes that path. It reads `observe_head` before writing, so it now refuses a direct HEAD the same way the online write does.
- When two remotes both have a dangling recorded HEAD, the error now names the first one, as the precedence contract says ("remember the first one"). The old code kept the last one. No existing test covered two dangling remotes.
- Building `git_probe` on `scoped_git` gives every existing default-branch lookup `LC_ALL=C` and the stripped overrides, which is the point of review 23-01 HIGH.
- `RemoteQuery` derives `Clone, Copy, Debug`. All online items stay `pub(crate)` with `#[cfg_attr(not(test), allow(dead_code))]`, as the plan requires. Plan 23-03 makes them `pub`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Non-UTF-8 fixture rebuilt on packed-refs**
- **Found during:** Task 3 RED
- **Issue:** `git update-ref refs/heads/caf\xe9` failed on macOS with "Illegal byte sequence", because APFS refuses non-UTF-8 file names. The test crashed in its fixture before reaching any assertion.
- **Fix:** the fixture writes the ref line into the bare origin's `packed-refs` with no header, so git sorts it, and then asserts that `ls-remote` really returns non-UTF-8 output. This works the same on APFS and ext4.
- **Files modified:** baude-core/src/git.rs (test only)
- **Verification:** the test passes on macOS and in the Linux gate.
- **Committed in:** `72dbe71`

**2. [Rule 1 - Ordering] `Corrected` landed in Task 1 instead of Task 2**
- **Found during:** Task 1 GREEN
- **Issue:** Task 1 step 11 asked for source `Remote` on every write. I implemented the full Task 2 rule at once: `Corrected { from }` when a different, dangling or malformed HEAD was recorded.
- **Fix:** no code change was needed. The Task 2 correction tests passed at RED and are documented as guards. The Task 2 RED target, the unfetched refusal, still failed on its planned assertion.
- **Committed in:** `48642b3`

**3. [Rule 1 - Lint] clippy `byte_char_slices` in the new fixture**
- **Found during:** Task 3 verify
- **Fix:** `.chain(*b"\n")`
- **Committed in:** `898743c`

---

**Total deviations:** 3 auto-fixed (1 blocking fixture, 1 ordering, 1 lint)
**Impact on plan:** none on behavior or scope. Each acceptance criterion was met in the task that owns it.

## Issues Encountered

None beyond the deviations above.

## Verification

- `cargo nextest run -p baude-core -E 'test(default_branch::) | test(remote_head_parse::)'`: pass
- Task 3 acceptance filter: 23 passed, against at least 21 required
- `cargo fmt --check` and `cargo clippy -p baude-core --all-targets -- -D warnings`: exit 0
- `scripts/gate.sh` (macOS, git 2.54.0): all steps passed, 1242 tests
- `scripts/gate.sh --linux` (rust:1-bookworm, git 2.39.5): all steps passed, 1242 tests. Here `symref_transaction_refuses_a_stale_expected_value` took its version branch and asserted that 2.39 is below 2.46, and `record_remote_head_never_writes_over_an_expected_direct_head` ran with no version gate.
- Every assertion reads git output back from the repository; no test greps source.

## User Setup Required

None. No external service configuration is required.

## Next Phase Readiness

- Plan 23-02 can delete the adoption path and the checkout-branch source, add the name fallback and call `refuse_direct_head` for its write.
- Plan 23-03 replaces the wait inside `query_remote_head`, whose signature is unchanged, with the deadline-enforcing poll, and then makes the online items `pub`.
- Plans 23-04, 23-05 and 23-06 compare `DefaultBranchProposal::identity()` with `repository_identity`.
- Still open, as the plan intended: `ensure_default_worktree` and branch activation keep their own git builders, not `scoped_git`.

---
*Phase: 23-remote-authoritative-default-branch*
*Completed: 2026-11-30*

## Self-Check: PASSED

- Commits found on this branch: 967804d, 48642b3, ce49015, 2e5dd52, 72dbe71, 898743c, 46c130f
- Files found: baude-core/src/git.rs, 23-01-SUMMARY.md
- evaluation-scope resolved the plan commits on this branch
