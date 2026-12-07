---
phase: "26"
slug: "validation-and-v3-0-0-release"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-07"
revised: "2026-12-07, cycle 1 review 19644d8"
---

# Phase 26 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `#[test]` under cargo-nextest 0.9.150, the CI pin; doctests under `cargo test --doc`; the PWA's node:test suites through `scripts/check-web-suites.sh`; phase scripts in `.planning/phases/26-validation-and-v3-0-0-release/scripts/`, bash and Python standard library only, for the released-binary drills, the live check with its preflight and leak check, and the release text with its notes and merged modes |
| **Config file** | `scripts/gate.sh`, `.github/workflows/ci.yml`; release behavior in `release-please-config.json`, `.github/workflows/release-please.yml` and `.github/workflows/release.yml` |
| **Quick run command** | the touched crate only: `cargo nextest run -p <crate> -E '<filter>'`, for example `cargo nextest run -p baude-core -E 'test(migration::)'`; `bash scripts/check-web-suites.sh` for the PWA |
| **Full suite command** | `scripts/gate.sh`, then `scripts/gate.sh --linux`, in order with exit codes captured directly, each between two clean-tree and same-commit checks, in plan 26-08 only, on the commit that is pushed |
| **Private evidence** | `${BAUDE_LIVE_PRIVATE:-$HOME/.local/state/baude-v3-live}`, mode 0700, outside the repository: the full audit baseline, the live `before` capture, the private logs and the isolated 3.0 build; committed evidence names live rows by id only, because the repository is public |
| **Estimated runtime** | about 60 seconds for a filtered run over real clones; a tag or HEAD archive build about 2.5 minutes; the drills and rehearsal a few minutes once built; the macOS gate about 28 minutes and the Linux gate several minutes |

---

## Sampling Rate

