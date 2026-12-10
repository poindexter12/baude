# Phase 26: Validation and v3.0.0 Release - Research

**Researched:** 2026-12-07
**Domain:** end-to-end validation of the v3.0 default-branch work, a migration notice rewording, release documentation, and a hand-merged major release through release-please
**Confidence:** HIGH for the code, the old-binary procedure and the release mechanics. MEDIUM for the audit row list, which is reconstructed and was never written down.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Release mechanics
- One PR from gsd/v3.0-pinned-default-rows carrying phases 24, 25 and 26, squash-merged with the title `feat!: pin default rows to the default branch and migrate state to schema 4` and a `BREAKING CHANGE:` footer naming the three breaking changes: state schema 4 with the `.schema3.bak` backup and older binaries refusing it, default-row behavior, and default-branch resolution with the `git remote set-head <remote> -a` hint. release-please then proposes 3.0.0 on its own. — **Reversibility:** one-way — a published major version, tag and GitHub Release cannot be withdrawn cleanly
- The branch is pushed and the PR opened only after `scripts/gate.sh` and `scripts/gate.sh --linux` both pass on the final commit and the owner says go at a checkpoint. The owner squash-merges the PR and then merges the 3.0.0 release PR by hand. No agent merges either PR. — **Reversibility:** one-way — pushing to main triggers release-please and publishes the release
- The squash title and body must contain no nested parentheses, or release-please skips the commit; check with `scripts/check-commit-message.sh`. The branch must be based on current origin/main before the PR opens.

#### Live-state migration, criterion 2
- After the PR's CI is green and before the owner merges, the owner launches the 3.0 build once on live state. Immediately before that, a dated tarball of `~/.config/baude` is taken into a durable location outside the scratchpad. After the run, each of the 8 default rows the 2026-11-29 audit found on a feature branch is checked: it sits on its default branch or shows why it cannot, and each `.schema3.bak` is present and byte-equal to the pre-run file. — **Reversibility:** one-way — migrates the owner's real state; the backup and tarball allow a downgrade but the run itself cannot be undone

#### Migration notice wording, review IN-01
- Demoted repositories get their own count and clause: the head reads like 'moved 3; demoted 1; left 1 as it was', and each demoted repository gets a clause 'demoted <name>: <reason>'. Held-elsewhere and removed-folder cases are demoted; only repositories truly left byte-equal are 'left'. The same wording applies in the TUI notice, the `i` modal and the PWA note, and in the daemon's log line, all from the one `MigrationReport::message()`.

#### README
- A dedicated 'Upgrading to 3.0' section covering: state schema 4, where the `.schema3.bak` backup is kept and how to downgrade by copying it back, that older binaries refuse schema 4; default-row behavior, rows pinned to the default branch; default-branch resolution and the `git remote set-head <remote> -a` hint. Existing sections are corrected where they contradict it, including README line 25's 'schema-v3 state'.

#### Decided autonomously
- [End-to-end tests] Q: 'Fixture shape for criterion 1' → Selected: 'Extend the existing tracer fixtures with a real clone and a git init repository with an added remote and no origin/HEAD, covering each resolution step, every pinning transition and a schema 3 migration, asserting on Git metadata and state files' — test-only code
- [Old-binary check] Q: 'Source of the released binaries for criterion 5' → Selected: 'Build v2.8.1 and v2.9.0 from their tags in scratch worktrees with their own target directories, --locked --offline, as the WR-03 golden was built; no downloads' — scratch only, nothing kept
- [Old-binary check] Q: 'Which released versions to run' → Selected: 'Both v2.8.1, as criterion 5 requires, and v2.9.0, the realistic downgrade target, each through the full criterion 5 procedure' — adds one run
- [Docs] Q: 'Stale README text' → Selected: 'Fix README line 25 schema-v3 wording with the upgrade section' — docs edit
- [Docs] Q: 'Release-note extras' → Selected: 'Also state the restore-hang fix dbc3c99 and that a remote TUI older than 3.0 cannot remove a default row from a 3.0 daemon, Phase 24 IN-03' — text edit before merge

### Claude's Discretion
None.

### Deferred Ideas (OUT OF SCOPE)
- Core backstop refusing a schema 4 write over a path that still needs migration, Phase 25 IN-06.
- A restore-error list instead of the single slot, Phase 25 IN-07.
- Golden coverage of the remaining persisted variants, Phase 25 IN-08.
- The discover_repository git-spawn cut and the Phase 23 follow-ups.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| REL-03 | v3.0.0 ships through release-please as a major release merged by hand, with release notes stating the breaking changes: the state schema, default-row behavior and default-branch resolution. | Release mechanics: the config, the gate workflow's major tier, the parser rules from release-please `src/commit.ts`, a checked squash-message draft, and the push and branch facts. Criteria 1, 2, 3 and 5 are the evidence REL-03 releases on: the coverage matrix and gaps, the live-state check script, the README plan, and the old-binary procedure, which was run end to end against v2.8.1 and v2.9.0. |
</phase_requirements>

## Summary

The code that ships is done; Phase 26 is mostly evidence and release work. One code change is required, review IN-01. Today `classify` (`baude-core/src/migration.rs:358-379`) and the TUI's `seed_migrated_defaults` (`baude/src/app.rs:10535-10556`) send held and removed repositories into the same `Left` bucket as the ones that really were left byte-equal. So the status notice, the daemon log line and the TUI `i` modal all say "left as it was" for a row that was in fact demoted. The fix is a new `RepositoryMigration::Demoted` variant, a reworded `message()`, and a kind stored with each reason in the TUI and the daemon. One finding changes the PWA scope: the daemon already leaves held and removed repositories out of its `GET /rows` `migration` note (`bauded/src/manager.rs:6052-6081`). So the PWA's "left as it was" is correct today, and the PWA only needs to change if the planner gives the note a `demoted` state for parity. If it does, the `sw.js` cache goes from `baude-v12` to `baude-v13`.

Criterion 5 was run end to end in this session against a synthetic schema 4 copy of the v2.9.0 golden, with both tags built in scratch worktrees using `--locked --offline`. Each build takes about 2.5 minutes. A Python pty driver that sets the window size and waits for frames, plus a small screen model that rebuilds ratatui's diffed output, drove `n`, Enter, Ctrl-Q and `q` reliably. Both processes exited 0, and the copied files were byte-equal afterwards. **v2.8.1 meets criterion 5 word for word. v2.9.0 does not.** Its `n` path goes through the Phase 23 online add, which refuses with `State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.`. That text does not start with `repository admission failed:` and does not carry the schema error. Every other v2.9.0 capture matches. The plan has to record the v2.9.0 variant as the expected value for that one step.

The release path is clear. The branch's merge-base is current `origin/main`, f64393f. The remote branch of the same name still points at 88aace5, the head of the already-merged PR #153, and that commit is not an ancestor of HEAD. So the push must be `--force-with-lease` pinned to 88aace5, or a plain push is rejected. The release-please parser joins a `BREAKING CHANGE:` note only up to the first blank line, and it splits a message on a blank line followed by a conventional `type: ` line. So the breaking footer must be one paragraph, and the restore-hang fix can ride as a trailing `fix:` piece. The repository's squash default body is `COMMIT_MESSAGES`, so the owner must replace it with the curated body. A `BEGIN_COMMIT_OVERRIDE` block in the PR description makes the release notes independent of what gets typed in the merge dialog.

**Primary recommendation:** Plan in this order:
1. IN-01, test first.
2. The e2e gap tests.
3. The README and release text.
4. The criterion 5 drills on both tags, plus a downgrade drill, all in scratch.
5. Both gates on the final commit.
6. The owner's go, the force-with-lease push and the PR.
7. Green CI, the owner's live-state run and the check script.
8. The owner merges, the agent checks the release PR's notes, and the owner merges 3.0.0.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Migration notice text, the counts and the per-repository verb | baude-core, `migration.rs` | — | D-SHARED: one `message()` feeds every surface |
| Per-repository migration note for the `i` modal | TUI, `baude/src/app.rs` + `ui.rs` | baude-core supplies the kind | The TUI caches the reason per repository until a default is published |
| `GET /rows` `migration` note and the daemon log line | Daemon, `bauded/src/manager.rs` | baude-core | The wire shape lives in the daemon |
| PWA migration line | Browser, `bauded/web/removal-controller.js` | Daemon wire, `sw.js` cache | Renders the daemon's note only |
| E2E fidelity tests | Test code in baude-core, baude and bauded | `baude_core::testing` fixtures | Fixture realism rule in CLAUDE.md |
| Old-binary refusal proof | Scratch build and run, no repo code | — | Scratch only, nothing kept |
| Live-state migration | Owner's machine, `~/.config/baude` | A read-only check script | One-way, the owner runs it |
| Release | GitHub Actions: release-please and the tier gate | The owner merges | No agent merges |

