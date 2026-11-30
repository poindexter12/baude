---
phase: 23-remote-authoritative-default-branch
plan: "05"
subsystem: daemon
status: complete
tags: [bauded, api, default-branch, remote-query, spawn-blocking, reservation, redaction, tdd]

requires:
  - phase: 23-01
    provides: "propose_remote_default_branch, apply_default_branch_proposal with its identity recheck, DefaultBranch::summary"
  - phase: 23-02
    provides: "the offline resolver the proposal runs on"
  - phase: 23-03
    provides: "RemoteQuery::within, REMOTE_QUERY_BOUND, the ssh command double, process_is_gone"
provides:
  - "POST /repositories/{key}/refresh-default on bauded"
  - "refresh_default: target and slot under the lock before spawn_blocking"
  - "run_refresh_default: propose with no lock and no reservation, then reserve, recheck and apply; removal outranks every resolution failure"
  - "RefreshDefaultResponse, RefreshFailure, public_refresh_refusal with fixed public bodies"
  - "manager.rs: DefaultRefreshTarget, default_refresh_target, DefaultRefreshSlots, DefaultRefreshSlot, DefaultRefreshRefusal, MAX_CONCURRENT_DEFAULT_REFRESHES, reserve_for_default_refresh_commit, RefreshCommitRefusal, remote_query_bound with test setters"
  - "README endpoint row and the offline daemon first-add note"
affects: [23-06, 23-07]

actuals:
  tokens: 11360
  tasks: 3
  commits: 7
plan_head_before: c7e7cf4674385c0a6590ab321120fcac4e5c559a
plan_head_after: 6b0af8d0d6c7bfeb8cbce64c548164a98da4cf2a

tech-stack:
  added: []
  patterns:
    - "Async handler refuses before scheduling: target and slot are taken under the lock in the handler, and the slot guard moves into the spawn_blocking closure"
    - "Propose unlocked, commit reserved: the network stage holds neither the manager lock nor a repository reservation; the write runs only after reserving and rechecking the row and common dir"
    - "One function turns every failure into a response, with an exhaustive match over DefaultBranchUnavailable so a new variant must be judged before it reaches a client"
    - "Concurrent request tests on the current-thread runtime: spawn_request spawns a plain oneshot, and the test body's one fixture scope is what the handler captures"

key-files:
  created: []
  modified:
    - bauded/src/api.rs
    - bauded/src/manager.rs
    - README.md

key-decisions:
  - "Stage (b) records a mismatched common dir as Moved and a discovery failure as Unreadable, and both still wait for stage (c), so a removal made meanwhile answers 404 first"
  - "note_scheduled is called inside the locked block right after try_acquire; nothing between it and spawn_blocking can refuse"
  - "QueryCancelled answers 503; every other DefaultBranchUnavailable except UnsupportedCommand answers 409 with its Display, which names only remotes, refs and fixed reasons"
  - "The removal-race tests use a longer bound and assert that the removal returned before the refresh finished, because the host load made the planned 3 s and 1 s margins too thin"

patterns-established:
  - "A daemon refresh changes no daemon state and saves nothing; it records the remote's answer in Git only"

requirements-completed: [DEFR-05, DEFR-02]

