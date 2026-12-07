---
phase: "26"
slug: "validation-and-v3-0-0-release"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-07"
revised: "2026-12-07, cycle 2 review 16a7d47"
---

# Phase 26 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `#[test]` under cargo-nextest 0.9.150, the CI pin; doctests under `cargo test --doc`; the PWA's node:test suites through `scripts/check-web-suites.sh`; phase scripts in `.planning/phases/26-validation-and-v3-0-0-release/scripts/`, bash and Python standard library only, for the released-binary drills, the live check with its production preview, preflight and destination check, the history scan and scrub, and the release text with its notes, merged and release-tree modes |
| **Config file** | `scripts/gate.sh`, `.github/workflows/ci.yml`; release behavior in `release-please-config.json`, `.github/workflows/release-please.yml` and `.github/workflows/release.yml` |
| **Quick run command** | the touched crate only: `cargo nextest run -p <crate> -E '<filter>'`, for example `cargo nextest run -p baude-core -E 'test(migration::)'`; `bash scripts/check-web-suites.sh` for the PWA |
| **Full suite command** | `scripts/gate.sh`, then `scripts/gate.sh --linux`, in order with exit codes captured directly, each between two clean-tree and same-commit checks, in plan 26-08 only, on the commit that is pushed |
| **Private evidence** | `${BAUDE_LIVE_PRIVATE:-$HOME/.local/state/baude-v3-live}`, mode 0700, outside the repository: the full audit baseline, the owner's dispositions, the preview copies and records, the `before` capture, the private logs, the scrub maps and the isolated 3.0 build; committed evidence names live rows by `<state filename>:<checkout key>` only, because the repository is public |
| **Estimated runtime** | about 60 seconds for a filtered run over real clones; a tag or HEAD archive build about 2.5 minutes; the drills, the rehearsals and a preview a few minutes once built; the history scrub under a minute; the macOS gate about 28 minutes and the Linux gate several minutes |

---

## Sampling Rate

