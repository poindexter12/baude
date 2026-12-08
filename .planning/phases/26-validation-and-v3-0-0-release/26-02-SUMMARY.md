---
phase: 26-validation-and-v3-0-0-release
plan: "02"
subsystem: daemon-pwa
status: complete
tags: [migration, notice, daemon, pwa, service-worker, tdd, IN-01]
requires:
  - plan 26-01, MigrationNoteKind with state and RepositoryMigration::note
provides:
  - GET /rows migration note with state left or demoted, from MigrationNoteKind::state
  - daemon migration_notes store with the changed-row lifetime
  - PWA migrationLine label chosen by note.state
  - service worker shell cache baude-v13
affects:
  - plan 26-05, README and release notes that describe the PWA note
tech-stack:
  added: []
  patterns:
    - a migration note cleared only when a published default differs from the cached one, now in both binaries
    - a PWA label chosen from a fixed set by comparing a wire value, never interpolated from it
key-files:
  created: []
  modified:
    - bauded/src/manager.rs
    - bauded/src/api.rs
    - bauded/src/web.rs
    - bauded/web/removal-controller.js
    - bauded/web/tests/removal-controller.test.js
    - bauded/web/sw.js
decisions:
  - The daemon records a demoted note for every held or removed default the migration demoted, and a left note only for a Left outcome with no row; an unresolved repository still carries no note
  - publish_default removes the note only when no entry was cached or the cached row differs from the published one
  - The PWA draws demoted for state demoted and left as it was for any other state, including an unknown or hostile one
metrics:
  duration: 7min
  completed: 2026-12-08
actuals:
  tokens: 5200
  tasks: 2
  commits: 4
plan_head_before: 1b0029c8ba210181380b3e30acfcf12d9b302f6f
plan_head_after: 545cbf60a7e0354d5654a397ddbab3588c77b54d
---

# Phase 26 Plan 02: Demoted migration note on GET /rows and the PWA Summary

`GET /rows` now serves `migration: {state: "demoted", reason}` for a held or removed default the v3 migration demoted. It keeps the note across a recheck that republishes the same row and drops it once the repository's default really changes. The PWA labels the note `migration · demoted` or `migration · left as it was`, a constant chosen by `state`. The service worker shell cache moved to `baude-v13`.

## What changed

- **Daemon, `bauded/src/manager.rs`:**
  - `migration_notes: HashMap<RepositoryKey, (MigrationNoteKind, String)>` replaces the reason-only `migration_left`.
  - `seed_migrated_defaults` stores `migrated.outcome.note()`: a Demoted note always, and a Left note only when the outcome has no row. An unresolved Left with a row still gets no entry.
  - `migration_note_view` serves `kind.state()`.
  - `publish_default` reads the cached entry first. It removes the note only when no entry was cached or `previous.row != entry.row`.
  - The field doc, the `RepositoryRowView.migration` doc and the `MigrationNoteView` doc name both states. The rule that `reason` is never Git stderr is kept.
- **Daemon tests, `bauded/src/api.rs`:**
  - The held entry in `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` now expects `migration.state == "demoted"`, with a reason that starts `the default branch main is held: ` and contains `workspace other`.
  - New `migration_rows_removed_default_is_served_as_demoted` and `migration_rows_demoted_note_survives_an_unchanged_poll`.
- **PWA, `bauded/web/removal-controller.js`:** `migrationLine` computes `note.state === "demoted" ? "demoted" : "left as it was"` and puts only that constant after the role span. The class and the escaped reason line are unchanged, so the stylesheet is unchanged.
- **PWA test:** new `migration_demoted_repository_shows_its_reason_line`, which includes a hostile-state case.
- **Cache:** `bauded/web/sw.js` uses `const CACHE = "baude-v13";`. `service_worker_shell_matches_served_assets` pins `"baude-v13"` and refuses `baude-v12`.

## Tasks and commits

| Task | Phase | Commit | Message |
|------|-------|--------|---------|
| 1 | RED | 7537692 | test(26-02): GET /rows names a demoted repository until its default changes |
| 1 | GREEN | c823196 | fix(26-02): serve a demoted migration note on GET /rows and keep it until the default changes |
| 2 | RED | 94cbeff | test(26-02): the PWA names a demoted repository |
| 2 | GREEN | 545cbf6 | fix(26-02): label demoted repositories in the PWA |

## TDD Gate Compliance

**Task 1 RED, at 7537692.** The scaffolding was a rename only, with no behavior change, and it compiled. `cargo nextest run -p bauded -E 'test(migration_shapes_) | test(migration_own_file_) | test(migration_rows_)'` exited 100: 7 run, 4 passed, 3 failed. All three failures were assertions:

- `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` at api.rs:10866: `left: Null` / `right: "demoted"`. The held entry had no note.
- `migration_rows_removed_default_is_served_as_demoted` at api.rs:11025: `left: Null` / `right: Object {"reason": String("the default checkout was removed from baude"), "state": String("demoted")}`. The body already showed `"default":{"branch":null,…,"state":"removed"}`.
- `migration_rows_demoted_note_survives_an_unchanged_poll` at api.rs:11108: `left: Null` / `right: "demoted"`. This is the first-read assertion, because no demoted note was seeded yet.

**Task 1 GREEN, at c823196:**

