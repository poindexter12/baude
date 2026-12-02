---
phase: 23-remote-authoritative-default-branch
verified: 2026-12-02T15:05:14Z
status: passed
score: 5/5 ROADMAP success criteria verified; 17/17 artifacts and 18/18 key links pass mechanical verification at f64393f; 21 targeted behavioral tests passed (16 carried from the 2026-12-01 run on unchanged production code, 5 re-run at f64393f); 2/2 human checks passed in UAT
covered_files: [".planning/phases/23-remote-authoritative-default-branch/23-01-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-01-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-02-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-02-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-03-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-03-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-04-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-04-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-05-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-05-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-06-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-06-SUMMARY.md", ".planning/phases/23-remote-authoritative-default-branch/23-07-PLAN.md", ".planning/phases/23-remote-authoritative-default-branch/23-07-SUMMARY.md", "README.md", "baude-core/src/git.rs", "baude-core/src/testing.rs", "baude/src/app.rs", "baude/src/hierarchy.rs", "baude/src/ui.rs", "bauded/src/api.rs", "bauded/src/manager.rs"]
covered_digest: "v4:sha256:59d4fc9f921e72cc6b0632c850daef4c4d965c6407ff20544f3d87a36db45cd2"
behavior_unverified: 0
overrides_applied: 0
re_verification:
  previous_status: passed
  previous_score: 5/5 ROADMAP success criteria verified
  reason: "Prior report went stale because baude-core/src/git.rs changed in f64393f (PR #153); the change is test-only"
  gaps_closed: []
  gaps_remaining: []
  regressions: []
human_verification_resolved:
  - test: "1Password SSH agent approval during an add (press n, ignore the approval dialog)"
    result: passed
    source: 23-UAT.md test 1, 2026-12-01
  - test: "r refresh on a real repository with a stale recorded origin/HEAD (nexia-fulfillment)"
    result: passed
    source: 23-UAT.md test 2, 2026-12-01
---

# Phase 23: Remote-Authoritative Default Branch Verification Report

**Phase Goal:** baude takes a repository's default branch from its remote, in a fixed order, refuses when none resolves, and never adopts the branch a checkout or worktree is on. Remotes are consulted one at a time, the main branch's upstream remote before `origin`, and the first remote with evidence decides: when the repository is added or refreshed, that remote's own answer (`git ls-remote --symref <remote> HEAD`), else its recorded, commit-verified `refs/remotes/<remote>/HEAD`; offline, the recorded HEAD alone. Only when no remote has such evidence does baude fall back to `<remote>/main`, then `<remote>/master`, remote by remote.

**Verified:** 2026-12-02T15:05:14Z at f64393f
**Status:** passed
**Re-verification:** Yes. The prior report (2026-12-01T00:08:16Z, status passed, no gaps) went stale only because `baude-core/src/git.rs` changed after it ran.

## What changed since the prior verification

`git diff 4e85f9e f64393f -- README.md baude-core baude/src bauded/src` (4e85f9e was HEAD at the prior verification) touches only `baude-core/Cargo.toml` (release version bump) and `baude-core/src/git.rs`. `git diff e02ba91 f64393f -- baude-core/src/git.rs` shows both hunks inside `mod tests` (lines 8327 onward):

1. A new test constant `LOADED_HOST_BOUND: Duration = Duration::from_secs(30)` next to the existing `END_TO_END_BOUND` (1.5 s, unchanged and still used by the timeout tests).
2. `remote_query_runs_without_a_terminal_or_prompts` now builds its ssh double with `SshBehavior::Answer { upload_pack_repo: origin }` instead of `SshBehavior::Hang`, passes `RemoteQuery::within(LOADED_HOST_BOUND)`, and rewords one assertion message.

No production code changed. The test still asserts the same non-interactive environment, `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS=`, `SSH_ASKPASS_REQUIRE=never` and `GCM_INTERACTIVE=never`, and still asserts `recorded_lines(&double.tty_file) == ["no-tty"]`. The `Answer` double gives the same evidence as `Hang`: in `baude-core/src/testing.rs:1382-1390` the double script records env and tty before it runs its behavior-specific action, so the switches and the tty probe are captured on both paths. With an answering remote the test ends when ssh finishes, so the longer bound is never waited out on a healthy host. This makes the test more robust and does not weaken what it checks.

## Goal Achievement