## Project Constraints (from CLAUDE.md)

- Run `scripts/gate.sh` before every push, then `scripts/gate.sh --linux` for platform code. Capture exit codes directly and never pipe a gate to `tail` or `grep`. [VERIFIED: baude/CLAUDE.md]
- The suite runs under cargo-nextest, pinned to `cargo-nextest-0.9.150` in CI. The local machine has 0.9.152. [VERIFIED: `cargo nextest --version` → `cargo-nextest 0.9.152`]
- release-please owns versions, tags and the GitHub Release. Majors are merged by hand, and `main` is protected, so every change lands by PR. [VERIFIED: baude/CLAUDE.md]
- Never nest parentheses in a commit body, squash message or PR title. `scripts/check-commit-message.sh` catches it. [VERIFIED: baude/CLAUDE.md, scripts/check-commit-message.sh]
- Fixtures must take the shapes real users produce: cloned repositories vs `git init` repositories, stale runtime rows. Assert on fixture output, never by grepping source. [VERIFIED: baude/CLAUDE.md]
- Global rules:
  - `git fetch origin` before branching or pushing, and never base on a stale default branch.
  - Commit or push only when asked.
  - Use SSH for git auth, never HTTPS.
  - Do not prefix commands with `cd` into the project root.
  - Never print environment variables or tokens.
  - Keep `~/.config/baude` read-only until the owner's run. [VERIFIED: global CLAUDE.md, task brief]
- Estate CLAUDE.md, SSH CA only: not relevant to this phase.

## Standard Stack

No new libraries. Everything uses the existing workspace and tooling.

| Tool | Version | Purpose | Notes |
|------|---------|---------|-------|
| cargo-nextest | 0.9.150 in CI, 0.9.152 local | Test runner | `mise use -g github:nextest-rs/nextest@cargo-nextest-0.9.150` to match CI [VERIFIED: CLAUDE.md, local probe] |
| release-please-action | `googleapis/release-please-action@v5` | Release PR and tag | release-type `simple`, `bump-minor-pre-major: false` [VERIFIED: .github/workflows/release-please.yml, release-please-config.json] |
| python3 | 3.15.2, stdlib `pty`, `fcntl`, `termios` | TUI pty driver for criterion 5 | No pyte, so the screen model is hand-rolled; see Code Examples [VERIFIED: local probe] |
| node | v26.14.0 | PWA node:test suites | `scripts/check-web-suites.sh` [VERIFIED: local probe] |
| docker | 29.10.1 | `gate.sh --linux` | [VERIFIED: `docker info`] |
| gh | 2.106.1 | PR creation and release PR inspection | [VERIFIED: local probe] |

## Package Legitimacy Audit

Not applicable. This phase installs no external package; it uses only crates already in `Cargo.lock`, Python's standard library and existing CI actions.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| none | — | — | — | — | — | — |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram: release and evidence flow

```
 IN-01 fix (core message + TUI/daemon kind) ─┐
 E2E gap tests (clone + init-with-remote) ───┤
 README "Upgrading to 3.0" + line 25 ────────┼─▶ final commit ─▶ gate.sh ─▶ gate.sh --linux
 Criterion 5 drills (scratch, v2.8.1+v2.9.0)─┘                     (exit codes captured directly)
                                                                       │
                                     owner "go" checkpoint ◀───────────┘
                                                │
              git fetch; merge-base == origin/main? ── no ──▶ rebase onto origin/main, re-gate
                                                │ yes
            push --force-with-lease=<branch>:88aace5 ─▶ gh pr create (title feat!:…, body has
                                                │       BEGIN_COMMIT_OVERRIDE block)
                                     CI: check ubuntu, check macos, docker
                                                │ green
           owner: dated tarball of ~/.config/baude ─▶ owner launches 3.0 build per workspace
                                                │
                       read-only check script: audited rows, .schema3.bak bytes, no new worktrees
                                                │ pass
             owner squash-merges (curated message) ─▶ push to main ─▶ release-please.yml
                                                │
                    release PR "3.0.0", labels release:major + release:manual, auto-merge off
                                                │
               agent reads release PR notes: ⚠ BREAKING CHANGES text + fix entry present?
                    no ─▶ edit merged PR body BEGIN_COMMIT_OVERRIDE, wait for regenerated PR
                                                │ yes
                     owner merges release PR ─▶ tag v3.0.0 + GitHub Release ─▶ release.yml assets
```

### Pattern 1: IN-01, a `Demoted` outcome from one core source

**What:** Split `RepositoryMigration::Left` into `Left` and `Demoted`. Today `classify` maps both cases to `Left`:

```rust
        DefaultRow::Unresolved { .. } => RepositoryMigration::Left {
            reason: left_reason(&row),
            row: Some(row),
        },
        DefaultRow::Held { .. } | DefaultRow::Removed if demoted => RepositoryMigration::Left {
            reason: left_reason(&row),
            row: Some(row),
        },
```
[VERIFIED: baude-core/src/migration.rs:368-375]

`transition()` returns `Left { row: None, reason }` for a gather failure or a refused apply or record, and restores the snapshot first, so that state is truly byte-equal [VERIFIED: migration.rs:328-346]. `Unresolved` never demotes, because `plan_default_transition` returns `changes: Vec::new()` for an unresolved default [VERIFIED: baude-core/src/default_row.rs:499-511].

So:

- **Left**, byte-equal: a gather failure (missing folder), a refused apply or record, and `Unresolved`.
- **Demoted**: `Held` or `Removed` when `demoted` is true.

**Where the text is built today**, verbatim:

- `left()` counts every `Left` [migration.rs:86-91].
- `message()` builds `"moved {moved} default {rows}, left {left} {as_they_were}"` and the other three head forms, then appends `format!("; left {}: {reason}", repository.name)` for every `Left` [migration.rs:117-144].
- `left_reason` gives `"the default branch {branch} is held: {reason}"`, `"the default branch cannot be resolved: {reason}"`, `"the default checkout was removed from baude"` [migration.rs:384-396].

**Every consumer that must change:**

| Site | Today | Change |
|------|-------|--------|
| `baude-core/src/migration.rs:49-72` enum + `row()` | `Moved`, `Unchanged`, `Left{row,reason}` | Add `Demoted { row: DefaultRow, reason: String }`. `row()` returns it |
| `migration.rs:84-91` `left()` | counts all `Left` | add `demoted()`. `left()` then counts only true `Left` |
| `migration.rs:93-145` `message()` + doc comment | four head forms with `left {k}` | new head and clause wording, below |
| `baude/src/app.rs:1225-1229` `migration_left: HashMap<RepositoryKey, String>` and `:10535-10556` `seed_migrated_defaults` | stores the reason for every `Left`, held included | store `(kind, reason)` for `Left` and `Demoted` |
| `baude/src/ui.rs:2262-2270` `i` modal | `lines.push(row("migration", "left as it was".to_string()));` | draw `"demoted"` or `"left as it was"` by kind |
| `bauded/src/manager.rs:914-916` `migration_log_line` | `format!("state migration: {}", report.message())` | no change, it already uses `message()` |
| `bauded/src/manager.rs:6052-6081` `seed_migrated_defaults`, `migration_note_view` | records only `Left { row: None, .. }` and serves `state: "left"` | Option A: keep it. Option B, parity: also record `Demoted` and serve `state: "demoted"` |
| `bauded/src/manager.rs:1097-1121` doc for `migration` and `MigrationNoteView` (`state`: "always `left`") | | update the doc if Option B |
| `bauded/web/removal-controller.js:608-614` `migrationLine` | `left as it was` literal | Option B: label from `note.state` |
| `bauded/web/sw.js:4` `const CACHE = "baude-v12";` + pin `bauded/src/web.rs:211-216` | | Option B only: bump to `baude-v13`, update the pin and assert `!contains("baude-v12")` |

**Tests that assert the current wording.** Each must be updated, and the held cases must move to `demoted`:

- `baude-core/src/migration.rs`:
  - `:1158-1166`, isolation, `"moved 1 default row, left 1 as it was; …; left clone: …"`. That one is a missing folder, so it stays `left`.
  - `:1494-1556` `shape_default_held_by_another_workspace_is_demoted_and_left`. It matches `RepositoryMigration::Left { row, .. }` at :1520 and expects `"; left clone: the default branch main is held: …"` and `starts_with("state upgraded to schema 4; no default rows moved, left 1 as it was")` at :1533-1545. All of this becomes `Demoted`.
  - Also `:1479-1481` init-repo, unresolvable, stays left; `:1697`; `:1765-1771` `count_every_repository_left_still_saves_schema_4`; `:1909-1940` `message_order_follows_first_seen_order`.
