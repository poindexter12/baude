---
phase: 26-validation-and-v3-0-0-release
plan: "01"
subsystem: migration
status: complete
tags: [migration, notice, tui, daemon, tdd, IN-01]
requires: []
provides:
  - RepositoryMigration::Demoted and MigrationReport::demoted
  - MigrationNoteKind with label and state, RepositoryMigration::note
  - the semicolon-joined MigrationReport::message
  - TUI migration_notes store with migration_note accessor and changed-row lifetime
affects:
  - plan 26-02, which serves MigrationNoteKind::state and applies the same note lifetime in the daemon
  - plan 26-05, README and release notes quoting the notice
tech-stack:
  added: []
  patterns:
    - one notice text from MigrationReport::message, shown verbatim by the TUI status line and the daemon log line
    - a migration note cleared only when a published default differs from the cached one
key-files:
  created: []
  modified:
    - baude-core/src/migration.rs
    - baude/src/app.rs
    - baude/src/ui.rs
    - bauded/src/api.rs
decisions:
  - A held or removed default the migration demoted is RepositoryMigration::Demoted, counted and named demoted; Left means the migration changed none of the repository's rows
  - The message head joins moved, demoted and left with semicolons and omits zero counts; the moved-only and zero-change heads keep their Phase 25 wording
  - The fixed wording of message has no parenthesis; repository names, the backup path and reasons are copied verbatim
  - The TUI clears a migration note only when a published default differs from the cached one, so an unchanged 30 second recheck keeps it
metrics:
  duration: 12min
  completed: 2026-12-08
actuals:
  tokens: 9500
  tasks: 2
  commits: 4
plan_head_before: 0ca0720688bcd769801d0cf82b49b3310a0d5299
plan_head_after: 8152a83231f376a4bafc402dc250a042eadf1c1f
---

# Phase 26 Plan 01: Demoted migration outcome Summary

The v3 migration now reports a held or removed default it demoted as `Demoted`, with its own count and clause in the one notice, for example `moved 1 default row; demoted 1; left 1 as it was; backup at …`. The TUI status line and the daemon log line show that text verbatim. The TUI `i` modal labels each repository `demoted` or `left as it was` from the kind the core reported, and keeps that label until the repository's default really changes.

## What changed

- **Core, `baude-core/src/migration.rs`:**
  - `RepositoryMigration::Demoted { row, reason }`, `MigrationReport::demoted()`, and `MigrationNoteKind { Left, Demoted }` with `label()` (`left as it was` / `demoted`) and `state()` (`left` / `demoted`).
  - `RepositoryMigration::note()` returns the kind and reason for a demoted or left repository.
  - `classify` returns `Demoted` for a demoted `Held` or `Removed` default. `Unresolved` stays `Left`.
  - `message()` builds the head from parts joined by `; ` and leaves out zero counts. It then adds one `; demoted {name}: {reason}` or `; left {name}: {reason}` clause per repository, in report order.
  - The `Left` doc now defines left at the migration boundary, and the `message()` doc narrows the no-parenthesis rule to the fixed wording.
- **TUI, `baude/src/app.rs` and `baude/src/ui.rs`:**
  - The `migration_notes: HashMap<RepositoryKey, (MigrationNoteKind, String)>` store replaces `migration_left`, and `migration_note()` replaces `migration_left_reason()`.
  - `seed_migrated_defaults` stores `note()` results.
  - `publish_default` clears a note only when `previous != Some(&entry.row)`.
  - The `i` modal draws `kind.label()`.
- **Daemon, `bauded/src/api.rs`:** only the test expectation changed. `migration_log_line` is still `message()` verbatim, and `manager.rs` was not touched.

## Tasks and commits

| Task | Phase | Commit | Message |
|------|-------|--------|---------|
| 1 | RED | 107091e | test(26-01): pin the demoted wording of the migration notice |
| 1 | GREEN | 40362aa | fix(26-01): name demoted repositories in the migration notice |
| 2 | RED | d9b961c | test(26-01): the i modal names a demoted repository and keeps it across a recheck |
| 2 | GREEN | 8152a83 | fix(26-01): label demoted repositories in the i modal and keep the label across rechecks |

## TDD Gate Compliance

**Task 1 RED, at 107091e.** The scaffolding compiled. The three filters exited non-zero, and every failure was an assertion:

- `cargo nextest run -p baude-core -E 'test(migration::)'` exited 100: 36 run, 30 passed, 6 failed. The failures were `count_every_repository_left_still_saves_schema_4`, `message_heads_join_moved_demoted_and_left_with_semicolons`, `message_keeps_user_names_and_paths_verbatim`, `isolation_a_missing_main_folder_is_left_and_the_next_repository_moves`, `shape_removed_default_that_followed_is_demoted` and `shape_default_held_by_another_workspace_is_demoted`.
  - One failing assertion line, from the removed shape: `left: Left { row: Some(Removed), reason: "the default checkout was removed from baude" }` / `right: Demoted { row: Removed, reason: "the default checkout was removed from baude" }`.
  - `message_keeps_user_names_and_paths_verbatim` did **not** pass at RED. The plan allowed that it might, but the pre-GREEN `message()` ignored `Demoted` outcomes, so the `demoted 1` part and the clause were missing: `left: "state upgraded to schema 4; no default rows moved; backup at …/state (copy)/state.json.schema3.bak"`.
