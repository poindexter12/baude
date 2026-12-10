# Phase 25: v3 State Migration - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-03
**Phase:** 25-v3-state-migration
**Areas discussed:** Backup, Schema bump, Announcement

---

## Backup

| Option | Description | Selected |
|--------|-------------|----------|
| One copy, kept | Write state-<ws>.json.schema3.bak before changing anything; never overwrite or delete it | ✓ |
| Timestamped copies | A new timestamped backup on every migration attempt | |
| Delete after a clean run | Remove the backup after the next successful schema 4 load | |

**User's choice:** One copy, kept

---

## Schema bump

| Option | Description | Selected |
|--------|-------------|----------|
| Bump anyway | Save at schema 4; unmovable rows keep their reason and the runtime rule retries them | ✓ |
| Stay on 3 until all move | Keep schema 3 until every row moves | |

**User's choice:** Bump anyway

---

## Announcement

| Option | Description | Selected |
|--------|-------------|----------|
| One status message | One TUI message with the count and backup path, one daemon log line | ✓ |
| Silent | No message | |
| Per-row notices | The Phase 24 notice for every moved row | |

**User's choice:** One status message

---

## Decided autonomously

[auto] [Where it runs] — Q: "Inside the file loader or after load?" → Selected: "After load, with the Phase 24 shared rule" (reversible technical — decided autonomously: internal call order)
[auto] [Crash safety] — Q: "How is a crash part-way handled?" → Selected: "Backup first, transitions on a clone, one atomic save at schema 4; rerun until it lands" (reversible technical — decided autonomously: uses the existing atomic save)
[auto] [Shared code] — Q: "Where does the migration logic live?" → Selected: "One baude-core function used by both clients" (reversible technical — decided autonomously: internal layout)
[auto] [Resolution] — Q: "Network during migration?" → Selected: "Offline only, as every Phase 24 transition" (reversible technical — decided autonomously: matches existing rules)
[auto] [No creation] — Q: "Create a default worktree during migration?" → Selected: "No, Phase 24 decision holds" (reversible technical — decided autonomously: already decided)
[auto] [Old binaries] — Q: "What makes v2.8.1 refuse?" → Selected: "Its existing UnsupportedVersion path; real-binary check in Phase 26" (reversible technical — decided autonomously: test approach only)

## Claude's Discretion

None.

## Deferred Ideas

- Release notes for the backup, downgrade steps and IN-03: Phase 26.