- `baude/src/app.rs`:
  - `:25082-25130` `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` expects `" moved 1 default row, left 2 as they were; backup at "` and `"; left held: "`.
  - `:25162-25246` `migration_shapes_a_left_reason_is_readable_on_its_row` expects `info_rows(&held, "migration") == vec!["left as it was"]` at :25214-25217.
  - `:24741` and `:25446` cover moved-only and stay as they are.
- `bauded/src/api.rs`: `:10750-10920` `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` expects `"state migration: moved 1 default row, left 2 as they were; backup at "` and `"; left held: "` at :10900-10912. Also `:10866`, `held_entry.get("migration").is_none()`, which flips under Option B.
- `bauded/web/tests/removal-controller.test.js:2150-2180`, `left as it was`. Keep it, and under Option B add a `demoted` case.
- **Coverage gap:** no migration test produces `DefaultRow::Removed` with a demotion. `grep` finds `DefaultRow::Removed` in migration.rs only at :372 and :392. Add a core shape test for a removed default that drifted.

**Recommended wording.** No parentheses, and the moved-only form is unchanged so the moved-only assertions stay green. `n`, `d` and `k` are the counts, and parts whose count is zero are omitted:

- head = the non-empty parts joined by `; `:
  - `moved {n} default row{s}`. When this is the only part, `moved {n} default row{s} to their default branch`, as today.
  - `demoted {d}`
  - `left {k} as it was|as they were`
- when nothing moved, the head starts `state upgraded to schema 4; no default rows moved`, followed by `; demoted {d}` and `; left {k} …` when they are non-zero.
- then `; backup at {path}`, then per repository in report order `; demoted {name}: {reason}` or `; left {name}: {reason}`.

Example: `moved 1 default row; demoted 1; left 1 as it was; backup at /…/state-x.json.schema3.bak; demoted held: the default branch main is held: branch main is checked out in workspace other …; left missing: cannot inspect the saved main worktree with Git`. The exact separator between the head parts is the planner's call within the locked example, `moved 3; demoted 1; left 1 as it was`. Write the expected strings into the tests first, per tdd_mode.

**PWA, Option A vs B.** Under Option A the daemon serves no note for held or removed repositories. That is by its own documented design: "A held or unresolved repository is not recorded here: it already carries its reason in `default.reason`" [VERIFIED: manager.rs:995-1002]. So the PWA never shows the wrong "left as it was" today, and Option A needs no PWA change and no cache bump. The locked decision says the wording applies "in … the PWA note", and the TUI `i` modal does show demoted repositories. **Recommendation: Option B.** It gives TUI, daemon and PWA parity, which is the PIN-05 spirit, and it reads the decision literally. Its cost is one wire state, one JS label, and the cache bump to `baude-v13`. Ask the planner to confirm. See Open Questions.

### Pattern 2: E2E coverage for criterion 1

**Fixture shapes that already exist:**

| Shape | Builder | Git metadata |
|-------|---------|--------------|
| Real clone | `baude_core::testing::default_row_clone` (testing.rs:524-544); TUI `admission_repo_cloned` (app.rs:11577-11592); bauded `cloned_repo` (api.rs:6677) | `refs/remotes/origin/HEAD` recorded |
| `git init` + `remote add` + `push -u`, the shape `gh repo create` leaves | `testing::default_row_pushed` (testing.rs:547-552, via `pushed_repo` at :714); TUI `admission_repo` (app.rs:11513-11574) | no `origin/HEAD`; default from the `origin/main` fallback |
| `git init` + remote, never fetched | `migration::tests::init_with_unfetched_remote` (migration.rs:1229) | unresolvable |
| Topology | `testing::cloned_topology` (testing.rs:419) | clone + default + managed worktrees |

[VERIFIED: files read this session]

**Coverage matrix.** "clone" is the real clone shape and "init" is `git init` with a remote added. A ✓ means at least one test asserts the step's effect; Git means Git metadata is asserted, and disk means the saved state file is read back.

| Step | Core (baude-core) | TUI (baude/src/app.rs) | Daemon (bauded/src/api.rs) | Gap for criterion 1 |
|------|-------------------|------------------------|----------------------------|---------------------|
| R1 ls-remote answer recorded | `online_resolve_records_the_remote_answer_on_the_pushed_shape` (git.rs:6897), init | `online_add_records_the_remote_default_before_deriving_the_primary` (15020), init, Git `recorded_origin_head`, in-memory state only | `refresh_default_records_the_remote_answer` (9893), clone | init and clone with a **state-file** read-back |
| R2 recorded `origin/HEAD` used offline | `unreachable_remote_keeps_a_verified_recorded_head` (6431) | `online_add_keeps_the_recorded_default_when_the_remote_is_unreachable` (15791), clone | — | the disk assertion |
| R3 `origin/main` fallback | `online_resolve_falls_back_to_main_and_records_it_when_the_remote_is_unreachable` (6956), `offline_resolve_falls_back_to_main_without_writing` (6995) | `online_add_falls_back_to_main_when_the_remote_is_unreachable` (15647), init | — | the disk assertion |
| R4 `origin/master` fallback | `fallback_uses_master_when_main_is_absent` (6367), local fixture | **none** | **none** | **init on `master` through the TUI add, Git + disk** |
| R5 set-head refusal | `no_configured_remote_is_refused_naming_set_head_origin` (6492) | `online_add_refuses_a_repository_with_no_resolvable_default` (15679), init, reads `saved_common_dirs(&state_root)` | `refresh_default_unfetched_without_recorded_head_conflicts` (9988) | already reads disk; add the clone variant only if cheap |
| R6 stale recorded head corrected, DEFR-05 | `online_resolve_corrects_a_recorded_head_the_remote_disagrees_with` (7529) | `online_add_corrects_a_stale_recorded_head` (15856), `refresh_default_corrects_a_stale_recorded_head_and_moves_the_default` (15978), clone | `refresh_default_corrects_a_stale_recorded_head` (9945) | the disk assertion |
| R7 the #73 adoption rule is gone | `pushed_repo_tracking_a_feature_branch_is_never_adopted` (6215) | `online_add_of_a_clone_on_a_feature_branch_uses_the_default_not_the_checkout` (15766), clone | — | the init variant |
| P1 main checkout on default is the default row, no extra worktree | `tracer_main_checkout_switch_moves_the_default_and_back` (default_row.rs:1838) | `default_row_admission_on_default_creates_no_worktree` (24436), clone | `default_row_rows_follow_a_main_checkout_switch` (11463), clone | **init shape** |
| P2 main switches, default moves, no worktree created | tracer clone (1838) + pushed (1946) | `default_row_tick_moves_the_default_when_the_main_checkout_switches` (24314), clone | `default_row_rows_follow_a_main_checkout_switch`, clone | **TUI and daemon on init** |
| P2b reuse an existing worktree on default | `holder_existing_linked_row_becomes_the_default_row` (2712) | `default_row_admission_reuses_a_worktree_on_default` (26744), clone | `default_row_rows_reuse_an_existing_worktree_on_default` (11658) | init |
| P2c open creates the worktree | `open_default_creates_a_managed_worktree_on_explicit_open` (2372) | `default_row_*` Enter tests | — | the disk assertion |
| P3 baude-made default switched away becomes managed, notice, `D` | `demote_baude_made_default_switched_away_becomes_a_managed_branch_row` (4173) | `default_row_baude_made_default_switched_away_notifies_and_d_removes_it` (26940) | `default_row_moved_event_names_the_switched_worktree` (12877) | init |
| P4 held, another workspace | `holder_default_held_by_another_workspace_is_held_with_its_reason` (2804) | `default_row_removal_elsewhere_keeps_describing_a_retained_default_as_held` (28180) | `default_row_rows_held_reason_is_public` (11691) | — |
| P4 removed | `holder_removed_primary_with_nothing_on_default_is_removed` (2878) | `default_row_admission_with_a_removed_default_opens_the_admitted_path` (26646) | `default_row_rows_removed` (11775) | — |
| P4 detached main | `detached_main_moves_the_default_row` (2032) | `default_row_admission_of_a_detached_main_opens_its_main_row` (26843) | — | — |
| P4 no Git mutation | `invariant_no_transition_moves_any_branch_or_head` (4642) | porcelain and branch-head equality in several tests | — | assert it in each new e2e |
| P5 TUI, daemon and PWA parity | `parity_tui_and_daemon_state_shapes_describe_the_same_default` (3574) | — | `default_row_rows_match_the_tui_shaped_description_after_each_switch` (12762) | — |
| M schema 3 migration | `tracer_followed_main_checkout_moves_and_saves_at_schema_4` (migration.rs:825), shape tests, clone, plus the unresolvable init | `migration_restore_seeds_the_default_and_announces_after_restore` (24753), `relaunch_fixture`, which is a clone (13443) | `migration_tracer_daemon_restore_saves_schema_4` (10492), clone | **migration of a drifted default on the init shape, which resolves offline through `origin/main` → Moved; and the removed-demoted shape** |

