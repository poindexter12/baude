---
phase: 26-validation-and-v3-0-0-release
plan: "07"
subsystem: release-validation-live-check
status: complete
tags: [criterion-2, live-state, read-only, route-b, fixture-realism, REL-03]
requires:
  - plan 26-01 and 26-02, the migration outcomes, the i modal migration row and the GET /rows default and migration objects the verdict reads
  - plan 26-06, c5.sh pair-v2 and head, drive_tui.py and screen.py, and the finding that a real v2 daemon file holds only main rows
provides:
  - scripts/check-live-migration.py with baseline, preflight, destination, archive, before, after and verdict-self-test modes
  - scripts/live-daemon-capture.sh, the daemon launch the owner and the rehearsal share
  - scripts/rehearse-live-check.sh, the end-to-end rehearsal on scratch pairs
  - 26-AUDIT-BASELINE.md, nine candidates by stable id, pending owner disposition
  - the private baseline at ~/.local/state/baude-v3-live, mode 0700, never committed
affects:
  - plan 26-10, which runs preflight, archive, before, the launches and after against live state
  - plan 26-08, which rejudges the snapshot with the candidate's checker and cleans rehearsal-* directories
  - plan 26-13, which freezes its redaction tokens from the private baseline
tech-stack:
  added: []
  patterns:
    - verdict derived from production's own default description on the run that migrated, cross-checked against the saved rows, never predicted
    - stable ids from file and row, and a record that refuses to be overwritten
    - archive created O_CREAT|O_EXCL|O_NOFOLLOW under a directory descriptor matched by device and inode
    - checker output echoed indented by the rehearsal, so an expected refusal never reads as a rehearsal failure
key-files:
  created:
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/check-live-migration.py
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/live-daemon-capture.sh
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/rehearse-live-check.sh
    - .planning/phases/26-validation-and-v3-0-0-release/26-AUDIT-BASELINE.md
  modified: []
decisions:
  - The rehearsal sets the daemon row's role to primary_default in its schema 3 bytes, because no v2 daemon writes that role and the daemon launch route needs an audit id to be exercised; the release-written bytes are kept and baselined separately, listing only the TUI id
  - The live baseline lists nine candidates, all in TUI stores; daemon stores hold none, so plan 26-10's capture line is expected to be empty
  - The rehearsal echoes each checker call indented, so only an expectation that does not hold prints a line starting REHEARSAL FAIL
  - A repository whose recorded heads cannot be read gets reason code unreadable rather than being silently dropped
metrics:
  duration: 36min
  completed: 2026-12-08
actuals:
  tokens: 23850
  tasks: 3
  commits: 6
plan_head_before: 4712acdac15f7666e68ae028646aa7bea454e7a4
plan_head_after: 431b6d681c07e5dfaa01d1b076dd1553e4235917
---

# Phase 26 Plan 07: The read-only live migration check, rehearsed on every outcome Summary

`check-live-migration.py` judges the owner's one-way migration from what that run itself showed: the `i` modal's default and migration rows for a TUI store, `GET /rows` for a daemon store, cross-checked against the rows the run saved, its notice or log line, the tarball and the `.schema3.bak` files. It never runs baude or bauded. This is Route B, so there is no preview. The rehearsal drove it end to end on scratch pairs that released v2.9.0 wrote and the HEAD build migrated. All eight outcome kinds were derived from real migrated files. Every damage, stale, unlaunched, record and disposition case was refused by name. The live baseline then recorded nine candidates read-only under ids no rerun can reassign.

## What changed

| Commit | Task | Change |
|---|---|---|
| `b921c47` | 1 | `check-live-migration.py` with every mode, `live-daemon-capture.sh`, and the rehearsal's `moved` section |
| `0678c39` | 2 | `verdict_self_test` renamed to the plan's name, an empty `capture:` printed bare, and the rehearsal sections `self-test`, `unresolved`, `read-only`, `rejudge`, `damage`, `unlaunched`, `stale` and `dispositions` |
| `f566587` | 3 | rehearsal sections `preflight`, `destination` and `archive` |
| `f655396` | 3 | timezone-aware UTC stamps, because the owner's `python3` is 3.15, which warns on `utcnow` |
| `d8bf342` | 3 | `26-AUDIT-BASELINE.md` |
| `431b6d6` | 3 | `mode_archive` renamed `archive_mode`, so the acceptance grep for `def archive` finds the handler |

The preflight, destination and archive modes landed in Task 1's commit, because `before` repeats the preflight checks and the tracer's archive step needs the destination rule. Task 3 rehearsed them.

## Route B, and what the check reads