- **After every task commit:** run that task's filter or script from the map below.
- **After every plan wave:** waves 1 to 5 run crate-scoped filters, the PWA suites, the matrix check and the phase scripts only; the full gates run once per candidate, in plan 26-08, which also deletes and rebuilds the drill pairs, reruns the drills, both rehearsals and the history check on that candidate.
- **Before `/gsd-verify-work`:** `scripts/gate.sh` and `scripts/gate.sh --linux` green on `gated_sha` between clean-tree checks; the drills, both rehearsals and the history check green on `gated_sha`; the PR's checks green; `live/after.txt` ending `live check: PASS` with eight `matches-preview` passes; the merged tree equal to the gated tree with `message_check` ok or owner-accepted; the release head proven metadata-only by `release-tree`; and tag v3.0.0 published on a tree equal to the approved release head, with the verified five assets, a four-entry checksum manifest, and notes that pass `check-release-text.py notes`.
- **Max feedback latency:** about 60 seconds for a task's filter; the drill, preview, scrub and gate tasks are long by nature and run once per candidate.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 26-01-01 | 01 | 1 | REL-03 | T-26-01, T-26-02, T-26-03 | held and removed defaults the migration demoted are `Demoted`, counted and named `demoted`; left means the migration changed none of the repository's rows; every head form pinned; names and paths verbatim while the fixed wording has no parenthesis; no `fatal:` | unit, integration on real clones, rendered TUI frame, daemon log | `cargo nextest run -p baude-core -E 'test(migration::)'`, `cargo nextest run -p baude -E 'test(migration_)'`, `cargo nextest run -p bauded -E 'test(migration_)'` | ✅ extend migration tests; ❌ removed shape, message-forms and verbatim tests created by 26-01 | ⬜ pending |
| 26-01-02 | 01 | 1 | REL-03 | T-26-02, T-26-35 | the RED commit compiles with ui.rs already on `migration_note`; the `i` modal labels a demoted repository `demoted` and a left one `left as it was`; the note survives a recheck proven by a newer `checked_at_ms` and clears on a real change | integration, rendered 120-column frame | `cargo nextest run -p baude --no-run` at RED, `cargo nextest run -p baude -E 'test(migration_shapes_) \| test(migration_own_file_)'`, `cargo nextest run -p baude -E 'test(migration_) \| test(default_row_)'` | ✅ app tests; ❌ survival test created by 26-01 | ⬜ pending |
| 26-02-01 | 02 | 2 | REL-03 | T-26-05, T-26-35 | GET /rows, read before any poll, serves `demoted` for held and removed and `left` for a gather failure; the note survives a poll proven by a newer `default_checked_at_for_test` and clears on a real change; reasons are public text only | integration, HTTP over real clones | `cargo nextest run -p bauded -E 'test(migration_shapes_) \| test(migration_own_file_) \| test(migration_rows_)'`, `cargo nextest run -p bauded -E 'test(migration_) \| test(default_row_)'` | ✅ api tests; ❌ removed and survival tests created by 26-02 | ⬜ pending |
| 26-02-02 | 02 | 2 | REL-03 | T-26-04, T-26-06 | the PWA label is a constant chosen by state, a hostile state renders no markup, the reason is escaped; cache `baude-v13` pinned | node:test, HTTP | `bash scripts/check-web-suites.sh`, `cargo nextest run -p bauded -E 'test(service_worker_shell_matches_served_assets)'` | ✅ PWA suite; ❌ demoted test created by 26-02 | ⬜ pending |
| 26-03-01 | 03 | 2 | REL-03 | T-26-07, T-26-08 | every walk transition on a clone and a `git init` repository through `tick_now` and the production Enter, asserted on the saved file, porcelain and refs, each test with a behavior-changing control | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_pinning_walk_/)'` | ❌ created by 26-03 | ⬜ pending |
| 26-03-02 | 03 | 2 | REL-03 | T-26-07, T-26-08, T-26-46 | the remote's answer, `trunk`, told apart from the `origin/main` fallback by an in-test unreachable control on both shapes; R2 to R7 on disk, the refusal's health and missing default included | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_online_add_/) \| test(online_add_)'` | ✅ extend five online-add tests; ❌ four e2e tests created by 26-03 | ⬜ pending |
| 26-03-03 | 03 | 2 | REL-03 | T-26-07, T-26-08 | schema 3 migration and default reuse on the `git init` shape, the migration test with a no-switch and a current-schema control | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_migration_/) \| test(/e2e_admission_/) \| test(migration_tracer_tui_)'`, then the plan regression filter | ❌ created by 26-03 | ⬜ pending |
| 26-04-01 | 04 | 3 | REL-03 | T-26-09, T-26-10 | the `git init` shape migrates in the core and the daemon; the daemon's migration-boundary report and first `GET /rows`, read before any poll, show the transition; a current-schema control leaves no report and a no-switch control reports `Unchanged` | integration, real repositories | `cargo nextest run -p baude-core -E 'test(migration::tests::shape_init_)'`, `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | ❌ created by 26-04 | ⬜ pending |
| 26-04-02 | 04 | 3 | REL-03 | T-26-09, T-26-10 | the daemon walks every pinning transition on the `git init` shape; GET /rows, the saved role and branch and Git agree after each step | integration, HTTP over a real repository | `cargo nextest run -p bauded -E 'test(/e2e_daemon_/)'`, then the daemon regression filter | ❌ created by 26-04 | ⬜ pending |
| 26-05-01 | 05 | 2 | REL-03 | T-26-11, T-26-13 | README Upgrading to 3.0 states the three breaking changes in README's own online cases, a silent remote and an unfetched default keeping a verified recorded HEAD and refusing only when nothing is recorded, the backup, older-binary refusal, the downgrade without deleting locks, where each surface shows a migration reason, and the remote TUI limit; line 25 fixed | docs check | the `upgrade-section-ok` awk and grep chain in 26-05 Task 1 | ✅ README.md | ⬜ pending |
| 26-05-02 | 05 | 2 | REL-03 | T-26-11, T-26-12, T-26-47 | the squash text and the override block are identical by v17.6.0's substring extraction, the footer rebuilds as one note with every fragment, `verified recorded` and `when nothing is recorded` included, the split yields `feat!:` and `fix:` only, and no parenthesis nests | format guard, commit-message guard | `python3 -I .../scripts/check-release-text.py <squash> <body>`, `bash scripts/check-commit-message.sh` on both files and the title | ❌ created by 26-05 | ⬜ pending |
| 26-05-03 | 05 | 2 | REL-03 | T-26-47, T-26-59 | `notes` requires identical 3.0.0 sections with the approved bullets; `merged` requires the curated squash message; `release-tree` admits only release metadata over a feature merge; all proven by mutation, `release-tree` also on release 2.9.0's real metadata commit | script self-test, real release | `python3 -I .../scripts/check-release-text.py --self-test <squash> <body>`, `... release-tree --repo . e02ba91 7dcdac3 --version 2.9.0` | ❌ created by 26-05 | ⬜ pending |
| 26-06-01 | 06 | 3 | REL-03 | T-26-14, T-26-15, T-26-16, T-26-56 | released v2.8.1 refuses a file the migration wrote: TUI first frame, `n` admission failure, daemon block, startup save-guard line, 503, both alive, bytes unchanged; pair steps wait for `c5-saved-clone` and `backup at`; the release reopens its own saved session; pairs bound by `PAIR_FROM`; scratch only | scripted drill, real released binary | `bash .../scripts/c5.sh refuse v2.8.1` | ❌ created by 26-06 | ⬜ pending |
| 26-06-02 | 06 | 3 | REL-03 | T-26-14, T-26-15, T-26-45, T-26-56 | released v2.9.0 refuses the same way with its recorded `n` text; the README copy-back restores the saved session on both surfaces from a neutral launch directory, the TUI reopen recorded by `agent-mark` as in the v2-bytes control and absent in the negative control | scripted drill, real released binary | `bash .../scripts/c5.sh refuse v2.9.0`, `... c5.sh downgrade v2.9.0`, `... c5.sh refuse v2.8.1` | ❌ created by 26-06 | ⬜ pending |
| 26-14-01 | 14 | 3 | REL-03 | T-26-07, T-26-08, T-26-55 | the criterion 1 matrix names a TUI test per route and shape; a default held by another workspace on the `git init` shape | integration, App over real repositories | `cargo nextest run -p baude -E 'test(e2e_default_held_by_another_workspace_on_an_init_repository)'` | ❌ created by 26-14 | ⬜ pending |
| 26-14-02 | 14 | 3 | REL-03 | T-26-07, T-26-08 | removed, detached, recorded, stale and unfetched-but-recorded defaults on the `git init` shape, each with a control | integration, App over real repositories | the five-test filter in 26-14 Task 2 | ❌ created by 26-14 | ⬜ pending |
| 26-14-03 | 14 | 3 | REL-03 | T-26-07, T-26-08, T-26-55 | `origin/main` and `origin/master` fallbacks and the `set-head` refusal on a clone without a recorded HEAD, the unfetched refusal on both shapes; every matrix test exists and passes | integration, matrix check | the five-test filter, the `matrix-tests-exist` check and the matrix filter in 26-14 Task 3 | ❌ created by 26-14 | ⬜ pending |
| 26-07-01 | 07 | 4 | REL-03 | T-26-17, T-26-18, T-26-37, T-26-48 | one scratch pair end to end: stable ids, dispositions, a production preview whose Git capture is unchanged, `before`, the launch through both routes, `after` matching the preview; a rerun reassigns no id; the source config is never written | scripted rehearsal | `bash .../scripts/rehearse-live-check.sh` | ❌ created by 26-07 | ⬜ pending |
| 26-07-02 | 07 | 4 | REL-03 | T-26-17, T-26-19, T-26-49 | the unresolved outcome passes; damage, stale inputs, a different shell, incomplete dispositions and an audit count other than expected each fail by name; byte changes, never `touch`; read-only proof | scripted rehearsal | `bash .../scripts/rehearse-live-check.sh` | ❌ created by 26-07 | ⬜ pending |
| 26-07-03 | 07 | 4 | REL-03 | T-26-18, T-26-50 | `preflight` refuses every daemon source, a moved config root and a binary mismatch without printing a planted value; `destination` refuses denied roots and symlinks into them before writing; the live candidates are recorded read-only by stable id | scripted rehearsal, read-only against live state | `bash .../scripts/rehearse-live-check.sh`, `python3 -I .../scripts/check-live-migration.py baseline --config "$HOME/.config/baude" --md ...` | ❌ created by 26-07 | ⬜ pending |
| 26-13-01 | 13 | 5 | REL-03 | T-26-36, T-26-51, T-26-54 | a name added in an ancestor and removed at the tip is missed by a tip-only grep and caught by the history check; the scrub removes it with the tip tree unchanged and the backup ref still holding it | scripted rehearsal, synthetic repository | `bash .../scripts/rehearse-history-scrub.sh` | ❌ created by 26-13 | ⬜ pending |
| 26-13-02 | 13 | 5 | REL-03 | T-26-51, T-26-53 | the scrub refuses dirty trees, detached heads, published commits, merges and a token in a commit message; the tip is redacted; the scrub passes on a private clone of the real history | scripted rehearsal, real history clone | `bash .../scripts/rehearse-history-scrub.sh` | ❌ created by 26-13 | ⬜ pending |
| 26-13-03 | 13 | 5 | REL-03 | T-26-36, T-26-51, T-26-52 | this branch's unpublished history is scrubbed behind `refs/backup/26-pre-scrub-*` with five invariants; the history check passes; old ids mapped | history check, ref check | `python3 -I .../scripts/history-leak.py check ... --base origin/main --candidate HEAD`, the `scrub-landed` check | ❌ created by 26-13 | ⬜ pending |
| 26-08-01 | 08 | 6 | REL-03 | T-26-20, T-26-21, T-26-36, T-26-38 | the candidate is current with main, every commit and the release text pass the guards, the history check passes over everything the push carries, and the drills on freshly built pairs, both rehearsals and the focused filter pass on the candidate; live evidence carries automatically only across non-behavioral paths | guards, history check, drills, focused filter | `git fetch origin && test ... && echo branch-current`, `bash scripts/check-commit-message.sh --range origin/main..HEAD`, `history-leak.py check`, `c5.sh` runs, both rehearsals, the focused workspace filter | ✅ | ⬜ pending |
| 26-08-02 | 08 | 6 | REL-03 | T-26-20, T-26-38 | both gates pass on the candidate, each between clean-tree and same-commit checks; recorded as `gated_sha` | full gate, Linux image | the `tree-is-candidate` check four times, `scripts/gate.sh`, `scripts/gate.sh --linux` | ✅ | ⬜ pending |
| 26-08-03 | 08 | 6 | REL-03 | T-26-22, T-26-36 | the owner says go at a blocking human checkpoint, seeing the history check, the backup ref and id map, and on re-entry deciding the live-evidence carry | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-09-01 | 09 | 7 | REL-03 | T-26-23, T-26-24, T-26-39, T-26-57 | the resume state is named from GitHub, interrupted writes reconciled from intents, the base is current, only `.planning/` changed since the gate, the release text and checker equal the gated commit's, and the dry-run push with that state's lease succeeds | read-only remote checks | `only-planning-since-gate`, `release-text-is-gated`, `base-current`, `lease-target-matches`, the dry-run push | ✅ | ⬜ pending |
| 26-09-02 | 09 | 7 | REL-03 | T-26-23 | on first publication only, the owner chooses how the branch replaces merged PR #153's head | checkpoint:decision | none, owner choice | n/a | ⬜ pending |
| 26-09-03 | 09 | 7 | REL-03 | T-26-24, T-26-25, T-26-39, T-26-57 | the target and open PRs are rechecked before each write; an intent precedes each write; exactly `gated_sha` is pushed with the state's lease; one PR carries it with the gated title and body, auto-merge off | remote check | the `pr-head-is-gated` command in 26-09 Task 3 | ✅ | ⬜ pending |
| 26-10-01 | 10 | 8 | REL-03 | T-26-29, T-26-48 | required checks green and none failed on the PR; both 3.0 binaries built from an isolated archive of the gated commit; candidates rechecked by stable id; a dry-run preview on copies changes no Git state | CI watch, build identity, dry run | `gh pr checks "$N" --required --watch`, the `build-is-gated` and `dry-run-ready` checks | ✅ | ⬜ pending |
| 26-10-02 | 10 | 8 | REL-03 | T-26-26, T-26-27, T-26-28, T-26-40, T-26-49 | the owner dispositions every candidate with exactly eight `audit`, passes `preflight` and the authoritative `preview`, writes the tarball only after `destination` passed, passes `before`, and launches every file on the `launch:` list through the TUI or the daemon | checkpoint:human-action | none, owner reply naming files and reason rows | n/a | ⬜ pending |
| 26-10-03 | 10 | 8 | REL-03 | T-26-26, T-26-27, T-26-28, T-26-41 | every audited row equals production's preview and shows its reason when it has one, every launched file's backup equals the tarball, every unlaunched file is unchanged, Git is unchanged, and a failure is reported with exact RECOVERY lines | read-only check against live state, history check | `test -f <private>/before.json && grep -c 'live check: PASS' .../live/after.txt`, `history-leak.py check` | ❌ created by 26-10 | ⬜ pending |
| 26-11-01 | 11 | 9 | REL-03 | T-26-31, T-26-42, T-26-58 | the PR is ready on `gated_sha` with no failed check, main has not moved, no other auto-merge or release PR is pending, and the body GitHub holds passes the gated checker; the owner's one command checks main and pins the head | remote check | `gh pr checks "$N" --required`, the `handoff-ready` and `merge-window-clear` checks | ✅ | ⬜ pending |
| 26-11-02 | 11 | 9 | REL-03 | T-26-30, T-26-42 | the owner squash-merges with the guarded command; no dialog | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-11-03 | 11 | 9 | REL-03 | T-26-31, T-26-42 | the merged tree equals the gated tree and its parent is `base_at_handoff`; `message_check` is `ok`, or the phase holds for the owner; release-please's run succeeds and `chore(main): release 3.0.0` exists | remote check | the `feature-pr-merged` and `merged-tree-is-gated` commands, `check-release-text.py merged`, `gh run watch <id> --exit-status` | ✅ | ⬜ pending |
| 26-12-01 | 12 | 10 | REL-03 | T-26-32, T-26-33, T-26-43, T-26-59 | on its final head the release PR proposes 3.0.0, is labelled major and manual, auto-merge off, all four artifact-readiness builds succeeded, its notes equal the approved text, main still equals `merge_commit` and the head adds only release metadata | remote check, notes and tree comparison | the `release-pr-gated` and `release-builds-green` commands, `check-release-text.py notes` and `release-tree` from the gated checker | ✅ | ⬜ pending |
| 26-12-02 | 12 | 10 | REL-03 | T-26-34, T-26-59 | the owner merges the release PR by hand with the guarded command pinned to `release_head` | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-12-03 | 12 | 10 | REL-03 | T-26-33, T-26-43, T-26-59 | tag v3.0.0 on the release merge commit whose parents and tree are the approved ones, a published Release whose notes pass `notes`, a four-entry manifest then all four archives verified, host binaries reporting 3.0.0, main's manifest at 3.0.0 | remote check, downloaded assets | the `release-published`, `manifest-3.0.0`, `assets-verified` and `tag-tree-is-approved` commands, `check-release-text.py notes` on the Release body | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `baude-core/src/migration.rs`: `shape_removed_default_that_followed_is_demoted`, `message_heads_join_moved_demoted_and_left_with_semicolons` and `message_keeps_user_names_and_paths_verbatim`, written RED first by 26-01 Task 1
- [ ] `baude/src/app.rs`: `migration_shapes_a_demoted_note_survives_an_unchanged_recheck`, written RED first by 26-01 Task 2, in a RED commit that compiles
- [ ] `bauded/src/api.rs`: `migration_rows_removed_default_is_served_as_demoted` and `migration_rows_demoted_note_survives_an_unchanged_poll`, written RED first by 26-02 Task 1
- [ ] `bauded/web/tests/removal-controller.test.js`: `migration_demoted_repository_shows_its_reason_line`, written RED first by 26-02 Task 2
- [ ] `baude/src/app.rs`: `admission_repo_on`, `advertise_trunk` and eight `e2e_` tests, 26-03; `admission_repo_cloned_on` and eleven `e2e_` tests, 26-14; `bauded/src/api.rs` and `baude-core/src/migration.rs`: three init-shape tests, 26-04
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/26-CRITERION-1-MATRIX.md`, 26-14 Task 1
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/check-release-text.py` with its guard, `notes`, `merged`, `release-tree` and `--self-test`, 26-05 Tasks 2 and 3
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/c5.sh`, `drive_tui.py` and `screen.py`, 26-06 Task 1, from the research drafts
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/check-live-migration.py` with `baseline`, `preview`, `before`, `after`, `preflight` and `destination`, and `rehearse-live-check.sh`, 26-07
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/history-leak.py`, `scrub-history.sh` and `rehearse-history-scrub.sh`, 26-13
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/26-AUDIT-BASELINE.md`, redacted, and the private `audit-baseline.json` and `.md`, captured read-only by 26-07 Task 3

