---
phase: 25-v3-state-migration
plan: "07"
subsystem: validation
tags: [state-migration, gates, linux-gate, phase-handoff, release-readiness]
status: complete

requires:
  - phase: 25-v3-state-migration
    provides: "25-01 to 25-06: the schema 4 migration, its backup, the per-repository outcomes, the scanner's backup reading, the TUI and daemon surfaces, the crash-safety tests and GATE_LINUX_TARGET_DIR"
provides:
  - "Phase 26 success criterion 5 in ROADMAP.md: the released v2.8.1 TUI and daemon run against writable copies of migrated state, with per-binary observations and stops defined"
  - "Phase-level evidence: the migration and default-row workspace filter, scripts/gate.sh and scripts/gate.sh --linux all exit 0 on fb17237"
affects: [26-validation-and-v3.0.0-release]

actuals:
  tokens: 1100
  tasks: 2
  commits: 2
plan_head_before: af7e072f51366f255681e740a19e41094e49caa6
plan_head_after: fb1723715ab11867efb6080da0893d507fb91f9b

tech-stack:
  added: []
  patterns:
    - "Gate evidence is one log per run in the session scratchpad, with the load average, the commit and the exit code captured straight from the command, never through a pipe"

key-files:
  created:
    - .planning/phases/25-v3-state-migration/25-07-SUMMARY.md
  modified:
    - .planning/ROADMAP.md
    - .planning/phases/25-v3-state-migration/deferred-items.md

key-decisions:
  - "The deferred-items update was committed before the gates, so the focused filter and both gates ran on one final commit, fb17237, and only this SUMMARY's docs commit follows it"
  - "The Linux gate used the default bind-mounted target directory, as plan 25-06 advised; it hit no E0463, so the BL-15 fallback was not needed"

requirements-completed: [MIGR-01, MIGR-02, MIGR-03, MIGR-04]

coverage:
  - id: D1
    description: "The released-binary check is Phase 26 success criterion 5, added as one inserted line with no other roadmap change"
    requirement: MIGR-04
    verification:
      - kind: command
        ref: "sed -n '/^### Phase 26:/,/^## Progress/p' .planning/ROADMAP.md, region greps for Released v2.8.1, the save-guard refusal, repository admission failed:, BAUDE_WORKSPACE= and HTTP 503, each 1"
        status: pass
      - kind: command
        ref: "git show --stat 35fb48b -- .planning/ROADMAP.md: 1 insertion, no deletion"
        status: pass
    human_judgment: false
  - id: D2
    description: "Every migration, default-row, persist and scanner test passes in one workspace run"
    requirement: MIGR-01
    verification:
      - kind: integration
        ref: "cargo nextest run --workspace -E 'test(migration) | test(default_row) | test(pending_default_) | test(persist::) | test(worktree_scan::)': 327 of 327 on fb17237"
        status: pass
    human_judgment: false
  - id: D3
    description: "scripts/gate.sh and scripts/gate.sh --linux both exit 0 on fb17237"
    requirement: MIGR-02
    verification:
      - kind: command
        ref: "scripts/gate.sh: exit 0, nextest 1587 of 1587, PWA 99 of 99, doctests 1 of 1"
        status: pass
      - kind: command
        ref: "scripts/gate.sh --linux: exit 0, nextest 1587 of 1587, PWA 99 of 99, doctests 1 of 1, image Git 2.39.5"
        status: pass
    human_judgment: false
  - id: D4
    description: "Released v2.8.1 actually refuses migrated state as criterion 5 describes"
    requirement: MIGR-04
    verification: []
    human_judgment: true
    rationale: "Handed to Phase 26 by design, D-OLDBIN: only Phase 26 runs the released binaries. This phase pins the schema 4 bump and the refusal in tests, which D2 and D3 cover"

duration: "about 50 min"
completed: 2026-12-07
---

# Phase 25 Plan 07: Final Validation of the v3 State Migration Summary

**The released v2.8.1 run is now Phase 26 success criterion 5, and the focused migration filter (327 of 327), the macOS gate and the Linux gate (1587 of 1587 each) all exit 0 on one final commit, fb17237, with no fix needed and no rerun.**

## Performance

- **Duration:** about 50 min, almost all of it test time
- **Started:** 2026-12-07T04:51:23Z
- **Completed:** 2026-12-07T05:41Z
- **Tasks:** 2 of 2
- **Files modified:** 2, both under `.planning/`; no source file changed

## Accomplishments

- **Phase 26 handoff.** Criterion 5 under `### Phase 26:` names the scratch `XDG_CONFIG_HOME`, `BAUDE_WORKSPACE=<ws>`, the TUI's `n` refusal starting `repository admission failed: ` with the retained schema error, the daemon's startup `save state: persistence is blocked after a state load failure` as the save-guard proof, `POST /sessions` as a separate HTTP 503 admission check, a byte comparison after both, and what "stops" means. Commit 35fb48b, 1 insertion and no deletion.
- **Deferred item closed.** The `persist.rs` `assertions_on_constants` item in `deferred-items.md` is marked resolved by e87cefc. Both gates' clippy and fmt steps confirm it.
- **One final commit, three green runs.** The workspace filter, `scripts/gate.sh` and `scripts/gate.sh --linux` all ran on fb17237, in that order, never at the same time.

## Gate Evidence