- **No binary from the check.** `grep -n subprocess` lists four calls. Lines 333 and 342 run git: `git -C <repo> <read>` and `git --version`, the second for `before`'s version hash. Line 453 runs `pgrep -x baude` or `bauded`, inside `preflight` and `before` only. Line 548 runs `/usr/bin/tar -czf - -C <parent> <base>` inside `archive`, with stdout set to the exclusive file descriptor.
- **Writes.** Every `open(` and `os.open` was checked:
  - Reads: `read_bytes` at 226, `sha_file` at 236, the dispositions hash at 813, `tarfile.open` read-only at 396 and 590, and the archive reopened `O_RDONLY|O_NOFOLLOW` at 565 and 569.
  - Writes: `write_private` at 204, `O_TRUNC|O_NOFOLLOW` mode 0600, used for files under the private directory and for `--out` and `--private-log`. The `--md` table at 740 and 741. The archive name under its directory descriptor at 519 and 530, `O_DIRECTORY|O_NOFOLLOW` then `O_CREAT|O_EXCL|O_NOFOLLOW`.
  - `guard_output` refuses any `--md`, `--out` or `--private-log` path inside the config directory.
- **Never opened:** `daemon-vapid.json`. The tarball is read in memory, and only `baude/<state file>` members go through `extractfile`.
- **Proven read-only.** The `read-only` section runs `after` against a `chmod -R a-w` copy of the migrated config, and it passes.

## Verify results, final HEAD `431b6d6`, exit codes captured directly

| Command | Exit | Notes |
|---|---|---|
| `bash scripts/rehearse-live-check.sh` at `b921c47`, Task 1 | 0 | `rehearsal: PASS`, no line starting `REHEARSAL FAIL` |
| the same at `0678c39`, Task 2 | 0 | adds `verdict-self-test: PASS kinds=8 refusals=10` |
| the same at `f566587`, Task 3 | 0 | `secret-url-probe` 0 times in the output |
| the same at `d8bf342` | 0 | 0 FAIL lines, 0 probe hits |
| the same at `431b6d6` | 0 | 0 FAIL lines, 0 probe hits, `verdict-self-test: PASS kinds=8 refusals=10`, no cleanup line |
| `python3 -I check-live-migration.py baseline --config "$HOME/.config/baude" --md 26-AUDIT-BASELINE.md` | 0 | `baseline: PASS`, live state hashes unchanged, compared with `cmp` |
| `after` and `verdict-self-test` under the owner's Python 3.15 with `-W error` | 0 | `live check: PASS` and `verdict-self-test: PASS kinds=8 refusals=10` |

Each verify rebuilt the HEAD binaries with `c5.sh head` for its own commit, 60 to 64 s incrementally. After each run `pgrep -f baude-c5` found no process. The rehearsal's EXIT trap would have stopped any process whose command line names a `rehearsal-` directory, and it reported none.

## Task 1: the moved pair end to end

`c5.sh pair-v2 v2.9.0` built `rehearsal-moved`, with `tui_key=1` and `daemon_key=1`. The release-written bytes, kept in `v2-release-bytes/`, baseline to one candidate only: `state-c5.json:1 place=main baude-made=no reason=off-recorded-head`, with `candidates 1 tui=1 daemon=0`. That matches 26-06: the v2 daemon wrote `main`. The daemon row's role was then set to `primary_default` in the schema 3 bytes, as the deviation below explains, and baseline listed both ids.

`before --expect-audit 2`, run in the pair's `env -i` environment:

```
REHEARSAL launch: daemon-state-c5.json,state-c5.json
REHEARSAL observe: state-c5.json:1
REHEARSAL capture: daemon-state-c5.json
REHEARSAL before: PASS
```

The launches ran the HEAD TUI through `drive_tui.py ... quit --wait-first 'backup at' --deadline 60` from the clone. The rendered notice line was saved as `notice-state-c5.json.txt`. Then `live-daemon-capture.sh` printed `capture: PASS daemon-c5`. The clone's `GET /rows` entry was `default=not_created branch=main migration=none why=no`, and the TUI's observation line was written from it. Notices, kept in the private log only:

- TUI: `moved 1 default row to their default branch; backup at <pair>/xdg/baude/state-c5.json.schema3.bak`
- daemon: `state migration: moved 1 default row to their default branch; backup at <pair>/xdg/baude/daemon-state-c5.json.schema3.bak`

`after`:

