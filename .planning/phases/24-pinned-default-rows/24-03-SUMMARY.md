---
phase: 24-pinned-default-rows
plan: "03"
subsystem: baude-core default branch resolution, default-row fingerprint and default worktree creation
status: complete
tags: [rust, git-worktree, default-branch, remote-authority, fingerprint, compensation, tdd]

requires:
  - phase: 24-pinned-default-rows
    provides: "24-01 default_row module and find_default_holder; 24-02 demotion, Transitions binding and the commit-once contract"
provides:
  - "authority_remotes: the HEAD-independent remote order, the default local branch's upstream remote, then the anchor, then origin"
  - "resolve_with resolves a detached main checkout; DetachedMainHead removed from DefaultBranchUnavailable and from bauded public_refresh_refusal"
  - "the convergence contract documented on gather_default_facts, DefaultFacts::read and propose_remote_default_branch"
  - "HeadFingerprint and head_fingerprint, stat-only, no process"
  - "DEFAULT_RECHECK_MS = 30_000 with the eligibility-threshold contract"
  - "scripts/gate.sh --linux-tests <filterset>, sharing one container function with --linux"
  - "compensation at the add boundary inside ensure_default_worktree, EnsureDefaultWorktreeError::Uncompensated, crate-private ensure_default_worktree_with_post_add_hook"
  - "open_default_worktree, OpenedDefault with outcome, CreatedDefault, OpenDefaultError with Uncompensated"
affects: [24-04, 24-05, 24-06, 24-08]

plan_head_before: c5409bc776510a9587ac50774aaa818dcad99c46
plan_head_after: 31d4bfdc91154c9083f7e0c492518053ab9b20e0
actuals:
  tokens: 24140
  tasks: 3
  commits: 7

tech-stack:
  added: []
  patterns:
    - "Remote authority read from config and refs only: anchor remote, its recorded HEAD or main/master as the candidate, the candidate local branch's upstream first"
    - "Stat-only fingerprint of a fixed input list under the common dir, with a bounded recheck for what it cannot see"
    - "Git add is the commit boundary inside the helper, and the caller compensates its own later steps; both layers report Uncompensated with the path"

key-files:
  created: []
  modified:
    - baude-core/src/git.rs
    - baude-core/src/default_row.rs
    - bauded/src/api.rs
    - scripts/gate.sh

key-decisions:
  - "The anchor's candidate branch comes from a symbolic refs/remotes/<anchor>/HEAD inside the anchor namespace; a malformed target falls through to main then master, a dangling one still names its branch"
  - "The candidate's upstream is read with for-each-ref on the exact refs/heads/<candidate> and matched by refname, so a branch whose name extends the candidate can never make the read multi-line"
  - "open_default_worktree decides through plan_default_transition, so creation and the transition share one rule: only NotCreated creates, Checkout or an adoption applies, Held, Removed and Unresolved refuse"
  - "Adoption inside open_default_worktree applies on a clone and commits only when the result names a checkout, so every refusal leaves the state untouched"
  - "The new row's session name follows derive_primary_row: the main worktree's folder name"
  - "OpenDefaultError::Uncompensated keeps the original failure as cause but its Display shows only the path and the git worktree remove instruction"

