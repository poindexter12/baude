# Phase 26: Validation and v3.0.0 Release - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-07
**Phase:** 26-validation-and-v3-0-0-release
**Areas discussed:** Release mechanics, Live-state migration, Migration notice wording, README

---

## Release mechanics

| Option | Description | Selected |
|--------|-------------|----------|
| Accept, recommended | One PR, feat! title plus BREAKING CHANGE footer, Claude pushes on the owner's go, the owner merges both PRs by hand | ✓ |
| Release-As footer | Same single PR, version forced with a Release-As: 3.0.0 footer | |
| Split PRs | One PR per phase merged back to back before any release PR | |

**User's choice:** Accept, recommended

---

## Live-state migration

| Option | Description | Selected |
|--------|-------------|----------|
| Accept, recommended | Tarball first, the owner runs the 3.0 build on live state after CI is green and before merging, Claude checks the result | ✓ |
| After release | Migrate live state only with the released 3.0.0 binary after both PRs merge | |
| Run it now | First Phase 26 step, with the current local build | |

**User's choice:** Accept, recommended

---

## Migration notice wording

| Option | Description | Selected |
|--------|-------------|----------|
| Separate count | 'moved 3; demoted 1; left 1 as it was' with 'demoted <name>: <reason>' clauses | ✓ |
| Verb per clause | One left count, each clause says what happened | |
| You decide | Claude picks consistent wording | |

**User's choice:** Separate count

---

## README

| Option | Description | Selected |
|--------|-------------|----------|
| Upgrade section | A dedicated 'Upgrading to 3.0' section | ✓ |
| Inline edits | Update existing sections in place, release notes carry the upgrade story | |
| You decide | Claude picks the structure | |

**User's choice:** Upgrade section

---

## Decided autonomously

[auto] [End-to-end tests] — Q: "Fixture shape for criterion 1" → Selected: "Extend tracer fixtures with a real clone and a git init repository with an added remote and no origin/HEAD" (reversible technical — decided autonomously: test-only code)
[auto] [Old-binary check] — Q: "Source of the released binaries" → Selected: "Build v2.8.1 and v2.9.0 from tags in scratch worktrees, --locked --offline" (reversible technical — decided autonomously: scratch only)
[auto] [Old-binary check] — Q: "Which released versions to run" → Selected: "Both v2.8.1 and v2.9.0" (reversible technical — decided autonomously: adds one run)
[auto] [Docs] — Q: "Stale README text" → Selected: "Fix README line 25 with the upgrade section" (reversible technical — decided autonomously: docs edit)
[auto] [Docs] — Q: "Release-note extras" → Selected: "Restore-hang fix and the remote-TUI compatibility note" (reversible technical — decided autonomously: text edit before merge)

## Claude's Discretion

None.

## Deferred Ideas

Phase 25 IN-06, IN-07 and IN-08; the discover_repository git-spawn cut and the Phase 23 follow-ups.
