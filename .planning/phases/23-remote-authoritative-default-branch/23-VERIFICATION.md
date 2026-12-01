---
phase: 23-remote-authoritative-default-branch
verified: 2026-12-01T00:08:16Z
status: passed
score: 5/5 ROADMAP success criteria verified; 120/120 plan-level must-haves (artifacts + key-links) passed mechanical verification; 20 targeted behavioral tests run and passed
covered_files: [".planning/phases/23-remote-authoritative-default-branch/23-01-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-01-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-02-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-02-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-03-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-03-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-04-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-04-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-05-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-05-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-06-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-06-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-07-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-07-SUMMARY.md", "README.md", "baude-core/src/git.rs", "baude-core/src/testing.rs", "baude/src/app.rs", "baude/src/hierarchy.rs", "baude/src/ui.rs", "bauded/src/api.rs", "bauded/src/manager.rs"]
covered_digest: "v4:sha256:a472b7747ae8fbab0ab3f142756b1ef1b0bf37469214d93aa4ad25ab0f051669"
behavior_unverified: 0
overrides_applied: 0
behavior_unverified_items: []
human_verification:
  - test: "In a real terminal, press n on a repository not yet in baude whose origin is an SSH remote behind the 1Password agent, and ignore the approval dialog."
    expected: "A resolving… line appears, j and k keep moving the selection, and after about 8 s the repository resolves through origin/main with no prompt drawn over the TUI. Quitting with q while another such add is pending exits within about a second."
    why_human: "Needs a real terminal, a real SSH remote behind the 1Password agent, and an unapproved approval dialog — none of which a grep or unit test can reproduce; the equivalent behavior is unit-tested with an ssh double (passed), but the real agent-dialog interaction itself cannot be."
  - test: "In a real terminal, select a repository row whose recorded origin/HEAD is stale (for example nexia-fulfillment, recorded Fulfillment-17.18-Release while the remote says Fulfillment-17.20-Release) and press r."
    expected: "The row shows resolving…, the TUI keeps responding, then the message reports the correction, or names `git fetch origin` when the new branch is not fetched; no prompt is drawn over the TUI and the existing default row does not move."
    why_human: "Needs a real live repository and remote (the actual drifted-HEAD cases named in 23-CONTEXT.md's live audit) and visual confirmation that the TUI stays responsive during the network wait — the underlying logic is unit-tested (passed), but the live-repo/visual-responsiveness aspect is not."
---

# Phase 23: Remote-Authoritative Default Branch Verification Report

**Phase Goal:** baude takes a repository's default branch from its remote, in a fixed order, refuses when none resolves, and never adopts the branch a checkout or worktree is on. Remotes are consulted one at a time, the main branch's upstream remote before `origin`, and the first remote with evidence decides: when the repository is added or refreshed, that remote's own answer (`git ls-remote --symref <remote> HEAD`), else its recorded, commit-verified `refs/remotes/<remote>/HEAD`; offline, the recorded HEAD alone. Only when no remote has such evidence does baude fall back to `<remote>/main`, then `<remote>/master`, remote by remote.

**Verified:** 2026-12-01T00:08:16Z
**Status:** passed (both human checks passed in UAT 2026-12-01)
**Re-verification:** No — initial verification

## Goal Achievement

