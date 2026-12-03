---
phase: 24-pinned-default-rows
plan: "06"
subsystem: bauded default-row wiring
status: complete
tags: [rust, daemon, axum, sse, git-worktree, default-branch, fingerprint, persistence, tdd]

requires:
  - phase: 24-pinned-default-rows
    provides: "24-01 default_row rule and describe_default; 24-02 demotion, notices, reverify pair; 24-03 head_fingerprint, DEFAULT_RECHECK_MS, offline authority; 24-04 the TUI publication rule mirrored here"
provides:
  - "poll_default_rows: an unlocked fingerprint pass that reserves, gathers, stages on a clone, re-verifies protected rows and commits with one save"
  - "Manager::default_rows cache, default_row_candidates, stage_default_facts, commit_default_facts, publish_default, forget_default_row"
  - "transition_default_locked for admission, reopen and checkout removal"
  - "RepositoryRowView.default: DefaultRowView, the additive GET /rows default object"
  - "DaemonEvent::DefaultRowMoved, SSE name default_row_moved, DefaultRowMovedEvent"
  - "The poll thread calls poll_default_rows after its locked block"
affects: [24-07, 24-08]

plan_head_before: b3d498423e0899862fcecbee8ec613dc610adfac
plan_head_after: 894fc574bc6e5fa82d3508f4c3d1f76804aabc45
actuals:
  tokens: 29104
  tasks: 3
  commits: 6

tech-stack:
  added: []
  patterns:
    - "Reserve, then gather with the lock released, stage on a clone, verify unlocked, commit to the latest live state with one save, then publish"
    - "One publication helper owns the cache entry and its events; a pre-replacement save failure leaves the previous entry and fingerprint"
    - "Explicit user actions, admission, reopen and checkout removal, run the same transition under the lock as the documented exception"

key-files:
  created: []
  modified:
    - bauded/src/manager.rs
    - bauded/src/main.rs
    - bauded/src/api.rs

key-decisions:
  - "poll_default_rows counts a repository as applied when its transition was committed and published, whether or not the state changed; a busy skip, an unreadable gather, a refusal or a failed save count zero"
  - "The removal commit drops the cache entry through a repository carried on RemovalInFlight, because core's PreparedRemoval exposes no target"
  - "The admission lift forgets only the admitted repository's entry, since the daemon knows which repository the lifted row belongs to"
  - "begin_removal answers drift on any state change the confirm-time transition saved, even when the recomputed report is identical, so the client always previews against current roles"
  - "Reopen adopts an unrowed main checkout on the default branch as the user's default row, as the TUI does since 24-04"

