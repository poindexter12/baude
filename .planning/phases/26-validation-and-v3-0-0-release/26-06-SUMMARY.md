---
phase: 26-validation-and-v3-0-0-release
plan: "06"
subsystem: release-validation-drills
status: complete
tags: [criterion-5, downgrade, old-binaries, pty, fixture-realism, REL-03]
requires:
  - plan 26-02, the HEAD build whose migration writes the schema 4 files and the notice
  - plan 26-05, the README Upgrading to 3.0 downgrade step the drill runs
provides:
  - scripts/c5.sh with build, head, pair, pair-v2, pair-v3, refuse and downgrade subcommands
  - scripts/drive_tui.py, a pty driver that advances on rendered frames with deadlines and per-invocation runtime markers
  - scripts/screen.py, an incremental screen model with an importable replay
affects:
  - plan 26-08, which reruns these drills on fresh pairs against the final candidate
  - plan 26-07, see the daemon-file observation below
tech-stack:
  added: []
  patterns:
    - builds keyed by source commit in BUILT_FROM, sources from git archive, cargo --locked --offline
    - schema 3 pairs written by the release itself on a scratch clone, then migrated by the HEAD build, bound by PAIR_FROM
    - per-invocation session command agent-mark-<step> recording pid, lstart and cwd; quit waits for its own line; cleanup checks lstart and comm before signalling
key-files:
  created:
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/c5.sh
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/drive_tui.py
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/screen.py
  modified: []
decisions:
  - The daemon file's clone row is asserted with role main, not primary_default, because no v2 daemon writes primary_default; admitted_checkout_role in bauded/src/manager.rs of both tags says PrimaryDefault is never assigned there
  - The downgrade runs press f, through drive_tui.py --show-all, because a 2.x TUI launched from a neutral folder hides other rows behind its folder-context hint; the negative control gets the same option
  - Marker lines are tab-separated, because ps lstart contains spaces and the driver matches the third field
metrics:
  duration: 25min
  completed: 2026-12-08
actuals:
  tokens: 13700
  tasks: 2
  commits: 3
plan_head_before: b25c1ff4074f0d9d9be5f2c824f77894c7b546c6
plan_head_after: 8a9ec098fc407e6fe940a9758d5b7d9be2021a4f
---

# Phase 26 Plan 06: Criterion 5 against released v2.8.1 and v2.9.0, and the downgrade drill Summary

Three committed scripts reproduce criterion 5 against files the HEAD build really migrated. Released v2.8.1 and v2.9.0, each built from its tag offline, wrote the schema 3 pair themselves on a scratch clone named `c5-saved-clone`. Both releases refuse the migrated copies in the TUI and the daemon, word for word, and leave the bytes unchanged. The README downgrade step, copying each `.schema3.bak` back, gives v2.9.0 its saved session again on both surfaces. A control on the original v2 bytes and a negative control on an empty config prove that the backup, not the launch path, is what restored it. Every run passed with exit 0 and no FAIL line.

## What changed

- **Task 1, `988c26c`, plus fix `d941cae`:**
  - **`screen.py`:** an incremental `Screen` that keeps a split escape sequence or UTF-8 character for the next chunk. It handles CSI `H f G d A-F K J s u`, OSC, charset designators and tabs, and ignores SGR. `replay(raw, rows, cols)` and `replay_at` are importable, and the CLI form is kept.
  - **`drive_tui.py`:** forks a 50 by 300 pty and imports `screen.py` by absolute path. Every step waits on the rendered screen with a `--deadline`, default 20 s. A missed deadline is a `timeout_<step>` mark. It has `admit` and `quit` modes, `--wait-first`, `--wait-marker FILE TEXT`, `--no-marker FILE TEXT --settle S` and `alive_before_quit`. It writes `.raw`, `.txt` and `.marks`.
  - **`c5.sh`:** root guard, `env -i` isolation, free port with 8642 and 8643 refused, `build`, `head`, `pair-v2`, `pair-v3`, `pair` and `refuse`, all as the plan specifies.
  - **`d941cae`:** the path import wrote `__pycache__` into the phase directory, which tripped the HEAD build's clean-tree guard partway through a run. The driver now turns off bytecode writes, and c5.sh runs Python with `-B`.
