---
phase: 23-remote-authoritative-default-branch
plan: "03"
subsystem: git
tags: [git, ls-remote, ssh, setsid, waitid, process-group, non-blocking-io, partial-clone, tdd]

requires:
  - phase: 23-01
    provides: "query_remote_head, scoped_git, RemoteQuery::within, RemoteAnswer, RemoteSilence::TimedOut, propose and apply, GitFixture::pushed, ask_and_apply, REMOTE_QUERY_BOUND"
  - phase: 23-02
    provides: "name_fallback reading each remote's silence, so TimedOut flows into NameFallback with no further change"
provides:
  - "query_remote_head bounded by the resolve's one deadline: setsid in pre_exec, non-blocking pipes read one READ_CHUNK per pipe per iteration, settle_query deciding cancel then deadline before an exit is accepted, waitid WNOWAIT observation, cleanup_query_group signalling the group before reaping the leader"
  - "Buffers capped at 64 KiB and 8 KiB, a post-exit drain capped by FINAL_DRAIN_BUDGET, stdout overflow as no answer, no reader thread"
  - "Non-interactive query: credential.interactive=false, an empty GIT_ASKPASS, SSH_ASKPASS_REQUIRE=never, GCM_INTERACTIVE=never, GIT_TERMINAL_PROMPT=0, null stdin; the user's ssh command and helpers untouched"
  - "local_git: an empty GIT_ALLOW_PROTOCOL, GIT_NO_LAZY_FETCH=1 and protocol.allow=never for git_bytes, git_probe and the update-ref write"
  - "RemoteQuery::cancel_handle, pub RemoteQueryCancel with cancel, RemoteAnswer::Cancelled, DefaultBranchUnavailable::QueryCancelled"
  - "Public online API: RemoteQuery, RemoteQuery::within, DefaultBranchProposal with default, writes and identity, propose_remote_default_branch, apply_default_branch_proposal"
  - "The bound statement in the REMOTE_QUERY_BOUND doc comment"
  - "baude_core::testing: SshBehavior, SshDouble with Drop, ssh_double, use_ssh_double, process_is_gone"
affects: [23-04, 23-05, 23-06, 23-07, 24]

actuals:
  tokens: 19910
  tasks: 3
  commits: 6
plan_head_before: f4b01e305c6390583950501898758ccb17c4add0
plan_head_after: 0ef16873694562f0d7fe369f80890ba360a030ed

tech-stack:
  added: []
  patterns:
    - "Observe the leader with waitid WEXITED|WNOHANG|WNOWAIT so it stays unreaped, signal the group, reap last; an unobservable leader is reaped and never signalled"
    - "A pure step function decides cancel, then deadline, then leader state, so a late exit can never win"
    - "One bounded read per readable pipe per loop iteration; the only drain loop is the budgeted one after exit"
    - "Local git commands get an empty GIT_ALLOW_PROTOCOL, the one override neither a protocol rule nor an inherited allow-list can undo"
    - "An ssh command double named ssh, wired through the repository's own core.sshCommand, that records only prompting variables"
    - "Timing tests time the unit the bound covers, and a missed precondition fails loudly instead of retrying"

key-files:
  created: []
  modified:
    - baude-core/src/git.rs
    - baude-core/src/testing.rs

key-decisions:
  - "The flood, holder and first-seen-late tests time query_remote_head itself: REMOTE_QUERY_BOUND bounds the network query, and local commands are explicitly not deadline-bounded"
  - "End-to-end timing tests use END_TO_END_BOUND = 1500 ms, not 500 ms: the resolve's deadline also covers about seven local git starts, which took the whole 500 ms on a loaded macOS host before git reached ssh"
  - "No retry around a missed timing precondition, per ci.yml: a flake never hides behind a retry; whether ssh started is an explicit assertion"
  - "The ssh double is named ssh, so git treats it as OpenSSH without the -G variant probe, as a real core.sshCommand of ssh with options does"
  - "The double records only GIT_*, SSH_ASKPASS* and GCM_* variables, because a failed assertion prints the record and a developer environment holds credentials"