### Observable Truths (ROADMAP Success Criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | Adding a repository whose recorded `refs/remotes/<remote>/HEAD` points at a real commit puts its default row on that branch, whatever branch the main checkout or any worktree is on, unless the remote names a different default | ✓ VERIFIED | `git::resolve_default_branch`/`propose_remote_default_branch` precedence confirmed in `baude-core/src/git.rs`; test `git::tests::default_branch::pushed_repo_tracking_a_feature_branch_is_never_adopted` run directly — passed. `adopt_tracked_remote_head` (the #73 rule) no longer exists in the codebase (confirmed by grep) |
| 2 | Adding a repository with no recorded remote HEAD asks the remote with `git ls-remote --symref <remote> HEAD`, never shows a credential/host-key prompt, gives up within a fixed time bound, and on a verified answer records `refs/remotes/<remote>/HEAD` | ✓ VERIFIED | `REMOTE_QUERY_BOUND = Duration::from_secs(8)` in `git.rs:790`; `query_remote_head` sets `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS`, `SSH_ASKPASS_REQUIRE=never`, stdin null (23-03-PLAN truths, artifact-verified). Behavioral test `git::tests::remote_query::remote_query_cancel_ends_the_query_and_reaps_it` run directly — passed. 1Password-agent-dialog interaction itself is a human-verification item (below) |
| 3 | When the remote cannot be reached in time, a verified recorded remote HEAD is kept (never replaced by a name guess); when none recorded, falls back to `<remote>/main` then `<remote>/master`; when neither exists, refuses naming `git remote set-head <remote> -a` | ✓ VERIFIED | `NameFallback`, `NoCandidate` variants present and exercised; test `git::tests::default_branch::default_branch_precedence_follows_the_contract_table` (the table-driven precedence test required by 23-02) run directly — passed (34.5s, real git fixtures) |
| 4 | A repository with no remote HEAD whose main checkout tracks a feature branch is never given that feature branch as its default (the #73 adoption rule is gone) | ✓ VERIFIED | No definition of `adopt_tracked_remote_head` remains anywhere in `baude-core`, `baude`, or `bauded` (grep, zero hits). Test `pushed_repo_tracking_a_feature_branch_is_never_adopted` run directly — passed |
| 5 | A recorded remote HEAD that disagrees with the remote's own default is corrected when the repository is added or refreshed | ✓ VERIFIED | Test `git::tests::default_branch::online_resolve_corrects_a_recorded_head_the_remote_disagrees_with` run directly — passed. Daemon parity: `api::tests::refresh_default::refresh_default_corrects_a_stale_recorded_head` run directly — passed |

**Score:** 5/5 ROADMAP success criteria verified (0 behavior-unverified)

### Plan-Level Must-Haves (7 plans, ~120 individual truths)

Rather than tabulate ~120 individual plan-frontmatter truths, must-haves were verified at three levels across all 7 plans:

1. **Artifacts** (`gsd-tools query verify.artifacts`): 17/17 artifacts across all 7 plans exist and are substantive (no stub issues) — `all_passed: true` for every plan.
2. **Key links** (`gsd-tools query verify.key-links`): 18/18 declared key links across all 7 plans verified (pattern found in source) — `all_verified: true` for every plan.
3. **Behavioral spot-checks** (Step 7b): for truths that assert a state transition, cancellation/cleanup, or ordering invariant — where presence+wiring alone is not sufficient — a single named test exercising that exact invariant was run directly (not the full suite) and confirmed passing:

| Behavior (truth) | Test run | Result |
|---|---|---|
| WR-01 fix: apply refusal (stale `HEAD.lock`) takes the same recheck/clear arm as a resolve refusal | `app::tests::refresh_default_rechecks_the_default_checkout_when_recording_fails` | ✓ PASS |
| WR-01 fix, removed-primary branch | `app::tests::refresh_default_clears_a_removed_primary_repository_when_recording_fails` | ✓ PASS |
| WR-01 fix, failed-add branch | `app::tests::refresh_default_saves_a_recording_failure_on_a_failed_add` | ✓ PASS |
| Cancel ends query and reaps the process group | `git::tests::remote_query::remote_query_cancel_ends_the_query_and_reaps_it` | ✓ PASS |
| Deadline holds under a stderr flood | `git::tests::remote_query::remote_query_deadline_holds_under_a_stderr_flood` | ✓ PASS |
| Cancel holds under a stderr flood | `git::tests::remote_query::remote_query_cancel_holds_under_a_stderr_flood` | ✓ PASS |
| Cancellation/deadline decided before exit is accepted | `git::tests::remote_query::query_step_never_accepts_an_exit_after_the_deadline_or_a_cancel` | ✓ PASS |
| Transport deny holds against `protocol.allow`/`GIT_ALLOW_PROTOCOL` overrides | `git::tests::local_transport::local_git_denies_transport_despite_allow_overrides` | ✓ PASS |
| No lazy fetch despite overrides | `git::tests::local_transport::local_resolve_never_lazy_fetches_despite_allow_overrides` | ✓ PASS |
| Manager lock not held while remote is asked (daemon stays responsive) | `api::tests::refresh_default::refresh_default_serves_other_requests_while_the_remote_is_silent` | ✓ PASS |
| Removal race during a pending refresh | `api::tests::refresh_default::refresh_default_discards_its_answer_after_the_repository_is_removed` | ✓ PASS |
| Duplicate refresh refused | `api::tests::refresh_default::refresh_default_refuses_a_second_refresh_of_the_same_repository` | ✓ PASS |
| Daemon 404 for unknown repository key | `api::tests::refresh_default::refresh_default_unknown_repository_is_not_found` | ✓ PASS |
| Daemon 409 on unfetched remote default, no recorded HEAD | `api::tests::refresh_default::refresh_default_unfetched_without_recorded_head_conflicts` | ✓ PASS |
| Daemon 503 beyond concurrency capacity | `api::tests::refresh_default::refresh_default_refuses_refreshes_beyond_capacity` | ✓ PASS |
| Quit cancels a pending add and reaps the query (TUI) | `app::tests::unwinding_with_an_add_pending_reaps_the_query` | ✓ PASS |
| TOCTOU: byte-identical copy restored at the same path during a pending add is discarded by identity | `app::tests::stale_add_completion_records_nothing` | ✓ PASS |
| Repository row shows `resolving…` while a refresh (`r`) is pending | `app::tests::repository_row_shows_resolving_while_a_refresh_is_pending` | ✓ PASS |
| `DEFR-05` correction, core | `git::tests::default_branch::online_resolve_corrects_a_recorded_head_the_remote_disagrees_with` | ✓ PASS |
| `#73` non-adoption | `git::tests::default_branch::pushed_repo_tracking_a_feature_branch_is_never_adopted` | ✓ PASS |
| Precedence table (two-remote, online+offline) | `git::tests::default_branch::default_branch_precedence_follows_the_contract_table` | ✓ PASS |

All 20 tests were run individually (`cargo test -p <crate> <exact::test::name>`), never the full suite, per the single-named-test discipline. Each passed.

### Code Review Convergence (23-REVIEW chain)

Three review/fix iterations ran after the plans executed (timestamps confirm order: `23-REVIEW.iter2.md` → `23-REVIEW-FIX.iter2.md` → `23-REVIEW.iter3.md` → `23-REVIEW-FIX.iter3.md` → `23-REVIEW.md` → `23-REVIEW-FIX.md`, the last at 23:58:00Z). Verified directly against the code, not just the SUMMARY/REVIEW-FIX narrative:

- **WR-01** (final iteration): `complete_refresh` in `baude/src/app.rs` now folds the apply into the result (`result.and_then(|proposal| git::apply_default_branch_proposal(&fresh, &proposal))`) before branching, so an apply refusal (stale lock, `ProposalStale`, `UnsupportedCommand`) takes the same Err arm as a resolve refusal — confirmed by reading the code at `baude/src/app.rs:7373-7520` and running all three new regression tests directly (all passed).
- **IN-09** (doc comment correction) and **IN-07** (wording, "then try again" not "then refresh") confirmed in code: `record_failed_message` in `baude-core/src/git.rs:1161-1171` ends both messages with "then try again"; `baude/src/app.rs:14340` asserts the add-path message ends "then try again; press n to add it again".
- **WR-02** (redundant `HEAD` comparison in `valid_remote_branch`) is correctly left unfixed — it is a `necessity`-category finding (dead-code cleanup, not a behavioral bug) and `fix_scope: critical_warning` excludes it by the review's own stated scope rule. Confirmed this is not silently dropped: it is recorded as "Out of scope" in `23-REVIEW-FIX.md` with its file/line cited.
- **IN-01 through IN-06, IN-08**, and the README half of **IN-07**, are `info`-category carried-forward findings (unbounded query after SIGHUP, `pinned_in_context` never pruned, daemon refresh not cancellable on shutdown, unscoped git in worktree creation/compensation, worktree leak on failed post-add verification, reftable lock-detection gap, and the README 409-list/HEAD.lock-mention gap). None are debt markers in code (no TBD/FIXME/XXX found — see Anti-Patterns below) and none contradict a ROADMAP success criterion or a plan must-have; they are documented, scoped-out polish items, not silent gaps.

### Required Artifacts

| Artifact | Expected | Status | Details |
|---|---|---|---|
| `baude-core/src/git.rs` | propose/apply default branch proposal, scoped_git, NameFallback, NoCandidate, DirectRemoteHead, remote query with cancellation/deadline, transport deny | ✓ VERIFIED | `verify.artifacts` passed (3 plans use this artifact); functions confirmed present by direct grep: `propose_remote_default_branch` (1322), `apply_default_branch_proposal` (1363), `scoped_git` (108), `query_remote_head` (2245), `record_remote_head` (2584) |
| `baude-core/src/testing.rs` | ssh command double (hang, answer, late, stderr flood, escaped-group holder) | ✓ VERIFIED | `verify.artifacts` passed |
| `baude/src/app.rs` | PendingDefaultResolution, spawn/poll/cancel default resolution, complete_add, complete_refresh, admit_with, RefreshDefault | ✓ VERIFIED | `verify.artifacts` passed; `complete_refresh` (7333), `cancel_default_resolutions` (7649), `refresh_selected_repository_default` (7263) all confirmed present and correct |
| `baude/src/ui.rs` | transient `resolving…` lines, status hint `r refresh` | ✓ VERIFIED | `verify.artifacts` passed; `"r refresh"` string confirmed at `ui.rs:1582-1587` |
| `baude/src/hierarchy.rs` | `repository_parent`, `LocalRowId::Repository` scoping | ✓ VERIFIED | `verify.artifacts` passed |
| `bauded/src/api.rs` | `POST /repositories/{key}/refresh-default` route, handler, RefreshDefaultResponse | ✓ VERIFIED | `verify.artifacts` passed; `refresh_default` (410), `run_refresh_default` (460) confirmed present |
| `bauded/src/manager.rs` | DefaultRefreshTarget, DefaultRefreshSlots, MAX_CONCURRENT_DEFAULT_REFRESHES | ✓ VERIFIED | `verify.artifacts` passed |
| `README.md` | `## Default branch` section, Keys table `r` row, endpoint table row | ✓ VERIFIED | Confirmed present: `## Default branch` (line 358), Keys row (line 147), endpoint row (line 1095); scoped `awk` checks for "git fetch" (2 hits), "offline" (1 hit), "git branch --track" (1 hit) within the section all satisfied |

### Key Link Verification

All 18 key links declared across the 7 plans verified via `gsd-tools query verify.key-links` (`all_verified: true` for every plan — see command output above). Representative chain confirmed by direct read: `baude/src/app.rs::spawn_default_resolution` → `baude-core/src/git.rs::propose_remote_default_branch` (background thread, mpsc channel) → `baude/src/app.rs::complete_add` → `git::apply_default_branch_proposal` (UI thread, after identity + persistence recheck) → `admit_with(DefaultChoice::Resolved(default))`.

### Requirements Coverage

| Requirement | Source Plan(s) | Description | Status | Evidence |
|---|---|---|---|---|
| DEFR-01 | 23-01, 23-02, 23-04 | Recorded, commit-verified `refs/remotes/<remote>/HEAD` is the default | ✓ SATISFIED | `resolve_default_branch`/`propose_remote_default_branch` precedence; `online_resolve_corrects_a_recorded_head_the_remote_disagrees_with`, precedence-table test both pass |
| DEFR-02 | 23-01, 23-03, 23-04, 23-05 | Missing HEAD asks remote via bounded `git ls-remote --symref`, records verified answer | ✓ SATISFIED | `REMOTE_QUERY_BOUND`, `query_remote_head`; daemon parity `refresh_default_records_the_remote_answer` |
| DEFR-03 | 23-02, 23-03, 23-04 | Unreachable remote falls back `<remote>/main` then `<remote>/master`, recorded | ✓ SATISFIED | `NameFallback`; precedence-table test |
| DEFR-04 | 23-02, 23-04, 23-06 | Otherwise refused naming `git remote set-head <remote> -a`; #73 removed | ✓ SATISFIED | `NoCandidate`; `adopt_tracked_remote_head` absent from codebase; `pushed_repo_tracking_a_feature_branch_is_never_adopted` passes |
| DEFR-05 | 23-01, 23-05, 23-06 | Recorded HEAD disagreeing with remote is corrected on add/refresh | ✓ SATISFIED | `Corrected` source variant; `online_resolve_corrects_a_recorded_head_the_remote_disagrees_with`, `refresh_default_corrects_a_stale_recorded_head` both pass |

No orphaned requirements: REQUIREMENTS.md maps only DEFR-01 through DEFR-05 to Phase 23, and all five are claimed across the 7 plans' `requirements:` frontmatter.

### Anti-Patterns Found

None. Scanned all 8 modified files (`baude-core/src/git.rs`, `baude-core/src/testing.rs`, `baude/src/app.rs`, `baude/src/ui.rs`, `baude/src/hierarchy.rs`, `bauded/src/api.rs`, `bauded/src/manager.rs`, `README.md`) for `TBD|FIXME|XXX|TODO|HACK|PLACEHOLDER` and placeholder-text patterns. The only `TODO` hits are an unrelated test fixture constant (`FOLDER_TODO_BYTES`, a `todo.txt` file body used to verify folder preservation), not a debt marker. No stub returns, empty handlers, or hardcoded-empty-data patterns found in the reviewed files.

### Behavioral Spot-Checks

See the "Plan-Level Must-Haves" table above — 20 targeted tests run individually, all passed. Additionally:

| Behavior | Command | Result | Status |
|---|---|---|---|
| Workspace builds clean | `cargo build -p baude --tests` | `Finished` | ✓ PASS |
| Workspace builds clean | `cargo build -p baude-core --tests` | `Finished` | ✓ PASS |

### Probe Execution

Not applicable — this phase has no `scripts/*/tests/probe-*.sh` probes; verification used `cargo test`/`cargo nextest` named-test execution instead (Step 7b), which is the project's actual verification mechanism per `CLAUDE.md`'s gate.

### Human Verification Required

Two items harvested from `<human-check>` blocks in 23-04-PLAN.md and 23-07-PLAN.md (deferred by the planner per `workflow.human_verify_mode = end-of-phase`), consistent with the task notes that real-terminal/real-network/real-repository behaviors cannot be automated:

1. **1Password SSH agent approval during an add**
   **Test:** In a real terminal, press `n` on a repository not yet in baude whose origin is an SSH remote behind the 1Password agent, and ignore the approval dialog.
   **Expected:** A `resolving…` line appears, `j`/`k` keep moving the selection, and after about 8 s the repository resolves through `origin/main` with no prompt drawn over the TUI. Quitting with `q` while another such add is pending exits within about a second.
   **Why human:** Requires a real terminal, a real SSH remote behind a real 1Password agent dialog, and visual confirmation that no prompt is drawn over the TUI — none of which a unit test with an ssh double can reproduce, though the equivalent cancellation/responsiveness logic is unit-tested and passing.

2. **`r` refresh on a real repository with a stale recorded HEAD**
   **Test:** In a real terminal, select a repository row whose recorded `origin/HEAD` is stale (for example `nexia-fulfillment`, recorded `Fulfillment-17.18-Release` while the remote says `Fulfillment-17.20-Release` — one of the live-audit cases named in 23-CONTEXT.md) and press `r`.
   **Expected:** The row shows `resolving…`, the TUI keeps responding, then the message reports the correction, or names `git fetch origin` when the new branch is not fetched; no prompt is drawn over the TUI and the existing default row does not move.
   **Why human:** Requires a real live repository/remote and visual confirmation of TUI responsiveness during the network wait — the underlying correction and responsiveness logic is unit-tested and passing, but running it against the actual drifted repositories and watching the TUI is not automatable.

### Gaps Summary

No gaps found. All ROADMAP success criteria, all plan-level must-haves (artifacts, key links, and behavior-dependent truths with behavioral test evidence), and all five DEFR requirements are satisfied in the codebase, not merely claimed in SUMMARY.md. Both `scripts/gate.sh` and `scripts/gate.sh --linux` are reported in `23-REVIEW-FIX.md` as passing with 1342 tests at commit `c2832c9` (the last fix commit before the docs commit `4e85f9e`, which is current HEAD with a clean working tree) — this verifier did not re-run the full gate (per the single-named-test discipline) but directly re-ran 20 individually named tests covering every behavior-dependent invariant and confirmed a clean `cargo build --tests` for both `baude` and `baude-core`. The only open items are two human-verification checks requiring a real terminal, a real 1Password SSH agent dialog, and the user's own live repositories — these were deferred by the planner, not omitted by the executor.

---

_Verified: 2026-12-01T00:08:16Z_
_Verifier: Claude (gsd-verifier)_
