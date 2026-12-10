# Phase 26: Validation and v3.0.0 Release - Context

**Gathered:** 2026-12-07
**Status:** Ready for planning

<domain>
## Phase Boundary

Prove default-branch fidelity end to end on realistic fixtures and on the owner's live state, document the three breaking changes, and ship v3.0.0 through release-please with the major merged by hand. Phases 24, 25 and 26 ship together: Phase 24 must never reach main alone. The phase also fixes the migration notice wording for demoted repositories, review IN-01 from Phase 25, before the release.

</domain>

<decisions>
## Implementation Decisions

### Release mechanics
- One PR from gsd/v3.0-pinned-default-rows carrying phases 24, 25 and 26, squash-merged with the title `feat!: pin default rows to the default branch and migrate state to schema 4` and a `BREAKING CHANGE:` footer naming the three breaking changes: state schema 4 with the `.schema3.bak` backup and older binaries refusing it, default-row behavior, and default-branch resolution with the `git remote set-head <remote> -a` hint. release-please then proposes 3.0.0 on its own. — **Reversibility:** one-way — a published major version, tag and GitHub Release cannot be withdrawn cleanly
- The branch is pushed and the PR opened only after `scripts/gate.sh` and `scripts/gate.sh --linux` both pass on the final commit and the owner says go at a checkpoint. The owner squash-merges the PR and then merges the 3.0.0 release PR by hand. No agent merges either PR. — **Reversibility:** one-way — pushing to main triggers release-please and publishes the release
- The squash title and body must contain no nested parentheses, or release-please skips the commit; check with `scripts/check-commit-message.sh`. The branch must be based on current origin/main before the PR opens.

### Live-state migration, criterion 2
- After the PR's CI is green and before the owner merges, the owner launches the 3.0 build once on live state. Immediately before that, a dated tarball of `~/.config/baude` is taken into a durable location outside the scratchpad. After the run, each of the 8 default rows the 2026-11-29 audit found on a feature branch is checked: it sits on its default branch or shows why it cannot, and each `.schema3.bak` is present and byte-equal to the pre-run file. — **Reversibility:** one-way — migrates the owner's real state; the backup and tarball allow a downgrade but the run itself cannot be undone

### Migration notice wording, review IN-01
- Demoted repositories get their own count and clause: the head reads like 'moved 3; demoted 1; left 1 as it was', and each demoted repository gets a clause 'demoted <name>: <reason>'. Held-elsewhere and removed-folder cases are demoted; only repositories truly left byte-equal are 'left'. The same wording applies in the TUI notice, the `i` modal and the PWA note, and in the daemon's log line, all from the one `MigrationReport::message()`.

### README
- A dedicated 'Upgrading to 3.0' section covering: state schema 4, where the `.schema3.bak` backup is kept and how to downgrade by copying it back, that older binaries refuse schema 4; default-row behavior, rows pinned to the default branch; default-branch resolution and the `git remote set-head <remote> -a` hint. Existing sections are corrected where they contradict it, including README line 25's 'schema-v3 state'.

### Decided autonomously
- [End-to-end tests] Q: 'Fixture shape for criterion 1' → Selected: 'Extend the existing tracer fixtures with a real clone and a git init repository with an added remote and no origin/HEAD, covering each resolution step, every pinning transition and a schema 3 migration, asserting on Git metadata and state files' — test-only code
- [Old-binary check] Q: 'Source of the released binaries for criterion 5' → Selected: 'Build v2.8.1 and v2.9.0 from their tags in scratch worktrees with their own target directories, --locked --offline, as the WR-03 golden was built; no downloads' — scratch only, nothing kept
- [Old-binary check] Q: 'Which released versions to run' → Selected: 'Both v2.8.1, as criterion 5 requires, and v2.9.0, the realistic downgrade target, each through the full criterion 5 procedure' — adds one run
- [Docs] Q: 'Stale README text' → Selected: 'Fix README line 25 schema-v3 wording with the upgrade section' — docs edit
- [Docs] Q: 'Release-note extras' → Selected: 'Also state the restore-hang fix dbc3c99 and that a remote TUI older than 3.0 cannot remove a default row from a 3.0 daemon, Phase 24 IN-03' — text edit before merge

### Claude's Discretion
None.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `baude-core/src/testing.rs` fixture helpers: `followed_by_v2`, `drift_like_v2`, `write_schema3_state`, `raw_schema_version`, `FixtureRoot`, and the git template repos via `BAUDE_GIT_TEMPLATE_DIR`.
- Tracer tests: `migration::tests::tracer_*` in baude-core, `migration_tracer_*` in baude and bauded; Phase 23 resolution tests for ls-remote, origin/main and origin/master fallbacks and the set-head refusal; Phase 24 pinning tests.
- `MigrationReport::message()` in baude-core/src/migration.rs is the single source of the notice text; `classify` around line 358 counts held and removed as left.
- Phase 25 UAT scratch procedure: `XDG_CONFIG_HOME` scratch dir, `BAUDE_WORKSPACE`, `BAUDE_CLAUDE_CMD=true`, and a `check.sh` for schema version, backup bytes and temp leftovers.

### Established Patterns
- Gates: `scripts/gate.sh` then `scripts/gate.sh --linux`, exit codes captured directly, never piped.
- release-please, release-type simple, CHANGELOG.md plus Cargo.toml versions; PRs are squash-merged with the PR title as the subject; majors merged by hand.
- `scripts/check-commit-message.sh` and `.githooks` refuse nested parentheses.
- The PWA cache version in bauded/web/sw.js must be bumped when web assets change, pinned by a test in bauded/src/web.rs.

### Integration Points
- README.md, CHANGELOG.md through release-please, the PR body and squash message.
- migration.rs `message()` and `classify`; the TUI `i` modal in ui.rs; the daemon /rows note in manager.rs; removal-controller.js `migrationLine`.

</code_context>

<specifics>
## Specific Ideas

- Criterion 5 procedure is fully specified in ROADMAP Phase 26 criterion 5; apply it to v2.8.1 and v2.9.0.
- The 8 audited drifted rows from 2026-11-29 include maxwells-wallet on claude/deps-sweep-in-range and ai-scorecard on gsd/v2.3-milestone-close, two of them baude-made worktrees; the full list is in the milestone record; the Phase 25 scratch run already showed loadout, jacaranda-apps and maxwells-wallet demoted in the poindexter12 workspace.

</specifics>

<deferred>
## Deferred Ideas

- Core backstop refusing a schema 4 write over a path that still needs migration, Phase 25 IN-06.
- A restore-error list instead of the single slot, Phase 25 IN-07.
- Golden coverage of the remaining persisted variants, Phase 25 IN-08.
- The discover_repository git-spawn cut and the Phase 23 follow-ups.

</deferred>
