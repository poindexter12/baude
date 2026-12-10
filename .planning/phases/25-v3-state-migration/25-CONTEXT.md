# Phase 25: v3 State Migration - Context

**Gathered:** 2026-12-03
**Status:** Ready for planning

<domain>
## Phase Boundary

The first load under baude 3.0 moves every drifted default row in existing TUI state (`state-<ws>.json`) and daemon state (`daemon-state-<ws>.json`) onto the default branch by the Phase 24 rules, with no user action, and saves the file at schema 4. It keeps the schema 3 file as a backup, survives a crash at any point, leaves rows that cannot move as they were with their reason, and leaves older binaries refusing the new file. Out of scope: live-state validation against the user's real state and the v3.0.0 release (Phase 26), the discover_repository git-spawn cut.

</domain>

<decisions>
## Implementation Decisions

### Backup
- Before changing anything, write one copy of the schema 3 file as `<state file>.schema3.bak` beside it, for example `state-<ws>.json.schema3.bak` and `daemon-state-<ws>.json.schema3.bak`. Never overwrite an existing backup and never delete it. Downgrading to v2 means copying it back. — **Reversibility:** one-way — release notes and downgrade docs name the file, and users rely on it to go back to v2.

### Schema bump
- Save at schema 4 even when some default rows cannot be moved. Those rows stay as they were with their reason shown, and the Phase 24 runtime rule keeps retrying them. Once saved, v2.8.1 refuses the file. — **Reversibility:** one-way — it decides when older binaries stop opening the user's state, and a schema 4 file cannot be read back as schema 3.

### Announcement
- The TUI shows one status message after migration, naming how many default rows moved and the backup path, for example `moved 3 default rows to their default branch; backup at <path>`. The daemon logs one line with the same content. Rows that could not move show their reason on the row itself, as Phase 24 already does.

### Research follow-ups (2026-12-03)
- Held default: migration follows the Phase 24 rule exactly. A drifted row whose default branch is held elsewhere stops being the default, and the default line shows held with the reason. Migration and the running app agree, so nothing changes again on the next check.
- The announcement appears even when no default rows moved, with the backup path, for example `state upgraded to schema 4; no default rows moved; backup at <path>`.
- The announcement also counts rows left as they were, for example `moved 3 default rows, left 1 as it was; backup at <path>`. The daemon log line names each repository left and why.
- An existing backup is never overwritten, including after a downgrade and re-upgrade; the first backup is kept.

### Decided autonomously
- [Where it runs] Q: 'Inside the file loader or after load?' → Selected: 'After load, where Git facts can be gathered, using the Phase 24 shared rule in baude-core (gather_default_facts and apply_default_facts) for every repository; the loader only reports that the file was schema 3' — internal call order, changeable before release.
- [Crash safety] Q: 'How is a crash part-way handled?' → Selected: 'Backup first, all transitions in memory on a clone, then one atomic save at schema 4; until that save lands the file is still schema 3, so the next launch reruns the migration from the start and the Phase 24 transitions are idempotent' — uses the existing atomic save; no new file format.
- [Shared code] Q: 'Where does the migration logic live?' → Selected: 'One function in baude-core used by both the TUI and the daemon, each migrating its own file on its own first load' — internal layout.
- [Resolution] Q: 'Network during migration?' → Selected: 'No network: the default is resolved offline from the recorded remote HEAD, as every Phase 24 transition does; an unresolvable repository is left with the public reason and the existing r refresh hint' — matches Phase 23 and 24 rules.
- [No creation] Q: 'Does migration create a default worktree when the main checkout is off default?' → Selected: 'No: Phase 24's decision holds, the default worktree is created only when the user opens it' — already decided in Phase 24.
- [Old binaries] Q: 'What makes v2.8.1 refuse?' → Selected: 'The existing UnsupportedVersion path in v2.8.1, which accepts only schema 1 to 3, names the file and version, and writes nothing; automated tests pin the schema 4 bump and the message shape, and Phase 26 runs the real v2.8.1 binary against migrated state' — test approach only.

### Claude's Discretion
None.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `baude-core/src/persist.rs`: `SCHEMA_VERSION = 3`, `load_for_workspace_strict_at` (version dispatch, v1 and v2 migrate in the loader and save at once), `LoadError::UnsupportedVersion`, `save_current_at` atomic write, `LoadOutcome::{Current, Legacy, Missing}`.
- `baude-core/src/default_row.rs`: the Phase 24 rule, `gather_default_facts`, `DefaultFacts::read_verified`, `apply_default_facts_reserved`, `reverify_transitioned_rows`, `record_reverified_rows`, `describe_default`, `DefaultNotice::message`.
- `baude-core/src/testing.rs`: `default_row_clone`, `default_row_pushed`, real clone fixtures with real `git switch`.

### Established Patterns
- Migrations so far are pure and run inside the loader; this one needs Git, so it runs after load.
- Every Phase 24 change is applied on a clone and checked with `validate_for_save` before it is committed, and nothing is published before the single save.
- Fixtures must be the shapes real users produce: schema 3 files written by v2.8.x with drifted default rows, cloned repositories, baude-made and user-owned worktrees.

### Integration Points
- TUI load: `baude/src/app.rs` around 1994-2010 (`load_for_workspace*`).
- Daemon load: `bauded/src/manager.rs` around 1497-1520.
- The TUI status line and the daemon log for the one announcement.

</code_context>

<specifics>
## Specific Ideas

- The 2026-11-29 live-state audit found 8 drifted default rows, for example maxwells-wallet on claude/deps-sweep-in-range and ai-scorecard on gsd/v2.3-milestone-close, 2 of them baude-made worktrees. They are the cases this phase migrates and the shapes its fixtures should copy.
- Phase 24 must not merge alone; Phases 24 and 25 ship together as v3.0.0, a major merged by hand in Phase 26.

</specifics>

<deferred>
## Deferred Ideas

- Release notes naming the backup file, the downgrade steps and IN-03 (a remote TUI older than eda938d cannot remove a default row from a newer daemon): Phase 26.

</deferred>