requirements-completed: []
# The daemon half of PIN-01 to PIN-04 and the wire half of PIN-05 land here;
# the PWA rendering is 24-07 and the gates 24-08, so the requirements stay
# Pending, as in 24-01 to 24-04.
requirements-advanced: [PIN-01, PIN-02, PIN-03, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "A real main-checkout switch moves the default in GET /rows after one unlocked poll pass, the session kept, no worktree created"
    requirement: PIN-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p bauded -E 'test(default_row_rows_follow)'"
        status: pass
  - id: D2
    description: "Admission, reopen and removal run the transition; reuse, held, unresolved, removed and retained defaults are served with public reasons; nothing is published before its save"
    requirement: PIN-01
    verification:
      - kind: integration
        ref: "cargo nextest run -p bauded -E 'test(default_row) | test(restart_api_follows_a_branch_switch_on_a_main_checkout)'"
        status: pass
  - id: D3
    description: "A switched baude-made default worktree publishes one default_row_moved event with the shared wording and is removable; main and user worktree switches are silent"
    requirement: PIN-03
    verification:
      - kind: integration
        ref: "cargo nextest run -p bauded -E 'test(default_row)'"
        status: pass

duration: 26min
completed: 2026-12-03
---

# Phase 24 Plan 06: The Default Row in the Daemon Summary

**The daemon now runs the shared default-row rule in an unlocked fingerprint pass and at admission, reopen and removal. `GET /rows` serves each repository's `default` object, the same description the TUI renders. A switched baude-made default worktree publishes one `default_row_moved` SSE event with the shared wording, and only after the one save that committed the demotion and its verified lift.**

## Performance

- **Duration:** about 26 min
- **Started:** 2026-12-03T07:56Z
- **Completed:** 2026-12-03T08:22Z
- **Tasks:** 3
- **Files modified:** 3

## Accomplishments

- `poll_default_rows(&Shared)` runs on the poll thread after the locked `m.poll(); m.list()` block. It reads candidates under a brief lock, returns 0 while persistence is blocked, and for each repository:
  1. stats `head_fingerprint` with no lock and skips an unchanged entry younger than DEFAULT_RECHECK_MS;
  2. takes the repository reservation under a brief lock, and a busy reservation skips the repository;
  3. calls `gather_default_facts(observed_main_worktree, observed_common_dir)` with the lock released and the guard held;
  4. stages on a clone;
  5. runs `reverify_transitioned_rows` unlocked when a touched row is stored Protected with a liftable cause;
  6. commits under the lock.

  Two cfg(test) pause points, `Gathered` and `Verifying`, let tests act between those steps.
- `commit_default_facts` re-applies the same facts to the latest live state, records the verification results, syncs live session branches and saves once when the state changed. `publish_default` is the only place the cache entry and events become visible. A pre-replacement save failure restores the state and live branches, sets `persistence_dirty`, publishes nothing and keeps the old entry and fingerprint. A gather error, IdentityChanged included, or a refusal records a failure memo that is logged once per fingerprint.
- `rows()` adds `default` from `describe_default` over `state_for_save` and the published cache entry. It stays a pure read: the region grep for Git and save calls is 0. `DefaultRowView` documents the client label rule and that a retained checkout shows the description's branch and reason, never its own saved branch.
- `transition_default_locked` runs in four places:
  - `Manager::create`, once for both routes, after `admit` returns and after the suppression lift. The POST response is re-read with `self.info`.
  - `reopen_checkout`, under the reopen guard and before the reconcile, when the repository is due. `restore_loaded` reaches it through reopen.
  - `begin_removal`, for a checkout target, under the removal's reservation. A saved change answers Drift with the recomputed report, and a pre-replacement save failure answers Blocked.
- `admitted_checkout_role` treats a PrimaryDefault row at the main worktree path as holding the main role.
- The cache entry is dropped at the admission lift, after a committed removal and when a refresh records its answer. The refresh response stays the remote's answer, and its documentation says `GET /rows` is authoritative.
- `DaemonEvent::DefaultRowMoved(DefaultRowMovedEvent { repository_key, checkout_key, branch, default_branch, message })` has the SSE name `default_row_moved`. Its message is `DefaultNotice::message` for the `GET /rows` display name.

## Task Commits

1. **Task 1, tracer: a main-checkout switch moves the default after one unlocked pass**
   - RED `5987d56` test(24-06): add the failing daemon tracer for a main-checkout switch moving the default in GET /rows
   - GREEN `1f62298` feat(24-06): notice a main-checkout switch in an unlocked daemon poll pass and serve the default in GET /rows
2. **Task 2: admission, reopen and removal transitions, every default state, one main role**
   - RED `ffbcb65` test(24-06): add failing daemon admission, reopen, removal, held, unresolved, retained and protection default-row tests
   - GREEN `2eb63df` feat(24-06): run the shared default-row transition at daemon admission, reopen and removal and serve every default state
3. **Task 3: default_row_moved, removability, silence**
   - RED `42fd67b` test(24-06): add failing default_row_moved event tests and silence guards for main and user worktree switches
   - GREEN `894fc57` feat(24-06): publish default_row_moved with the shared notice wording after the save that demoted a baude-made default worktree

## TDD Gate Compliance

- **Task 1 RED:** `cargo nextest run -p bauded --config-file <scratch>/nextest-red.toml --profile red -E 'test(default_row_rows_follow)'`, exit 100, 1 of 1 failed. The classifier answered `RED_EVIDENCE_OK`. Admission answered 201. The first planned assertion failed: role `main` where `primary_default` was expected, because the compile-only `poll_default_rows` applied nothing. There was no fixture or build fault.
- **Tracer feedback gate:** auto mode is on, so the Task 1 verify was re-run after GREEN: exit 0, 1 test. The 13 existing `rows` tests then passed with the field pin extended to `default`.
- **Task 2 RED:** filter `test(default_row) | test(restart_api_follows_a_branch_switch_on_a_main_checkout)`, exit 100, 22 run, 17 failed. The target, `default_row_post_response_matches_rows_after_admission`, failed on `default.state` being null straight after POST, because admission ran no transition. The classifier answered `RED_EVIDENCE_OK`. All 17 failures were on that same planned cause: `default: null`, or `managed_branch` where the admission transition should have promoted the row. Five tests passed as guards on behavior Task 1 already delivered: the tracer, the identity refusal, the two refresh cache-drop tests and the restart test.
- **Task 3 RED:** filter `test(default_row)`, exit 100, 25 run, 3 failed. The target, `default_row_moved_event_names_the_switched_worktree`, failed on "one default_row_moved event" with no frame. The save-failure and verification-pause tests failed only on their new event-arrival assertions. The classifier answered `RED_EVIDENCE_OK`. The preview, main-switch and user-worktree tests passed as guards.
- Evidence records are under `.gsd/tdd-evidence/24-06/`, which is git-ignored. This section is the durable record.

### Guard mutations, each applied alone and reverted

`manager.rs` was compared byte for byte after each revert.

| Mutation | Test that failed | Result |
|---|---|---|
| Cache entry inserted before the save result | default_row_poll_save_failure_publishes_nothing: `default.state` read `not_created` where `checkout` was expected | 1 failed, exit 100 |
| No confirm-time transition in begin_removal | default_row_removal_after_a_switch_without_a_poll_rechecks: 200 where the drift 409 was expected | 1 failed, exit 100 |
| Unlocked re-check skipped in the pass | default_row_poll_lifts_a_stale_protection_on_a_demoted_row: Protected(BranchChanged) where Inactive was expected | 1 failed, exit 100 |

## Tests updated, none deleted

- `row_kinds_repository_parent_drops_three_rows_in_one_save`: the 21-09 role pin now expects `primary_default` for the checkout at the repository path on the default branch.
- `rel01_cloned_parent_removal_clears_binding_and_repository_dir_on_disk`: the main row is `primary_default` after admission.
- `row_kinds_second_plain_session_on_a_main_checkout_is_admitted`: it partitions on `primary_default`. The second row is still `managed_branch`.
- `manager::tests::lifecycle_create_activate_manager_persists_once_and_reuses_runtime`: the reopen inside the test now adopts the unrowed main checkout on `main` as the user's default row. It expects three rows, exactly one PrimaryDefault at the repository path with `managed_by_baude` false, and still two runtimes.
- `restart_api_follows_a_branch_switch_on_a_main_checkout` also asserts role `main` after the restart.
- The `/rows` field pin `ROWS_REPOSITORY_FIELDS` gains `default`.

## Verification

- `cargo nextest run -p bauded -E 'test(default_row_rows_follow)'`: exit 0, 1 test.
- `cargo nextest run -p bauded -E 'test(default_row) | test(restart_api_follows_a_branch_switch_on_a_main_checkout)'`: exit 0, 22 tests after Task 2. Every test the acceptance criteria name was in that run.
- `cargo nextest run -p bauded -E 'test(default_row)'`: exit 0, 25 tests, the plan's floor.
- `cargo nextest run -p bauded --no-fail-fast`: exit 0, 246 passed. The baseline was 221 before this plan; the 25 new tests make 246.
- `cargo fmt --check`: exit 0. `cargo clippy --all-targets -- -D warnings` and `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. Every exit was captured unpiped.
- The `baude` suite was not re-run. This plan touched no file outside `bauded/`, so its 443/443 from 24-04 stands. `scripts/gate.sh` and `--linux` were not run, per the orchestrator; 24-08 runs both.
- Acceptance greps:

  | Pattern | File | Count | Required |
  |---|---|---|---|
  | `pub fn poll_default_rows` | manager.rs | 1 | at least 1 |
  | `poll_default_rows` | main.rs | 1 | at least 1 |
  | `pub default: Option<DefaultRowView>` | manager.rs | 1 | at least 1 |
  | Git and save calls in the `rows()` region | manager.rs | 0 | exactly 0 |
  | `transition_default_locked` | manager.rs | 5 | at least 4 |
  | `DefaultRowMoved` | manager.rs | 5 | at least 2 |
  | `"default_row_moved"` | manager.rs | 1 | at least 1 |
- No test or double prints the environment. Held and unresolved tests assert that the body contains no `fatal:`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The event halves of two Task 2 tests moved to Task 3's RED**
- **Found during:** Task 2
- **Issue:** `default_row_poll_save_failure_publishes_nothing` and `default_row_poll_paused_during_verification_serves_the_old_rows` must pass at Task 2's end, and they also expect a `default_row_moved` frame. That event is Task 3's, and building it in Task 2 would have left Task 3's RED with nothing to fail.
- **Fix:** Task 2 asserted the rows and no-frame halves. Task 3's RED commit extended both with "exactly one event arrives after the one save", and both failed there for that reason.
- **Commits:** ffbcb65, 42fd67b

**2. [Rule 3 - Blocking] `worktrees_base` is crate-private in baude-core**
- **Found during:** Task 2 RED build
- **Fix:** the held test derives the managed root from the public `testing::managed_worktree_dir`, two levels up, and puts another workspace's worktree under `smoke`, as the TUI test does.
- **Commit:** ffbcb65

**3. [Rule 1 - Bug] The test's injected save failure stayed armed for the removal's own save**
- **Found during:** Task 2 GREEN
- **Issue:** a removal commit's save reads `atomic_failure_for_test` directly, not through the `fail_saves_after_for_test` window. After the confirm-time transition consumed the one scheduled failure, the final removal still failed with the injected rename error.
- **Fix:** `default_row_removal_refused_when_the_transition_save_fails` clears the failure with `persist_at_for_test(.., None)`, which is the plan's "with the failure cleared". Production code was not changed.
- **Commit:** 2eb63df

**4. [Rule 2 - Missing critical] RemovalInFlight carries its repository**
- **Found during:** Task 1
- **Issue:** a committed removal must drop its repository's cache entry. Core's `PreparedRemoval` exposes no target, and a removed checkout row no longer names its repository.
- **Fix:** `begin_removal` stores the reserved repository on the in-flight value, and `commit_removal` forgets that entry after it publishes.
- **Commit:** 1f62298

### Scope adjustments

- The refresh cache drop and the admission and removal invalidations landed in Task 1, which the plan's Task 1 action lists. Task 2 added only the refresh documentation, so the two refresh tests were guards in Task 2's RED.
- `poll_default_rows` returns how many repositories it published, unchanged ones included. The tests depend on this: the tracer's second pass returns 0 because its entry is fresh, not because nothing changed.
- When the admission transition does not apply (busy, unreadable, refused or a failed save), the admission stays committed, the reason is logged and no cache entry is left, so the next pass retries.

## Gaps handed to later plans

- **24-07:** the PWA should render `GET /rows` `default` by the rule documented on `DefaultRowView`, and turn `default_row_moved` into a notice from its `message`. `baude/src/remote.rs` still needs the plan's test that an added `default` field parses.
- **24-08:** gates and README. The README admission section should say that the daemon also runs the default-row transition at admission, reopen and checkout removal.
- **Behavior notes:**
  - The poll thread now does the default-row Git work for due repositories on the same thread as the notifier. A repository is due when its fingerprint changed or its entry is older than DEFAULT_RECHECK_MS. A slow `discover_repository` delays that tick's push notifications by its duration, but never holds the manager lock.
  - Reopening a row through `activate_branch_worktree` adopts an unrowed main checkout on the default branch as the default row, as the TUI does.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. T-24-22: reasons come only from `DefaultDescription`, and the event message only from `DefaultNotice::message`. T-24-23: `rows()` stays pure, and the pass takes no lock across Git. T-24-24, T-24-57, T-24-69 and T-24-70: the reservation is held through the commit, there is one publication helper, publication waits for the save, and removal answers Blocked. T-24-25: the main role is checked. T-24-41: there is one admission hook. T-24-56: identity comes from `gather_default_facts`. T-24-58: removal answers drift on a change.

## Issues Encountered

No timing flakes. Every full suite run passed on its first attempt.

## Next Phase Readiness

24-07 can render the daemon's `default` object and the `default_row_moved` notice in the PWA. 24-08 can run the full gates.

## Self-Check: PASSED

The three modified source files and this SUMMARY exist. All six commits are ancestors of HEAD: 5987d56, 1f62298, ffbcb65, 2eb63df, 42fd67b and 894fc57. `git rev-list --count b3d4984..HEAD` was 6 before this SUMMARY's commit.