- **Task 2, `8a9ec09`:**
  - **`downgrade <tag>`:** three runs from `<run>/neutral`: control, negative control and downgrade. Each has its own `agent-mark-tui` and `agent-mark-daemon`, and the checks are D0 to D7.
  - **`drive_tui.py --show-all`:** added here and committed in Task 1's file, because the driver landed whole in `988c26c`.
  - **`c5-saved-clone` guard:** `downgrade` refuses any clone path that does not end in `c5-saved-clone`, because D2's negative proof rests on that unique name.

## Builds

| Build | Source commit, BUILT_FROM | `--version` | Duration |
|---|---|---|---|
| v2.8.1 | `0c649639d3b75bdbd97e1ab765a27cd625509ccb` | `baude 2.8.1`, `bauded 2.8.1` | 103 s, `--locked --offline`, exit 0 |
| v2.9.0 | `b0d65d90eee72e87c1f9f04d5a74fbdddec53ce6` | `baude 2.9.0`, `bauded 2.9.0` | 78 s, exit 0 |
| HEAD, final verifies | `8a9ec098fc407e6fe940a9758d5b7d9be2021a4f` | `baude 2.9.0`, `bauded 2.9.0` | 50 s, incremental on the shared head-target; the first HEAD build from `b25c1ff` took 91 s |

HEAD and v2.9.0 report the same version string, which is why builds are keyed by commit. Nothing was downloaded.

## Verify results, final HEAD `8a9ec09`, exit codes captured directly

| Command | Exit | FAIL lines |
|---|---|---|
| `c5.sh refuse v2.9.0` | 0 | 0 |
| `c5.sh downgrade v2.9.0` | 0 | 0 |
| `c5.sh refuse v2.8.1`, the Task 1 rerun | 0 | 0 |
| `c5.sh refuse v2.8.1` at Task 1's HEAD `d941cae` | 0 | 0 |

`git worktree list --porcelain` was saved before and after each verify batch, and `cmp` returned 0 both times. The list holds only the main checkout. No lock file was deleted to make a run work. Each refuse and downgrade run used a fresh `mktemp -d` directory. A stale pair is deleted whole and rebuilt only after every process in it has exited, as the `PAIR_FROM` rule specifies. After every run no `sleep 600`, `baude` or `bauded` from the scratch root was left running, and nothing listened on 8642 or 8643. The scratch build trees, `c5r` at 1.4 GB, were removed afterwards.

## The pairs: what the releases wrote, then the migration

pair-v2 P lines, identical for both tags on the final run:

```
PASS pair-v2 steps: both TUI passes and both daemons ran clean
PASS P1 state-c5.json is raw schema 3
PASS P1 daemon-state-c5.json is raw schema 3
tui_key=1 tui_branch=refs/heads/claude/deps-sweep-in-range
daemon_key=1 daemon_branch=refs/heads/claude/deps-sweep-in-range
PASS P2 state-c5.json holds a primary_default row for c5-saved-clone on refs/heads/claude/deps-sweep-in-range
PASS P2 daemon-state-c5.json holds a main row for c5-saved-clone on refs/heads/claude/deps-sweep-in-range
daemon2 stdout: bauded listening on http://127.0.0.1:<port> — c5 · Claude Code (1 session(s) restored)
PASS P3 the second daemon start restored 1 session(s), at least 1
PASS P3 marks/daemon2.log holds the clone's line
PASS P4 marks/tui2.log holds the clone's line
PASS P4 the tui2 pass has marker_after and no timeout mark
```

`daemon1 POST /sessions` returned 201 for both tags. tui2 marks: `first_frame_after=1.13` for v2.9.0 and `1.23` for v2.8.1, then `marker_after=0.00 alive_before_quit=true exit_status=0`. The session had already started when the clone row drew.