patterns-established:
  - "Every exit path after spawn goes through one cleanup helper nested in the function that spawned, so a reader sees all of them in one place"
  - "Child re-exec tests assert the child exited 0 and printed 1 passed before reading its result file"

requirements-completed: [DEFR-02, DEFR-03]

coverage:
  - id: D1
    description: "A silent SSH remote costs one bound: the proposal returns in under 3 s, falls back to origin/main with NameFallback TimedOut, apply records it, and the ssh double is gone"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#git::tests::remote_query::remote_query_times_out_and_falls_back_within_the_bound"
        status: pass
    human_judgment: false
  - id: D2
    description: "The loop decides cancel, then deadline, before an exit, and reads one chunk per pipe per call"
    requirement: DEFR-02
    verification:
      - kind: unit
        ref: "baude-core/src/git.rs#query_step_never_accepts_an_exit_after_the_deadline_or_a_cancel, read_chunk_reads_at_most_one_chunk_per_call, bounded_append_keeps_at_most_the_cap"
        status: pass
    human_judgment: false
  - id: D3
    description: "No prompt and no terminal: ssh sees the four non-interactive variables and cannot open /dev/tty, even when the query's parent has a real controlling PTY"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#remote_query_runs_without_a_terminal_or_prompts, remote_query_launched_from_a_controlling_pty_never_reaches_it"
        status: pass
    human_judgment: false
  - id: D4
    description: "The user's ssh command answers normally, and two silent remotes share one deadline"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#remote_query_answers_through_the_users_ssh_command, remote_query_uses_one_deadline_across_remotes"
        status: pass
    human_judgment: false
  - id: D5
    description: "No local command reaches the network: the partial-clone resolve reads a promised commit as dangling and fetches nothing, also under a repository allow rule and an inherited GIT_ALLOW_PROTOCOL, and local_git ls-remote fails where scoped_git succeeds"
    requirement: DEFR-03
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#git::tests::local_transport::local_resolve_never_lazy_fetches_from_a_promisor, local_resolve_never_lazy_fetches_despite_allow_overrides, local_git_denies_transport_despite_allow_overrides"
        status: pass
    human_judgment: false
  - id: D6
    description: "Cancellation, holders, late answers and the cleanup order: cancel returns QueryCancelled within 1 s even under a stderr flood, an in-group holder is swept, an escaped holder delays nothing, a late answer is never recorded, an answer first seen after the deadline is not used, the deadline holds under a flood, and the group is signalled before the leader is reaped"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude-core/src/git.rs#remote_query_cancel_ends_the_query_and_reaps_it, remote_query_cancel_holds_under_a_stderr_flood, remote_query_sweeps_an_in_group_stderr_holder, remote_query_does_not_wait_for_an_escaped_stderr_holder, remote_query_never_uses_a_late_answer, remote_query_ignores_an_answer_first_seen_after_the_deadline, remote_query_deadline_holds_under_a_stderr_flood"
        status: pass
      - kind: unit
        ref: "baude-core/src/git.rs#query_cleanup_signals_the_group_before_reaping_the_leader"
        status: pass
    human_judgment: false
  - id: D7
    description: "The platform process code holds on Linux"
    verification:
      - kind: other
        ref: "scripts/gate.sh --linux on rust:1-bookworm: 1274 passed, gate: all steps passed"
        status: pass
    human_judgment: false

duration: 65min
completed: 2026-11-30
status: complete
---

# Phase 23 Plan 03: Bounded, Silent and Owned Remote Query Summary

**`git ls-remote` now runs in its own session with every documented non-interactive switch. baude reads its pipes itself, one 4 KiB chunk per pipe per iteration, and gives up at the resolve's single deadline or on cancel. Every exit kills the process group while the git leader is still unreaped, then reaps it. Local resolver commands get an empty `GIT_ALLOW_PROTOCOL`, so none of them can reach a remote or lazily fetch in a partial clone.**

## Performance

- **Duration:** 65 min
- **Started:** 2026-11-30T18:49:02Z
- **Completed:** 2026-11-30T19:54:13Z
- **Tasks:** 3
- **Files modified:** 2