```
REHEARSAL checker <sha256 of the script>
REHEARSAL PASS covered
REHEARSAL PASS schema4 / backup-present / backup-equals-tarball / tarball-equals-before / no-temp, for both files
REHEARSAL PASS git-unchanged
REHEARSAL PASS head-unchanged daemon-state-c5.json:1
REHEARSAL PASS head-unchanged state-c5.json:1
REHEARSAL PASS verdict daemon-state-c5.json:1 not-created
REHEARSAL PASS verdict state-c5.json:1 not-created
REHEARSAL PASS migration-line, why and observed for both ids; notice for both files
REHEARSAL RECOVERY tarball-readable PASS, tarball-member and backup PASS for both files
REHEARSAL live check: PASS
```

A rerun of `baseline` on `v2-bytes` into a fresh private directory listed `daemon-state-c5.json:1 state-c5.json:1`, the same ids. A rerun into the first private directory printed `FAIL baseline-exists` and exited 1.

## Task 2: every kind, the unresolved pair, rejudge and refusals

`verdict-self-test --pair rehearsal-moved`, on the pair's real `v2-bytes/state-c5.json` and migrated `state-c5.json`:

```
PASS self-test kind not-created / same-row / moved / held / unusable-holder / removed / unresolved / left
PASS self-test refuses checkout-without-primary verdict
PASS self-test refuses checkout-other-branch verdict
PASS self-test refuses not-created-with-primary verdict
PASS self-test refuses removed-still-primary verdict
PASS self-test refuses unresolved-demoted verdict
PASS self-test refuses held-migration-none migration-line
PASS self-test refuses none-migration-none migration-line
PASS self-test refuses held-why-no why
PASS self-test refuses daemon-checkout-key-other verdict
PASS self-test refuses observation-word observed
verdict-self-test: PASS kinds=8 refusals=10
```

Each refusal requires its named check to be the only one that fails.

- **unresolved:** `remote set-head origin -d` and `update-ref -d refs/remotes/origin/main` were run in the clone. `GET /rows` gave `default=unresolved branch=- migration=none why=yes`. `after` printed `PASS verdict state-c5.json:1 unresolved`, the same for the daemon id, `PASS clause daemon-state-c5.json:1` and `live check: PASS`. The daemon line's head was `state upgraded to schema 4; no default rows moved; left 1 as it was`, followed by `; left c5-saved-clone: the default branch cannot be resolved: ...`.
- **read-only:** `after` on a `chmod -R a-w` copy exited 0 with `live check: PASS`.
- **rejudge:**
  - `--snapshot <private>/after-snapshot` passed with `PASS snapshot`.
  - With `git branch rehearsal-after-snapshot` present in the clone, `--rejudge` still passed, printing `rejudge` after the checker line.
  - After one byte of the snapshot's backup was changed, `--rejudge` failed `backup-equals-tarball state-c5.json`.

Negative cases, every one exit 1. Each runs on fresh copies of the migrated config and its private records, and every FAIL line it printed is listed:

| Case | FAIL lines |
|---|---|
| backup bytes replaced | `backup-equals-tarball state-c5.json` |
| backup deleted | `backup-present state-c5.json`, `backup-equals-tarball state-c5.json` |
| empty `.state-c5.json.schema4.tmp-rehearsal` | `no-temp state-c5.json` |
| `git branch rehearsal-stray` | `git-unchanged` |
| `git switch -c rehearsal-head` | `git-unchanged`, `head-unchanged daemon-state-c5.json:1`, `head-unchanged state-c5.json:1` |
| `--files state-c5.json` | `covered`, `unlaunched-unchanged daemon-state-c5.json` |
| `--files` plus `state-other.json` | `covered`, then the per-file checks for the absent file |
| tarball rebuilt with one byte changed | `backup-equals-tarball state-c5.json`, `tarball-equals-before state-c5.json` |
| audited TUI row set to `primary_default`, observed `not_created` | `verdict state-c5.json:1` |
| TUI observation line removed | `observed state-c5.json:1` |
| `daemon-c5.rows.json` deleted | `observed daemon-state-c5.json:1` |
| `notice-state-c5.json.txt` deleted | `notice state-c5.json` |
| `state migration: ` line removed from `daemon-c5.err` | `notice daemon-state-c5.json` |
| notice head rewritten to `state upgraded to schema 4; no default rows moved` | `notice state-c5.json` |
| **unlaunched**: daemon id `exclude rehearsal-unlaunched`, `before --expect-audit 1` printing `launch: state-c5.json` and a bare `capture:`, TUI-only launch, one byte appended to the daemon file with `printf ' ' >>` | `unlaunched-unchanged daemon-state-c5.json`, with `PASS covered` and `PASS verdict state-c5.json:1 not-created` |
| **stale**: one byte appended to `state-c5.json` after `before`, both routes launched | `backup-equals-tarball state-c5.json` |
| dispositions missing the daemon id | `dispositions daemon-state-c5.json:1`, `dispositions audit-count` |
| the daemon id left as `?` | `dispositions daemon-state-c5.json:1`, `dispositions audit-count` |
| both `audit` with `--expect-audit 3` | `dispositions audit-count` |
| a copy with the audited TUI row deleted | `missing state-c5.json:1`, `tarball-member state-c5.json` |