**Gaps criterion 1 still needs.** Write the tests first and keep them small:

1. **The init shape for pinning.** TUI P1, P2 and P3 on `admission_repo`, the pushed shape, asserting `git worktree list --porcelain` and branch heads unchanged, plus the saved state file read through `saved_state_at`. That file holds the `primary_default` role and `observed_branch`, and a not-created default leaves no `primary_default` row. At least one daemon test on a pushed repository also belongs here; `pushed_repo` is already used at api.rs:10261.
2. **R4, the master fallback e2e.** A TUI online add of an init repository whose only branch is `master`, with the remote unreachable or giving no symref. Assert that `refs/remotes/origin/HEAD` records `refs/remotes/origin/master` and that the saved default row is on `refs/heads/master`. `CommittedRepo { branch: Some("master"), .. }` builds it.
3. **Disk read-back for R1, R2, R3 and R6.** Extend the existing online-add and refresh tests to read the saved state file, through `online_add_app`'s `state_root` at app.rs:14961-14969, not only `app.repository_state`.
4. **Migration on the init shape.** A core `migration::tests` shape and a TUI relaunch case: a schema 3 file written with `testing::write_schema3_state` for a `default_row_pushed` repository whose main checkout `followed_by_v2` onto a feature branch. It must come out `Moved(NotCreated{branch:"main"})`, with raw schema 4 (`testing::raw_schema_version`), backup bytes equal to the source, and Git porcelain unchanged.
5. **The removed-demoted migration shape**, for IN-01 coverage.
6. Optional: one cross-shape test parameterized over `[clone, init]` that walks P1 → P2 → back → P3 in the TUI and reads disk after each step. That would satisfy "every pinning transition" in one place.

### Pattern 3: Release mechanics

**Config.** Verbatim from the repository:

- `.release-please-manifest.json`: `{ ".": "2.9.0" }`
- `release-please-config.json`: `"release-type": "simple"`, `"bump-minor-pre-major": false`, `"changelog-path": "CHANGELOG.md"`, `"include-component-in-tag": false`, and extra-files `Cargo.toml` (generic) plus three `toml` files at `$.package.version`.

[VERIFIED: both files read]

**Bump.** The release-please README says `!` prefixes "represent a breaking change … and will result in a SemVer major", and its versioning doc says "Breaking changes bump the major version" for the default strategy. [CITED: github.com/googleapis/release-please README and docs/customizing.md] From 2.9.0 that makes 3.0.0. `bump-minor-pre-major` affects only versions below 1.0 [ASSUMED], so it is irrelevant at 2.9.0.

**Gate workflow** [VERIFIED: .github/workflows/release-please.yml]:

- The tier is computed from the release PR title against the manifest.
- `major)`: label `release:manual`, `gh pr merge "$num" --disable-auto`, and a comment saying "Major version bump — auto-release is disabled. Review and merge manually to cut the release."
- `release-automerge.yml` lists only `--label 'release:minor'` PRs, so it never touches a major.
- `finalize release branch metadata` runs `cargo update --workspace` and commits `chore: finalize release metadata`.

**How release-please parses the message** [VERIFIED: raw.githubusercontent.com/googleapis/release-please/main/src/commit.ts, fetched this session]:

- A `BREAKING CHANGE` footer becomes a note. In post-processing, "Lines are joined with spaces until the first blank line", so **the breaking note must be one paragraph**. Bullet lines directly after it switch to an extended mode.
- `splitMessages` splits on `/\r?\n\r?\n(?=(?:feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(?:\(.*?\))?: )/`. So a blank line followed by `fix: …` at the bottom becomes a separate changelog entry. **And any such line in a default squash body would inject entries.**
- `BEGIN_COMMIT_OVERRIDE … END_COMMIT_OVERRIDE` in the PR body replaces the message: "if (commit.pullRequest) …", and it still goes through `splitMessages`.
- A parse failure drops the commit, with only a debug-level log.

**Repository merge settings** [VERIFIED: `gh api repos/poindexter12/baude`]:

- `squash_merge_commit_title: COMMIT_OR_PR_TITLE`, which uses the PR title when there are several commits, plus ` (#N)`.
- `squash_merge_commit_message: COMMIT_MESSAGES`, which by default concatenates every commit as `* …` bullets. v2.9.0's squash e02ba91 shows that shape, and its CHANGELOG got exactly one entry.
- `delete_branch_on_merge: false`.
- Required checks: `check (ubuntu-22.04)`, `docker`, `check (macos-15)`.
- No rulesets.

CI checks the PR title and the branch commits (`ci.yml:88-94`), **not the squash body**. So check the curated body with `scripts/check-commit-message.sh <file>`.

**Squash message draft.** It passed `check-commit-message.sh` this session with exit 0, and the title also passed through `-` with exit 0:

```
feat!: pin default rows to the default branch and migrate state to schema 4 (#NNN)

A repository's default row now stays on its default branch through any git switch, and baude takes the default branch from the remote instead of from whatever branch a checkout is on. The first 3.0 launch migrates each workspace's state file once.

BREAKING CHANGE: state files move to schema 4. On first load each workspace's file is migrated once and the schema 3 original is kept beside it as `<state file>.schema3.bak`; baude 2.x refuses a schema 4 file with "unsupported state schema version 4", so to downgrade, quit baude and copy the backup over the state file. Default rows are pinned to the default branch: when a checkout switches away, its row stays where it is as an ordinary row and the default row moves to a worktree on the default branch, which baude creates only when you open it. The default branch comes from the remote, then origin/main, then origin/master, and a repository with none of these is refused with a message naming `git remote set-head <remote> -a`. A remote TUI older than 3.0 cannot remove a default row from a 3.0 daemon.

fix: a restore no longer stalls when one session's release fails
```

Put the same text between `BEGIN_COMMIT_OVERRIDE` and `END_COMMIT_OVERRIDE` in the PR description. Then the release notes do not depend on the owner replacing the `COMMIT_MESSAGES` default in the merge dialog. They should replace it anyway, so main's history is clean. Before the owner merges the release PR, the agent reads its body with `gh pr view <n> --json body,title,labels`. It must show the title `chore(main): release 3.0.0`, the labels `release:major` and `release:manual`, a `⚠ BREAKING CHANGES` section with the footer text, and a Bug Fixes entry. The section heading is [ASSUMED] from release-please's usual CHANGELOG format, because this repository has never had one; 2.0.0 went through Release-As.

The restore-hang fix dbc3c99 is real in released code. v2.9.0 restore Phase B picked `self.sessions.iter_mut().find(|s| s.is_gated())` with no failed-release memory, so one failed release blocked every later session. [VERIFIED: `git show dbc3c99` diff removes those lines; `git show v2.9.0:baude/src/app.rs:969-974`]

**Branch and push facts** [VERIFIED: git and gh this session]:

- After `git fetch`, `git merge-base HEAD origin/main` is `f64393f…`, which equals `origin/main`, so the branch is current. Re-check right before the push.
- `origin/gsd/v3.0-pinned-default-rows` is `88aace5`, the head of **PR #153, MERGED 2026-12-02**. `git merge-base --is-ancestor 88aace5 HEAD` exits 1, because #153 was squash-merged and the branch was rebuilt on f64393f.
- The local branch tracks `origin/gsd/v3.0-pinned-default-rows`.
- So `git push` is rejected as non-fast-forward. To keep the locked branch name, use `git push --force-with-lease=gsd/v3.0-pinned-default-rows:88aace5 origin gsd/v3.0-pinned-default-rows`, then `gh pr create --base main --head gsd/v3.0-pinned-default-rows`. GitHub allows a new PR from a head whose earlier PR merged [ASSUMED]. #153's commits stay reachable through its PR refs. No ruleset protects `gsd/*`.
- The branch carries 166 commits beyond origin/main.

### Pattern 4: Criterion 5 procedure, run this session

**Builds**, which worked offline:

```
git worktree add --detach <scratch>/v281 v2.8.1
(cd <scratch>/v281 && CARGO_TARGET_DIR=<scratch>/target281 cargo build --locked --offline --release -p baude -p bauded)   # exit 0, 2m17s
git worktree add --detach <scratch>/v290 v2.9.0   # same, exit 0, 2m41s
git worktree remove --force <scratch>/v281 <scratch>/v290; git worktree list   # only the main checkout
```

**Isolation**, per binary and per tag, each in a fresh directory:

- `<run>/xdg/baude/state-<ws>.json` and `<run>/xdg/baude/daemon-state-<ws>.json`, both copies of migrated files.
- `env -i PATH=/usr/bin:/bin TERM=xterm-256color HOME=<run>/home XDG_CONFIG_HOME=<run>/xdg XDG_DATA_HOME=<run>/data CLAUDE_CONFIG_DIR=<run>/home/.claude BAUDE_WORKSPACE=<ws> BAUDE_CLAUDE_CMD=true`.
- `env -i` guarantees `BAUDE_DAEMON_URL` and `BAUDE_AUTO_DAEMON` are unset. With no `config.json` in `<run>/xdg/baude`, the TUI attaches to no daemon. `ensure_daemon` returns `None` unless `BAUDE_DAEMON_URL`, `daemon_url` or `auto_daemon` is set [VERIFIED: `git show v2.8.1:baude/src/main.rs:28-43`].
- Config is read from `config_base().join("config.json")`, which is `$XDG_CONFIG_HOME/baude/config.json` [VERIFIED: `git show v2.8.1:baude-core/src/persist.rs:874-880,1092-1095`].
- The filename is `format!("{base}-{}.json", self.name)` [VERIFIED: `git show v2.8.1:baude-core/src/workspace.rs:87-89`].
- The TUI also writes `folder-workspaces.json` and `.lock` files into the scratch dir, so compare only the two state copies.
- Never delete a lock file between runs; use a fresh `<run>` dir instead.

**Where the migrated files come from.** Criterion 5 asks for files "Phase 25 migrated". Produce them with the HEAD build:

- Run the release `bauded` at HEAD once against a scratch copy of a real schema 3 daemon file, as 25-UAT test 1 did.
- Run the HEAD TUI through the same pty driver against a copy of a real `state-<ws>.json`, as 25-UAT test 2 did.
- Then copy the outputs into each old-binary run dir.

This session used a synthetic file, the v2.9.0 golden with `schema_version` set to 4, to prove the procedure only.

**TUI driving: the earlier failure and the fix.** The earlier `script` attempt with piped keys captured 738 bytes and never quit. A missing window size, keys sent during the 250 ms keyboard probe, and the 150 ms sidebar settle gate (`SIDEBAR_ACTION_SETTLE_MS: u64 = 150`, v2.8.1 app.rs:43) all fit that symptom. `q` quits only with sidebar focus; Ctrl-Q steps out to the sidebar (v2.8.1 app.rs:5537-5541, 6065-6067). The working method:

- Python `pty.fork()`, with `TIOCSWINSZ` set to 50×300.
- Pump output for 3 s before the first key.
- Send `n` and wait 4 s; the modal appears with the launch repo prefilled as `<repo>/`, per v2.8.1 `open_new_session_modal` at app.rs:5782-5799.
- Send `\r` and wait 3 s.
- Send `\x11`, wait 0.5 s, send `q`.
- Rebuild the screen from the raw bytes, because ratatui writes only changed cells. Grepping raw output finds split, partial strings.

At `AFTER_N=1.5` the modal had not yet been drawn when Enter was sent, although the refusal still appeared. Use 4 s, and assert that the modal title is visible before sending Enter.

**Results observed this session.** Both TUI runs exited 0; both daemons answered SIGINT with exit 0; every copy was unchanged by sha1, `896dc92b…`, before and after.

| Check | v2.8.1 | v2.9.0 |
|-------|--------|--------|
| TUI first frame | `persistence is blocked: unsupported state schema version 4 in <path>/state-c5ws.json; repair or move the named state file, then restart`, sidebar `no sessions yet` | identical |
| TUI `n` + Enter | `repository admission failed: persistence is blocked: unsupported state schema version 4 in <path>/state-c5ws.json; repair or move the named state file, then restart` | **`State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.`** |
| Daemon stderr at startup, before any request | `daemon persistence blocked: unsupported state schema version 4 in <path>/daemon-state-c5ws.json; repair or move the named state file, then restart` then `save state: persistence is blocked after a state load failure` | identical |
| Daemon stdout | `bauded listening on http://127.0.0.1:<port> — c5ws · Claude Code (0 session(s) restored)` | identical |
| `POST /sessions {"repo":"<scratch repo>"}` | `503`, body `daemon persistence is blocked after a state load failure` | identical |
| Process alive after the checks | yes, `kill -0` | yes |

The source of each string [VERIFIED: `git show <tag>:…`]:

- `"unsupported state schema version {version} in {}"`: persist.rs:218 in both tags.
- `"persistence is blocked: {error}; repair or move the named state file, then restart"`: v2.8.1 app.rs:1595, v2.9.0 app.rs:1757.
- `format!("repository admission failed: {e}")`: v2.8.1 app.rs:6607.
- `"daemon persistence blocked: {error}; repair or move the named state file, then restart"`: v2.8.1 manager.rs:1050, v2.9.0 manager.rs:1169.
- `eprintln!("save state: {error}")` with `"persistence is blocked after a state load failure"`: v2.8.1 manager.rs:1219,1229, v2.9.0 manager.rs:1338,1348.
- `"daemon persistence is blocked after a state load failure"`: v2.8.1 manager.rs:2265 in `admit`, mapped by `MutationError::Persistence(error) => (StatusCode::SERVICE_UNAVAILABLE, error.to_string())` at v2.8.1 api.rs:133.
- The v2.9.0 `n` path: `if self.persistence_blocked || self.persistence_dirty { self.set_message(PERSISTENCE_ACTION_REFUSAL.into()); return; }` in `begin_online_add`, v2.9.0 app.rs:7051-7053, with the constant at app.rs:45.

The daemon prints `save state: …` once more at SIGINT shutdown. Copy stderr **before** the POST, so the startup line is the captured save-guard proof. Bind a scratch port with `--bind 127.0.0.1:<free port>` and never use 8642 or 8643, the owner's auto-daemon ports. Run the daemon with its cwd in the scratch repo.

**Downgrade drill.** 25-UAT deferred it to this phase. After the HEAD build migrates a scratch copy, `cp <file>.schema3.bak <file>`, then run v2.9.0 on it. It should load and restore with no `persistence is blocked`. That validates the README downgrade text. This drill was not run this session.

### Pattern 5: The live-state run, criterion 2

**The audit list was never written down.** REQUIREMENTS.md:8, 24-CONTEXT.md:69 and 25-CONTEXT.md:67 give only two examples and the count. A read-only reconstruction this session reads every non-`.bak` state file and lists `primary_default` rows whose recorded `observed_branch` is not `refs/heads/<origin/HEAD target>`. It found exactly **8 rows, 2 of them baude-made**, which matches the audit description. It also found one 9th candidate, the DEFR-05 case. [VERIFIED: read-only script over `~/.config/baude`, all files `schema=3`]

| # | Workspace file | Repository | Checkout key | Recorded branch | Baude-made | Path | Live HEAD now | Recorded default |
|---|----------------|-----------|--------------|-----------------|-----------|------|---------------|------------------|
| 1 | state-iarx-com.json | ai-scorecard | 1 | gsd/v2.3-milestone-close | yes | linked, `primary-1` | same | main |
| 2 | state-iarx-com.json | [private state-iarx-com.json:72 repository] | 72 | [private state-iarx-com.json:72 recorded_branch] | yes | linked, `primary-72` | same | main |
| 3 | state-iarx-com.json | [private state-iarx-com.json:79 repository] | 79 | [private state-iarx-com.json:79 recorded_branch] | no | main | **main**, so it will re-observe as Unchanged on its default | main |
| 4 | state-iarx-com.json | [private state-iarx-com.json:81 repository] | 81 | [private state-iarx-com.json:81 recorded_branch] | no | main | same | main |
| 5 | state-marketplaces.json | [private state-marketplaces.json:2 repository] | 2 | [private state-marketplaces.json:2 recorded_branch] | no | main | [private state-marketplaces.json:2 live_head] | main |
| 6 | state-marketplaces.json | [private state-marketplaces.json:3 repository] | 3 | [private state-marketplaces.json:3 recorded_branch] | no | main | same | main |
| 7 | state-marketplaces.json | [private state-marketplaces.json:67 repository] | 67 | [private state-marketplaces.json:67 recorded_branch] | no | main | same | main |
| 8 | state-poindexter12.json | maxwells-wallet | 130 | claude/deps-sweep-in-range | no | main | [private state-poindexter12.json:130 live_head] | main |
| 9? | state-ado.json | nexia-fulfillment | 1 | [private state-ado.json:1 recorded_branch] | no | linked | [private state-ado.json:1 live_head] | Fulfillment-17.18-Release, a stale recorded HEAD; the remote says 17.20 |

**What this means for the plan:**