## Accomplishments

- `query_remote_head` keeps its signature and replaces the wait. It spawns with `setsid` in `pre_exec`, sets both pipes `O_NONBLOCK`, and loops: `observe_leader` (waitid with WNOWAIT), then `settle_query(leader, cancelled, expired)`, then a `poll` of at most 20 ms and one `read_chunk` per readable pipe. No reader thread exists. Nothing waits for end of file after the leader exits.
- `cleanup_query_group` is the one exit path. It signals the group and then reaps for Running and Exited, and only reaps for Unobservable. The nested `end_query` passes it `kill(-pgid, SIGKILL)` and `wait` or `try_wait`.
- The query adds `credential.interactive=false`, an empty `GIT_ASKPASS`, `SSH_ASKPASS_REQUIRE=never` and `GCM_INTERACTIVE=never` beside `GIT_TERMINAL_PROMPT=0` and a null stdin. No ssh command or credential helper is overridden.
- `local_git` sits under `git_bytes`, `git_probe` and the `update-ref --no-deref --stdin` write. Each switch has its reason inline. The `REMOTE_QUERY_BOUND` doc comment states what is bounded and what is not.
- Cancellation: `RemoteQuery::cancel_handle` returns a cloneable `RemoteQueryCancel`. The loop sees the flag every iteration, and `resolve_with` checks it before each remote. The result is `QueryCancelled`, and nothing is recorded.
- The online API is public now that it enforces its deadline.
- `baude_core::testing` gains the ssh command double, with seven behaviors, plus `use_ssh_double` and the zombie-tolerant `process_is_gone`. It is shared with the baude and bauded tests through `test-support`.

## Task Commits

1. **Task 1: Silent SSH remote given up at the deadline (tracer)**: RED `3e248cb`, GREEN `0902298`
2. **Task 2: No terminal, no prompt, one deadline, the user's ssh, no transport for local commands**: RED `623ed06`, GREEN `7ae9995`
3. **Task 3: Cancellation, holders, late answers, cleanup order, Linux gate**: RED `e2e490a`, GREEN `0ef1687`

No REFACTOR commits. The tracer feedback gate re-ran Task 1's verify end to end after `0902298` and passed, so expansion went ahead.

## TDD Gate Compliance

Each RED run was recorded from a nextest JUnit report and classified with `gsd_run check tdd-red-evidence`. All three returned RED_EVIDENCE_OK. As in 23-01 and 23-02, each RED commit carried compile-only shapes, so its tests could fail on their assertions rather than on the build.

- **Task 1 RED (3 run, 3 failed):** the target `remote_query_times_out_and_falls_back_within_the_bound` failed its elapsed assertion after 30.49 s, because the 23-01 wait ran until the double's `sleep 30` ended. `settle_query` failed on (Exited, false, true) and gave Accept. That stub carried the pre-review "accept any exit" shape. `read_chunk` read 16384 bytes in one call, because its stub drained the pipe. Every failure was on its planned assertion.
- **Task 2 RED (10 run, 4 failed):** the target `local_git_denies_transport_despite_allow_overrides` reported `local=true`, because the stub `local_git` was still `scoped_git`. Both lazy-fetch tests failed because plain git fetched X from the promisor, which matches the plan's probe. The no-prompt test failed on a missing `GIT_ASKPASS=`. The PTY, users-ssh-command and one-deadline tests passed as guards, because Task 1's `setsid` and shared deadline already made them true.
- **Task 3 RED (4 run, 2 failed):** the target `remote_query_cancel_ends_the_query_and_reaps_it` failed with "still running 1 s after cancel". Its flood twin failed the same way, since the stub handle set a flag that nothing read. The pure cleanup-order and `bounded_append` tests passed as guards on Task 1 code. As the plan anticipated, the holder, late-answer, flood-deadline and first-seen tests are guards on the Task 1 loop. Evidence was recorded on the cancel targets alone, because the guards' timing on this host was unrelated to the planned RED; see Deviations 4.

## Files Created/Modified