## Task 3: preflight, destination, archive, and the live baseline

Preflight on a scratch config and a scratch binary:

| Case | Result |
|---|---|
| clean, `--rehearsal` | `preflight: PASS`, with `SKIP no-baude-process` and `SKIP no-bauded-process` |
| `BAUDE_DAEMON_URL=http://secret-url-probe` | `FAIL daemon-url-env` |
| `BAUDE_AUTO_DAEMON=1` | `FAIL auto-daemon-env` |
| `config.json` `daemon_url` | `FAIL config-daemon-url` |
| `config.json` `auto_daemon: true` | `FAIL config-auto-daemon` |
| `config.json` `workspaces.c5.daemon_url` | `FAIL workspace-daemon-url c5` |
| wrong `--sha256` | `FAIL binary` |
| no `--rehearsal`, scratch `XDG_CONFIG_HOME` | `FAIL xdg`, plus `FAIL no-baude-process`, because the owner's 2.9.0 TUI is running, which plan 26-10's checklist covers |
| `before` on a schema 3 copy, clean environment | `before: PASS` |
| the same `before` under `BAUDE_DAEMON_URL` | `FAIL daemon-url-env` |

No preflight or before log contains `secret-url-probe`. Neither does the rehearsal's own output.

Destination:

- A fresh directory passed with `--create`, mode 700.
- A directory inside `--deny-extra`, the symlink `<scratch>/link` into that root, and `<scratch>/link/sub` with `--create` each failed `destination-denied`.
- A regular file failed `destination-not-dir`, its bytes unchanged.
- No failing case created anything.

Archive:

- `planted.tgz`, a symlink to a scratch file, failed `archive-exists`. The link and its target's sha256 were unchanged.
- An existing `taken.tgz` failed `archive-exists`, its bytes unchanged.
- A `--config` that does not exist failed `archive-tar` and left no `broken.tgz`.
- `--dir` inside a denied root failed `destination-denied` and created nothing. No failing case wrote `tarball.txt`.
- A clean run passed `archive-exclusive`, `archive-mode` and `archive-member` for both files. The file is mode 600, `tar -tzf` lists `baude/state-c5.json`, and `tarball.txt` holds its resolved path.

**Live baseline**, read-only, after the whole rehearsal passed. The default private directory `~/.local/state/baude-v3-live` was created mode 700. `BAUDE_LIVE_PRIVATE` was unset, checked without printing a value. The run wrote `audit-baseline.json`, `audit-baseline.md` and `dispositions.template.txt`, all mode 600. The sha256 of every live state file was the same before and after the run, and no `.schema3.bak` or `tmp-` entry appeared.

```
candidate state-ado.json:1 place=linked baude-made=no reason=off-recorded-head
candidate state-iarx-com.json:1 place=linked baude-made=yes reason=off-recorded-head
candidate state-iarx-com.json:72 place=linked baude-made=yes reason=off-recorded-head
candidate state-iarx-com.json:79 place=main baude-made=no reason=off-recorded-head
candidate state-iarx-com.json:81 place=main baude-made=no reason=off-recorded-head
candidate state-marketplaces.json:2 place=main baude-made=no reason=off-recorded-head
candidate state-marketplaces.json:3 place=main baude-made=no reason=off-recorded-head
candidate state-marketplaces.json:67 place=main baude-made=no reason=off-recorded-head
candidate state-poindexter12.json:130 place=main baude-made=no reason=off-recorded-head
candidates 9 tui=9 daemon=0
baseline: PASS
```

That is nine candidates, nine from TUI stores and none from daemon stores. Twelve state files were read, all at schema 3. The comparison with 26-RESEARCH.md's table is in `research-compare.txt` in the private directory, mode 600. It matches all nine research rows, the eight audit rows plus row `9?`, with no id only on one side and every repository name equal. The owner's dispositions file therefore needs eight `audit` lines and one `exclude`, most likely for the `9?` row, which research marks as a stale recorded head. That choice is the owner's at plan 26-10.

Acceptance greps:

| Check | Count |
|---|---|
| `pending owner disposition` | 1 |
| ids matching the stable-id pattern | 9 |
| the two repository names the criterion greps for, in the private `audit-baseline.md` | 2 |
| `stat -f '%Lp'` of the private directory | 700 |
| `def verdict` | 2 |
| `def preview`, `def expected_default` | 0 each |
| `O_EXCL` | 1 |
| `O_NOFOLLOW` | 5 |
| `def verdict_self_test` | 1 |
| `unusable-holder` | 4 |
| `same-row` | 3 |
| `def destination` | 1 |
| `def archive` | 1 |
| `/rows` in the capture script | 3 |
| `8642` in the capture script | 2 |
| `rehearsal-unlaunched` | 3 |
| `--rejudge` | 2 |
| `printf ' ' >>` | 2 |
| `secret-url-probe` in the rehearsal script | 6 |
| `planted.tgz` | 3 |

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Fixture] The moved pair's daemon file holds no candidate as v2.9.0 writes it**
- **Found during:** Task 1, planned from 26-06's observation
- **Issue:** the plan expects `baseline` on the moved pair to list a TUI id and a daemon id. A v2 daemon saves the clone's row as `main`, so the release-written daemon file holds no `primary_default` row and no candidate. The daemon launch route and the `GET /rows` verdict would then go unexercised.
- **Fix:** `new_pair` keeps the release bytes in `v2-release-bytes/` and baselines them on their own, requiring only the TUI id. It then sets that one row's role to `primary_default` in the schema 3 daemon file and in `v2-bytes/`, so every backup comparison holds. The HEAD daemon migrates it as `moved 1 default row`, and `GET /rows` shows `not_created` on `main`. The edit gives a shape no released daemon writes. It exists only so the checker's daemon route gets tested, and the comment in the script says so. The live baseline confirms the realistic case: no daemon store holds a candidate.
- **Commit:** `b921c47`

**2. [Rule 3 - Blocking] Development outside the repository**
- **Issue:** `c5.sh head` refuses a working tree with untracked files.
- **Fix:** the scripts were developed in a scratch copy with `C5_REPO` pointing here, then copied in and committed. Every verify above ran the committed copy after its commit. One verify at `f655396` was refused by `head`, because the uncommitted baseline table made the tree dirty. It reran green after `d8bf342`.

**3. [Rule 1 - Bug] `utcnow` deprecation on the owner's Python 3.15**
- **Fix:** `datetime.now(timezone.utc)`, which gives the same text on 3.9 and 3.15. `after` and `verdict-self-test` were rerun under 3.15 with `-W error`.
- **Commit:** `f655396`

**4. [Rule 2 - Correctness] Reason code `unreadable`**
- **Fix:** `baseline` marks a repository whose recorded remote heads cannot be read `unreadable` instead of `no-recorded-head`, so a missing repository is visible. No live candidate has it.

**5. Naming.** FAIL lines carry the file or id after the check name, for example `FAIL backup-equals-tarball state-c5.json`, so a multi-file run says which file failed. `preflight` accepts `--rehearsal` hidden from its help: Task 3 relies on it for `xdg` and the process checks, which the truth statement about other modes does not contradict. The rehearsal adds `TERM` and `CLAUDE_CONFIG_DIR` to the launch environment, as c5.sh does, so the session gate stays in scratch. `live-daemon-capture.sh` passes `--noproxy '*'` to curl, so a proxy variable cannot redirect the loopback GET.

## Notes for later plans

- **26-10:** `capture:` will print empty on live state, since no daemon store holds a candidate. `preflight` fails `no-baude-process` while any 2.9.0 TUI runs. The live state files' sha256 at baseline time sit in `audit-baseline.json`.
- **26-13:** the committed table names the workspace state filenames, which the ids require, and no repository, path or branch. The private `audit-baseline.json` holds the tokens to freeze.
- **26-08:** the rehearsal leaves `rehearsal-*` directories, `rehearsal-logs` and `rehearsal-private` under the c5 root, all removed by the next run.

## Known Stubs

None.

## Threat Flags

None. The check adds no endpoint and no auth path. Its file access matches the threat model's T-26-17, T-26-18, T-26-50 and T-26-62 mitigations.

## Self-Check: PASSED

- FOUND: scripts/check-live-migration.py, scripts/live-daemon-capture.sh, scripts/rehearse-live-check.sh, 26-AUDIT-BASELINE.md
- FOUND commits `b921c47`, `0678c39`, `f566587`, `f655396`, `d8bf342`, `431b6d6` on HEAD
- FOUND the private directory at mode 700 with `audit-baseline.json`, `audit-baseline.md`, `dispositions.template.txt` and `research-compare.txt`, all mode 600
- A count-only scan for private tokens from the private baseline found none in this summary or the committed table