coverage:
  - id: D1
    description: "POST /repositories/{key}/refresh-default on a pushed daemon repository answers 200 with origin, main, outcome remote, and records origin/HEAD as origin/main"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "bauded/src/api.rs#api::tests::refresh_default::refresh_default_records_the_remote_answer"
        status: pass
    human_judgment: false
  - id: D2
    description: "A stale recorded origin/HEAD is corrected to the remote's fetched release branch through the daemon"
    requirement: DEFR-05
    verification:
      - kind: integration
        ref: "bauded/src/api.rs#api::tests::refresh_default::refresh_default_corrects_a_stale_recorded_head"
        status: pass
    human_judgment: false
  - id: D3
    description: "Unknown key 404 with no remote contact; unfetched remote default 409 naming git fetch origin without a recorded HEAD, 200 remote_moved_unfetched with one"
    verification:
      - kind: integration
        ref: "bauded/src/api.rs#refresh_default_unknown_repository_is_not_found, refresh_default_unfetched_without_recorded_head_conflicts, refresh_default_unfetched_with_recorded_head_keeps_it"
        status: pass
    human_judgment: false
  - id: D4
    description: "No body carries Git or ssh stderr: an unreadable repository, a fallback over a failing ssh double, and UnsupportedCommand detail; a cancelled query answers 503"
    verification:
      - kind: integration
        ref: "bauded/src/api.rs#refresh_default_unreadable_repository_body_carries_no_git_output, refresh_default_fallback_body_carries_no_remote_stderr"
        status: pass
      - kind: unit
        ref: "bauded/src/api.rs#public_refresh_refusal_never_formats_command_detail, public_refresh_refusal_answers_a_cancelled_query_unavailable"
        status: pass
    human_judgment: false
  - id: D5
    description: "A silent remote blocks no request: GET /rows answers in under 1 s while the refresh waits, then the refresh answers fallback and the double is gone"
    verification:
      - kind: integration
        ref: "bauded/src/api.rs#refresh_default_serves_other_requests_while_the_remote_is_silent"
        status: pass
    human_judgment: false
  - id: D6
    description: "Duplicate refresh 409 and excess refresh 503 before any work is scheduled, proven by the scheduled counter and an unstarted second double"
    verification:
      - kind: integration
        ref: "bauded/src/api.rs#refresh_default_refuses_a_second_refresh_of_the_same_repository, refresh_default_refuses_refreshes_beyond_capacity"
        status: pass
    human_judgment: false
  - id: D7
    description: "A removal made while the remote is asked returns at once; the refresh then answers 404 and records nothing, also when its answer was an unfetched branch"
    verification:
      - kind: integration
        ref: "bauded/src/api.rs#refresh_default_discards_its_answer_after_the_repository_is_removed, refresh_default_reports_removal_over_an_unfetched_answer"
        status: pass
    human_judgment: false
  - id: D8
    description: "README endpoint row and the note that daemon and PWA first adds never ask the remote and assign no default checkout"
    verification:
      - kind: command
        ref: "grep -c refresh-default README.md is 2; grep -c 'assign a default checkout' README.md is 1"
        status: pass
    human_judgment: true
    rationale: "Whether the README sentence reads clearly to a daemon client is a judgment; the claim itself was checked against admitted_checkout_role"

duration: 15 min
completed: 2026-11-30
---

# Phase 23 Plan 05: Daemon Default-Branch Refresh Summary

**`POST /repositories/{key}/refresh-default` asks the remote with no lock and no reservation held. It records the answer only after reserving the repository and rechecking its row and common dir. Duplicate and excess refreshes are refused before any thread is scheduled, and every error body is a fixed public text.**

## Performance

- **Duration:** 15 min
- **Started:** 2026-11-30T20:39:20Z
- **Completed:** 2026-11-30T20:54:25Z
- **Tasks:** 3
- **Files modified:** 3

## Accomplishments

- A daemon client can now ask a repository's remote for its default branch. On the pushed shape the endpoint answers `{remote: origin, branch: main, outcome: remote}` and records `refs/remotes/origin/HEAD`. If the recorded HEAD is stale, it corrects it (DEFR-02 and DEFR-05 through the daemon).
- The work is split into stages. Stage (a), in the async handler, reads the target and takes a slot under the lock. Stage (b) asks the remote with nothing held. Stage (c) reserves the repository and confirms its row and common dir. Stage (d) rediscovers the repository and applies the proposal while holding the reservation.
- When the repository was removed meanwhile, the endpoint answers 404 ahead of every resolution or discovery failure.
- Every refusal goes through `public_refresh_refusal`. Discovery errors and `UnsupportedCommand` detail are never formatted.
- The README endpoint table has the new row, followed by an exact note: daemon and PWA first adds never ask the remote and assign no default checkout.

## Task Commits