### Observable Truths (ROADMAP Success Criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | Adding a repository whose recorded `refs/remotes/<remote>/HEAD` points at a real commit puts its default row on that branch, whatever branch the main checkout or any worktree is on, unless the remote names a different default | ✓ VERIFIED | Production precedence code unchanged since the prior verification. `git::tests::default_branch::pushed_repo_tracking_a_feature_branch_is_never_adopted` re-run at f64393f and passed |
| 2 | Adding a repository with no recorded remote HEAD asks the remote with `git ls-remote --symref <remote> HEAD`, never shows a credential/host-key prompt, gives up within a fixed time bound, and on a verified answer records `refs/remotes/<remote>/HEAD` | ✓ VERIFIED | `remote_query_runs_without_a_terminal_or_prompts` (the changed test) re-run at f64393f and passed. It asserts the four non-interactive switches and no tty. `remote_query_times_out_and_falls_back_within_the_bound` and `remote_query_cancel_ends_the_query_and_reaps_it` also re-run and passed. The real 1Password dialog case passed in UAT test 1 |
| 3 | When the remote cannot be reached in time, a verified recorded remote HEAD is kept; with none recorded, the fallback is `<remote>/main` then `<remote>/master`; with neither, the add is refused naming `git remote set-head <remote> -a` | ✓ VERIFIED | Production code unchanged. Precedence-table test `default_branch_precedence_follows_the_contract_table` passed in the prior run, and the full gate passed on macOS and Linux at f64393f (reported by the orchestrator) |
| 4 | A repository with no remote HEAD whose main checkout tracks a feature branch is never given that feature branch as its default (the #73 adoption rule is gone) | ✓ VERIFIED | `adopt_tracked_remote_head` has zero occurrences in `baude-core/src/git.rs`, `baude/src/app.rs`, `bauded/src/api.rs`. Non-adoption test re-run and passed |
| 5 | A recorded remote HEAD that disagrees with the remote's own default is corrected when the repository is added or refreshed | ✓ VERIFIED | `online_resolve_corrects_a_recorded_head_the_remote_disagrees_with` re-run at f64393f and passed. The live `r` refresh on nexia-fulfillment passed in UAT test 2 |

**Score:** 5/5 truths verified (0 present, behavior-unverified)

### Plan-Level Must-Haves

| Plan | Artifacts (`verify.artifacts`) | Key links (`verify.key-links`) |
|------|------|------|
| 23-01 | 1/1, exit 0 | 3/3, exit 0 |
| 23-02 | 1/1, exit 0 | 2/2, exit 0 |
| 23-03 | 2/2, exit 0 | 2/2, exit 0 |
| 23-04 | 3/3, exit 0 | 4/4, exit 0 |
| 23-05 | 3/3, exit 0 | 2/2, exit 0 |
| 23-06 | 3/3, exit 0 | 3/3, exit 0 |
| 23-07 | 2/2, exit 0 | 2/2, exit 0 |
| **Total** | **17/17** | **18/18** |

Re-run at f64393f. The results match the prior verification.

### Required Artifacts

| Artifact | Expected | Status | Details |
|---|---|---|---|
| `baude-core/src/git.rs` | propose/apply default branch proposal, scoped_git, NameFallback, NoCandidate, remote query with cancellation and deadline, transport deny | ✓ VERIFIED | Only the test module changed in f64393f |
| `baude-core/src/testing.rs` | ssh command double (hang, answer, late, stderr flood, escaped-group holder) | ✓ VERIFIED | Unchanged. `Answer` records env and tty before answering |
| `baude/src/app.rs` | pending default resolution, spawn/poll/cancel, complete_add, complete_refresh, `r` refresh | ✓ VERIFIED | Unchanged |
| `baude/src/ui.rs` | `resolving…` lines, `r refresh` hint | ✓ VERIFIED | Unchanged |
| `baude/src/hierarchy.rs` | `repository_parent`, `LocalRowId::Repository` scoping | ✓ VERIFIED | Unchanged |
| `bauded/src/api.rs` | `POST /repositories/{key}/refresh-default` | ✓ VERIFIED | Unchanged |
| `bauded/src/manager.rs` | DefaultRefreshTarget, DefaultRefreshSlots, concurrency cap | ✓ VERIFIED | Unchanged |
| `README.md` | `## Default branch` section, `r` key row, endpoint row | ✓ VERIFIED | Unchanged |

### Key Link Verification

All 18 key links verified (table above). Representative chain unchanged: `app.rs::spawn_default_resolution` → `git.rs::propose_remote_default_branch` (worker thread) → `app.rs::complete_add` / `complete_refresh` → `git::apply_default_branch_proposal` (UI thread, after identity recheck).

### Data-Flow Trace (Level 4)

Not applicable as a separate check. The values involved are git refs read from real repositories and real `git ls-remote` output. The fixture tests above exercise them end to end against real git repositories and an ssh double running the real `git-upload-pack`.

### Behavioral Spot-Checks

Re-run at f64393f, one named test per run, never the full suite:

| Behavior | Command | Result | Status |
|---|---|---|---|
| Query is non-interactive and has no tty (changed test) | `cargo test -p baude-core --lib git::tests::remote_query::remote_query_runs_without_a_terminal_or_prompts -- --exact` | 1 passed, 1.10 s | ✓ PASS |
| #73 non-adoption | `cargo test -p baude-core --lib -- --exact git::tests::default_branch::pushed_repo_tracking_a_feature_branch_is_never_adopted …` | ok | ✓ PASS |
| DEFR-05 correction | `… git::tests::default_branch::online_resolve_corrects_a_recorded_head_the_remote_disagrees_with` | ok | ✓ PASS |
| Silent remote times out within the bound and falls back | `… git::tests::remote_query::remote_query_times_out_and_falls_back_within_the_bound` | ok | ✓ PASS |
| Cancel ends the query and reaps it | `… git::tests::remote_query::remote_query_cancel_ends_the_query_and_reaps_it` | ok | ✓ PASS |

The batch of four ran in 13.47 s, exit 0. The other 16 behavioral tests from the 2026-12-01 report cover production code that has not changed since (WR-01 apply-refusal paths, stderr-flood deadline and cancel, transport deny, daemon refresh 404/409/503, removal race, lock not held during the query, quit reaping, TOCTOU identity, `resolving…` row, precedence table), so their results still hold. The orchestrator also reports the full gate (`scripts/gate.sh` and `--linux`) passing at f64393f and CI passing on PR #153. This verifier did not re-run the full gate.

### Probe Execution

Not applicable. The phase has no `scripts/*/tests/probe-*.sh` probes. Verification uses named cargo tests.

### Requirements Coverage

| Requirement | Source Plan(s) | Description | Status | Evidence |
|---|---|---|---|---|
| DEFR-01 | 23-01, 23-02, 23-04 (+1) | A recorded, commit-verified `refs/remotes/<remote>/HEAD` is the default | ✓ SATISFIED | Truth 1, precedence table |
| DEFR-02 | 6 plans | A missing HEAD triggers a bounded, non-interactive `ls-remote --symref`, and a verified answer is recorded | ✓ SATISFIED | Truth 2, changed test re-run and passing |
| DEFR-03 | 4 plans | An unreachable remote falls back to `<remote>/main` then `<remote>/master` | ✓ SATISFIED | Truth 3 |
| DEFR-04 | 4 plans | Otherwise the add is refused naming `git remote set-head <remote> -a`, and #73 is removed | ✓ SATISFIED | Truth 4 |
| DEFR-05 | 5 plans | A stale recorded HEAD is corrected on add or refresh | ✓ SATISFIED | Truth 5, UAT test 2 |

Every DEFR-01..05 ID appears in at least one plan's `requirements:` frontmatter (4, 6, 4, 4 and 5 plans respectively). REQUIREMENTS.md maps exactly these five IDs to Phase 23, all marked Complete. No orphaned requirements.

### Supporting Phase Artifacts

- `23-UAT.md`: status complete, 2/2 passed, 0 issues (2026-12-01T21:08:34Z).
- `23-SECURITY.md`: status verified, `threats_open: 0`, audit trail 59/59 closed (gsd-security-auditor at b0d65d9; production code identical at f64393f).
- `23-VALIDATION.md`: status validated, `nyquist_compliant: true`, `wave_0_complete: true`.
- `23-REVIEW-FIX.md`: the WR-01, IN-07 and IN-09 fixes were confirmed in code by the prior verification. That code is unchanged. WR-02 and the info items are recorded as out of scope, not silently dropped.

### Anti-Patterns Found

None. The f64393f diff adds no `TBD`, `FIXME` or `XXX` (zero hits in `baude-core/src/git.rs`). The change only lengthens one test bound and swaps one double's behavior. Every assertion stays as strict as before.

### Human Verification

Both items harvested from the `<human-check>` blocks in 23-04-PLAN.md and 23-07-PLAN.md were run in UAT on 2026-12-01 and **passed** (23-UAT.md):

1. **1Password SSH agent approval during an add.** Passed. A `resolving…` line appeared, the TUI stayed responsive, the add resolved through `origin/main` with no prompt over the TUI, and quit exited promptly.
2. **`r` refresh on a real stale recorded HEAD (nexia-fulfillment).** Passed. The row showed `resolving…`, the TUI kept responding, the correction was reported, no prompt appeared, and the default row did not move.

No outstanding human-verification items.

### Gaps Summary

No gaps. The only change since the last verification is a test-only hardening in `baude-core/src/git.rs`. It keeps every non-interactive and no-tty assertion and now passes on its own. Production code, artifacts, key links and requirements are all unchanged and re-checked. Both human checks passed in UAT. The phase goal is achieved.

---

_Verified: 2026-12-02T15:05:14Z_
_Verifier: Claude (gsd-verifier)_
