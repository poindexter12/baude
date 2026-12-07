---
phase: "26"
slug: "validation-and-v3-0-0-release"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-07"
---

# Phase 26 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `#[test]` under cargo-nextest 0.9.150, the CI pin; doctests under `cargo test --doc`; the PWA's node:test suites through `scripts/check-web-suites.sh`; phase scripts in `.planning/phases/26-validation-and-v3-0-0-release/scripts/`, bash and Python standard library only, for the released-binary drills, the live check and the release text |
| **Config file** | `scripts/gate.sh`, `.github/workflows/ci.yml`; release behavior in `release-please-config.json` and `.github/workflows/release-please.yml` |
| **Quick run command** | the touched crate only: `cargo nextest run -p <crate> -E '<filter>'`, for example `cargo nextest run -p baude-core -E 'test(migration::)'`; `bash scripts/check-web-suites.sh` for the PWA |
| **Full suite command** | `scripts/gate.sh`, then `scripts/gate.sh --linux`, in order with exit codes captured directly, in plan 26-08 only, on the commit that is pushed |
| **Estimated runtime** | about 60 seconds for a filtered run over real clones; a tag build about 2.5 minutes; the macOS gate about 28 minutes and the Linux gate several minutes |

---

## Sampling Rate

- **After every task commit:** run that task's filter or script from the map below.
- **After every plan wave:** waves 1 to 4 run crate-scoped filters, the PWA suites and the phase scripts only; the full gates run once, in plan 26-08, on the final commit.
- **Before `/gsd-verify-work`:** `scripts/gate.sh` and `scripts/gate.sh --linux` green on `gated_sha`, the PR's required checks green, `live/after.txt` ending `live check: PASS`, and tag v3.0.0 published.
- **Max feedback latency:** about 60 seconds for a task's filter; the drill and gate tasks are long by nature and run once each.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 26-01-01 | 01 | 1 | REL-03 | T-26-01, T-26-02, T-26-03 | held and removed defaults the migration demoted are `Demoted`, counted and named `demoted`; left means byte-equal; every head form pinned exactly; the TUI notice and the daemon log line carry the same text; no parenthesis and no `fatal:` | unit, integration on real clones, rendered TUI frame, daemon log | `cargo nextest run -p baude-core -E 'test(migration::)'`, `cargo nextest run -p baude -E 'test(migration_)'`, `cargo nextest run -p bauded -E 'test(migration_)'` | ✅ extend migration tests; ❌ removed shape and message-forms tests created by 26-01 | ⬜ pending |
| 26-01-02 | 01 | 1 | REL-03 | T-26-02 | the `i` modal labels a demoted repository `demoted` and a left one `left as it was`, from the core's kind | integration, rendered 120-column frame | `cargo nextest run -p baude -E 'test(migration_shapes_) \| test(migration_own_file_)'` | ✅ app tests | ⬜ pending |
| 26-02-01 | 02 | 2 | REL-03 | T-26-05 | GET /rows serves `migration.state` `demoted` for a demoted repository and `left` for a gather failure; reasons are public text only | integration, HTTP over real clones | `cargo nextest run -p bauded -E 'test(migration_shapes_) \| test(migration_own_file_) \| test(migration_rows_left_)'` | ✅ api tests | ⬜ pending |
| 26-02-02 | 02 | 2 | REL-03 | T-26-04, T-26-06 | the PWA label is a constant chosen by state, a hostile state renders no markup, the reason is escaped; cache `baude-v13` pinned | node:test, HTTP | `bash scripts/check-web-suites.sh`, `cargo nextest run -p bauded -E 'test(service_worker_shell_matches_served_assets)'` | ✅ PWA suite; ❌ demoted test created by 26-02 | ⬜ pending |
| 26-03-01 | 03 | 2 | REL-03 | T-26-07, T-26-08 | every pinning transition on a clone and on a `git init` repository, asserted on the saved file, porcelain and refs | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_pinning_walk_/)'` | ❌ created by 26-03 | ⬜ pending |
| 26-03-02 | 03 | 2 | REL-03 | T-26-07, T-26-08 | R1 to R7 asserted on disk, including the master fallback and a feature-tracking init repository never adopted | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_online_add_/) \| test(online_add_)'` | ✅ extend online-add tests; ❌ three e2e tests created by 26-03 | ⬜ pending |
| 26-03-03 | 03 | 2 | REL-03 | T-26-07, T-26-08 | schema 3 migration and default reuse on the `git init` shape through restore and admission | integration, App over real repositories | `cargo nextest run -p baude -E 'test(/e2e_migration_/) \| test(/e2e_admission_/) \| test(migration_tracer_tui_)'`, then the plan regression filter | ❌ created by 26-03 | ⬜ pending |
| 26-04-01 | 04 | 3 | REL-03 | T-26-09, T-26-10 | the `git init` shape migrates in the core and the daemon: raw schema 4, byte-equal backup, Git unchanged | integration, real repositories | `cargo nextest run -p baude-core -E 'test(migration::tests::shape_init_)'`, `cargo nextest run -p bauded -E 'test(migration_tracer_)'` | ❌ created by 26-04 | ⬜ pending |
| 26-04-02 | 04 | 3 | REL-03 | T-26-09, T-26-10 | the daemon walks every pinning transition on the `git init` shape; GET /rows, the saved file and Git agree after each step | integration, HTTP over a real repository | `cargo nextest run -p bauded -E 'test(/e2e_daemon_/)'`, then the daemon regression filter | ❌ created by 26-04 | ⬜ pending |
| 26-05-01 | 05 | 2 | REL-03 | T-26-11, T-26-13 | README Upgrading to 3.0 states the three breaking changes, the backup, older-binary refusal, the downgrade without deleting locks, the IN-01 notice and the remote TUI limit; line 25 fixed | docs check | the `upgrade-section-ok` awk and grep chain in 26-05 Task 1 | ✅ README.md | ⬜ pending |
| 26-05-02 | 05 | 2 | REL-03 | T-26-11, T-26-12 | the squash text and the override block are identical, the footer is one paragraph with every fragment, release-please's split yields `feat!:` and `fix:` only, and no parenthesis nests | script with self-test, commit-message guard | `python3 -I .planning/phases/26-validation-and-v3-0-0-release/scripts/check-release-text.py <squash> <body>`, its `--self-test`, `bash scripts/check-commit-message.sh` on both files and the title | ❌ created by 26-05 | ⬜ pending |
| 26-06-01 | 06 | 3 | REL-03 | T-26-14, T-26-15, T-26-16 | released v2.8.1 refuses a file the migration wrote: TUI first frame, `n` admission failure with the schema error, daemon block, startup save-guard line, 503, both alive, bytes unchanged; scratch only | scripted drill, real released binary | `bash .planning/phases/26-validation-and-v3-0-0-release/scripts/c5.sh refuse v2.8.1` | ❌ created by 26-06 | ⬜ pending |
| 26-06-02 | 06 | 3 | REL-03 | T-26-14, T-26-15 | released v2.9.0 refuses the same way with its recorded `n` text; the README copy-back restores v2.9.0 | scripted drill, real released binary | `bash .planning/phases/26-validation-and-v3-0-0-release/scripts/c5.sh refuse v2.9.0`, `... c5.sh downgrade v2.9.0`, `... c5.sh refuse v2.8.1` | ❌ created by 26-06 | ⬜ pending |
| 26-07-01 | 07 | 4 | REL-03 | T-26-17, T-26-18 | the live check reads only; the audited rows are recorded for owner confirmation | script, read-only against live state | `python3 -I .planning/phases/26-validation-and-v3-0-0-release/scripts/check-live-migration.py baseline --config "$HOME/.config/baude" --json ... --md ...` | ❌ created by 26-07 | ⬜ pending |
| 26-07-02 | 07 | 4 | REL-03 | T-26-17, T-26-19 | the after check passes a real scratch migration, fails each of four kinds of damage, and succeeds on a read-only copy | scripted rehearsal | `bash .planning/phases/26-validation-and-v3-0-0-release/scripts/rehearse-live-check.sh` | ❌ created by 26-07 | ⬜ pending |
| 26-08-01 | 08 | 5 | REL-03 | T-26-20, T-26-21 | the branch is current with main, every commit and the release text pass the guards, and the macOS gate passes on one commit | full gate | `git fetch origin && test ... && echo branch-current`, `bash scripts/check-commit-message.sh --range origin/main..HEAD`, the focused workspace filter, `scripts/gate.sh` | ✅ | ⬜ pending |
| 26-08-02 | 08 | 5 | REL-03 | T-26-20 | the Linux gate passes on the same commit, recorded as `gated_sha` | full gate, Linux image | `scripts/gate.sh --linux` | ✅ | ⬜ pending |
| 26-08-03 | 08 | 5 | REL-03 | T-26-22 | the owner says go at a blocking human checkpoint | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-09-01 | 09 | 6 | REL-03 | T-26-23, T-26-24 | the lease target is unchanged, only `.planning/` changed since the gate, no open PR, the dry-run push succeeds | read-only remote checks | the four commands in 26-09 Task 1 | ✅ | ⬜ pending |
| 26-09-02 | 09 | 6 | REL-03 | T-26-23 | the owner chooses how the branch replaces merged PR #153's head | checkpoint:decision | none, owner choice | n/a | ⬜ pending |
| 26-09-03 | 09 | 6 | REL-03 | T-26-24, T-26-25 | exactly `gated_sha` is pushed with the lease and the PR opens with the checked title and body, auto-merge off | remote check | the `pr-head-is-gated` command in 26-09 Task 3 | ✅ | ⬜ pending |
| 26-10-01 | 10 | 7 | REL-03 | T-26-29 | required checks green on the PR, the 3.0 build made from the gated code | CI watch, build | `gh pr checks "$N" --required --watch`, `cargo build --release --locked -p baude -p bauded` | ✅ | ⬜ pending |
| 26-10-02 | 10 | 7 | REL-03 | T-26-26, T-26-27, T-26-28 | the owner takes a 0600 tarball outside scratch, repository and synced storage, captures `before`, and launches the 3.0 build per audited workspace | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-10-03 | 10 | 7 | REL-03 | T-26-26, T-26-27, T-26-28 | every audited row on its default or showing why, every backup byte-equal to the tarball, no temp, Git unchanged | read-only check against live state | `test -f .../live/before.json && grep -c 'live check: PASS' .../live/after.txt` | ❌ created by 26-10 | ⬜ pending |
| 26-11-01 | 11 | 8 | REL-03 | T-26-31 | the PR is mergeable on `gated_sha` and its GitHub-held body passes the release text checker | remote check | `gh pr checks "$N" --required` and the checker on the fetched body | ✅ | ⬜ pending |
| 26-11-02 | 11 | 8 | REL-03 | T-26-30 | the owner squash-merges with the curated title and body | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-11-03 | 11 | 8 | REL-03 | T-26-31 | the squash commit passes the guard, release-please's run succeeds, `chore(main): release 3.0.0` exists | remote check | the `feature-pr-merged` command in 26-11 Task 3, `gh run watch <id> --exit-status` | ✅ | ⬜ pending |
| 26-12-01 | 12 | 9 | REL-03 | T-26-32, T-26-33 | the release PR proposes 3.0.0, is labelled major and manual, auto-merge off, with the breaking section and the fix entry | remote check | the `release-pr-gated` and `release-notes-complete` commands in 26-12 Task 1 | ✅ | ⬜ pending |
| 26-12-02 | 12 | 9 | REL-03 | T-26-34 | the owner merges the release PR by hand | checkpoint:human-action | none, owner reply | n/a | ⬜ pending |
| 26-12-03 | 12 | 9 | REL-03 | T-26-33 | tag v3.0.0, a published Release with assets and the breaking section, main's manifest at 3.0.0 | remote check | the `release-published` and `manifest-3.0.0` commands in 26-12 Task 3 | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `baude-core/src/migration.rs`: `shape_removed_default_that_followed_is_demoted` and `message_heads_join_moved_demoted_and_left_with_semicolons`, written RED first by 26-01 Task 1
- [ ] `bauded/web/tests/removal-controller.test.js`: `migration_demoted_repository_shows_its_reason_line`, written RED first by 26-02 Task 2
- [ ] `baude/src/app.rs`: `admission_repo_on` and seven `e2e_` tests, 26-03; `bauded/src/api.rs` and `baude-core/src/migration.rs`: three init-shape tests, 26-04
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/check-release-text.py` with `--self-test`, 26-05 Task 2
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/c5.sh`, `drive_tui.py` and `screen.py`, 26-06 Task 1, from the research drafts
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/scripts/check-live-migration.py`, 26-07 Task 1, and `rehearse-live-check.sh`, 26-07 Task 2
- [ ] `.planning/phases/26-validation-and-v3-0-0-release/26-AUDIT-BASELINE.json` and `.md`, captured read-only by 26-07 Task 1

The framework, nextest, node, Docker, the Linux gate image, `gh` and Python's standard library already exist; no install is needed.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| The owner says go before anything is pushed | REL-03, D-GATE-GO | The locked decision requires the owner's word | 26-08 Task 3: review the gated commit, both gate results and the release text, reply `go` or `hold` |
| How the branch replaces merged PR #153's head | REL-03 | A newly surfaced one-way door | 26-09 Task 2: choose `lease-locked-name`, `new-branch-name` or `hold` |
| First 3.0 launch on live state, criterion 2 | REL-03, D-LIVE | One-way migration of the owner's real state; only the owner launches it | 26-10 Task 2: confirm the audited rows and tarball directory, quit 2.9.0, take the 0600 tarball, run `before`, launch the 3.0 build per workspace, read the notice and `i`; 26-10 Task 3 then judges it with the read-only `after` check |
| The owner squash-merges the v3.0 PR | REL-03, D-ONE-PR | No agent merges | 26-11 Task 2 with the curated title and body |
| The owner merges the 3.0.0 release PR | REL-03, criterion 4 | Majors are merged by hand | 26-12 Task 2, after the agent's read in Task 1 |
| PWA on a paired phone shows `baude-v13` and the `demoted` line | REL-03, D-IN01 | Service-worker replacement and mobile rendering cannot be observed from node:test; carried from the Phase 25 UAT deferral | the `<human-check>` in 26-02 Task 2, at end of phase |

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