1. **Task 1: endpoint, staged handler, manager accessors and slots**
   - `c81238f` test(23-05): add failing test for the daemon default-branch refresh
   - `9138f18` feat(23-05): add POST /repositories/{key}/refresh-default to the daemon
2. **Task 2: correction, refusals, fixed public bodies**
   - `4686959` test(23-05): add failing tests for refresh correction, refusals and redaction
   - `af3716b` feat(23-05): give every refresh refusal a fixed public body
3. **Task 3: concurrency guards and README**
   - `9113b70` test(23-05): pin that a silent remote blocks no request, removal or slot
   - `df38380` test(23-05): read the scheduled refresh count directly in each refusal test
   - `6b0af8d` docs(23-05): list the refresh-default endpoint and the offline daemon first add

## TDD Gate Compliance

Each RED run was recorded from a nextest JUnit report under `.gsd/tdd-evidence/23-05/` and classified with `gsd_run check tdd-red-evidence`. Tasks 1 and 2 returned `RED_EVIDENCE_OK`.

- **Task 1 RED (1 run, 1 failed):** `refresh_default_records_the_remote_answer` failed its first assertion: 404 instead of 200, because the route did not exist. The fixture, the push and the admission all succeeded. No stubs were needed, since an unrouted path still compiles.
- **Task 2 RED (9 run, 3 failed):**
  - The target `public_refresh_refusal_never_formats_command_detail` failed because the body was the error's Display: `installed Git cannot perform remote HEAD symbolic-ref: fatal: secret-token`.
  - `public_refresh_refusal_answers_a_cancelled_query_unavailable` got 409 instead of 503.
  - `refresh_default_unreadable_repository_body_carries_no_git_output` got the provisional text `repository 1 is unreadable`.
  - Six tests passed as guards on Task 1 code: correction, unknown key, both unfetched cases, the fallback body with no stderr, and the tracer.
- **Task 3 RED (14 run, 0 failed):** all five concurrency tests passed on the Task 1 and 2 code, as the plan anticipated. Task 1 already built the staged design, so Task 3 has no `feat` commit. To make sure the guards actually catch regressions, three mutations were applied and then reverted without committing:
  - Reporting a resolution error before the removal check failed `refresh_default_reports_removal_over_an_unfetched_answer`.
  - Holding the manager lock across the remote query failed `refresh_default_serves_other_requests_while_the_remote_is_silent` with `GET /rows took 2.547s`.
  - Counting the schedule before the slot check, applied together with the lock mutation, failed both refusal tests.

## Files Created/Modified

- `bauded/src/api.rs`: the route, `RefreshDefaultResponse`, `RefreshFailure`, `public_refresh_refusal`, `refresh_refusal`, `refresh_default` and `run_refresh_default`. Also a `refresh_default` test module with 14 tests and their helpers: `refresh_fixture`, `recorded_origin_head`, `spawn_request`, `double_started`, `wire_double`, `remove_repository` and others.
- `bauded/src/manager.rs`: the slot types, the target, the commit reservation, the `remote_query_bound` and `default_refreshes` fields, and the test setters.
- `README.md`: the endpoint row and the first-add note.

## Decisions Made

See `key-decisions` in the frontmatter.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Test design] Wider margins on the two removal-race tests**
- **Found during:** Task 3
- **Issue:** The plan sets a 3 s bound for the Hang removal test, and a 1 s delay with a 5 s bound for the AnswerAfter test. On this host, whose load average was 17 to 28, a repository removal that kills a runtime can approach those margins. If the query ended first, the test would fail for a reason unrelated to the code.
- **Fix:** The Hang removal test uses a 6 s bound. The AnswerAfter test uses a 2 s delay and an 8 s bound. Both now assert that the removal returned while the refresh was still pending, so the ordering is checked rather than assumed. The other three concurrency tests keep the planned 3 s bound.
- **Files modified:** bauded/src/api.rs
- **Commit:** `9113b70`