| Run | Commit | Load average at start | Exit | Counts | Wall time |
|---|---|---|---|---|---|
| Workspace filter `test(migration) \| test(default_row) \| test(pending_default_) \| test(persist::) \| test(worktree_scan::)` | fb17237 | 36.88 34.57 33.26 | 0 | 327 run, 327 passed, 7 slow, 1261 skipped | 568 s |
| `scripts/gate.sh` | fb17237 | 25.86 28.82 31.03 | 0 | nextest 1587 passed, 4 slow, 1 skipped; PWA 99 of 99; doctests 1 of 1 | 05:02:42Z to 05:32:34Z |
| `scripts/gate.sh --linux` | fb17237 | 27.93 29.68 29.74 | 0 | nextest 1587 passed, 1 skipped; PWA 99 of 99; doctests 1 of 1 | 05:32:55Z to 05:37:41Z |

- Each exit code was captured with `; echo "exit=$?"` straight after the command, whose output went to a file, never through a pipe. Both gates end with `gate: all steps passed`, and neither log has a `FAIL (` line.
- `bash scripts/check-commit-message.sh --range origin/main..HEAD` exits 0, and both gates ran it as a step.
- **Linux environment.** Host `Darwin 27.3.0`. Docker server `29.10.1`. Image `baude-gate` on `rust:1-bookworm`, Git 2.39.5, run as uid 1000. Target directory: the default `/work/target/linux-gate/target` on the bind mount. No E0463, so the BL-15 container-local fallback was not used.
- **Linux coverage of the platform paths.** All 33 `migration::tests` passed in the Linux run, including the SIGKILL children, the backup's hard link and exclusive-rename publication, the no-follow read and fsync paths, on the image's older Git.
- **Load-sensitive tests.** Every test the handoff named passed in both full runs: the two `git::tests::remote_query` tests, `matrix_drift_row_set_change_is_409...`, `refresh_default_refuses_refreshes_beyond_capacity`, `removals_admission_in_another_repository_survives_the_commit` and `pty::tests::group_extinction_after_leader_exit`. No isolated rerun was needed.
- Logs, kept in the session scratchpad: `gate-25.log`, `gate-25-linux.log` and `filter-25.log`, each with a `.meta` or `.uptime` file holding the load, the commit and the exit code.

## Task Commits

1. **Task 1: hand the v2.8.1 run to Phase 26, workspace filter, macOS gate.** `35fb48b` docs(25-07): hand the v2.8.1 binary run to phase 26; `fb17237` docs(25-07): mark the persist.rs clippy item resolved by e87cefc
2. **Task 2: Linux gate on the same commit.** No commit, because the gate passed on fb17237 with nothing to fix.

**Plan metadata:** this SUMMARY's docs commit, with STATE.md, ROADMAP.md and REQUIREMENTS.md.

## Files Created/Modified

- `.planning/ROADMAP.md`: Phase 26 success criterion 5, one line.
- `.planning/phases/25-v3-state-migration/deferred-items.md`: the clippy item marked resolved.
- `.planning/phases/25-v3-state-migration/25-07-SUMMARY.md`: this file.

## Decisions Made

- The deferred-items edit was committed before any test ran, so the filter and both gates share one commit. The only commit after fb17237 is this docs-only SUMMARY commit, which no gate step reads except the commit-message check, and that check was rerun by hand on it.
- The default Linux target directory was used, following 25-06's note that a per-run directory builds cold in over 2 minutes.

## Deviations from Plan

None. The plan ran as written. Marking the clippy item resolved in `deferred-items.md` came from the orchestrator's handoff, not from a gate failure. It is a docs-only commit made before the gates, so it changes no evidence.

## Issues Encountered

- **Host load.** Load averages ran from 25 to 37 throughout. The macOS gate's nextest step took 1702 s at four threads; the Linux one took 151 s.
- No gate step failed, so there were no fixes and no reruns.

## Known Stubs

None.

## Threat Flags

None. No source changed. T-25-34 holds: nothing was merged, pushed, released or announced, and README was not touched. T-25-35 and T-25-44 are covered by the evidence table and criterion 5.

## Next Phase Readiness: What Phase 26 Must Know

- **Criterion 5 is new.** Phase 26 must run released v2.8.1's TUI and daemon against writable copies of migrated state exactly as the line says, and capture the refusals. An unchanged file alone does not count.
- **README line 25** still says "schema-v3 state". Phase 26's README pass owns it; this phase left README alone.
- **Release-notes candidates** from this phase: the `.schema3.bak` backup and the downgrade steps, from CONTEXT's Deferred Ideas; and 25-04's `restore_release_failed` fix, because before it a PTY gate-write failure hung restore's Phase B.
- **PWA cache** is `baude-v12`, bumped in 2bd9895.
- **Timing tests.** The load-sensitive tests listed in `deferred-items.md` all passed in both full gates at load 26 to 32. If one fails in Phase 26's gates, rerun it alone and record the load before treating it as real.
- **Gate cost on this host.** The macOS gate takes about 30 min at load 30; the Linux gate about 5 min with a warm default target directory.
- **Nothing is merged.** The branch `gsd/v3.0-pinned-default-rows` carries Phases 24 and 25 unpushed by this plan. Phase 26 ships them together as v3.0.0, with the major release PR merged by hand.

## Self-Check: PASSED

- `.planning/phases/25-v3-state-migration/25-07-SUMMARY.md`, `.planning/ROADMAP.md` and `.planning/phases/25-v3-state-migration/deferred-items.md` exist.
- Commits `35fb48b` and `fb17237` are ancestors of HEAD.
- `git rev-list --count af7e072..fb17237` is 2.