- Migration runs per state file on first load. The 8 rows span **three workspaces, iarx-com, marketplaces and poindexter12**, plus `ado` for the candidate. So the owner launches the 3.0 TUI once per workspace, `BAUDE_WORKSPACE=<ws>` or from a folder bound to it.
- The other files migrate whenever their workspace is next opened: claude, jacaranda, joese-iarx, nexia, opencode, and the three `daemon-state-*`.
- A workspace lock is held while that workspace's v2.9.0 TUI runs. A baude process was running during research. Quit each workspace's 2.9.0 instance first.
- The installed binary is the mise shim `baude 2.9.0`. After the run, that binary refuses the migrated files. So until 3.0.0 is released and installed, the owner must keep using the 3.0 build, through the `baude-prerelease` lane from the memory notes [ASSUMED], or downgrade from the backups.
- `config.json` has no `auto_daemon`, so the TUI runs local. [VERIFIED: keys only, `auto_daemon= None`]
- Migration resolves offline from recorded refs, D-RESOLUTION. Row 9 will therefore be demoted against `Fulfillment-17.18-Release`, and only an `r` refresh corrects it to 17.20.
- Rows whose live HEAD moved, 5 and 8, are moved by the live HEAD, not the recorded one.

**Check-script design.** Read-only, Python `-I`, `GIT_OPTIONAL_LOCKS=0`. It never prints env or `config.json`.

1. Before the run:
   - Record sha256 for every `state-*.json` and `daemon-state-*.json`.
   - Record `git worktree list --porcelain` and `git for-each-ref refs/heads` for each audited repository.
   - Save the audit table above as `26-AUDIT-BASELINE.md`, or as JSON, in the phase dir. That fixes the list the owner confirms.
2. After the run, for each file the owner launched:
   - `schema_version == 4`.
   - `<file>.schema3.bak` exists and its sha256 equals the pre-run hash. Also `cmp` it against the tarball copy.
   - No `.<file>.schema4.tmp-*` or `.<file>.schema3.bak.tmp-*` leftovers [VERIFIED: persist.rs:993-997 naming].
3. For each audited checkout key, PASS if either:
   - (a) the row is no longer `primary_default`: it is `main` for a main checkout, or `managed_branch` with `managed_by_baude: true` for rows 1 and 2, and its `observed_branch` is unchanged or equals the live HEAD. In that case either another row of that repository is `primary_default` on `refs/heads/<default>`, or no `primary_default` row exists, which means the default is not created, held or removed; or
   - (b) the row is still `primary_default` and now `observed_branch == refs/heads/<default>`, which is the expected result for row 3.
4. Git is unchanged: worktree porcelain and branch heads equal the pre-run capture. No worktree is created, per D-NOCREATE.
5. Manual: the owner reads the announcement text, the `i` modal of each demoted or left repository, and the sidebar `default · <branch> · not created` or held reason. For a not-created default, a state file cannot show "why it cannot", because a `NotCreated` default is derived and not persisted.

Tarball: `tar -czf ~/<durable dir>/baude-config-$(date +%Y%m%dT%H%M%S).tgz -C ~/.config baude`, stored with mode 0600. It contains `daemon-vapid.json`, the PWA push key, so keep it out of the scratchpad, out of git and off anything cloud-synced. Suggest a location such as `~/Backups/baude/`, and confirm it with the owner.

### Pattern 6: README

Current state, read this session:

- Line 25 says "schema-v3 state retains standalone sessions across restarts". It should say "the state file" or "schema 4 state".
- Lines 358-528 hold `## Default branch`, `### Default row`, `### Where the answer comes from`, `### Offline` and `### Online`. Phases 23 and 24 already wrote these, and they already name `git remote set-head <remote> -a` at :428.
- Line 77 gives the state file location `~/.config/baude/state-<workspace>.json`.
- Lines 959-961 cover legacy state files.
- Nothing mentions schema 4, `.schema3.bak`, downgrade or the migration notice.

**The "Upgrading to 3.0" section** should sit after `## Install` (:42) or before `## Usage` (:68), and contain:

1. Three breaking changes, each with a link to its full section: state schema 4; default rows pinned (`#default-row`); default branch from the remote (`#where-the-answer-comes-from`) with the `git remote set-head <remote> -a` hint.
2. What first launch does. Each workspace's file migrates once, on that workspace's first 3.0 load, by the TUI or the daemon for its own file. Drifted default rows move by the default-row rule; nothing in Git is switched, created or deleted. The one notice uses the new IN-01 wording, with an example. `i` shows a repository's demoted or left reason.
3. The backup: `<state file>.schema3.bak` beside the state file, for example `~/.config/baude/state-<workspace>.json.schema3.bak`, written before anything changes. It is named after the primary file even when the source was the legacy un-suffixed file [VERIFIED: persist.rs:252-261]. A later re-upgrade keeps the first backup [VERIFIED: migration.rs:2438-2486 `downgrade_and_reupgrade_keeps_the_first_backup`].
4. Older binaries: 2.x shows `persistence is blocked: unsupported state schema version 4 in <path>; …` and restores nothing, and the daemon logs `daemon persistence blocked: …`. Neither rewrites the file.
5. Downgrade: quit every baude and bauded for that workspace, `cp ~/.config/baude/state-<ws>.json.schema3.bak ~/.config/baude/state-<ws>.json`, the same for `daemon-state-<ws>.json`, then start 2.x. Changes made under 3.0 are lost. Never delete lock files; see "When a workspace is already open".
6. Remote TUI compatibility: a remote TUI older than 3.0 cannot remove a default row from a 3.0 daemon, so upgrade both.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Old-binary acquisition | downloads of release assets | `git worktree add --detach <tag>` + `cargo build --locked --offline` | Decided; offline builds worked this session |
| Detecting nested parentheses | ad-hoc grep | `scripts/check-commit-message.sh <file>` and `-` | Same oracle as CI |
| Release notes fix-up | editing CHANGELOG.md on the release branch | `BEGIN_COMMIT_OVERRIDE` in the feature PR body | release-please regenerates its PR and would overwrite a hand edit |
| Fixture repositories | new git setup code | `testing::pushed_repo`, `default_row_clone`, `default_row_pushed`, `admission_repo`, `admission_repo_cloned`, `write_schema3_state`, `followed_by_v2`, `drift_like_v2`, `raw_schema_version`, `worktree_porcelain`, `branch_heads` | Templates via `BAUDE_GIT_TEMPLATE_DIR`; realistic shapes |
| Terminal capture | grepping raw pty output | the screen model in Code Examples | ratatui draws only the changed cells, so raw text is fragmented, as seen this session |

## Runtime State Inventory

The live run is a data migration, so this inventory covers it.

| Category | Items Found | Action Required |
|----------|-------------|------------------|
| Stored data | `~/.config/baude`, all at schema 3: `state-{ado,claude,iarx-com,jacaranda,joese-iarx,marketplaces,nexia,opencode,poindexter12}.json` and `daemon-state-{claude,opencode,prerelease}.json`. A legacy `daemon-state.json` from Jul 2 is still there, along with older dated `.bak-2026…` copies. | Data migration happens on each workspace's first 3.0 load. Take the tarball before; the check script runs after. |
| Live service config | None. The daemons are not running, and the `daemon-state-*` files date from Sep. | None |
| OS-registered state | A running `baude` process (pid seen during research) holds a workspace lock. The mise shim `baude` reports 2.9.0. | The owner quits the 2.9.0 instances per workspace before the run, and uses the 3.0 build afterwards. |
| Secrets/env vars | `daemon-vapid.json`, the PWA VAPID key, goes into the tarball. Nothing is renamed. | Tarball mode 0600 in a durable, non-synced location |
| Build artifacts | `~/.local/share/baude/worktrees/<ws>` hold baude-made worktrees, including `primary-1` and `primary-72` for rows 1 and 2. They are not changed by migration, per D-NOCREATE. | None; the check script verifies they are unchanged |

## Common Pitfalls

### Pitfall 1: The default squash body injects or breaks release notes
**What goes wrong:** `COMMIT_MESSAGES` concatenates 166 commits. A body line after a blank line that starts `fix: ` or `docs(26): ` at column 0 is split into its own changelog entry, and nested parentheses in any of them can drop the commit.
**How to avoid:** The owner pastes the curated message, and the PR body carries `BEGIN_COMMIT_OVERRIDE`. Check with `check-commit-message.sh`.
**Warning signs:** The release PR body lists `docs(...)` entries, or there is no release PR at all after the merge.

### Pitfall 2: A multi-paragraph BREAKING CHANGE footer gets truncated
**What goes wrong:** release-please joins the note only to the first blank line.
**How to avoid:** Make the footer one paragraph, as in the draft above.

