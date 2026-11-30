---
phase: 23-remote-authoritative-default-branch
plan: "07"
subsystem: ui
status: complete
tags: [tui, status-hint, help-modal, readme, default-branch, docs, gate]

requires:
  - phase: 23-05
    provides: "POST /repositories/{key}/refresh-default, the README endpoint row and the offline daemon first-add note, MAX_CONCURRENT_DEFAULT_REFRESHES = 4"
  - phase: 23-06
    provides: "ActionView::repository_parent, SidebarAction::RefreshDefault, the refusal suffix `fix it, then press r on the repository row`, the resolving row"
  - phase: 23-02
    provides: "DefaultLocalRefMissing and DefaultLocalRefUnverifiable hints naming git branch --track and git branch -f --track"
  - phase: 23-03
    provides: "REMOTE_QUERY_BOUND of 8 s and its bound statement"
provides:
  - "Status hint names r refresh on every repository parent at both widths, ahead of any retry capability"
  - "Help modal r line rewritten in place: `restart/retry; repo: refresh default branch`, modal still 45 rows"
  - "README Keys r row covering repository parents"
  - "README ## Default branch section: order and source, offline mode, online mode, TUI and daemon endpoint described apart"
  - "Phase-level proof: scripts/gate.sh and scripts/gate.sh --linux green on the finished phase"
affects: [24, 26]

actuals:
  tokens: 3810
  tasks: 2
  commits: 4
plan_head_before: 58d8fcf00eea5abbc6646c327dbaf1a872b6aca6
plan_head_after: fb26dea56983c4303a745297cce5334eacad9fd1

tech-stack:
  added: []
  patterns:
    - "A repository-parent branch in action_status_hint ahead of the kind arms, so r refresh shows for available and unavailable parents alike"
    - "Help modal text changes stay inside the 58-column interior and the fixed 45-row height; the render tests run at the modal's own height"

key-files:
  created: []
  modified:
    - baude/src/ui.rs
    - README.md

key-decisions:
  - "An unavailable repository parent shows r refresh even when its kind carries a retry capability, because r there dispatches RefreshDefault (plan 23-06)"
  - "README names the detached and unborn refusal as `in this version` rather than citing a phase number, matching the README's existing wording for the daemon first add"
  - "A dedicated test, repository_parent_status_hint_names_r_refresh, was added so the plan's nextest filter test(status_hint) actually runs a hint test"

patterns-established:
  - "README describes default-branch resolution scoped to what resolution writes, never to the surrounding open, add or activate operation"

requirements-completed: [DEFR-01, DEFR-02, DEFR-03, DEFR-04, DEFR-05]

coverage:
  - id: D1
    description: "A repository parent, available or not, shows r refresh in the status hint at both widths; checkout and remote hints are unchanged"
    requirement: DEFR-05
    verification:
      - kind: unit
        ref: "baude/src/ui.rs#ui::tests::repository_parent_status_hint_names_r_refresh"
        status: pass
      - kind: unit
        ref: "baude/src/ui.rs#ui::tests::hierarchy_copy_contract_matches_ui_spec_for_empty_pending_success_and_hints"
        status: pass
    human_judgment: false
  - id: D2
    description: "The help modal r line names the repository refresh, and the modal still fits at 80 by 45 with its closing line"
    requirement: DEFR-05
    verification:
      - kind: unit
        ref: "baude/src/ui.rs#ui::tests::help_modal_names_r_on_repository_rows"
        status: pass
      - kind: unit
        ref: "baude/src/ui.rs#ui::tests::help_overlay_lists_shift_enter"
        status: pass
    human_judgment: false
  - id: D3
    description: "README Keys r row and the Default branch section with the offline and online modes apart, the TUI and HTTP endpoint described apart, every write statement scoped to resolution"
    requirement: DEFR-04
    verification:
      - kind: other
        ref: "region-scoped grep criteria of Task 2: git fetch 2, git branch --track 1, assign a default checkout 1, client disconnects 1, branch -f --track 1, offline 1, detached 1, never replaced by a name guess 1"
        status: pass
    human_judgment: true
    rationale: "Whether the section reads clearly and promises nothing beyond the code is a reading judgment; the plan lists it as judgment criteria"
  - id: D4
    description: "Both phase gates green on the finished phase"
    verification:
      - kind: other
        ref: "scripts/gate.sh: exit 0, 1326 passed, 1 skipped, gate: all steps passed"
        status: pass
      - kind: other
        ref: "scripts/gate.sh --linux: exit 0, 1326 passed, 1 skipped, gate: all steps passed"
        status: pass
    human_judgment: false
  - id: D5
    description: "In a real terminal, r on a repository whose recorded origin/HEAD is stale shows resolving…, keeps the TUI responsive, reports the correction or names git fetch origin, draws no prompt and does not move the default row"
    requirement: DEFR-05
    human_judgment: true
    rationale: "Task 2 human-check against a real repository and SSH agent; deferred to the end of the phase by human_verify_mode end-of-phase, together with the 23-04 and 23-06 checks"