- **After every task commit:** run that task's filter or script from the map below.
- **After every plan wave:** waves 1 to 4 run crate-scoped filters, the PWA suites and the phase scripts only; the full gates run once per candidate, in plan 26-08, which also reruns the drills and the rehearsal on that candidate.
- **Before `/gsd-verify-work`:** `scripts/gate.sh` and `scripts/gate.sh --linux` green on `gated_sha` between clean-tree checks, the drills and rehearsal green on `gated_sha`, the PR's checks green, `live/after.txt` ending `live check: PASS`, the merged tree equal to the gated tree, and tag v3.0.0 published with the verified five assets and notes that pass `check-release-text.py notes`.
- **Max feedback latency:** about 60 seconds for a task's filter; the drill and gate tasks are long by nature and run once per candidate.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 26-01-01 | 01 | 1 | REL-03 | T-26-01, T-26-02, T-26-03 | held and removed defaults the migration demoted are `Demoted`, counted and named `demoted`; left means the migration changed none of the repository's rows; every head form pinned; names and paths verbatim while the fixed wording has no parenthesis; no `fatal:` | unit, integration on real clones, rendered TUI frame, daemon log | `cargo nextest run -p baude-core -E 'test(migration::)'`, `cargo nextest run -p baude -E 'test(migration_)'`, `cargo nextest run -p bauded -E 'test(migration_)'` | ✅ extend migration tests; ❌ removed shape, message-forms and verbatim tests created by 26-01 | ⬜ pending |
| 26-01-02 | 01 | 1 | REL-03 | T-26-02, T-26-35 | the `i` modal labels a demoted repository `demoted` and a left one `left as it was`; the note survives an unchanged recheck and clears on a real change | integration, rendered 120-column frame | `cargo nextest run -p baude -E 'test(migration_shapes_) \| test(migration_own_file_)'`, `cargo nextest run -p baude -E 'test(migration_) \| test(default_row_)'` | ✅ app tests; ❌ survival test created by 26-01 | ⬜ pending |
| 26-02-01 | 02 | 2 | REL-03 | T-26-05, T-26-35 | GET /rows, read before any poll, serves `demoted` for held and removed and `left` for a gather failure; the note survives an unchanged poll and clears on a real change; reasons are public text only | integration, HTTP over real clones | `cargo nextest run -p bauded -E 'test(migration_shapes_) \| test(migration_own_file_) \| test(migration_rows_)'`, `cargo nextest run -p bauded -E 'test(migration_) \| test(default_row_)'` | ✅ api tests; ❌ removed and survival tests created by 26-02 | ⬜ pending |
| 26-02-02 | 02 | 2 | REL-03 | T-26-04, T-26-06 | the PWA label is a constant chosen by state, a hostile state renders no markup, the reason is escaped; cache `baude-v13` pinned | node:test, HTTP | `bash scripts/check-web-suites.sh`, `cargo nextest run -p bauded -E 'test(service_worker_shell_matches_served_assets)'` | ✅ PWA suite; ❌ demoted test created by 26-02 | ⬜ pending |
| 26-03-01 | 03 | 2 | REL-03 | T-26-07, T-26-08 | every pinning transition on a clone and a `git init` repository through `tick_now` and the production Enter, asserted on the saved file, porcelain and refs, each test with a behavior-changing control | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_pinning_walk_/)'` | ❌ created by 26-03 | ⬜ pending |
| 26-03-02 | 03 | 2 | REL-03 | T-26-07, T-26-08, T-26-46 | the remote's answer, `trunk`, told apart from the `origin/main` fallback by an in-test unreachable control on both shapes; R2 to R7 on disk, the refusal's health and missing default included | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_online_add_/) \| test(online_add_)'` | ✅ extend five online-add tests; ❌ four e2e tests created by 26-03 | ⬜ pending |
| 26-03-03 | 03 | 2 | REL-03 | T-26-07, T-26-08 | schema 3 migration and default reuse on the `git init` shape through restore and admission | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_migration_/) \| test(/e2e_admission_/) \| test(migration_tracer_tui_)'`, then the plan regression filter | ❌ created by 26-03 | ⬜ pending |
| 26-04-01 | 04 | 3 | REL-03 | T-26-09, T-26-10 | the `git init` shape migrates in the core and the daemon; the daemon's migration-boundary report and first `GET /rows`, read before any poll, show the transition; saved branch and Git compared explicitly; a later poll is idempotent | integration, real repositories | `cargo nextest run -p baude-core -E 'test(migration::tests::shape_init_)'`, `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | ❌ created by 26-04 | ⬜ pending |
| 26-04-02 | 04 | 3 | REL-03 | T-26-09, T-26-10 | the daemon walks every pinning transition on the `git init` shape; GET /rows, the saved role and branch and Git agree after each step | integration, HTTP over a real repository | `cargo nextest run -p bauded -E 'test(/e2e_daemon_/)'`, then the daemon regression filter | ❌ created by 26-04 | ⬜ pending |
| 26-05-01 | 05 | 2 | REL-03 | T-26-11, T-26-13 | README Upgrading to 3.0 states the three breaking changes in the README's online and offline terms with both refusals, the backup, older-binary refusal, the downgrade without deleting locks, the IN-01 notice and the remote TUI limit; line 25 fixed | docs check | the `upgrade-section-ok` awk and grep chain in 26-05 Task 1 | ✅ README.md | ⬜ pending |
| 26-05-02 | 05 | 2 | REL-03 | T-26-11, T-26-12, T-26-47 | the squash text and the override block are identical by v17.6.0's substring extraction, the footer rebuilds as one note with every fragment, the split yields `feat!:` and `fix:` only, no extra or nested marker, and no parenthesis nests | format guard, commit-message guard | `python3 -I .../scripts/check-release-text.py <squash> <body>`, `bash scripts/check-commit-message.sh` on both files and the title | ❌ created by 26-05 | ⬜ pending |
| 26-05-03 | 05 | 2 | REL-03 | T-26-47 | the `notes` mode requires identical 3.0.0 sections across sources with exactly the approved bullets, and `merged` requires the curated squash message; both proven by mutation | script self-test | `python3 -I .../scripts/check-release-text.py --self-test <squash> <body>` | ❌ created by 26-05 | ⬜ pending |
| 26-06-01 | 06 | 3 | REL-03 | T-26-14, T-26-15, T-26-16 | released v2.8.1 refuses a file the migration wrote: TUI first frame, `n` admission failure, daemon block, startup save-guard line, 503, both alive, bytes unchanged; frames awaited with deadlines; builds keyed by commit; scratch only | scripted drill, real released binary | `bash .../scripts/c5.sh refuse v2.8.1` | ❌ created by 26-06 | ⬜ pending |
| 26-06-02 | 06 | 3 | REL-03 | T-26-14, T-26-15, T-26-45 | released v2.9.0 refuses the same way with its recorded `n` text; the README copy-back restores the saved session from a neutral launch directory, matching a control on the v2 bytes, with a negative control that cannot show the row | scripted drill, real released binary | `bash .../scripts/c5.sh refuse v2.9.0`, `... c5.sh downgrade v2.9.0`, `... c5.sh refuse v2.8.1` | ❌ created by 26-06 | ⬜ pending |
| 26-07-01 | 07 | 4 | REL-03 | T-26-17, T-26-18, T-26-36, T-26-37 | the live check reads only and models production's offline resolution for the single-`origin` shape, failing closed on any other; the audited rows are recorded privately with predicted classes; committed files carry row ids only | script, read-only against live state; leak check | `python3 -I .../scripts/check-live-migration.py baseline --config "$HOME/.config/baude" --md ...`, `... leak-check ... --fail-under <phase dir>` | ❌ created by 26-07 | ⬜ pending |
| 26-07-02 | 07 | 4 | REL-03 | T-26-17, T-26-19 | `before` fails closed on the tarball; `after` judges by predicted class, exact launched files and confirmed reasons; it passes a moved pair with two drifted files and an unresolved pair, fails ten kinds of damage, and succeeds on a read-only copy | scripted rehearsal | `bash .../scripts/rehearse-live-check.sh` | ❌ created by 26-07 | ⬜ pending |
| 26-07-03 | 07 | 4 | REL-03 | T-26-18, T-26-36 | `preflight` refuses every daemon source, a moved config root and a binary mismatch without printing a planted value; `leak-check` refuses a new token under the guarded path | scripted rehearsal | `bash .../scripts/rehearse-live-check.sh`, no `secret-url-probe` in its output | ❌ created by 26-07 | ⬜ pending |
| 26-08-01 | 08 | 5 | REL-03 | T-26-20, T-26-21, T-26-36, T-26-38 | the candidate is current with main, every commit and the release text pass the guards, no live name leaks into this phase's directory, and both drills, the downgrade drill and the rehearsal pass on the candidate's own build; live evidence carries only when no migration input changed | guards, drills, focused filter | `git fetch origin && test ... && echo branch-current`, `bash scripts/check-commit-message.sh --range origin/main..HEAD`, the leak check, `c5.sh` runs, `rehearse-live-check.sh`, the focused workspace filter | ✅ | ⬜ pending |
| 26-08-02 | 08 | 5 | REL-03 | T-26-20, T-26-38 | both gates pass on the candidate, each between clean-tree and same-commit checks; recorded as `gated_sha` | full gate, Linux image | the `tree-is-candidate` check four times, `scripts/gate.sh`, `scripts/gate.sh --linux` | ✅ | ⬜ pending |
| 26-08-03 | 08 | 5 | REL-03 | T-26-22, T-26-36 | the owner says go at a blocking human checkpoint, deciding the leak REPORT lines and, on re-entry, the live-evidence carry | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-09-01 | 09 | 6 | REL-03 | T-26-23, T-26-24, T-26-39 | the resume state is named from GitHub, the base is current, only `.planning/` changed since the gate, and the dry-run push with that state's lease succeeds | read-only remote checks | `only-planning-since-gate`, `base-current`, `lease-target-matches`, the dry-run push | ✅ | ⬜ pending |
| 26-09-02 | 09 | 6 | REL-03 | T-26-23 | on first publication only, the owner chooses how the branch replaces merged PR #153's head | checkpoint:decision | none, owner choice | n/a | ⬜ pending |
| 26-09-03 | 09 | 6 | REL-03 | T-26-24, T-26-25, T-26-39 | the target is rechecked after the checkpoint; exactly `gated_sha` is pushed with the state's lease or an empty lease for a new name; `pushed_sha` is recorded before the PR step; one PR carries it with the checked title and body, auto-merge off | remote check | the `pr-head-is-gated` command in 26-09 Task 3 | ✅ | ⬜ pending |
| 26-10-01 | 10 | 7 | REL-03 | T-26-29 | required checks green and none failed on the PR; the 3.0 build made from an isolated archive of the gated commit | CI watch, build identity | `gh pr checks "$N" --required --watch`, the `build-is-gated` check | ✅ | ⬜ pending |
| 26-10-02 | 10 | 7 | REL-03 | T-26-26, T-26-27, T-26-28, T-26-40 | the owner passes `preflight`, takes a 0600 tarball through a chain that stops on failure, passes `before`, and launches the 3.0 build per confirmed workspace | checkpoint:human-action | none, owner reply naming files and reason rows | n/a | ⬜ pending |
| 26-10-03 | 10 | 7 | REL-03 | T-26-26, T-26-27, T-26-28, T-26-41 | every confirmed row shows its predicted class, every launched file's backup equals the tarball, every unlaunched file is unchanged, Git is unchanged, and a failure is reported with exact RECOVERY lines | read-only check against live state | `test -f <private>/before.json && grep -c 'live check: PASS' .../live/after.txt` | ❌ created by 26-10 | ⬜ pending |
| 26-11-01 | 11 | 8 | REL-03 | T-26-31, T-26-42 | the PR is ready on `gated_sha` with no failed check, main has not moved, and its GitHub-held body passes the release text guard; the owner's command is pinned with `--match-head-commit` | remote check | `gh pr checks "$N" --required`, the `handoff-ready` check | ✅ | ⬜ pending |
| 26-11-02 | 11 | 8 | REL-03 | T-26-30 | the owner squash-merges with the pinned command | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-11-03 | 11 | 8 | REL-03 | T-26-31, T-26-42 | the merged tree equals the gated tree and its parent is `base_at_handoff`; the squash message is compared with the curated text; release-please's run succeeds and `chore(main): release 3.0.0` exists | remote check | the `feature-pr-merged` and `merged-tree-is-gated` commands, `check-release-text.py merged`, `gh run watch <id> --exit-status` | ✅ | ⬜ pending |
| 26-12-01 | 12 | 9 | REL-03 | T-26-32, T-26-33, T-26-43 | on its final head the release PR proposes 3.0.0, is labelled major and manual, auto-merge off, all four artifact-readiness builds succeeded, and its CHANGELOG section and body equal the approved notes | remote check, notes comparison | the `release-pr-gated` and `release-builds-green` commands and `check-release-text.py notes` on CHANGELOG and the PR body | ✅ | ⬜ pending |
| 26-12-02 | 12 | 9 | REL-03 | T-26-34 | the owner merges the release PR by hand, pinned to `release_head` | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-12-03 | 12 | 9 | REL-03 | T-26-33, T-26-43 | tag v3.0.0 on the release merge commit, a published Release whose notes pass `notes`, exactly five assets verified against `SHA256SUMS.txt`, host binaries reporting 3.0.0, main's manifest at 3.0.0 | remote check, downloaded assets | the `release-published`, `manifest-3.0.0` and `assets-verified` commands, `check-release-text.py notes` on the Release body | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `baude-core/src/migration.rs`: `shape_removed_default_that_followed_is_demoted`, `message_heads_join_moved_demoted_and_left_with_semicolons` and `message_keeps_user_names_and_paths_verbatim`, written RED first by 26-01 Task 1
- [ ] `baude/src/app.rs`: `migration_shapes_a_demoted_note_survives_an_unchanged_recheck`, written RED first by 26-01 Task 2
- [ ] `bauded/src/api.rs`: `migration_rows_removed_default_is_served_as_demoted` and `migration_rows_demoted_note_survives_an_unchanged_poll`, written RED first by 26-02 Task 1
- [ ] `bauded/web/tests/removal-controller.test.js`: `migration_demoted_repository_shows_its_reason_line`, written RED first by 26-02 Task 2
- [ ] `baude/src/app.rs`: `admission_repo_on`, `advertise_trunk` and eight `e2e_` tests, 26-03; `bauded/src/api.rs` and `baude-core/src/migration.rs`: three init-shape tests, 26-04
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/check-release-text.py` with its guard, `notes`, `merged` and `--self-test`, 26-05 Tasks 2 and 3
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/c5.sh`, `drive_tui.py` and `screen.py`, 26-06 Task 1, from the research drafts
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/check-live-migration.py` with `baseline`, `before`, `after`, `preflight` and `leak-check`, and `rehearse-live-check.sh`, 26-07
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/26-AUDIT-BASELINE.md`, redacted, and the private `audit-baseline.json` and `.md`, captured read-only by 26-07 Task 1