### Pitfall 3: A plain push to the locked branch name
**What goes wrong:** It is rejected, because the remote branch is 88aace5 from the merged #153 and not an ancestor. A bare `--force` could also clobber anything pushed in the meantime.
**How to avoid:** `--force-with-lease=gsd/v3.0-pinned-default-rows:88aace5`. Run `git fetch origin` and re-check `git merge-base HEAD origin/main == origin/main` immediately before.

### Pitfall 4: "Final commit" drift
**What goes wrong:** Phase docs such as SUMMARY or VERIFICATION get committed after the gates, so the gate no longer ran on the pushed commit. The macOS gate took about 28 min (1684.6 s suite at load 33) and the Linux gate about 2 min of tests [VERIFIED: 25-REVIEW-FIX.md].
**How to avoid:** Commit every pre-push artifact first, then gate, then push without new commits. Post-push records such as live-run evidence and UAT go in after the merge, or the gates re-run before the push.

### Pitfall 5: Criterion 5's v2.9.0 `n` string
**What goes wrong:** Expecting `repository admission failed:` from v2.9.0 makes the run look like a failure when it is not.
**How to avoid:** Record the v2.9.0 expected text, `State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.`, with its source line and the reason: the Phase 23 online add guards persistence before admission. The schema error is still shown at the first frame.

### Pitfall 6: Old-binary runs touching the owner's real state or daemons
**How to avoid:**
- Use `env -i` with every path in scratch, and a non-default `--bind` port.
- Never point `XDG_CONFIG_HOME` at `~/.config`.
- Compare only the two copied files; `folder-workspaces.json` and locks are created there legitimately.

### Pitfall 7: The BL-15 Linux gate E0463 race
**How to avoid:** If the Linux gate fails with `can't find crate`, re-run with `GATE_LINUX_TARGET_DIR=/tmp/linux-gate-target scripts/gate.sh --linux` [VERIFIED: gate.sh header].

### Pitfall 8: Load-sensitive timing tests
`remote_query_uses_one_deadline_across_remotes` and three bauded tests missed their bounds at load averages above 20 and passed alone [VERIFIED: 25 deferred-items.md]. Gate on a quiet host; never edit their bounds to pass.

### Pitfall 9: The live run blocked by the workspace lock, or attaching to an old daemon
**How to avoid:** Quit the 2.9.0 instance for each workspace first. With no `auto_daemon` in config this risk is low, but check `BAUDE_DAEMON_URL` is unset in the launching shell without printing it, for example `[ -z "${BAUDE_DAEMON_URL+x}" ] && echo unset`.

## Code Examples

### TUI pty driver
Run in this session; the file is `<scratchpad>/c5/scripts/drive_tui.py`.
```python
pid, fd = pty.fork()
if pid == 0:
    os.execv(binary, [binary, repo])          # launch dir = scratch repo, so n prefills it
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 300, 0, 0))
pump(fd, buf, 3.0)                            # keyboard probe 250 ms + restore + first frame
os.write(fd, b"n");   pump(fd, buf, 4.0)      # past the 150 ms settle gate; modal drawn
os.write(fd, b"\r");  pump(fd, buf, 3.0)      # submit the prefilled path
os.write(fd, b"\x11"); pump(fd, buf, 0.5)     # ctrl-q: focus the sidebar
os.write(fd, b"q");   pump(fd, buf, 5.0)      # quit; waitpid gives exit 0
```
`pump` reads with `select` so the child never blocks on a full pty. Call it as `python3 -I drive_tui.py <bin> <repo> <out>` under `env -i …`.

### Screen model
Rebuilds ratatui's diffed output; the file is `<scratchpad>/c5/scripts/screen.py`. It handles CSI `H`/`f` cursor moves, `K`/`J` erases, `A`-`D` moves and printable UTF-8, and ignores SGR. It prints the screen at given byte offsets. Assert on the bottom row, the status line, and on the modal title `new session — repo path or github url`.

