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
- **Before `/gsd-verify-work`:** `scripts/gate.sh` and `scripts/gate.sh --linux` both green (plan 23-07 Task 2).
- **Max feedback latency:** 60 seconds for the per-task command.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 23-01-01 | 01 | 1 | DEFR-02, DEFR-01 | T-23-01, T-23-04 | a proposal writes nothing; apply records only after verification; only the exact `HEAD` symref line is accepted | unit + real-git integration | `cargo nextest run -p baude-core -E 'test(online_resolve_records_the_remote_answer) \| test(parse_symref_head)'` | ❌ W0 (created by the task's RED step) | ⬜ pending |
| 23-01-02 | 01 | 1 | DEFR-05, DEFR-02 | T-23-01, T-23-13 | correction, unfetched refusal or keep, first deciding remote ends the loop; stderr never in summaries | real-git integration | `cargo nextest run -p baude-core -E 'test(online_resolve) \| test(default_branch_summary)'` | ❌ W0 | ⬜ pending |
| 23-01-03 | 01 | 1 | DEFR-02 | T-23-02, T-23-03, T-23-25, T-23-26, T-23-27 | inherited GIT_DIR overrides stripped; no self-targeting HEAD; stale proposals refused; unconfigured names never queried | real-git integration + child test process | `cargo nextest run -p baude-core -E 'test(online_resolve) \| test(exact_tracking_ref) \| test(remote_branch_name) \| test(apply_refuses) \| test(default_branch::)'` | ❌ W0 | ⬜ pending |
| 23-02-01 | 02 | 2 | DEFR-03 | T-23-14 | offline fallback writes nothing | real-git integration | `cargo nextest run -p baude-core -E 'test(falls_back_to_main)'` | ❌ W0 | ⬜ pending |
| 23-02-02 | 02 | 2 | DEFR-04, DEFR-01, DEFR-03 | T-23-15, T-23-16 | checkout branches never become the default; stale HEADs fail closed; tracking-ref-only activation refused until reopen | real-git integration (rewrites of the #73 tests) | `cargo nextest run -p baude-core -E 'test(default_branch::)' && cargo nextest run --workspace` | ✅ existing tests rewritten, ❌ W0 new ones | ⬜ pending |
| 23-02-03 | 02 | 2 | DEFR-01, DEFR-03 | T-23-28 | two-remote precedence follows one table, online and offline | real-git table-driven | `cargo nextest run -p baude-core -E 'test(default_branch_precedence_follows_the_contract_table)'` | ❌ W0 | ⬜ pending |
| 23-03-01 | 03 | 3 | DEFR-02, DEFR-03 | T-23-05, T-23-29, T-23-30 | one bound; group signalled while the leader is unreaped, then reaped; no reader threads | integration with ssh command double | `cargo nextest run -p baude-core -E 'test(remote_query_times_out_and_falls_back)'` | ❌ W0 (ssh double in testing.rs) | ⬜ pending |
| 23-03-02 | 03 | 3 | DEFR-02 | T-23-06, T-23-07 | no tty even when launched from a real PTY, no prompts, user's ssh untouched | integration with ssh command double + PTY child | `cargo nextest run -p baude-core -E 'test(remote_query)'` | ❌ W0 | ⬜ pending |
| 23-03-03 | 03 | 3 | DEFR-02, DEFR-03 | T-23-17, T-23-29, T-23-30 | cancellation, in-group and escaped stderr holders, late answers, signal-before-reap order | integration + pure units + Linux gate | `cargo nextest run -p baude-core -E 'test(remote_query) \| test(query_cleanup) \| test(bounded_append)'` then `scripts/gate.sh --linux` | ❌ W0 | ⬜ pending |
| 23-04-01 | 04 | 4 | DEFR-02 | T-23-09, T-23-31 | the worker only proposes; the UI thread revalidates, applies and derives from the applied default | app-level, real pushed fixture | `cargo nextest run -p baude -E 'test(online_add_records_the_remote_default) \| test(launch_dir_and_clone_completion_routes_lift_suppression) \| test(admission_fixture_records_no_remote_head)'` | ❌ W0 (drain helper) | ⬜ pending |
| 23-04-02 | 04 | 4 | DEFR-02, DEFR-03 | T-23-08, T-23-10, T-23-19, T-23-32, T-23-33 | resolving line, no startup network, one query per repository, quit saves nothing and reaps, stale completion records nothing | app-level + ui render | `cargo nextest run -p baude -E 'test(pending_add_) \| test(never_contacts_the_remote) \| test(second_open_while_resolving) \| test(quitting_mid_add) \| test(stale_add_completion)'` | ❌ W0 | ⬜ pending |
| 23-04-03 | 04 | 4 | DEFR-01, DEFR-03, DEFR-04, DEFR-05 | T-23-16, T-23-33 | refusal saved as an unavailable parent visible under folder scoping; feature checkout never the default | app-level, pushed and cloned fixtures | `cargo nextest run -p baude -E 'test(online_add) \| test(failed_add_parent)' && cargo nextest run -p baude` | ❌ W0 | ⬜ pending |
| 23-05-01 | 05 | 4 | DEFR-02, DEFR-05 | T-23-11, T-23-21, T-23-34 | network stage outside the lock and any reservation; commit under a reservation after an identity recheck | daemon API, real pushed fixture | `cargo nextest run -p bauded -E 'test(refresh_default_records_the_remote_answer)'` | ❌ W0 | ⬜ pending |
| 23-05-02 | 05 | 4 | DEFR-05 | T-23-20 | fixed public error bodies; no stderr in any body | daemon API + ssh double | `cargo nextest run -p bauded -E 'test(refresh_default) \| test(public_refresh_refusal)'` | ❌ W0 | ⬜ pending |
| 23-05-03 | 05 | 4 | DEFR-05 | T-23-11, T-23-34, T-23-35 | other requests and removal never wait on the remote; duplicates and excess refreshes refused up front | daemon API + ssh double, ssh-start signal | `cargo nextest run -p bauded -E 'test(refresh_default)' && cargo nextest run -p bauded` | ❌ W0 | ⬜ pending |
| 23-06-01 | 06 | 5 | DEFR-05 | T-23-24, T-23-36, T-23-38 | refresh never moves the default row; health only from reconcile_primary | app-level, cloned fixture | `cargo nextest run -p baude -E 'test(refresh_default_corrects) \| test(sidebar_action_d_yields_remove_project)'` | ❌ W0 | ⬜ pending |
| 23-06-02 | 06 | 5 | DEFR-05 | T-23-22, T-23-23, T-23-38 | persistence rechecked at completion; rollback on failed save; D during a refresh stays removed | keymap unit + app-level + ui | `cargo nextest run -p baude -E 'test(refresh_default) \| test(sidebar_r_on_a_repository_parent) \| test(hierarchy_action_matrix) \| test(repository_row_shows_resolving)'` | ❌ W0, ✅ matrix test updated | ⬜ pending |
| 23-06-03 | 06 | 5 | DEFR-05, DEFR-04 | T-23-36, T-23-37 | missing primary stays unavailable; failed-add repair without lifting suppression; removed primary stays removed | app-level, cloned fixtures | `cargo nextest run -p baude -E 'test(refresh_default) \| test(online_add)' && cargo nextest run -p baude` | ❌ W0 | ⬜ pending |
| 23-07-01 | 07 | 6 | DEFR-05 | T-23-39 | r refresh named in hints, help and README | ui unit | `cargo nextest run -p baude -E 'test(status_hint) \| test(help_modal)'` | ✅ hint test updated, ❌ W0 help test | ⬜ pending |
| 23-07-02 | 07 | 6 | DEFR-01 to DEFR-05 | all | full gate on macOS and Linux | gate | `scripts/gate.sh` then `scripts/gate.sh --linux` | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

Tests are written RED inside each task (`workflow.tdd_mode: true`), so each scaffold below is created by the first task that needs it rather than by a separate wave:

- [ ] `GitFixture::pushed(name, branch)` and `ask_and_apply(snapshot, bound)` in `baude-core/src/git.rs` tests: real bare origin through `crate::testing::pushed_repo` (plan 23-01 Task 1)
- [ ] `mod remote_head_parse` pure parser tests (plan 23-01 Task 1)
- [ ] child test process with inherited GIT_DIR overrides pointing at a decoy (plan 23-01 Task 3)
- [ ] `baude_core::testing::{SshBehavior, SshDouble, ssh_double, use_ssh_double, process_is_gone}` behind `test-support`, with Hang, Answer, AnswerAfter, in-group and escaped stderr holders and FailWithStderr (plan 23-03 Task 1)
- [ ] PTY child test process through `portable_pty` (plan 23-03 Task 2)
- [ ] `drain_default_resolutions(&mut App)` in `baude/src/app.rs` (plan 23-04 Task 1)
- [ ] `Manager::set_remote_query_bound_for_test` and `Manager::set_default_refresh_capacity_for_test` in `bauded/src/manager.rs` (plan 23-05 Task 1)

Fixture rule for every wave: a fixture that fetches and needs `refs/remotes/origin/HEAD` left as it was passes `-c remote.origin.followRemoteHEAD=never`. git 2.48 and later create that ref on a plain fetch when it is missing (verified on git 2.54.0 on 2026-11-30); git 2.39 in the Linux gate does not.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| A real 1Password SSH agent approval left unanswered during `n` | DEFR-02, DEFR-03 | the agent's GUI dialog cannot be driven by the suite; the ssh double models only its effect (a connection that never answers) | plan 23-04 Task 2 `<human-check>`: a resolving… line appears, j and k keep working, about 8 s later the repository resolves through origin/main, no prompt over the TUI; quitting with an add pending exits within about a second |
| `r` on a live repository whose recorded HEAD is stale (nexia-fulfillment) | DEFR-05 | live remote and live state; Phase 26 owns full live-state validation | plan 23-07 Task 2 `<human-check>`: the message reports the correction, or names `git fetch origin` when the new branch is not fetched, and the default row does not move |

The former manual `no-tty` check is now automated: plan 23-03 Task 2 `remote_query_launched_from_a_controlling_pty_never_reaches_it` runs the query from a child whose controlling terminal is a real PTY and asserts that precondition first.

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references (no `MISSING` sentinel is used; every scaffold is created RED by its first consumer)
- [x] No watch-mode flags
- [x] Feedback latency < 60s for per-task commands
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