The framework, nextest, node, Docker, the Linux gate image, `gh`, git with `filter-branch` and Python's standard library already exist; no install is needed.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| The owner says go before anything is pushed | REL-03, D-GATE-GO | The locked decision requires the owner's word | 26-08 Task 3: review the gated commit, the evidence table, both gate results, the release text, the history check, the scrub's backup ref and id map, and on re-entry the carry list; reply `go`, `go carry`, `rerun-live` or `hold` |
| How the branch replaces merged PR #153's head | REL-03 | A newly surfaced one-way door | 26-09 Task 2, first publication only: choose `lease-locked-name`, `new-branch-name` or `hold` |
| Which eight candidates are the audited rows | REL-03, D-LIVE, orchestrator decision 4 | Only the owner knows which rows the 2026-11-29 audit meant | 26-10 Task 2 step 1: one disposition per candidate in the private file, exactly eight `audit`, or `hold count` |
| First 3.0 launch on live state, criterion 2 | REL-03, D-LIVE | One-way migration of the owner's real state; only the owner launches it | 26-10 Task 2: `preflight`, the authoritative `preview`, `destination` then the 0600 tarball in one chain, `before`, then each file on the `launch:` list through the TUI or the daemon, pressing `i` on the reason rows; 26-10 Task 3 then judges it with the read-only `after` check |
| The owner squash-merges the v3.0 PR | REL-03, D-ONE-PR | No agent merges | 26-11 Task 2 with the one guarded command that checks main and pins the head; Task 3 proves the merged tree and holds on a message mismatch until the owner decides |
| The owner merges the 3.0.0 release PR | REL-03, criterion 4 | Majors are merged by hand | 26-12 Task 2 with the guarded command pinned to `release_head`, after the agent's read and `release-tree` in Task 1 |
| PWA on a paired phone shows `baude-v13` and the `demoted` line | REL-03, D-IN01 | Service-worker replacement and mobile rendering cannot be observed from node:test | Deferred out of this phase and not a v3.0.0 gate, per review 26-02 MEDIUM cycle 2: the note lives in the daemon's memory, seeded only by the run that migrates the file, so the owner opens the paired PWA during the first installed 3.0.0 daemon run on a schema 3 file; the automated stand-ins are the 26-02 node test, the cache pin and `migration_rows_demoted_note_survives_an_unchanged_poll` |

Everything else in the phase has an automated command; each manual step is followed by an automated read of its result.

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies, checkpoints excepted
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags, other than `gh pr checks --watch`, which ends when the checks finish
- [ ] Feedback latency under about 60 s for a task's filter
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