### Daemon check
Run in this session.
```bash
cd "$RUN/repo"
env -i PATH=/usr/bin:/bin HOME=$RUN/home XDG_CONFIG_HOME=$RUN/xdg XDG_DATA_HOME=$RUN/data \
  CLAUDE_CONFIG_DIR=$RUN/home/.claude BAUDE_WORKSPACE=$WS BAUDE_CLAUDE_CMD=true \
  "$BIN/bauded" --bind 127.0.0.1:$PORT > "$RUN/daemon.out" 2> "$RUN/daemon.err" & DPID=$!
# wait until GET /sessions answers, then:
cp "$RUN/daemon.err" "$RUN/daemon.err.before-post"     # startup save-guard proof
curl -s -o "$RUN/post.body" -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
  --data "{\"repo\":\"$RUN/repo\"}" "http://127.0.0.1:$PORT/sessions" > "$RUN/post.code"
kill -0 $DPID && echo running; kill -INT $DPID; wait $DPID; echo "exit=$?"
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| 2.0.0 via `Release-As` and betas | 3.0.0 via a `feat!:` + `BREAKING CHANGE:` squash | this phase | First major with a generated BREAKING CHANGES section here; verify the release PR body |
| The migration notice counts held and removed as left | `moved; demoted; left` | this phase, IN-01 | Test strings change in core, TUI and daemon |

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | `bump-minor-pre-major` matters only below 1.0, so `feat!` at 2.9.0 gives 3.0.0 | Pattern 3 | Wrong version proposed. Mitigated: the agent reads the release PR title before the owner merges |
| A2 | release-please renders the footer under a `⚠ BREAKING CHANGES` heading in CHANGELOG and the release body | Pattern 3 | Notes lack the section. Mitigated by the release-PR body check and the override fallback |
| A3 | GitHub accepts a new PR from a head branch whose earlier PR, #153, merged, after a force-with-lease push | Pattern 3 | Need a new branch name, which would contradict the locked "from gsd/v3.0-pinned-default-rows" and needs an owner decision |
| A4 | The reconstructed 8 rows are the 2026-11-29 audit's 8 | Pattern 5 | The wrong rows get checked. Mitigated: the owner confirms the baseline table before the run |
| A5 | nexia-fulfillment, row 9, was not counted in the 8 | Pattern 5 | Low; the check includes it as informational |
| A6 | The owner's `baude-prerelease` lane can run the 3.0 build until release | Pattern 5 | The owner is stuck on refused state. Fallback: the backups |
| A7 | The `fix:` trailing piece becomes a Bug Fixes entry without disturbing the feat!'s breaking note | Pattern 3 | Based on the `splitMessages` source read this session, MEDIUM; verify on the release PR |

## Open Questions (RESOLVED)

1. **PWA scope for IN-01, Option A vs B.**
   - What we know: the daemon note covers only gather-failed repositories, so the PWA's "left as it was" is not wrong today. The locked decision names the PWA note.
   - Recommendation: Option B, a `state: "demoted"` note, the PWA label taken from `state`, and the cache bumped to `baude-v13`. Confirm at plan check.
   - RESOLVED: Option B, implemented in 26-01 and 26-02.
2. **The exact head separator.** Is it `moved 1 default row; demoted 1; left 1 as it was` or `moved 1 default row, demoted 1, left 1 as it was`?
   - Recommendation: semicolons, as in the locked example. Keep the moved-only and zero forms unchanged.
   - RESOLVED: semicolons, 26-01 `message()`.
3. **The v2.9.0 `n` refusal text** differs from criterion 5's words.
   - Recommendation: record it as v2.9.0's expected value, with the source line, and run the rest of the procedure unchanged. v2.8.1 satisfies the ROADMAP text exactly.
   - RESOLVED: recorded as v2.9.0 expected value in 26-06.
4. **Which workspaces the owner launches.**
   - Recommendation: iarx-com, marketplaces and poindexter12, which are required for the 8 rows, plus ado for row 9. Others migrate on their next launch and need no check now.
   - RESOLVED: owner decides each candidate row at the 26-10 checkpoint; files to launch are printed by `before`.
5. **Where the tarball goes.** It must be durable and outside the scratchpad. Ask the owner, for example `~/Backups/baude/`.
   - RESOLVED: owner-chosen durable path, validated by the 26-07 `destination` and `archive` modes at 26-10.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo + offline registry | tag builds, gates | ✓ | builds of v2.8.1 and v2.9.0 succeeded `--offline` | — |
| cargo-nextest | gate | ✓ | 0.9.152, CI pins 0.9.150 | `mise use -g github:nextest-rs/nextest@cargo-nextest-0.9.150` |
| docker | `gate.sh --linux` | ✓ | 29.10.1 | — |
| node | web suites | ✓ | v26.14.0 | — |
| python3 stdlib pty | criterion 5 TUI driver | ✓ | 3.15.2 (no pyte) | `/usr/bin/expect` is present |
| git | everything | ✓ | 2.54.0 (Apple Git-157) | — |
| gh | PR, release PR inspection | ✓ | 2.106.1 | — |
| curl | daemon POST | ✓ | system | — |

**Missing dependencies with no fallback:** none.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | cargo-nextest, CI pin 0.9.150; `cargo test --doc` for doctests; node:test for the PWA |
| Config file | none at repo root; `scripts/gate.sh` sets the env (`BAUDE_GIT_TEMPLATE_DIR`, isolated HOME) |
| Quick run command | `cargo nextest run -p baude-core -E 'test(/^migration::tests::/)'` (baseline this session: 12 of 12 selected passed, exit 0, 22 s without templates) |
| Full suite command | `scripts/gate.sh`, then `scripts/gate.sh --linux` |

### Phase Requirements → Test Map
| Req / Criterion | Behavior | Test Type | Automated Command | File Exists? |
|-----|----------|-----------|-------------------|-------------|
| REL-03 / SC1 | Resolution steps R1-R7 on clone and init, with Git + state-file assertions | integration, TUI and daemon | `cargo nextest run -p baude -E 'test(/online_add_|refresh_default_|e2e_/)'`; `cargo nextest run -p bauded -E 'test(/refresh_default|default_row_/)'` | partial ✅; ❌ Wave 0: R4 master e2e, disk read-backs |
| REL-03 / SC1 | Pinning transitions P1-P5 on the init shape | integration | `cargo nextest run -p baude -E 'test(/default_row_/)'`, `-p bauded` same | ❌ Wave 0: init-shape variants |
| REL-03 / SC1 | Schema 3 migration on init + removed-demoted | unit + integration | `cargo nextest run -p baude-core -E 'test(/^migration::tests::shape_/)'`, `-p baude -E 'test(/migration_/)'` | ❌ Wave 0 |
| IN-01 | `message()` forms, `demoted()` count, `i` modal label, daemon log line, optional /rows note + PWA | unit + render + node | `cargo nextest run -p baude-core -E 'test(/^migration::tests::/)'`; `cargo nextest run -p baude -E 'test(/migration_shapes/)'`; `cargo nextest run -p bauded -E 'test(/migration_shapes/)'`; `bash scripts/check-web-suites.sh`; `cargo nextest run -p bauded -E 'test(service_worker_shell_matches_served_assets)'` | update existing; ❌ new removed-demoted test |
| SC2 | Live migration of the 8 rows, backups byte-equal, no Git change | manual + script | `python3 -I <phase>/scripts/check-live-migration.py --baseline … --config ~/.config/baude` (read-only) | ❌ Wave 0: script + baseline |
| SC3 | README section + line 25; release notes contain the 3 breaking changes + 2 extras | manual review + grep of fixture output | `grep -n 'Upgrading to 3.0\|schema3.bak\|set-head' README.md`; `gh pr view <release PR> --json body` | ❌ |
| SC4 | gates pass; release PR proposes 3.0.0, `release:major` + `release:manual`, not auto-merged; owner merges | script + manual | `scripts/gate.sh; echo $?`, `scripts/gate.sh --linux; echo $?`; `gh pr view <n> --json title,labels,autoMergeRequest` | n/a |
| SC5 | v2.8.1 and v2.9.0 TUI and daemon refusals, copies byte-equal, processes alive | scripted manual, scratch | `drive_tui.py` + `screen.py` + the daemon curl block above; `shasum` before and after | ❌ Wave 0: commit the drivers under `.planning/phases/26-…/scripts/` or keep them in scratch and paste the outputs into VALIDATION evidence |
| Downgrade | `.schema3.bak` copied back loads in v2.9.0 | scripted manual, scratch | the same harness, HEAD migrates then v2.9.0 loads | ❌ |

### Sampling Rate
- **Per task commit:** the targeted nextest filter for the touched crate, plus `bash scripts/check-web-suites.sh` when the PWA changes.
- **Per wave merge:** `cargo nextest run -p baude-core -p baude -p bauded -E 'test(/migration|default_row|online_add|refresh_default/)'`.
- **Phase gate:** `scripts/gate.sh` and `scripts/gate.sh --linux` on the final commit, both exit 0 captured directly, before the owner's go.

### Wave 0 Gaps
- [ ] Core migration shape tests: drifted default on the `default_row_pushed` init shape → `Moved(NotCreated main)`; removed default demoted → `Demoted`.
- [ ] TUI e2e on `admission_repo`, the init shape: P1, P2, P3 with `saved_state_at` + porcelain + branch heads; the R4 master fallback add.
- [ ] Disk read-back added to the R1, R2, R3 and R6 TUI tests.
- [ ] Daemon: one default-row transition on a `pushed_repo` repository.
- [ ] IN-01 tests rewritten first: expected strings for every head form with demoted.
- [ ] `check-live-migration` script + `26-AUDIT-BASELINE` captured read-only before the owner run.
- [ ] The criterion 5 harness, as scratch scripts, with expected strings per tag.

## Security Domain

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | no | the daemon is unchanged; the criterion 5 daemon binds 127.0.0.1 on a scratch port |
| V5 Input Validation / Output Encoding | yes | Migration reasons come only from public Display texts, never Git stderr [VERIFIED: migration.rs:111-116 doc]. The PWA escapes them with `removal.escapeHtml` [VERIFIED: removal-controller.js:611-614]. A new `demoted` label must stay a constant, not wire text |
| V6 Cryptography | no | — |
| V8 Data Protection | yes | The live tarball holds `daemon-vapid.json`: mode 0600, not synced, not in git. Never print env or config values in logs or evidence |
| V14 Configuration | yes | Release workflow permissions are unchanged; no agent merges |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Git stderr or paths leaking into the PWA through the migration note | Information disclosure | Keep reasons from `public_message()` and `HeldReason` Display; tests assert no `fatal:` (migration.rs:1167) |
| HTML injection through a repository name in a `demoted` clause on the PWA | Tampering | `esc(note.reason)`; label constant |
| Old-binary drill touching real state | Tampering | `env -i` + scratch XDG; sha compare |
| The live tarball exposing the VAPID key | Information disclosure | 0600, durable private dir |
| Release-notes manipulation via an unreviewed squash body | Repudiation | `BEGIN_COMMIT_OVERRIDE` in the reviewed PR body; release-PR body check before the owner's merge |

## Sources

### Primary (HIGH confidence)
- Repository files read this session:
  - `baude-core/src/migration.rs` (1-480, 1140-1175, 1520-1550, 2436-2500), `persist.rs` (18-29, 244-261), `default_row.rs` (68-101, 490-515), `testing.rs` (385-760)
  - `baude/src/app.rs` (1025-1040, 1220-1232, 5980-6000, 10530-10560, 11513-11592, 14961-14991, 15020-15075, 25082-25250), `baude/src/ui.rs` (2250-2285)
  - `bauded/src/manager.rs` (905-925, 995-1004, 1090-1125, 6045-6100), `bauded/src/web.rs` (195-225), `bauded/web/removal-controller.js` (600-620), `bauded/web/tests/removal-controller.test.js` (2150-2180), `bauded/web/sw.js`
  - `release-please-config.json`, `.release-please-manifest.json`, `.github/workflows/{release-please,release-automerge,release,ci}.yml`, `scripts/gate.sh`, `scripts/check-commit-message.sh`, `CHANGELOG.md`, `README.md`
- Tag sources via `git show v2.8.1:` and `v2.9.0:`, at the lines cited in Pattern 4.
- Live runs this session: v2.8.1 and v2.9.0 builds, TUI pty runs and daemon runs; the outputs are quoted in Pattern 4.
- `gh api` repository settings and branch protection; `gh pr list`, which shows #153 merged.
- release-please `src/commit.ts` (raw.githubusercontent.com), fetched this session.

### Secondary (MEDIUM confidence)
- release-please README and docs/customizing.md, through WebFetch summaries: `!` means a major bump, `BEGIN_COMMIT_OVERRIDE`, and footers carrying several changes.

### Tertiary (LOW confidence)
- The `⚠ BREAKING CHANGES` heading format, and whether a new PR can open from a previously merged head branch.

## Metadata

**Confidence breakdown:**
- IN-01 change map: HIGH. Every site and test was read.
- Coverage matrix: HIGH for the test names and fixture shapes, MEDIUM for completeness. Test names were mapped by grep, then the bodies were sampled.
- Criterion 5: HIGH. Both tags were built and run end to end.
- Release mechanics: HIGH for config, workflows and branch facts; MEDIUM for how the generated notes render. Check them on the release PR.
- The live audit list: MEDIUM, a reconstruction.

**Research date:** 2026-12-07
**Valid until:** 2026-12-21, or until origin/main moves or the owner's live state changes. The audit table reflects state files as of today.