- `baude-core/src/git.rs`: the bounded query and its helpers (`bounded_append`, `ChunkRead`, `read_chunk`, `QueryPipe`, `set_nonblocking`, `poll_pipes`, `LeaderState`, `observe_leader`, `cleanup_query_group`, `QueryStep`, `settle_query`, the `QUERY_FIRST_OBSERVE_DELAY` seam), `local_git`, cancellation, the public API, `mod tests::remote_query` with 16 tests and `mod tests::local_transport` with 3.
- `baude-core/src/testing.rs`: `SshBehavior`, `SshDouble`, `ssh_double`, `use_ssh_double`, `process_is_gone`.

## Decisions Made

See `key-decisions` in the frontmatter. Two shape the next plans:

- Quit can hold a `RemoteQueryCancel` per worker. A cancelled resolve is `Err(QueryCancelled)` and writes nothing, so plan 23-04 needs no other handle on the child.
- `RemoteAnswer` derives `Debug` and `PartialEq` for the query-level tests. It stays private.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Fixture bug] The flood double closed git's pipe**
- **Found during:** Task 3 RED
- **Issue:** `exec yes baude-noise >&2` replaces stdout, which is git's pipe from ssh. git saw end of file at once and exited 128, so the "never speaks, never exits" behavior was not modelled.
- **Fix:** `exec yes baude-noise 3>&1 >&2` keeps the pipe open on fd 3. Checked by hand: git then waits until it is killed.
- **Files modified:** baude-core/src/testing.rs
- **Commit:** `e2e490a`

**2. [Rule 2 - Security] The double recorded the whole environment**
- **Found during:** Task 2 RED
- **Issue:** the plan's `env` record, printed by a failed assertion, put the developer's full environment into test output, credentials included. This happened once in a local run. The RED evidence files were checked afterwards and hold no credential, and nothing was committed.
- **Fix:** the double records only `GIT_*`, `SSH_ASKPASS*` and `GCM_*`, which is everything the assertions read. `GIT_SSH_COMMAND` is still caught.
- **Files modified:** baude-core/src/testing.rs
- **Commit:** `623ed06`

**3. [Rule 3 - Blocking] The double is named `ssh`, not `ssh-double`**
- **Found during:** Task 2
- **Issue:** for a command whose name git does not recognise, git first runs `<cmd> -G` to probe the OpenSSH variant. That is one more shell start inside the bound, and under parallel load it ate the 500 ms.
- **Fix:** the executable is `<dir>/ssh`. A user's `core.sshCommand` of `ssh -i ...` gets the same treatment from git. The `-G` handling stays.
- **Files modified:** baude-core/src/testing.rs
- **Commit:** `623ed06`

**4. [Rule 1 - Test design] Timing tests no longer retry, and some bounds moved**
- **Found during:** Tasks 1 to 3
- **Issue:** the resolve's one deadline also covers about seven local git starts before the query. On this host, a git start took 45 to 436 ms under a load average of 35 to 69 from other sessions and endpoint agents. A 500 ms resolve-wide bound often expired before git reached ssh. A retry helper, `until_ssh_ran`, was added in `0902298`. Its use is against ci.yml ("a flake never hides behind a retry"), so it was removed in `0ef1687`.
- **Fix:**
  - The flood-deadline, in-group holder, escaped holder and first-seen-late tests time `query_remote_head` directly. That is the unit `REMOTE_QUERY_BOUND` bounds, and local commands are documented as not deadline-bounded. They assert the `RemoteAnswer` in place of the proposal's source. The first-seen test is back on the plan's 200 ms bound and 1500 ms delay.
  - The end-to-end tracer, no-prompt and late-answer tests use `END_TO_END_BOUND = 1500 ms`. The tracer keeps its 3 s limit, which still separates one bound from a 30 s hang. The late answer arrives 3 s late instead of 2 s, so it still lands after the bound.
  - Whether ssh started, or the tty record exists for the no-prompt test, is an explicit assertion with a clear message, never a retry.
  - The escaped-holder elapsed limit is 2.5 s, not 1.5 s. Its window includes the fixture's own perl start-up. Its `Branch("main")` answer already proves the query neither waited for the 30 s holder nor reached the 3 s bound.
  - **Must-have wording affected:** truth 1 ("a 500 ms bound ... under 3 s") is now a 1500 ms bound under 3 s. Truth 5 ("2 s late with a 500 ms bound") is now 3 s late with a 1500 ms bound. Truths 31 and 32 hold at the query level with the plan's own numbers.
