---
phase: "23"
slug: "remote-authoritative-default-branch"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: validated
nyquist_compliant: true
wave_0_complete: true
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
| 23-01-01 | 01 | 1 | DEFR-02, DEFR-01 | T-23-01, T-23-04 | a proposal writes nothing; apply records only after verification; only the exact `HEAD` symref line is accepted | unit + real-git integration | `cargo nextest run -p baude-core -E 'test(online_resolve_records_the_remote_answer) \| test(parse_symref_head)'` | ✅ | ✅ green |
| 23-01-02 | 01 | 1 | DEFR-05, DEFR-02 | T-23-01, T-23-13, T-23-41 | correction, unfetched refusal or keep (also for an exact tracking ref that is not a commit), first deciding remote ends the loop; stderr never in summaries | real-git integration | `cargo nextest run -p baude-core -E 'test(online_resolve) \| test(default_branch_summary)'` | ✅ | ✅ green |
| 23-01-03 | 01 | 1 | DEFR-02 | T-23-02, T-23-03, T-23-25, T-23-26, T-23-27, T-23-40, T-23-51, T-23-52 | inherited GIT_DIR overrides stripped; no self-targeting HEAD; stale proposals refused on the immediate ref state (absent, direct, first-link symbolic), on the relied-on resolved target and on repository identity (device and inode), written through an expected-old-value transaction on git 2.46+; a direct remote HEAD never written over on any git version; unconfigured names never queried | real-git integration + child test process + cfg(test) read seam | `cargo nextest run -p baude-core -E 'test(online_resolve) \| test(exact_tracking_ref) \| test(remote_branch_name) \| test(apply_refuses) \| test(observe_head) \| test(symref_transaction) \| test(parse_git_version) \| test(record_remote_head_never_writes) \| test(proposal_ties) \| test(default_branch::)'` | ✅ | ✅ green |
| 23-02-01 | 02 | 2 | DEFR-03 | T-23-14 | offline fallback writes nothing | real-git integration | `cargo nextest run -p baude-core -E 'test(falls_back_to_main)'` | ✅ | ✅ green |
| 23-02-02 | 02 | 2 | DEFR-04, DEFR-01, DEFR-03 | T-23-15, T-23-16, T-23-42, T-23-53, T-23-54 | checkout branches never become the default; stale HEADs fail closed; the name fallback never writes over a direct remote HEAD; tracking-ref-only, unmapped and unreadable-local-branch activation shapes each refused with a hint whose command is proven to repair that shape | real-git integration (rewrites of the #73 tests) | `cargo nextest run -p baude-core -E 'test(default_branch::)' && cargo nextest run --workspace` | ✅ | ✅ green |
| 23-02-03 | 02 | 2 | DEFR-01, DEFR-03 | T-23-28 | two-remote precedence follows one ratified table, online and offline on independent fixtures, with online-then-offline convergence | real-git table-driven | `cargo nextest run -p baude-core -E 'test(default_branch_precedence_follows_the_contract_table)'` | ✅ | ✅ green |
| 23-03-01 | 03 | 3 | DEFR-02, DEFR-03 | T-23-05, T-23-29, T-23-30, T-23-43 | one bound; group signalled while the leader is unreaped, then reaped; no reader threads; one bounded read per pipe per iteration; cancel and deadline decided before an exit is accepted | integration with ssh command double + pure units | `cargo nextest run -p baude-core -E 'test(remote_query_times_out_and_falls_back) \| test(query_step_never_accepts) \| test(read_chunk_reads_at_most)'` | ✅ | ✅ green |
| 23-03-02 | 03 | 3 | DEFR-02 | T-23-06, T-23-07, T-23-44, T-23-55 | no tty even when launched from a real PTY, no prompts, user's ssh untouched; local lookups never reach a transport or lazy-fetch from a promisor, even under a `protocol.<name>.allow` rule or an inherited GIT_ALLOW_PROTOCOL | integration with ssh command double + PTY child + partial clone + allow-override child process | `cargo nextest run -p baude-core -E 'test(remote_query) \| test(lazy_fetch) \| test(denies_transport)' && cargo nextest run -p baude-core -E 'test(default_branch::)'` | ✅ | ✅ green |
| 23-03-03 | 03 | 3 | DEFR-02, DEFR-03 | T-23-17, T-23-29, T-23-30, T-23-43 | cancellation, in-group and escaped stderr holders, late answers, a stderr flood against the deadline and cancel, an exit first seen after the deadline, signal-before-reap order | integration + pure units + Linux gate | `cargo nextest run -p baude-core -E 'test(remote_query) \| test(query_cleanup) \| test(bounded_append)'` then `scripts/gate.sh --linux` | ✅ | ✅ green |
| 23-04-01 | 04 | 4 | DEFR-02 | T-23-09, T-23-31, T-23-45, T-23-46 | the worker only proposes; the UI thread checks repository identity and persistence, applies, lifts suppression and derives from the applied default and the validated snapshot | app-level, real pushed fixture | `cargo nextest run -p baude -E 'test(online_add_records_the_remote_default) \| test(launch_dir_and_clone_completion_routes_lift_suppression) \| test(admission_fixture_records_no_remote_head)'` | ✅ | ✅ green |
| 23-04-02 | 04 | 4 | DEFR-02, DEFR-03 | T-23-08, T-23-10, T-23-19, T-23-32, T-23-33, T-23-45, T-23-46, T-23-56 | resolving line, no startup network, one query per repository, quit saves nothing, keeps suppression and reaps, a byte-identical same-path copy records nothing and keeps suppression on success or failure, persistence blocked meanwhile records nothing, a completed add never steals pane focus | app-level + ui render | `cargo nextest run -p baude -E 'test(pending_add_) \| test(never_contacts_the_remote) \| test(second_open_while_resolving) \| test(quitting_mid_add) \| test(stale_add_completion) \| test(stale_failed_add_completion) \| test(add_completion_discards) \| test(add_dispatch_is_refused) \| test(add_completion_never_steals_focus) \| test(add_completion_takes_focus)'` | ✅ | ✅ green |
| 23-04-03 | 04 | 4 | DEFR-01, DEFR-03, DEFR-04, DEFR-05 | T-23-16, T-23-33 | refusal saved as an unavailable parent visible under folder scoping; feature checkout never the default | app-level, pushed and cloned fixtures | `cargo nextest run -p baude -E 'test(online_add) \| test(failed_add_parent)' && cargo nextest run -p baude` | ✅ | ✅ green |
| 23-05-01 | 05 | 4 | DEFR-02, DEFR-05 | T-23-11, T-23-21, T-23-34, T-23-47 | slot taken before any work is scheduled; network stage outside the lock and any reservation; commit under a reservation after an identity recheck | daemon API, real pushed fixture | `cargo nextest run -p bauded -E 'test(refresh_default_records_the_remote_answer)'` | ✅ | ✅ green |
| 23-05-02 | 05 | 4 | DEFR-05 | T-23-20 | fixed public error bodies; no stderr in any body | daemon API + ssh double | `cargo nextest run -p bauded -E 'test(refresh_default) \| test(public_refresh_refusal)'` | ✅ | ✅ green |
| 23-05-03 | 05 | 4 | DEFR-05 | T-23-11, T-23-34, T-23-35, T-23-47, T-23-48 | other requests and removal never wait on the remote; duplicates and excess refreshes refused before scheduling; removal outranks an unfetched answer; the concurrency tests compile, with no redirect guard in a spawned future | daemon API + ssh double, ssh-start signal, current-thread runtime | `cargo check -p bauded --tests && cargo nextest run -p bauded -E 'test(refresh_default)' && cargo nextest run -p bauded` | ✅ | ✅ green |
| 23-06-01 | 06 | 5 | DEFR-05 | T-23-24, T-23-36, T-23-38 | refresh never moves the default row; health only from reconcile_primary | app-level, cloned fixture | `cargo nextest run -p baude -E 'test(refresh_default_corrects) \| test(sidebar_action_d_yields_remove_project)'` | ✅ | ✅ green |
| 23-06-02 | 06 | 5 | DEFR-05 | T-23-22, T-23-23, T-23-38 | persistence rechecked at completion; rollback on failed save; D during a refresh stays removed | keymap unit + app-level + ui | `cargo nextest run -p baude -E 'test(refresh_default) \| test(sidebar_r_on_a_repository_parent) \| test(hierarchy_action_matrix) \| test(repository_row_shows_resolving)'` | ✅ | ✅ green |
| 23-06-03 | 06 | 5 | DEFR-05, DEFR-04 | T-23-36, T-23-37, T-23-49, T-23-57, T-23-58 | missing primary stays unavailable; failed-add repair saved Inactive under one reservation without lifting suppression, checked in the state file, opened by Enter and not launched by a restart; a failed repair save removes the worktree it created and a retry keeps ownership; external switch observed like any reconcile; r then w repair; removed primary stays removed | app-level, cloned fixtures, relaunch | `cargo nextest run -p baude -E 'test(refresh_default) \| test(online_add)' && cargo nextest run -p baude && cargo nextest run -p baude-core` | ✅ | ✅ green |
| 23-07-01 | 07 | 6 | DEFR-05 | T-23-39 | r refresh named in hints, help and README; the help modal keeps 45 rows with the r line rewritten in place, and both help tests render at 45 rows | ui unit | `cargo nextest run -p baude -E 'test(status_hint) \| test(help_modal) \| test(help_overlay)'` | ✅ | ✅ green |
| 23-07-02 | 07 | 6 | DEFR-01 to DEFR-05 | all, T-23-50 | README scoped to what resolution writes and to the ratified order; full gate on macOS and Linux | gate | `scripts/gate.sh` then `scripts/gate.sh --linux` | ✅ | ✅ green |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

Tests are written RED inside each task (`workflow.tdd_mode: true`), so each scaffold below is created by the first task that needs it rather than by a separate wave:

- [x] `GitFixture::pushed(name, branch)` and `ask_and_apply(snapshot, bound)` in `baude-core/src/git.rs` tests: real bare origin through `crate::testing::pushed_repo` (plan 23-01 Task 1)
- [x] `mod remote_head_parse` pure parser tests (plan 23-01 Task 1)
- [x] child test process with inherited GIT_DIR overrides pointing at a decoy (plan 23-01 Task 3)
- [x] `baude_core::testing::{SshBehavior, SshDouble, ssh_double, use_ssh_double, process_is_gone}` behind `test-support`, with Hang, Answer, AnswerAfter, in-group and escaped stderr holders and FailWithStderr (plan 23-03 Task 1)
- [x] PTY child test process through `portable_pty` (plan 23-03 Task 2)
- [x] `drain_default_resolutions(&mut App)` in `baude/src/app.rs` (plan 23-04 Task 1)
- [x] `Manager::set_remote_query_bound_for_test` and `Manager::set_default_refresh_capacity_for_test` in `bauded/src/manager.rs` (plan 23-05 Task 1)
- [x] `SshBehavior::FloodStderr` and the `#[cfg(test)]` `QUERY_FIRST_OBSERVE_DELAY` seam (plan 23-03 Tasks 1 and 3); blobless partial-clone fixture with a never-fetched promised commit (plan 23-03 Task 2)
- [x] `DefaultRefreshSlots::scheduled_for_test` and the `spawn_request` helper, which asserts a current-thread runtime and spawns a Send `oneshot` future with no redirect guard, relying on the test body's single fixture scope (plan 23-05 Tasks 1 and 3; Round 3 replaced the install-in-the-future design, which could not compile)
- [x] `#[cfg(test)]` `BETWEEN_HEAD_READS` seam between the proposal's recorded-HEAD and observed-HEAD reads (plan 23-01 Task 3)
- [x] child test process with an inherited `GIT_ALLOW_PROTOCOL=file`, and `object_present_without_transport` (plan 23-03 Task 2)
- [x] relaunch over a saved state file with `restore()` for the save-only repair row (plan 23-06 Task 3)
- [x] Same-path replacement fixture: rename aside, then `cp -R` back to the original path (plans 23-01 Task 3 and 23-04 Task 2)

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

**Approval:** validated 2026-12-01

---

## Validation Audit 2026-12-01

| Metric | Count |
|--------|-------|
| Gaps found | 0 |
| Resolved | 0 |
| Escalated | 0 |

Every task's automated command was run on 2026-12-01 at `b0d65d9`: all named tests exist and pass. Under a host load average above 30, `remote_query_runs_without_a_terminal_or_prompts` (23-03-02) failed on its 1.5 s bound against a hanging ssh double, because the bound also had to cover the resolve's local git commands. The test now uses the answering double with a 30 s bound, which a healthy run never waits out; it passed 5 of 5 under the same load. The two manual-only checks passed in UAT the same day.