The framework, nextest, node, Docker, the Linux gate image, `gh` and Python's standard library already exist; no install is needed.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| The owner says go before anything is pushed | REL-03, D-GATE-GO | The locked decision requires the owner's word | 26-08 Task 3: review the gated commit, the evidence table, both gate results, the release text and the leak REPORT lines, reply `go`, `hold redact` or `hold` |
| How the branch replaces merged PR #153's head | REL-03 | A newly surfaced one-way door | 26-09 Task 2, first publication only: choose `lease-locked-name`, `new-branch-name` or `hold` |
| First 3.0 launch on live state, criterion 2 | REL-03, D-LIVE | One-way migration of the owner's real state; only the owner launches it | 26-10 Task 2: confirm the rows by id, pass `preflight`, take the 0600 tarball through the stopping chain, pass `before`, launch the isolated build per confirmed workspace, press `i` on the reason rows; 26-10 Task 3 then judges it with the read-only `after` check |
| The owner squash-merges the v3.0 PR | REL-03, D-ONE-PR | No agent merges | 26-11 Task 2 with the command pinned by `--match-head-commit`; Task 3 proves the merged tree |
| The owner merges the 3.0.0 release PR | REL-03, criterion 4 | Majors are merged by hand | 26-12 Task 2 with the command pinned to `release_head`, after the agent's read in Task 1 |
| PWA on a paired phone shows `baude-v13` and the `demoted` line | REL-03, D-IN01 | Service-worker replacement and mobile rendering cannot be observed from node:test; carried from the Phase 25 UAT deferral | the `<human-check>` in 26-02 Task 2, when the owner's daemon first loads its state under 3.0; the note now stays until the repository's default changes, so no timing is needed, and `migration_rows_demoted_note_survives_an_unchanged_poll` is its automated stand-in |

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