- **Files modified:** baude-core/src/git.rs
- **Commits:** `623ed06`, `e2e490a`, `0ef1687`

**5. [Rule 3 - Blocking] RED commits carried compile-only shapes**
- **Found during:** each RED step
- **Issue:** the RED tests named `settle_query`, `read_chunk`, `local_git`, `cancel_handle` and `QueryCancelled` before they existed.
- **Fix:** each RED commit added the shape with its pre-review behavior: an Accept-first step, a drain-until-empty read, `local_git` equal to `scoped_git`, and a cancel flag nothing reads. This is the practice of 23-01 and 23-02.
- **Commits:** `3e248cb`, `623ed06`, `e2e490a`

---

**Total deviations:** 5 auto-fixed: 2 fixture or test-design bugs, 1 security, 2 blocking.
**Impact on plan:** none on production behavior. Two must-have truths name different test bounds, as listed in deviation 4.

## Issues Encountered

- Host overload, from other sessions, a VM and endpoint security agents, made every macOS timing run slow. A first-pass full macOS suite at 4 threads was not attempted under a load of about 40. The macOS `baude-core` suite was run at 2 threads instead.
- The Linux gate ran green first time. The BL-15 bind-mount race did not occur.

## Verification

- `scripts/gate.sh --linux` (rust:1-bookworm, git 2.39.5) on the final tree: `gate: all steps passed`, 1274 tests passed.
- `cargo nextest run -p baude-core --test-threads 2` on macOS, git 2.54.0, at a load of about 40 to 47: 669 passed, exit 0. This includes all 16 `remote_query` tests and the 3 `local_transport` tests.
- `cargo nextest run -p baude-core -E 'test(default_branch::)'`: 56 passed after Task 2.
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: exit 0.
- Grep criteria: `fn settle_query` 1, `READ_CHUNK` 9, `setsid` 4, `WNOWAIT` 3, `O_NONBLOCK` 2, `fn cleanup_query_group` 1, `pub fn propose_remote_default_branch` 1, `cleanup_query_group` inside `query_remote_head` 2, `GIT_ALLOW_PROTOCOL` 10, `GIT_ALLOW_PROTOCOL` inside `local_git` 3, `GIT_NO_LAZY_FETCH` 2, `protocol.allow=never` 3, `local_git` inside `git_probe` 1, `GIT_ALLOW_PROTOCOL` inside `query_remote_head` 0, `SSH_ASKPASS_REQUIRE` 2, `GCM_INTERACTIVE` 2, `credential.interactive=false` 1, `QUERY_FIRST_OBSERVE_DELAY` 6 with every non-test use under `cfg(test)`, `QueryCancelled` 7, `pub fn cancel_handle` 1, `pub fn ssh_double` 1, `pub fn process_is_gone` 1.

## User Setup Required

None.

## Next Phase Readiness

- Plan 23-04 can run `propose_remote_default_branch` on a worker with a `RemoteQueryCancel` kept for quit. Quit waits for the worker's current local command and one 20 ms poll, never for the network.
- Plan 23-07 should copy the bound statement from the `REMOTE_QUERY_BOUND` doc comment into the README.
- The production bound is still `REMOTE_QUERY_BOUND = 8 s`, an owner-review assumption, unchanged.

---
*Phase: 23-remote-authoritative-default-branch*
*Completed: 2026-11-30*

## Self-Check: PASSED

- Commits found on this branch: 3e248cb, 0902298, 623ed06, 7ae9995, e2e490a, 0ef1687
- Files found: baude-core/src/git.rs, baude-core/src/testing.rs
- Plan verification: the Linux gate, the macOS baude-core suite, fmt and clippy all exit 0