| Check | Exit | Result |
|-------|------|--------|
| `test(migration_shapes_) \| test(migration_own_file_) \| test(migration_rows_)` | 0 | 7 passed, both new tests among them |
| `test(migration_) \| test(default_row_)` | 0 | 46 passed |
| `cargo clippy -p bauded --all-targets -- -D warnings` | 0 | |
| `cargo fmt --check` | 0 | |

**Mutation check of the lifetime rule.** After the GREEN commit, `publish_default` was temporarily put back to unconditional removal. `migration_rows_demoted_note_survives_an_unchanged_poll` then exited 100 with `an unchanged poll keeps the demoted note`. The file was then restored with `git checkout -- bauded/src/manager.rs`.

**Tracer gate.** Auto mode was on, so the first filter was re-run on the committed tree. It exited 0 with 7 passed, and the plan went on to Task 2.

**Task 2 RED, at 94cbeff:**

- `bash scripts/check-web-suites.sh` exited 1: tests 100, pass 99, fail 1. The failing test was `migration_demoted_repository_shows_its_reason_line`, whose rendered line was `<span class="role">migration</span>left as it was</div><div class="line2">the default branch main is held: …`.
- `cargo nextest run -p bauded -E 'test(service_worker_shell_matches_served_assets)'` exited 100 and panicked with `cache name is not baude-v13`.

**Task 2 GREEN, at 545cbf6:**

| Check | Exit | Result |
|-------|------|--------|
| `bash scripts/check-web-suites.sh` | 0 | tests 100, pass 100, fail 0 |
| `service_worker_shell_matches_served_assets` | 0 | 1 passed |

**Plan verification on HEAD 545cbf6:** `test(migration_) | test(default_row_)` exited 0 with 46 passed. Clippy exited 0 and `cargo fmt --check` exited 0.

Every exit code was captured directly. Logs are `26-02-*.log` in `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/`.

## How the survival test establishes the republish

The test reads `default_checked_at_for_test(held)` from the seeded entry, calls `forget_default_row(held)` and then `poll(&shared)`. It asserts that `poll` returned 1, meaning one `DefaultCommit::Published`. It also asserts that the checked time is strictly newer than the seeded one and that the `default` view is unchanged.

The `poll` count matters because a refusal memo also refreshes `checked_at_ms`, so the timestamp alone could not tell a republish from a refusal. The count rules that case out.

The test then frees `main` with `git worktree remove --force` of the holder worktree. It makes the entry due and polls, up to five times, until the default is no longer `held`, and then asserts that the `migration` key is gone.

## Acceptance greps

| Grep | Count | Expected |
|------|-------|----------|
| `migration_notes` in manager.rs | 6 | >= 3 |
| `migration_left` in manager.rs | 0 | == 0 |
| `held_entry["migration"]["state"]` in api.rs | 1 | >= 1 |
| `fn migration_rows_removed_default_is_served_as_demoted` | 1 | >= 1 |
| `fn migration_rows_demoted_note_survives_an_unchanged_poll` | 1 | >= 1 |
| `default_checked_at_for_test` in api.rs | 8 | >= 7 |
| `note.state === "demoted"` in removal-controller.js | 1 | >= 1 |
| `migration_demoted_repository_shows_its_reason_line` | 1 | >= 1 |
| `const CACHE = "baude-v13";` / `"baude-v12";` in sw.js | 1 / 0 | >= 1 / == 0 |
| `!worker.contains("baude-v12")` in web.rs | 1 | >= 1 |

## Deviations from Plan

1. **The free-the-branch half of the survival test calls `forget_default_row(held)` before each poll.**
   - The plan says only that a poll publishes a different default after the holder worktree is removed.
   - Removing a linked worktree may not change `head_fingerprint`, and the entry is otherwise only due after `DEFAULT_RECHECK_MS`, which is 30 s.
   - Plan 26-01 used the same pattern for the TUI.
2. **The survival test also asserts `poll` returned 1 for the unchanged republish.** This is in addition to the planned `checked_at` assertion, for the refusal-memo reason given above. It is a stronger check, not a change in behavior.
3. **The removed-default test also asserts `default.branch` is null.** This makes the review 26-02 LOW point explicit: the note is the only explanation on that surface.

Otherwise the plan executed as written.

## Deferred verification

Installed-client activation on a paired phone is deferred and not a v3.0.0 gate, as the plan's human-check says. When the owner first starts the installed 3.0.0 daemon on a schema 3 state file, they should open the paired PWA before restarting the daemon. It should load the `baude-v13` shell and show `migration · demoted` for a repository the migration demoted.

## Known Stubs

None.

## Threat Flags

None. No new surface was added:

- **T-26-04:** the label is one of two constants. The hostile-state node test shows that neither `<b>` nor `&lt;b&gt;x` from `state` reaches the page.
- **T-26-05:** the reason is the core's Display text. The `!body.contains("fatal:")` assertions remain in the held and removed tests.
- **T-26-06:** the shell cache is now `baude-v13`.
- **T-26-35:** the survival test covers both directions, and the mutation check above shows it catches a regression.

## Self-Check: PASSED

- All six modified files exist.
- Commits 7537692, c823196, 94cbeff and 545cbf6 are ancestors of HEAD.
- `git rev-list --count 1b0029c..HEAD` is 4 before the SUMMARY commit.
- STATE.md and ROADMAP.md were not modified.