pair-v3, both tags: every check PASS. That covers raw schema 4 in both files, both `.schema3.bak` byte-equal to `v2-bytes`, no `.tmp-` entry and no timeout mark. The texts were:

- TUI notice: `moved 1 default row to their default branch; backup at <pair>/xdg/baude/state-c5.json.schema3.bak`
- daemon log: `state migration: state upgraded to schema 4; no default rows moved; backup at <pair>/xdg/baude/daemon-state-c5.json.schema3.bak`

PAIR_FROM, final run:

| | v2.8.1 pair | v2.9.0 pair |
|---|---|---|
| tag_commit | `0c649639d3b75bdbd97e1ab765a27cd625509ccb` | `b0d65d90eee72e87c1f9f04d5a74fbdddec53ce6` |
| head_commit | `8a9ec098fc407e6fe940a9758d5b7d9be2021a4f` | `8a9ec098fc407e6fe940a9758d5b7d9be2021a4f` |
| v2_tui_sha256 | `869f488504d5efc1795af8df053751a6fe62ae7e0f583eadaced44cd0b1b5f0a` | `2d31284c732c2088ccdb6d4e9e7c83dfeaf6b32eb72378920af5ab03939ef387` |
| v2_daemon_sha256 | `a92370aae7bdde525f0c67e543a64b176b84c4c44d2c7c0e3a057c79651bd9ab` | `a41df7811d4458a0130d58f8f20ac796588489e325c48d2c6ae1a9a40ebd8957` |
| v4_tui_sha256 | `6c0518e0db477e1c0d80e24d815d0ad9df2c3543d48cfce695a7af66a50d8459` | `1c553000061f8bc13a4420d6131c6a236b0538824372b0b90f470c8a423b1514` |
| v4_daemon_sha256 | `766de01d2f5c55b799bc43d16fcf820f317011f10878b921a8a2dfc24c633138` | `77763e4f405069646351e2e48d22ff024d76764e08a0023784605361ae110a33` |

The v2.9.0 pair was built during `refuse v2.9.0`, and `downgrade v2.9.0` reused it with `PAIR_FROM matches`. The v2.8.1 pair was rebuilt for the final rerun because the HEAD commit changed.

## Criterion 5, v2.8.1, run root shown as `<run>`

```
PASS O1 first frame: 'persistence is blocked: unsupported state schema version 4 in <path>/state-c5.json' and 'no sessions yet'
PASS O2 n opened the modal 'new session — repo path or github url'
PASS O3 n refused with 'repository admission failed: persistence is blocked: unsupported state schema version 4 in <path>'
PASS O4 alive_before_quit=true, no timeout mark, TUI exit 0
PASS O5 daemon stderr before the POST: 'daemon persistence blocked: unsupported state schema version 4 in <path>/daemon-state-c5.json' and 'save state: persistence is blocked after a state load failure'
PASS O6 daemon stdout: '0 session(s) restored'
PASS O7 POST /sessions answered 503 'daemon persistence is blocked after a state load failure'
PASS O8 daemon ready=1, alive after the POST=1, SIGINT exit 0
PASS O9 sha256 unchanged: state-c5.json 6c0518e0…8459, daemon-state-c5.json 766de01d…3138
C5 refuse v2.8.1: PASS
```

Rendered screens:

- first frame: `│ no sessions yet ││ baude — multiple claude sessions, one terminal │` and `persistence is blocked: unsupported state schema version 4 in <run>/xdg/baude/state-c5.json; repair or move the named state file, then restart`
- after `n`: `╭ new session — repo path or github url (tab completes) ───────╮`
- after Enter: `repository admission failed: persistence is blocked: unsupported state schema version 4 in <run>/xdg/baude/state-c5.json; repair or move the named state file, then r`. The 300-column screen cuts the tail of the message; everything criterion 5 names is on screen.
- daemon stdout: `bauded listening on http://127.0.0.1:<port> — c5 · Claude Code (0 session(s) restored)`
- daemon stderr captured before the POST: `daemon persistence blocked: unsupported state schema version 4 in <run>/xdg/baude/daemon-state-c5.json; repair or move the named state file, then restart`, then `save state: persistence is blocked after a state load failure`
- `POST /sessions`: `503 daemon persistence is blocked after a state load failure`