duration: 13 min
completed: 2026-11-30
---

# Phase 23 Plan 07: Hints, Help and README for the Default Branch Summary

**`r` on a repository parent is now named in the status hint at both widths, in the help modal and in the README Keys table. A new README `## Default branch` section describes the ratified order, offline and online resolution as separate modes, and the TUI and the daemon endpoint as separate interfaces. Both `scripts/gate.sh` and `scripts/gate.sh --linux` pass on the finished phase.**

## Performance

- **Duration:** 13 min
- **Started:** 2026-11-30T21:25:44Z
- **Completed:** 2026-11-30T21:38:16Z
- **Tasks:** 2
- **Files modified:** 2

## Accomplishments

- `action_status_hint` returns the repository-parent strings before the `ActionKind::Repository` and `ActionKind::Unavailable` arms:
  - available, wide: `enter open default · w branch · r refresh · e edit · i info · D remove* · ? help`
  - available, narrow: `enter open · w branch · r refresh · D rm · ? more`
  - unavailable, wide: `i details · r refresh default · D remove* · ? help`
  - unavailable, narrow: `i details · r refresh · D rm · ? more`
- An unavailable parent shows these even when its kind carries a retry capability. Checkout and remote hints are byte-identical to before.
- The help line `  r           restart exited claude` became `  r           restart/retry; repo: refresh default branch`. That is 57 columns, the same width as the D line. The modal keeps 43 paragraph lines and 45 rows, and its `centered(area, 60, 45)` call and comment are unchanged.
- README Keys `r` row now covers repository parents and links to the new section.
- README `## Default branch`, placed before `## Worktrees`, has three parts:
  - **Where the answer comes from:** remotes one at a time, the upstream remote before `origin`. A remote's evidence is its `ls-remote` answer or its verified recorded HEAD. When the remote is silent, a verified recorded HEAD is kept and never replaced by a name guess. After that, `<remote>/main` then `<remote>/master`, then a refusal naming `git remote set-head <remote> -a`. A detached or unborn main checkout is refused.
  - **Offline:** covers startup, launch folder, reopening a known repository, and `w`. Resolution writes nothing, while the surrounding operation still creates worktrees and saves rows. Activation names `git branch --track …`, the `--no-track` form, or `git branch -f --track …`. Daemon and PWA first adds belong to neither mode.
  - **Online:** covers `n` or `c` on a new repository, `r`, and the daemon endpoint. The section gives the 8 s bound and the SSH agent caveat. The only write is the remote HEAD, and baude never fetches. A plain remote HEAD is never replaced. It describes corrections, the unfetched cases, the refused-add repair through `r` and the removed-default rule. The TUI part has `resolving…` and cancel on quit. The daemon part has no indicator, waits up to the bound, finishes after a client disconnect, and returns 409 for a duplicate and 503 past four at once.

## Task Commits

1. **Task 1: r refresh in the hint, the help modal and the README Keys table (tracer)**
   - `77dc943` test(23-07): add failing tests for r refresh in hints and the help modal
   - `d867b2d` feat(23-07): name r refresh on repository rows in the hint and help modal
   - `d0f9123` docs(23-07): describe r on a repository parent in the Keys table
2. **Task 2: README Default branch section and both gates**
   - `fb26dea` docs(23-07): add a Default branch section with the offline and online modes apart

Tracer feedback gate (auto mode): Task 1's verify was re-run after its GREEN and docs commits and passed 4 of 4, including `help_overlay_lists_shift_enter` and `help_modal_names_r_on_repository_rows`. ⚡ Tracer verified end-to-end, so expansion went ahead.

RED run for Task 1: 5 run, 3 failed on their planned assertions. `help_modal_names_r_on_repository_rows` found no new r line. The contract test and the new hint test got the old repository hint. The two existing help tests passed as guards.

## Files Created/Modified

- `baude/src/ui.rs`: the repository-parent branch in `action_status_hint`, the help r line, the updated contract-test expectations, and two new tests: `help_modal_names_r_on_repository_rows` and `repository_parent_status_hint_names_r_refresh`.
- `README.md`: the Keys `r` row and the `## Default branch` section.

## Decisions Made