requirements-completed: []
# Core only, as in 24-01 and 24-02: PIN-02, PIN-04 and PIN-05 promise TUI,
# daemon and PWA behavior that plans 24-04 to 24-08 deliver.
requirements-advanced: [PIN-02, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "No checkout's HEAD picks the remote; a detached main resolves offline and online and its row moves; convergence after a refresh"
    requirement: PIN-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(detached_main) | test(detached_resolves) | test(survives_main_switch) | test(remote_authority_) | test(default_branch_upstream_remote_wins)'"
        status: pass
  - id: D2
    description: "head_fingerprint notices every switch, worktree, ref and config change on git 2.54 and 2.39.5"
    requirement: PIN-05
    verification:
      - kind: integration
        ref: "scripts/gate.sh --linux-tests 'test(fingerprint_)'"
        status: pass
  - id: D3
    description: "open_default_worktree creates only on open, never forces, adopts a concurrent holder and compensates at both layers"
    requirement: PIN-04
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(open_default_) | test(ensure_default_compensates)'"
        status: pass

duration: 27min
completed: 2026-12-03
---

# Phase 24 Plan 03: Remote Authority, HEAD Fingerprint and Default Worktree Creation Summary

**The remote that defines the default is now a repository-level fact read from config and refs, never from a checkout's HEAD, so a `git switch` or `git switch --detach` cannot move the pinned default and a detached main checkout resolves and moves its row like any other switch. A stat-only fingerprint plus a 30-second recheck threshold lets the clients notice switches without running Git, proven on git 2.54 and 2.39.5. `open_default_worktree` is the single creation path: it creates only on an explicit open, adopts a worktree another actor made, never forces, and compensates from the moment Git added the worktree.**

## Performance

- **Duration:** about 27 min
- **Started:** 2026-12-03T06:30:38Z
- **Completed:** 2026-12-03T06:57Z
- **Tasks:** 3
- **Files modified:** 4

## Accomplishments

- `authority_remotes` reads `git remote`, the anchor's `refs/remotes/<anchor>/HEAD` and one exact `for-each-ref`, never a HEAD. The anchor is origin when configured, else the only configured remote, else origin. When the candidate local branch tracks a remote other than `.` and the anchor, that remote comes first; origin is appended last. `resolve_with` uses it for both contacts.
- `resolve_with` checks an attached main through `check_attached_main` for the unborn and malformed refusals, and lets a detached main, by inventory or `symbolic-ref` exit 1, resolve. `DetachedMainHead` is gone from the enum, its Display and `public_message`, and from bauded's `public_refresh_refusal`, whose match stays exhaustive.
- The convergence contract is documented where clients read it: an online proposal only records refs, and the transition after it gathers offline.
- `head_fingerprint` stats `HEAD`, `config`, `packed-refs`, the `worktrees` dir and each `worktrees/<name>/HEAD` and `locked`, the `refs/remotes` dir, each remote dir and its `HEAD`, and every `reftable` entry. It starts no process. `DEFAULT_RECHECK_MS` documents the eligibility threshold in completed checks or passes, with no wall-clock promise, and the cache-drop duties of plans 24-04 and 24-06.
- `scripts/gate.sh --linux-tests <filterset>` runs `cargo nextest run -p baude-core -E <filterset>` in the Linux gate image. `--linux` and `--linux-tests` share one `linux_container` function, the filterset is passed as a positional parameter rather than shell text, and plain `gate.sh` is untouched.
- `ensure_default_worktree` runs discovery, canonicalization and the three checks in one closure after the add; any error removes the worktree with plain `git worktree remove`, and a failed removal returns `Uncompensated { path, detail }`.
- `open_default_worktree` refuses Unresolved, Held and Removed, adopts a usable holder, otherwise allocates the key, creates at `managed_default_worktree_path`, verifies as `derive_primary_row` does, pushes a baude-made Inactive PrimaryDefault row, re-runs the transition over fresh facts, validates and commits. A failed add rediscovers once and adopts a Main or Linked holder. Every later failure compensates with `compensate_created_default_worktree`; a failed compensation, at either layer, is `OpenDefaultError::Uncompensated` naming the managed path.

## Task Commits

1. **Task 1, tracer: no checkout's HEAD picks the remote, and a detached main resolves**
   - RED `86da476` test(24-03): invert the detached and upstream default tests and add remote authority tests
   - GREEN `9d5cfb1` feat(24-03): resolve the default from a HEAD-independent remote order and tolerate a detached main
2. **Task 2: stat-only HEAD fingerprint on both Git versions**
   - RED `d3edf3d` test(24-03): add failing fingerprint tests for every switch, worktree, ref and config change
   - GREEN `dd3a188` feat(24-03): stat-only head fingerprint, DEFAULT_RECHECK_MS and a --linux-tests gate mode
3. **Task 3: open_default_worktree creates only on open and adopts**
   - RED `349033d` test(24-03): add failing tests for opening the default worktree and compensating at the add boundary
   - GREEN `28e899c` feat(24-03): open the default worktree only on an explicit open, adopt a concurrent one, and compensate at the add boundary
4. **Follow-up** `31d4bfd` test(24-03): restate the origin-asked-once premise under the HEAD-independent order

## TDD Gate Compliance

- **Task 1 RED:** 9 tests ran, 7 failed, exit 100. Target `remote_authority_ignores_the_main_checkout_head` passed its "on main" step and failed at "on a branch tracking fork" with `("fork", "develop")` against `("origin", "main")`, so the fixture was sound and the HEAD-driven order failed. The detached tests failed on `DetachedMainHead`, the inverted upstream test on topic's upstream still deciding, and the precedence table on its first upstream-first row. `default_branch_survives_main_switch_to_a_tracking_branch` and `remote_authority_converges_after_a_refresh` pass on the old order by construction and are guards. Classifier: `RED_EVIDENCE_OK`.
- **Tracer feedback gate:** auto mode is on, so the Task 1 `<verify>` was re-run end-to-end after GREEN: exit 0, 8 tests. Then the plan expanded.
- **Task 2 RED:** 4 of 4 failed against a stub `head_fingerprint` that stats nothing, each on its first planned assertion, after every fixture Git step succeeded. Classifier: `RED_EVIDENCE_OK`.
- **Task 3 RED:** 8 of 8 failed. Target `ensure_default_compensates_a_failure_inside_the_helper` saw the add succeed and the hook run, then failed on "no worktree is left at the managed path"; its sibling got the injected Verification instead of Uncompensated. The six `open_default_` tests failed on a stub returning `Verification("not implemented")`. Classifier: `RED_EVIDENCE_OK`.
- Evidence records are under `.gsd/tdd-evidence/24-03/`, which is ignored; this section is the durable record.

### Guard mutations, each applied alone and reverted

| Mutation | Tests that failed | Result |
|---|---|---|
| `config` dropped from the fingerprint | fingerprint_changes_on_every_ref_and_config_input_of_the_default_rule | 1 failed, exit 100 |
| Remote directories dropped from the fingerprint | the same test, at the fetch step | 1 failed, exit 100 |
| `worktrees/<name>/locked` dropped | fingerprint_changes_on_every_switch_and_worktree_change, at lock | 1 failed, exit 100 |
| No rediscovery adoption after a failed add | open_default_adopts_a_worktree_another_actor_created, open_default_returns_the_main_row_when_main_is_back_on_default | 2 failed, exit 100 |
| No compensation in open_default_worktree | open_default_compensates_when_its_own_commit_fails, open_default_reports_an_uncompensated_worktree_when_its_own_cleanup_fails | 2 failed, exit 100 |
| No compensation inside ensure_default_worktree | both ensure_default_compensates tests and the inner case of the open uncompensated test | 3 failed, exit 100 |

Dropping the `refs/remotes` directory entry or the per-remote `HEAD` entry alone fails nothing: a `git remote set-head` also changes the remote directory's metadata, so those entries are redundant cover for the same events, kept because the plan names them.

## Tests inverted, never deleted

- `main_upstream_remote_wins_and_slash_branch_is_preserved` became `default_branch_upstream_remote_wins_and_slash_branch_is_preserved`: the upstream is set on the local branch origin names, `origin-default`, and upstream still wins with `team/default` preserved. A companion repository sets only topic's upstream and now resolves origin's default.
- `detached_unborn_and_no_remote_are_unavailable` became `unborn_and_no_remote_are_unavailable_and_detached_resolves`: a detached main with no remote gives NoCandidate, with origin it resolves `trunk` Recorded; unborn and no-remote keep their refusals.
- `online_resolve_keeps_the_detached_and_unborn_main_refusals` became `online_resolve_resolves_a_detached_main_and_keeps_the_unborn_refusal`: offline and online give origin `main`, the online answer is recorded as `origin/HEAD`, and the unborn refusal stays.
- `default_branch_precedence_follows_the_contract_table`, the Phase 23 ten-row table: `build_row` now sets the upstream on a local `main` instead of the checked-out `topic`, and asserts every row's origin names `main`. All ten rows keep their expectations.
- `origin_is_asked_once_when_it_is_also_the_upstream`: expectation unchanged, its doc comment restated in `31d4bfd`.

## Verification

- `cargo nextest run -p baude-core --no-fail-fast`: exit 0, 731 passed, 1 skipped.
- Task 1 verify: 8 tests, exit 0. `cargo nextest run -p bauded -E 'test(public_refresh_refusal) | test(refresh_default)'`: 15 tests, exit 0.
- Task 2 verify: 4 tests, exit 0; `bash -n scripts/gate.sh` exit 0.
- `scripts/gate.sh --linux-tests 'test(fingerprint_)'` on the final tree: exit 0, 4 tests, in the `baude-gate` image whose `git --version` is 2.39.5. It passed on its first run, with no BL-15 E0463, so no rerun and no `CARGO_TARGET_DIR` override was needed. A second `--linux-tests` run over the Task 1 and Task 3 filters and the precedence table, 17 tests, also exited 0 on 2.39.5.
- Task 3 verify: 8 tests, exit 0, including `open_default_reports_an_uncompensated_worktree_when_its_own_cleanup_fails`.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. `cargo fmt --check`: exit 0. Every exit was captured unpiped.
- `scripts/gate.sh` and `scripts/gate.sh --linux` were not run, per C3-03; plan 24-08 runs both.
- Acceptance greps: `fn authority_remotes` 1, old upstream test 0, new 1, `DetachedMainHead` 0 across git.rs and api.rs, old detached tests 0, new 1, `pub const DEFAULT_RECHECK_MS` 1, `pub fn head_fingerprint` 1, `Command::new` in it 0, `--linux-tests` in gate.sh 4, `pub fn open_default_worktree` 1, non-comment `--force` in default_row.rs 0, `compensate_created_default_worktree` 3, `Uncompensated` in git.rs 6.
- No test asserts on Git stderr. No test double or failure message prints the environment.

## Deviations from Plan

### Auto-fixed Issues

None.

### Scope adjustments

**1. [Protocol] RED stubs committed with the tests**
- Task 2 and Task 3 tests name types and functions that did not exist. To fail on an assertion rather than a build error, each RED commit carries a stub: an empty `head_fingerprint`, and an `open_default_worktree` returning `Verification("not implemented")` plus the post-add hook seam and `Uncompensated` variant without compensation. GREEN replaced each stub.

**2. [Test seam] before_commit hook shape**
- The plan names a test-only seam that forces `validate_for_save` to refuse. It is `open_default_worktree_with_hooks`, crate-private, whose `before_commit` receives the managed path and the staged state; the tests push a duplicate of the new row, so the real `validate_for_save` refuses with `DuplicateCheckoutKey`. Its `after_add` is passed straight to `ensure_default_worktree_with_post_add_hook`, which is how the inner uncompensated case is driven through `open_default_worktree`.

**3. [Test placement] Where the new resolver tests live**
- `remote_authority_converges_after_a_refresh` and `detached_main_moves_the_default_row` are in `default_row::tests`, because they need `gather_default_facts` under a fixture redirect. The other Task 1 tests are in `git::tests::default_branch`, built on `testing::default_row_clone`.

**4. [Protocol] Requirements left Pending**
- As in 24-01 and 24-02, PIN-02, PIN-04 and PIN-05 promise surface behavior that plans 24-04 to 24-08 deliver, so `requirements.mark-complete` was not run.

### Additions within scope

- `open_default_refuses_held_removed_and_unresolved` builds the Held case on a real clone with a worktree in another workspace's managed directory, as the 24-01 holder test does, rather than synthesizing a HeldBranch.
- The open tests assert `branch_heads` unchanged and exactly one worktree on `refs/heads/main` after creation and adoption.

## Gaps handed to later plans

- **24-04:** the two `baude` crate tests named in 24-02 still fail and are the only failures across baude and bauded, 635 of 637 passing, exit 100: `app::tests::admit_repository_follows_a_git_switch_in_the_unmanaged_primary` and `app::tests::refresh_default_observes_an_external_switch_like_any_reconcile`. This plan added no new client failure. 24-04 also moves the TUI's two online call sites onto the offline resolve that the convergence contract documents, and drives the fingerprint cache with `DEFAULT_RECHECK_MS`.
- **24-05:** `open_default_worktree` replaces `derive_primary_row` as the creation path; the TUI compensates with `OpenedDefault.created` when its own save fails, and uses `OpenedDefault.outcome` for live branches and the verified re-check.
- **24-06:** the daemon's fingerprint cache, recheck and cache drops, and its next pass tested against the same offline resolution.
- **24-08:** README.md still says a detached main checkout is refused and describes the remote order as the main branch's upstream remote; 24-08 owns both rewrites. The STATE open question on the detached main is marked resolved.
- **Behavior note for 24-04 and 24-06:** the order now differs from Phase 23 only when the main checkout is not on the default local branch. A repository whose origin HEAD names a branch tracking another remote resolves that remote's default whatever the main checkout has checked out, and a refresh that moves origin's HEAD onto such a branch moves the default with it, which is the ruled intent.

## Known Stubs

None. The RED stubs were replaced in the GREEN commits.

## Threat Flags

None beyond the plan's register. `open_default_worktree` is the `git worktree add` path T-24-10 and T-24-11 cover; nothing new reaches `/rows`, and `OpenDefaultError::Uncompensated` shows no Git stderr.

## Issues Encountered

No timing flakes. Each suite passed on its first full run after GREEN.

## Next Phase Readiness

Plans 24-04 and 24-06 can wire `head_fingerprint` and `DEFAULT_RECHECK_MS` into the TUI tick and the daemon poll, and 24-05 can call `open_default_worktree` on Enter.

## Self-Check: PASSED

All four modified source files and this SUMMARY exist, and all seven commits, 86da476, 9d5cfb1, d3edf3d, dd3a188, 349033d, 28e899c and 31d4bfd, are ancestors of HEAD. `git rev-list --count c5409bc..HEAD` is 7.