## Criterion 5, v2.9.0

Every observation matches v2.8.1 except O3, as orchestrator decision 3 records:

```
PASS O3 n refused with 'State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.'
PASS O9 sha256 unchanged: state-c5.json 1c553000…1514, daemon-state-c5.json 77763e4f…0a33
C5 refuse v2.9.0: PASS
```

The source of O3 is `begin_online_add` in the v2.9.0 tag's `baude/src/app.rs`. It sets `PERSISTENCE_ACTION_REFUSAL` when `persistence_blocked || persistence_dirty`, before any admission, which is the Phase 23 online add guard (26-RESEARCH.md Pattern 4). The first frame still shows the schema error.

## Downgrade drill, v2.9.0, pair root shown as `<pair>`

```
control marker_after=0.00; negative control settle 10 s
PASS D0 the downgrade run's state-c5.json/daemon-state-c5.json were raw schema 4/4 before the README step
PASS D1 no rendered downgrade screen contains 'persistence is blocked'
PASS D2 the downgrade TUI drew c5-saved-clone
PASS D2 the control TUI drew c5-saved-clone
PASS D2 the negative control TUI drew no c5-saved-clone
PASS D3 downgrade daemon stderr has no 'persistence blocked'
restored sessions: control=1 downgrade=1 negative=0
PASS D4 the downgrade daemon restored 1 session(s), equal to the control's 1 and at least 1
PASS D4 the downgrade GET /sessions lists the clone
PASS D4 the control GET /sessions lists the clone
PASS D5 d-control: TUI drive exit 0, TUI exit 0, daemon ready/exit 1/0, no timeout mark
PASS D5 d-negative: TUI drive exit 0, TUI exit 0, daemon ready/exit 1/0, no timeout mark
PASS D5 d-downgrade: TUI drive exit 0, TUI exit 0, daemon ready/exit 1/0, no timeout mark
tui_key=1 (pair-v2 tui_key=1) daemon_key=1 (pair-v2 daemon_key=1)
PASS D6 state-c5.json is raw schema 3 after the run
PASS D6 daemon-state-c5.json is raw schema 3 after the run
PASS D6 state-c5.json keeps the primary_default row: key 1, branch refs/heads/claude/deps-sweep-in-range, as the v2 bytes
PASS D6 daemon-state-c5.json keeps the main row: key 1, branch refs/heads/claude/deps-sweep-in-range, as the v2 bytes
PASS D7 control marks/tui.log holds the clone's line, marker_after=0.00
PASS D7 downgrade marks/tui.log holds the clone's line, marker_after=0.00
PASS D7 negative control marks/tui.log holds no clone line, marker_absent=true
C5 downgrade v2.9.0: PASS
```

Per-run records:

| Run | TUI marks | `marks/tui.log` cwds | `marks/daemon.log` cwds | daemon stdout | `GET /sessions` cwds | screen rows naming the clone |
|---|---|---|---|---|---|---|
| control, v2 bytes | `first_frame_after=2.34 marker_after=0.00 show_all=1 alive_before_quit=true exit_status=0` | `<run>/neutral`, `<pair>/c5-saved-clone` | `<pair>/c5-saved-clone` | `(1 session(s) restored)` | `<pair>/c5-saved-clone` | 2 |
| negative, empty config | `first_frame_after=0.92 marker_absent=true show_all=0 alive_before_quit=true exit_status=0` | `<run>/neutral` only | none | `(0 session(s) restored)` | none | 0 |
| downgrade, README step | `first_frame_after=2.36 marker_after=0.00 show_all=1 alive_before_quit=true exit_status=0` | `<pair>/c5-saved-clone`, `<run>/neutral` | `<pair>/c5-saved-clone` | `(1 session(s) restored)` | `<pair>/c5-saved-clone` | 2 |

