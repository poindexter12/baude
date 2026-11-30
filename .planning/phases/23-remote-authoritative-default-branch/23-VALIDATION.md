---
phase: "23"
slug: "remote-authoritative-default-branch"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: draft
nyquist_compliant: true
wave_0_complete: false
created: "2026-11-30"
---

# Phase 23 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `#[test]` and `#[tokio::test]` under cargo-nextest (CI pins 0.9.150, local 0.9.152); doctests through `cargo test --doc` inside the gate |
| **Config file** | none for nextest; `scripts/gate.sh` drives the suite (four tests at a time, `GATE_TEST_THREADS`) |
| **Quick run command** | `cargo nextest run -p <crate> -E '<filter>'`, the filter named in each task's `<automated>` |
| **Full suite command** | `scripts/gate.sh`, and `scripts/gate.sh --linux` (required: this phase adds setsid and a negative-pgid kill) |
| **Estimated runtime** | quick: under 60 s once the crate is built; timeout tests bound themselves at 0.5 to 2 s each; full gate: several minutes |

---

## Sampling Rate

- **After every task commit:** run that task's `<automated>` command (crate-scoped nextest filter).
- **After every plan wave:** `cargo nextest run --workspace`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`.
- **Before `/gsd-verify-work`:** `scripts/gate.sh` and `scripts/gate.sh --linux` both green (plan 23-06 Task 3).
- **Max feedback latency:** 60 seconds for the per-task command.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 23-01-01 | 01 | 1 | DEFR-02, DEFR-01 | T-23-01, T-23-04 | only the exact `HEAD` symref line is accepted; the HEAD is written only after the target verifies | unit + real-git integration | `cargo nextest run -p baude-core -E 'test(online_resolve_records_the_remote_answer) \| test(parse_symref_head)'` | ❌ W0 (created by the task's RED step) | ⬜ pending |
| 23-01-02 | 01 | 1 | DEFR-05, DEFR-02 | T-23-01, T-23-02, T-23-03, T-23-13 | unconfigured names never queried; network ref names validated; stderr never in summaries | real-git integration | `cargo nextest run -p baude-core -E 'test(online_resolve) \| test(remote_branch_name) \| test(default_branch_summary)'` | ❌ W0 | ⬜ pending |
| 23-02-01 | 02 | 2 | DEFR-03 | T-23-14 | offline fallback writes nothing | real-git integration | `cargo nextest run -p baude-core -E 'test(falls_back_to_main)'` | ❌ W0 | ⬜ pending |
| 23-02-02 | 02 | 2 | DEFR-04, DEFR-01, DEFR-03 | T-23-15, T-23-16 | checkout branches never become the default; stale HEADs fail closed | real-git integration (rewrites of the #73 tests) | `cargo nextest run -p baude-core -E 'test(default_branch::)' && cargo nextest run --workspace` | ✅ existing tests rewritten, ❌ W0 new ones | ⬜ pending |
| 23-03-01 | 03 | 3 | DEFR-02, DEFR-03 | T-23-05, T-23-17 | one bound, whole group killed and reaped | integration with ssh command double | `cargo nextest run -p baude-core -E 'test(remote_query_times_out_and_falls_back)'` | ❌ W0 (ssh double in testing.rs) | ⬜ pending |
| 23-03-02 | 03 | 3 | DEFR-02 | T-23-06, T-23-07 | no tty, no prompts, user's ssh untouched | integration with ssh command double + Linux gate | `cargo nextest run -p baude-core -E 'test(remote_query)'` then `scripts/gate.sh --linux` | ❌ W0 | ⬜ pending |
| 23-04-01 | 04 | 4 | DEFR-02 | T-23-09 | add never blocks the UI thread | app-level, real pushed fixture | `cargo nextest run -p baude -E 'test(online_add_records_the_remote_default) \| test(launch_dir_and_clone_completion_routes_lift_suppression) \| test(admission_fixture_records_no_remote_head)'` | ❌ W0 (drain helper) | ⬜ pending |
| 23-04-02 | 04 | 4 | DEFR-02, DEFR-03 | T-23-09, T-23-10, T-23-19 | resolving row, no startup network, one query per repository | app-level + ui render | `cargo nextest run -p baude -E 'test(online_add_shows_resolving) \| test(never_contacts_the_remote) \| test(second_open_while_resolving) \| test(late_answer_for_a_removed_repository) \| test(repository_row_shows_resolving)'` | ❌ W0 | ⬜ pending |
| 23-04-03 | 04 | 4 | DEFR-01, DEFR-03, DEFR-04, DEFR-05 | T-23-16 | refusal names `git remote set-head origin -a`; feature checkout never the default | app-level, pushed and cloned fixtures | `cargo nextest run -p baude -E 'test(online_add)' && cargo nextest run -p baude` | ❌ W0 | ⬜ pending |
| 23-05-01 | 05 | 4 | DEFR-02, DEFR-05 | T-23-11, T-23-21 | lock released before git; path from state, not request | daemon API, real pushed fixture | `cargo nextest run -p bauded -E 'test(refresh_default_records_the_remote_answer)'` | ❌ W0 | ⬜ pending |
| 23-05-02 | 05 | 4 | DEFR-05 | T-23-11, T-23-20 | other requests served while the remote is silent; no stderr in bodies | daemon API + ssh double | `cargo nextest run -p bauded -E 'test(refresh_default)' && cargo nextest run -p bauded` | ❌ W0 | ⬜ pending |
| 23-06-01 | 06 | 5 | DEFR-05 | T-23-24 | refresh never moves the default row | app-level, cloned fixture | `cargo nextest run -p baude -E 'test(refresh_default_corrects) \| test(sidebar_action_d_yields_remove_project)'` | ❌ W0 | ⬜ pending |
| 23-06-02 | 06 | 5 | DEFR-05, DEFR-04 | T-23-22, T-23-23 | refresh gated on persistence; one query per repository | keymap unit + app-level + ui | `cargo nextest run -p baude -E 'test(refresh_default) \| test(sidebar_r_on_a_repository_parent) \| test(hierarchy_action_matrix) \| test(status_hint) \| test(online_add)'` | ❌ W0, ✅ matrix and hint tests updated | ⬜ pending |
| 23-06-03 | 06 | 5 | DEFR-01 to DEFR-05 | all | full gate on macOS and Linux | gate | `scripts/gate.sh` then `scripts/gate.sh --linux` | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

Tests are written RED inside each task (`workflow.tdd_mode: true`), so each scaffold below is created by the first task that needs it rather than by a separate wave:

- [ ] `GitFixture::pushed(name, branch)` in `baude-core/src/git.rs` tests: real bare origin through `crate::testing::pushed_repo` (plan 23-01 Task 1)
- [ ] `mod remote_head_parse` pure parser tests (plan 23-01 Task 1)
- [ ] `baude_core::testing::{SshBehavior, SshDouble, ssh_double, use_ssh_double, process_is_gone}` behind `test-support` (plan 23-03 Task 1)
- [ ] `drain_default_resolutions(&mut App)` and `hold_default_resolution_for_test` in `baude/src/app.rs` (plan 23-04 Tasks 1 and 2)
- [ ] `Manager::set_remote_query_bound_for_test` in `bauded/src/manager.rs` (plan 23-05 Task 1)

Fixture rule for every wave: a fixture that fetches and needs `refs/remotes/origin/HEAD` left as it was passes `-c remote.origin.followRemoteHEAD=never`. git 2.48 and later create that ref on a plain fetch when it is missing (verified on git 2.54.0 on 2026-11-30); git 2.39 in the Linux gate does not.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| A real 1Password SSH agent approval left unanswered during `n` | DEFR-02, DEFR-03 | the agent's GUI dialog cannot be driven by the suite; the ssh double models only its effect (a connection that never answers) | plan 23-04 Task 2 `<human-check>`: the row shows resolving…, j and k keep working, about 8 s later the row resolves through origin/main, no prompt over the TUI |
| `r` on a live repository whose recorded HEAD is stale (nexia-fulfillment) | DEFR-05 | live remote and live state; Phase 26 owns full live-state validation | plan 23-06 Task 3 `<human-check>`: the message reports the correction, or names `git fetch origin` when the new branch is not fetched |
| `no-tty` in the ssh double's tty file | DEFR-02 | discriminating only when the suite runs from a terminal; in CI there may be no controlling tty at all | run `cargo nextest run -p baude-core -E 'test(remote_query_runs_without_a_terminal_or_prompts)'` from an interactive terminal once |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references (no `MISSING` sentinel is used; every scaffold is created RED by its first consumer)
- [x] No watch-mode flags
- [x] Feedback latency < 60s for per-task commands
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