- `cargo nextest run -p baude -E 'test(migration_)'` exited 100: 20 run, 19 passed, 1 failed. `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` panicked with `the announcement is drawn`, because no row started with the new head.
- `cargo nextest run -p bauded -E 'test(migration_)'` exited 100: 11 run, 10 passed, 1 failed. The log line `state migration: moved 1 default row, left 2 as they were; backup at …` failed the `starts_with` assertion.

**Task 1 GREEN, at 40362aa:**

| Filter | Exit | Result |
|--------|------|--------|
| core `test(migration::)` | 0 | 36 passed |
| TUI `test(migration_)` | 0 | 20 passed |
| daemon `test(migration_)` | 0 | 11 passed |

`cargo clippy -p baude-core --all-targets -- -D warnings` and `-p baude` both exited 0, and `cargo fmt --check` exited 0. The tracer gate re-ran the automated verify and it passed, so the plan went on to Task 2.

**Task 2 RED, at d9b961c.** `cargo nextest run -p baude --no-run` exited 0, so nothing failed to compile. The filter `test(migration_shapes_) | test(migration_own_file_)` exited 100: 5 run, 3 passed, 2 failed, both on assertions:

- `migration_shapes_a_left_reason_is_readable_on_its_row`: `assertion left == right failed: the default branch main is held: … left: Left right: Demoted`
- `migration_shapes_a_demoted_note_survives_an_unchanged_recheck`: `an unchanged recheck keeps the migration note`

**Task 2 GREEN, at 8152a83:**

| Filter | Exit | Result |
|--------|------|--------|
| `test(migration_shapes_) \| test(migration_own_file_)` | 0 | 5 passed, `migration_shapes_a_demoted_note_survives_an_unchanged_recheck` among them |
| `test(migration_) \| test(default_row_)` | 0 | 59 passed |

`cargo clippy -p baude --all-targets -- -D warnings` exited 0, and `cargo fmt --check` exited 0.

The survival test checks that a recheck really ran, with these assertions:

```rust
assert!(rechecked, "the held default was never rechecked in 20 ticks: checked_at_ms stayed {before}");
assert!(after > before, "the recheck republished the held default: {after} > {before}");
```

Every exit code above was captured directly, without piping. Logs are in `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/`.

## Acceptance greps

**`baude-core/src/migration.rs`:**

| Grep | Count |
|------|-------|
| `Demoted {` | 10 |
| `pub fn demoted(&self)` | 1 |
| `pub enum MigrationNoteKind` | 1 |
| `fn shape_removed_default_that_followed_is_demoted` | 1 |
| `fn message_heads_join_moved_demoted_and_left_with_semicolons` | 1 |
| `fn message_keeps_user_names_and_paths_verbatim` | 1 |
| `no default rows moved, left` | 0 |

**Binaries:**

| Grep | Count |
|------|-------|
| `moved 1 default row; demoted 1; left 1 as it was` in app.rs | 1 |
| `state migration: moved 1 default row; demoted 1; left 1 as it was` in api.rs | 1 |
| `; left held: ` in app.rs | 0 |
| `; left held: ` in api.rs | 0 |
| `migration_notes` in app.rs | 5 |
| `migration_left` in app.rs | 0 |
| `"left as it was".to_string()` in ui.rs | 0 |
| `migration_note(` in ui.rs | 1 |
| `fn migration_shapes_a_demoted_note_survives_an_unchanged_recheck` in app.rs | 1 |

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The TUI seeds its note from `note()` already in Task 1 GREEN**
- **Found during:** Task 1 GREEN.
- **Issue:** `seed_migrated_defaults` matched only `RepositoryMigration::Left`. Once `classify` returned `Demoted` for the held repository, the TUI would have stored no note for it. The existing `migration_shapes_a_left_reason_is_readable_on_its_row`, which is inside Task 1's `test(migration_)` filter, expects a `migration` row for the held repository, so Task 1's verify would have failed.
- **Fix:** In 40362aa the seed stores the reason from `migrated.outcome.note()` for both kinds, still in the reason-only field. Task 2 then renamed the field and stored the kind as planned.
- **Files modified:** `baude/src/app.rs`.
- **Commit:** 40362aa.

**2. Note-lifetime test, second half**
- The plan says to tick until the row is no longer Held. Before that loop, the test calls `app.forget_default_row(three.held)` after removing the holder worktree.
- The reason: `head_fingerprint` may not change when a linked worktree is removed, and the cache entry is otherwise only due after `DEFAULT_RECHECK_MS`, which is 30 s. Making it due is the same pattern the existing readable-row test uses for the missing repository.

Otherwise the plan executed as written. `bauded/src/manager.rs` is unchanged. Its `seed_migrated_defaults` still records only `Left { row: None }`, which plan 26-02 owns.

## Known Stubs

None.

## Threat Flags

None. The change adds no new surface:

- Reasons are still `left_reason` and `GatherDefaultError` Display texts.
- The `!message.contains("fatal:")` assertions remain, and the held and removed shapes add new ones.

## Self-Check: PASSED

- All four modified files exist.
- Commits 107091e, 40362aa, d9b961c and 8152a83 are ancestors of HEAD.
- `git rev-list --count 0ca0720..HEAD` is 4 before the SUMMARY commit.
- STATE.md and ROADMAP.md were not modified.