`marker_after=0.00` means the clone's session had already started by the time its row could be drawn. Twice that is below the 10 s floor, so the negative control settled for 10 s.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] P2 and D6 expected a primary_default row in the daemon file, which no v2 daemon writes**
- **Found during:** Task 1, the first `pair-v2 v2.8.1` run
- **Issue:** the v2.8.1 daemon saved the clone's row with role `main`. `admitted_checkout_role` in `bauded/src/manager.rs` at both v2.8.1 and v2.9.0 gives an admitted main checkout `Main` and documents "`PrimaryDefault` is never assigned here".
- **Fix:** `TUI_ROLE=primary_default` and `DAEMON_ROLE=main`, with the source cited in the script. P2 and D6 assert each surface's real role, key, path and branch. Requiring a role the release cannot write would have been a fixture modelling a friendlier world.
- **Files modified:** c5.sh
- **Commit:** `988c26c`

**2. [Rule 3 - Blocking] The clone row was hidden by 2.x folder context in the neutral launches**
- **Found during:** Task 2, the first downgrade run. That run failed D2, D5 and D7 with `timeout_first`, and the screen showed `…/neutral · 1 more · f to show`.
- **Fix:** `drive_tui.py --show-all` sends Ctrl-Q then `f` when that hint is on screen, after the first frame and again before quit, and records `show_all=<presses>`. All three downgrade runs use it, so the negative control is judged on a screen with nothing hidden. The `f` handler is `toggle_show_all_context` in v2.9.0 `baude/src/app.rs`, and the hint text is in `baude/src/ui.rs`. Nothing about the restore changed.
- **Files modified:** drive_tui.py, c5.sh
- **Commit:** `988c26c` for the driver, `8a9ec09` for c5.sh

**3. [Rule 1 - Bug] The driver wrote `__pycache__` into the repository**
- **Found during:** Task 1 verify. The run stopped at `pair-v3` with `the working tree is not clean`.
- **Fix:** `sys.dont_write_bytecode` before the import, plus `-B` on every Python call. The stray directory, which this run created, was removed.
- **Commit:** `d941cae`

**4. Execution shape.** The scripts were developed in a scratch copy with `C5_REPO` pointing here, because `head` refuses a working tree with untracked files. The verifies ran from the committed copies afterwards. Before committing, the O5 and O9 two-file checks were folded into one line each, so `refuse` prints exactly nine O lines. D0, which checks schema 4 before the README step, was added beyond the plan's D1 to D7.

## Observations for later plans

- **Daemon file migration:** a v2 daemon file holds `main` rows only, so the HEAD daemon's migration of a real v2 daemon file reports `no default rows moved`. Only the TUI file reported `moved 1 default row`. The migration in `baude-core/src/migration.rs` targets `PrimaryDefault` rows only, and the clone-shape daemon test `migration_tracer_daemon_restore_saves_schema_4` asserts a live `not_created` default rather than a moved row. Plan 26-07's live judgment of the daemon notice should expect this. Plan 26-04's init-shape daemon test, which reports `Moved`, may be starting from a row shape v2 never wrote. That is worth checking against these real files when 26-08 reruns the drills; it is not established here as a defect.

## Self-Check: PASSED

- FOUND: scripts/c5.sh, scripts/drive_tui.py, scripts/screen.py
- FOUND commits `988c26c`, `d941cae`, `8a9ec09` on HEAD
- Acceptance greps: `alive_before_quit` 4, `--deadline` 3, `--wait-marker` 4, `lstart` 8, `BUILT_FROM` 14, `repository admission failed: ` 3, `8642` 2, the v2.9.0 refusal text 1, `c5-saved-clone` 2, `neutral` 5, `agent-mark` 9, `PAIR_FROM` 8, `def replay` 2