**2. [Rule 2 - Correctness] The unknown-key test proves no remote is contacted**
- **Found during:** Task 2
- **Issue:** The truth says an unknown key "contacts no remote". A bare 404 check would also pass on an unrouted path.
- **Fix:** The test wires a Hang double to the real repository and asserts the exact body `no repository 999999` and an absent pid file.
- **Commit:** `4686959`

**3. [Rule 2 - Correctness] A cancelled query has its own unit test**
- **Found during:** Task 2
- **Issue:** Task 2 maps `QueryCancelled` to 503, but no listed test covered that mapping.
- **Fix:** Added `public_refresh_refusal_answers_a_cancelled_query_unavailable`.
- **Commit:** `4686959`

**4. [Rule 3 - Blocking] scheduled_for_test is read in each refusal test directly**
- **Found during:** Task 3 acceptance
- **Issue:** A shared helper wrapped the one call, so `grep -c scheduled_for_test bauded/src/api.rs` was 1, but the criterion needs at least 2.
- **Fix:** The helper was inlined. The count is now 4, and behavior is unchanged.
- **Commit:** `df38380`

---

**Total deviations:** 4 auto-fixed: 1 test design, 2 correctness, 1 blocking.
**Impact on plan:** none on the planned behavior. Two tests use wider timing margins, as listed in deviation 1.

## Issues Encountered

- Task 1's GREEN commit `9138f18` built its test target with three dead-code warnings: the fixture's `origin` field, `scheduled_for_test`, and the two test setters. Tasks 2 and 3 use all of them, and clippy is clean on the final tree.

## Verification

Run on macOS with git 2.54.0, load about 17 to 28, every exit code captured unpiped:

- `cargo check -p bauded --tests` exit 0.
- `cargo nextest run -p bauded -E 'test(refresh_default)'`: 14 passed, exit 0. This includes `refresh_default_reports_removal_over_an_unfetched_answer`.
- `cargo nextest run -p bauded --no-fail-fast`: 220 passed, exit 0.
- `cargo fmt --check` exit 0. `cargo clippy --all-targets -- -D warnings` exit 0.
- Grep criteria:

  | Criterion | Count |
  |---|---|
  | `"/repositories/{key}/refresh-default"` in api.rs | 2 |
  | `propose_remote_default_branch` in api.rs | 1 |
  | `apply_default_branch_proposal` in api.rs | 1 |
  | `fn default_refresh_target` | 1 |
  | `fn reserve_for_default_refresh_commit` | 1 |
  | `fn note_scheduled` | 1 |
  | `fn public_refresh_refusal` | 1 |
  | `scheduled_for_test` in api.rs | 4 |
  | `RuntimeFlavor::CurrentThread` inside `spawn_request` | 1 |
  | `multi_thread` in the refresh tests | 0 |
  | `MAX_CONCURRENT_DEFAULT_REFRESHES` in manager.rs | 2 |
  | `refresh-default` in README.md | 2 |
  | `assign a default checkout` in README.md | 1 |

- Judgment criteria:
  - `refresh_default` calls `try_acquire` before `spawn_blocking`, and the slot guard moves into the closure.
  - `spawn_request` holds no `TestRedirect` and calls no `capture()`.
  - No Task 3 test moves a `TestRedirect` or a `FixtureRepo` into a spawned task, and the compile step proves it.
- Not run: `scripts/gate.sh --linux`. This plan adds no platform code. The phase gate should run it before push.

## User Setup Required

None.

## Next Phase Readiness

- Plan 23-06 adds the TUI refresh. The daemon endpoint is ready for a later remote TUI binding, which CONTEXT defers.
- Plan 23-07 carries the same first-add wording into the README Default branch section.

---
*Phase: 23-remote-authoritative-default-branch*
*Completed: 2026-11-30*

## Self-Check: PASSED

- Commits found on this branch: c81238f, 9138f18, 4686959, af3716b, 9113b70, df38380, 6b0af8d
- Files found: bauded/src/api.rs, bauded/src/manager.rs, README.md
- Plan verification: the whole bauded crate, fmt and clippy exit 0
