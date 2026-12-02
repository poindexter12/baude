---
phase: "24"
slug: "pinned-default-rows"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-02"
---

# Phase 24 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `#[test]` under cargo-nextest (CI pins 0.9.150); PWA `node --test` |
| **Config file** | none for nextest; `scripts/gate.sh`, `scripts/check-web-suites.sh` |
| **Quick run command** | `cargo nextest run -p <crate> -E '<filter>'` |
| **Full suite command** | `scripts/gate.sh` and `scripts/gate.sh --linux` |
| **Estimated runtime** | quick under 60 s once built; full gate several minutes |

---

## Sampling Rate

- **After every task commit:** Run the crate-filtered nextest command for the touched module
- **After every plan wave:** Run `scripts/gate.sh`
- **Before `/gsd-verify-work`:** Full suite must be green
- **Max feedback latency:** 60 seconds

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 24-01-01 | 01 | 1 | PIN-01, PIN-02 | T-24-04, T-24-33 | A transition commits only after validate_for_save on a clone and writes no lifecycle | integration, real clone and pushed shape | `cargo nextest run -p baude-core -E 'test(default_row::tests::tracer_)'` | ❌ W0, created in the task's RED step | ⬜ pending |
| 24-01-02 | 01 | 1 | PIN-02, PIN-04 | T-24-01, T-24-02, T-24-03, T-24-05, T-24-31, T-24-32 | Adoption never sets managed_by_baude; another workspace's, a removed, a locked or a prunable worktree is never adopted; a stale branch is never described as the default; reasons are public texts | integration | `cargo nextest run -p baude-core -E 'test(default_row::tests::holder_)'` | ❌ W0 | ⬜ pending |
| 24-01-03 | 01 | 1 | PIN-05 | T-24-04 | Idempotent apply; TUI and daemon state shapes describe the same default; one description names the only default label | integration | `cargo nextest run -p baude-core -E 'test(default_row::tests::parity_)'` | ❌ W0 | ⬜ pending |
| 24-02-01 | 02 | 2 | PIN-03 | T-24-06, T-24-34 | Demotion keeps managed_by_baude exactly; a notice needs the worktree's own HEAD to move | integration | `cargo nextest run -p baude-core -E 'test(default_row::tests::demote_)'` | ❌ W0 | ⬜ pending |
| 24-02-02 | 02 | 2 | PIN-03, PIN-04 | T-24-06, T-24-08, T-24-35 | No transition changes any ref, HEAD or worktree, and none lifts a protection | integration | `cargo nextest run -p baude-core -E 'test(default_row::tests::demote_) \| test(default_row::tests::invariant_)'` | ❌ W0 | ⬜ pending |
| 24-02-03 | 02 | 2 | PIN-01, PIN-02 | T-24-07 | No Protected beside a runtime; reconciliation never drags the default; inverted tests run on a real clone | integration | `cargo nextest run -p baude-core -E 'test(not_dragged) \| test(recorded_detached) \| test(never_protects_a_row_with_a_runtime) \| test(managed_branch_worktree_recovers_on_switch_back)'` | ✅ two tests exist and are inverted; ❌ three new | ⬜ pending |
| 24-03-01 | 03 | 3 | PIN-02, PIN-05 | T-24-36 | No checkout's HEAD decides which remote defines the default | integration, real Git | `cargo nextest run -p baude-core -E 'test(detached_main) \| test(detached_resolves) \| test(survives_main_switch) \| test(remote_authority_) \| test(default_branch_upstream_remote_wins)'` then `cargo nextest run -p baude-core --no-fail-fast` | ✅ three tests exist and are inverted; ❌ four new | ⬜ pending |
| 24-03-02 | 03 | 3 | PIN-05 | T-24-13, T-24-37 | Fingerprint runs no Git process and covers every ref, config and lock input; bounded recheck | integration plus Linux gate on git 2.39.5 | `cargo nextest run -p baude-core -E 'test(fingerprint_)'` then `scripts/gate.sh --linux` | ❌ W0 | ⬜ pending |
| 24-03-03 | 03 | 3 | PIN-02, PIN-04, PIN-05 | T-24-10, T-24-11, T-24-12 | Creation only on open; never forces; second creator adopts; compensation starts at the add boundary | integration | `cargo nextest run -p baude-core -E 'test(open_default_) \| test(ensure_default_compensates)'` | ❌ W0 | ⬜ pending |
| 24-04-01 | 04 | 4 | PIN-02 | T-24-16, T-24-38, T-24-39 | UI-thread Git work bounded to one repository per check, after the first frame; a quiet switch redraws; saves follow state difference | TUI integration plus a step_with frame test | `cargo nextest run -p baude -E 'test(default_row_tick_)'` | ❌ W0 | ⬜ pending |
| 24-04-02 | 04 | 4 | PIN-01, PIN-02 | T-24-14, T-24-39 | Admission, launch and repair create no worktree; admission saves sweep and transition together and releases its guard before opening | TUI integration | `cargo nextest run -p baude -E 'test(default_row_) \| test(admit_repository_) \| test(refresh_default_)'` | ✅ follow test exists and is inverted; ❌ new | ⬜ pending |
| 24-04-03 | 04 | 4 | PIN-03, PIN-05 | T-24-15, T-24-17, T-24-38 | Reserve before gather; notice text carries no Git output; a failing repository never starves the rest | TUI integration | `cargo nextest run -p baude -E 'test(default_row_)'` | ❌ W0 | ⬜ pending |
| 24-05-01 | 05 | 5 | PIN-02, PIN-05 | T-24-19, T-24-40 | Enter is the only creation gesture and is gated on safe persistence | TUI integration | `cargo nextest run -p baude -E 'test(pending_default_enter_)'` | ❌ W0 | ⬜ pending |
| 24-05-02 | 05 | 5 | PIN-04 | T-24-18, T-24-20, T-24-21 | D refused on a not-created row; no Main fallback | TUI integration | `cargo nextest run -p baude -E 'test(pending_default) \| test(hierarchy_action_matrix) \| test(sidebar_action_d_yields)'` | ✅ matrix tests exist; ❌ new | ⬜ pending |
| 24-05-03 | 05 | 5 | PIN-01, PIN-05 | T-24-19, T-24-40 | Both sides of a failed save keep ownership; TUI description matches a daemon-shaped description on one topology | TUI integration | `cargo nextest run -p baude -E 'test(pending_default)'` | ❌ W0 | ⬜ pending |
| 24-06-01 | 06 | 4 | PIN-02, PIN-05 | T-24-23, T-24-24 | Git runs outside the manager lock with the repository reserved; rows() stays pure | daemon API integration | `cargo nextest run -p bauded -E 'test(default_row_rows_follow)'` | ❌ W0 | ⬜ pending |
| 24-06-02 | 06 | 4 | PIN-04, PIN-05 | T-24-22, T-24-24, T-24-25, T-24-41 | Public reasons only; reservation held across gather and apply; one admission hook; one main role; GET /rows matches a TUI-shaped description | daemon API integration | `cargo nextest run -p bauded -E 'test(default_row) \| test(restart_api_follows_a_branch_switch_on_a_main_checkout)'` | ✅ restart test exists; ❌ new | ⬜ pending |
| 24-06-03 | 06 | 4 | PIN-03 | T-24-22 | Event carries only DefaultNotice::message | daemon API and SSE integration | `cargo nextest run -p bauded -E 'test(default_row)'` | ❌ W0 | ⬜ pending |
| 24-07-01 | 07 | 5 | PIN-05 | T-24-42 | The default object is the sole label authority; one default label per repository | node:test | `bash scripts/check-web-suites.sh` | ✅ suite exists; one assertion updated | ⬜ pending |
| 24-07-02 | 07 | 5 | PIN-03, PIN-04 | T-24-26, T-24-27, T-24-28, T-24-43 | Every daemon string escaped; malformed frames ignored; the reload after a frame is a fresh request | node:test plus Rust unit | `bash scripts/check-web-suites.sh` and `cargo nextest run -p baude -E 'test(remote_rows_parse_the_default_object)'` | ❌ W0 | ⬜ pending |
| 24-08-01 | 08 | 6 | PIN-01 to PIN-05 | T-24-29 | README states what D deletes and how the PWA tags rows | docs grep plus reading | `grep -c "^### Default row" README.md` | ✅ README exists | ⬜ pending |
| 24-08-02 | 08 | 6 | PIN-05 | T-24-30, T-24-44 | No release or merge before Phase 25; the SUMMARY claims only what the run proves | cross-crate run, full gates, recorded human check | `cargo nextest run --workspace -E 'test(parity_) \| test(default_row) \| test(pending_default) \| test(demote_) \| test(invariant_) \| test(open_default_) \| test(ensure_default_compensates) \| test(fingerprint_) \| test(detached_main) \| test(remote_authority_)'`, `scripts/gate.sh`, `scripts/gate.sh --linux` | ✅ scripts exist | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `baude-core/src/testing.rs`: `default_row_clone`, `default_row_pushed`, `managed_worktree_dir`, `worktree_porcelain`, `branch_heads`, which give a real clone and the pushed shape with real `git switch` in the main checkout and in linked worktrees (plan 24-01 Task 1)
- [ ] `baude-core/src/default_row.rs` `mod tests` (plan 24-01 Task 1); every later task adds its own tests in its RED step, since `workflow.tdd_mode` is on
- No framework install: cargo-nextest and node are present (RESEARCH "Environment Availability").

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| A switch is noticed with no key press in a real terminal; the TUI, the daemon and the phone show the same default for one clone admitted to both clients; a TUI-made default worktree gives the TUI message and a daemon-made one gives the phone toast, each with no notice on the other surface | PIN-02, PIN-03, PIN-05 | Needs a live TUI, a running daemon and a paired phone. baude and bauded are binary-only crates, so no single automated test can drive both; the automated tests compare each against the other's state shape on one topology | Plan 24-08 Task 2 human-check, steps 1 to 6 |

Everything else in the phase has automated verification.

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references
- [x] No watch-mode flags
- [ ] Feedback latency < 60s: the core filters are under it once built; some baude TUI filters ran over 60 s under host load in Phase 23, so validate-phase should measure them
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** {pending / approved YYYY-MM-DD}