See `key-decisions` in the frontmatter.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Verification coverage] A hint test the plan's filter can select**
- **Found during:** Task 1
- **Issue:** The existing hint contract test is named `hierarchy_copy_contract_matches_ui_spec_for_empty_pending_success_and_hints`. The plan's filter `test(status_hint) | test(help_modal) | test(help_overlay)` therefore runs no hint test.
- **Fix:** Added `repository_parent_status_hint_names_r_refresh`. It covers available and unavailable parents at widths 160, 80, 79 and 59, including an unavailable parent with a retry capability. It also pins an unavailable checkout, a retry checkout and a remote row as unchanged. The contract test's expectations were updated as the plan asked.
- **Files modified:** baude/src/ui.rs
- **Commit:** `77dc943`

**2. [Wording] The detached and unborn exception says `in this version`, not Phase 24**
- **Found during:** Task 2
- **Issue:** The plan text cites Phase 24. The README is user-facing and names no phases anywhere.
- **Fix:** The section says the shape is "refused in this version" and names the user's way out. This matches the README's existing daemon first-add wording.
- **Commit:** `fb26dea`

---

**Total deviations:** 2: 1 verification coverage, 1 wording.
**Impact on plan:** none on behavior. Every acceptance criterion holds as written.

## Issues Encountered

None. The Linux gate passed on its first run, so the BL-15 rerun procedure was not needed.

## Verification

Every exit code was captured unpiped, written to a log by the same shell that ran the command.

- Task 1 verify, `cargo nextest run -p baude -E 'test(status_hint) | test(help_modal) | test(help_overlay)'`: 4 passed, exit 0. The run includes `help_modal_names_r_on_repository_rows` and `help_overlay_lists_shift_enter`.
- `cargo nextest run -p baude -E 'test(ui::)'`: 53 passed.
- `scripts/gate.sh` on macOS: exit 0, `gate: all steps passed`, 1326 passed, 1 skipped.
- `scripts/gate.sh --linux` in rust:1-bookworm: exit 0, `gate: all steps passed`, 1326 passed, 1 skipped. Proof came from the first run.
- Grep criteria:

  | Criterion | Count |
  |---|---|
  | `restart/retry; repo: refresh default branch` in ui.rs | 2 |
  | `render(&app, 80, 45)` in ui.rs | 3 |
  | `refresh default branch` in ui.rs | 2 |
  | `r refresh` in ui.rs | 14 |
  | `repository parent, ask the remote for its default branch again` in README | 1 |
  | `^## Default branch` | 1 |
  | `git remote set-head` in README | 2 |
  | in section: `git fetch` | 2 |
  | in section: `offline`, case-insensitive | 1 |
  | in section: `git branch --track` | 1 |
  | in section: `assign a default checkout` | 1 |
  | in section: `detached`, case-insensitive | 1 |
  | in section: `never replaced by a name guess`, case-insensitive | 1 |
  | in section: `client disconnects` | 1 |
  | in section: `branch -f --track` | 1 |

- Judgment criteria:
  - "writes nothing" and "only Git write" are scoped to the resolution.
  - `resolving…` and cancel on quit appear only in the TUI paragraph. The daemon paragraph has no indicator and finishes after a disconnect.
  - Daemon and PWA first adds are in neither mode.
  - No sentence offers a reopen as the activation repair.
  - Both help tests render at 80 by 45 and assert the closing line.
- Each statement was checked against the code: `REMOTE_QUERY_BOUND` is 8 s, `MAX_CONCURRENT_DEFAULT_REFRESHES` is 4, and the `NoCandidate`, `DirectRemoteHead`, `UnfetchedRemoteDefault`, `RemoteMovedUnfetched`, `DefaultLocalRefMissing` and `DefaultLocalRefUnverifiable` texts and `DefaultBranch::summary` match.

## User Setup Required

None.

## Next Phase Readiness

- Phase 23 is complete: 7 of 7 plans, both gates green.
- The end-of-phase human checks are still open. They are the 23-07 stale-HEAD `r` check (nexia-fulfillment), the 23-04 add with a 1Password-backed SSH remote, and the 23-06 refresh responsiveness check.
- Phase 24 owns default-row pinning after a correction and the detached main checkout case. Phase 26 owns the breaking-change release notes.

---
*Phase: 23-remote-authoritative-default-branch*
*Completed: 2026-11-30*

## Self-Check: PASSED

- Commits found on this branch: 77dc943, d867b2d, d0f9123, fb26dea
- Files found: baude/src/ui.rs, README.md
- Plan verification: scripts/gate.sh and scripts/gate.sh --linux exit 0
