---
phase: 25-v3-state-migration
fixed_at: 2026-12-07T06:25:11Z
review_path: .planning/phases/25-v3-state-migration/25-REVIEW.md
iteration: 1
findings_in_scope: 4
fixed: 4
skipped: 0
status: all_fixed
---

# Phase 25: Code Review Fix Report

**Fixed at:** 2026-12-07T06:25:11Z
**Source review:** .planning/phases/25-v3-state-migration/25-REVIEW.md, at commit 5fbd86b
**Iteration:** 1

**Summary:**
- Findings in scope: 4, CR-01, WR-01, WR-02 and WR-03
- Fixed: 4
- Skipped: 0
- Info: IN-01 was considered under the one-line rule and left; IN-02 to IN-05 were out of scope

Each finding was checked against the code, given a failing test in a shape a real user produces, fixed, and committed on its own. `workflow.use_worktrees` is false, so every edit, test and commit ran in the main checkout.

## Fixed Issues

### CR-01: TUI `D` removal writes schema 4 over an unmigrated file while persistence is blocked

**Files modified:** `baude/src/app.rs`
**Commit:** 75d5afb
**Status:** fixed

**Verified:** real. Every TUI save goes through `save_durable_status`, which honours `persistence_blocked`, except one: the save closure in `confirm_remove_project` calls `persist::save_for_workspace_status` directly. The sidebar gate does not cover `SidebarAction::RemoveProject`, and `open_remove_project_modal` had no check. The other writers were checked too. `App::save`, the exit save in `main`, every lifecycle and recovery path, admission, archive and refresh all go through `save_durable_status`. The folder-context flush writes the breadcrumbs file, not the state file. Remote rows are removed by their daemon.

**Applied fix:** `open_remove_project_modal` refuses a local row with `PERSISTENCE_ACTION_REFUSAL` while blocked, the message the sidebar gate already uses. `confirm_remove_project` also refuses first, with `RemoveProjectError::Persistence` carrying the block reason, the way `save_durable_status` and the daemon's `begin_removal` do. Remote rows still go to their daemon.

**Test:** `app::tests::migration_failure_refuses_d_removal_and_leaves_schema_3`. Two cases: the backup write fails, so there is no backup, and the schema 4 write fails before replacement, so the backup holds v2. In each case the test presses `D` on a closed repository row, confirms with Enter, and calls `confirm_remove_project` directly with a preview taken before the key. It asserts raw schema 3, the v2 bytes, the backup exactly as the failure left it, the refusal message, and the repository still in memory.
- Before the fix: FAIL, `D and its confirmation stamped schema 4`, left 4, right 3.
- After the fix: PASS. The related TUI tests matching `remove | migration_ | persistence | hierarchy_action_matrix` ran 103 of 103 passed.
- Fixture note: the repository's session is closed. With a running row, the removal's own preflight refuses first, "row has a persisted runtime but no live handle", which hides the save.

### WR-01: A degraded TUI migration drops its error and leaves actions refused with no reason

**Files modified:** `baude/src/app.rs`
**Commit:** e0f9afd
**Status:** fixed, partly applied as suggested

**Verified:** real for the dropped text. Only half real for the dirt. `finish_restore_phase_a` never clears `persistence_dirty` itself, but every Phase A save path already clears it when its deferred save returns `Ok`: `reopen_checkout`, both recovery reconcilers, `persist_standalone_change` and admission. So the suggested clear had no observable effect, and no test could tell it apart. It was not made.

**Applied fix:** the `Ok(report)` arm routes `report.degraded` through `note_restore_error` as `state migration wrote <state file> but could not confirm it is durable: <error>`. The text is drawn ahead of the announcement, matching the daemon's `persistence_error`.

**Tests:**
- `migration_failure_after_replacement_is_a_degraded_success` no longer calls `app.save()`. It drives the loop and asserts that the failure row naming the state file is drawn before the announcement, and that the dirt stays because nothing wrote since.
- New `migration_failure_degraded_with_a_reopened_row_draws_the_failure`: the same with a running main row that Phase A reopens and writes.
- Before the fix: both FAIL, `the failure is drawn`. The drawn rows held only the announcement.
- After the fix: PASS. All 18 TUI `migration_` tests passed.

### WR-02: The exit-path `app.save()` can stamp an empty schema 4 file before `restore()` ever ran

**Files modified:** `baude/src/app.rs`, `baude/src/main.rs`
**Commit:** d2f7ff6
**Status:** fixed

**Verified:** real. `step_with` calls `restore()` only after the first `terminal.draw` succeeds. On a draw error, `main` still called `app.save()`, and `save_durable_status` wrote `StateFile::new(RepositoryState::default())` at schema 4.

**Applied fix:** a new `App::awaiting_restore` flag. `step_with` sets it through `await_restore()` while restore has not started and no first frame is drawn. `restore()` clears it once a load arm has installed state, before Phase A. `save_durable_status` refuses while it is set, checked after `persistence_blocked` and before deferral. `main`'s exit sequence moved into `shut_down` so the test drives the same code.

**Test:** `migration_first_draw_failure_saves_nothing_on_exit`. A `GoneTerminal` backend fails every draw, the way an ssh drop during startup does. The first `step_with` errors, then `crate::shut_down` runs. The test asserts the step erred, restore never started, raw schema 3, the v2 bytes and no backup. A second launch then migrates, and its own `shut_down` still saves with no dirt.
- Before the fix: FAIL, `the exit save stamped schema 4`, left 4, right 3.
- After the fix: PASS. The TUI tests matching `migration_ | /^tests::/ | restore | first_frame` ran 52 of 52 passed.

### WR-03: The schema 3 golden pins only a friendly state, and it names v2.8.1 rather than the latest v2 release

**Files modified:** `baude-core/src/persist.rs`, `baude-core/testdata/schema3-golden-v2.9.0.json`, which is new
**Commit:** 06ae079
**Status:** fixed

**Verified:** real. The golden's state had every row inactive and available, nothing archived, no resume id and no owned runtime.

**Decision:** the v2.8.1 golden and its test were kept, and a second golden was added. Both tests share one helper, `assert_schema3_golden`. The v2.8.1 one stays because Phase 26 runs the released v2.8.1 binary.

**Applied fix:** `schema3_realistic_golden_state` builds the realistic state:
- Repository `maxwells-wallet`, available:
  - a drifted `PrimaryDefault` row that is `Running`, with an owned agent and shell, an open shell and a resume id;
  - an archived, baude-made `ManagedBranch` row with `archived_by_user` and a resume id;
  - a user-owned row that is `Protected(BranchChanged)`;
  - a baude-made row that is `Protected(TeardownPending)`, with its agent identity and owned runtime.
- Repository `ai-scorecard`, with `RepositoryHealth::Unavailable(Missing)`; its `PrimaryDefault` row is `Protected(Missing)` and has a resume id.
- Standalones: one inactive with `ever_launched` and a resume id, one `Running` with an owned runtime and an open shell, and one archived row that is `Missing`.

Generation, from released tags only, never from the tree under test:
- `git worktree add --detach <scratchpad>/wr03/v290 v2.9.0`, at commit b0d65d9.
- The builder and the capture test below were appended to that worktree's `baude-core/src/persist.rs` tests module only.
- Run: `CARGO_TARGET_DIR=<scratchpad>/wr03/target cargo test --locked --offline -p baude-core --lib persist::tests::capture_schema3_realistic_golden -- --ignored --exact`. It exited 0 with 1 passed.
- The capture asserts that `StateFile::new` stamps 3, that `validate()` and `validate_lifecycle_views()` accept the state, and that the tag's own `load_current_at` reads the written bytes back equal.
- The same run at v2.8.1, commit 0c64963, also exited 0, and `cmp` found its output byte-identical to v2.9.0's.
- The output was copied to `baude-core/testdata/schema3-golden-v2.9.0.json`. Both worktrees were removed with `git worktree remove --force`, the scratch directory and its target were deleted, and `git worktree list` names only the main checkout.
- `cargo fmt` left the builder unchanged, so the copy in `persist.rs` is the one the tags compiled, character for character.

The capture test, where `<scratchpad>` stands for the literal session scratchpad path and `TAG` for the tag:

```rust
    #[test]
    #[ignore]
    fn capture_schema3_realistic_golden() {
        let file = StateFile::new(schema3_realistic_golden_state());
        assert_eq!(file.schema_version, 3);
        file.state.validate().unwrap();
        file.state.validate_lifecycle_views().unwrap();
        let bytes = serde_json::to_vec_pretty(&file).unwrap();
        let root = isolated_root("capture-realistic-golden");
        std::fs::write(root.join("state.json"), &bytes).unwrap();
        let loaded = load_current_at(&root, "state.json").unwrap();
        assert_eq!(loaded, file, "the tag reads back what it wrote");
        std::fs::write("<scratchpad>/wr03/schema3-golden-TAG.json", bytes).unwrap();
    }
```

**Test:** `persist::tests::schema3_golden_bytes_are_what_v2_9_0_wrote`.
- Before, with an empty golden: FAIL, `v3 writes the schema 3 bytes v2.9.0 wrote`.
- Mutation check: with `#[serde(rename = "running_mutant")]` on `CheckoutLifecycle::Running`, the v2.8.1 golden test PASSED and the v2.9.0 one FAILED. That shows the gap the finding names and that it is now closed. The mutation was reverted, and `git diff` on `repository.rs` was empty afterwards.
- After: PASS. `persist::tests::` ran 38 of 38 passed.

## Considered and Left

### IN-01: Held and Removed repositories are announced as "left as it was" though their row was demoted

**File:** `baude-core/src/migration.rs:117-144`, `baude/src/ui.rs:2266`, `bauded/web/removal-controller.js:613`
**Reason:** not a one-line message change. `MigrationReport::message` builds the head count and the `; left {name}:` clauses from one `Left` outcome. Rewording only Held and Removed means splitting them out of that loop and out of `left()`. That changes the counted totals the announcement prints, and the same wording sits in the TUI `i` modal and the PWA. Left for a decision, with Phase 26's release notes.

## Verification

Gates ran in the main checkout at 06ae079, one after the other, each logged in the session scratchpad with the load average, the commit and the exit code captured straight from the command, never piped.

| Gate | Log | Started, load average | Exit | Tests |
|------|-----|-----------------------|------|-------|
| `scripts/gate.sh` | `<scratchpad>/gate-25-fix1.log` | 22:18 PST, 33.34 | 0 | nextest 1591 of 1591 passed, 1 skipped, in 1684.6 s; doctests 1 passed; fmt, clippy `-D warnings`, web suites, commit-message range and roots-untouched all passed |
| `scripts/gate.sh --linux` | `<scratchpad>/gate-25-fix1-linux.log` | 22:48 PST, 32.07 | 0 | nextest 1591 of 1591 passed, 1 skipped, in 127.4 s; doctests 1 passed; the same steps all passed in `rust:1-bookworm` as uid 1000 |

No known timing test missed its bound on either run, so nothing was rerun. No timing test was edited.

## For a Human to Check

1. **CR-01 core backstop not added.** The review also proposed a process-wide "unmigrated path" set in `persist`, refusing a schema 4 write through `atomic_save_current`. The fix stays at the TUI's two removal entry points, matching the existing guard pattern. A future writer that bypasses `save_durable_status` could repeat the bug; the core backstop would stop that class of mistake.
2. **WR-01: Phase A clears dirt early.** Every Phase A save path sets `persistence_dirty = false` when its deferred save returns `Ok`, before the one write lands. If that write then fails, the all-stop branch of `finish_restore_phase_a` kills the gated sessions, but `persistence_dirty` stays false. This is pre-existing and was not changed here.
3. **WR-02 guard scope.** `awaiting_restore` is set only by the main loop. Tests and other callers that build state without `restore()` are not refused. Setting it in `App::new` would have refused the many tests that admit and save without a restore. Confirm that is acceptable.
4. **WR-02 exit message.** After a failed first draw, `shut_down`'s refused save sets an in-memory "state not saved: state was never loaded" message and dirt on an App that is about to exit. Nothing shows it.
5. **IN-02 interplay.** The WR-01 text uses the single `restore_error` slot. A later Phase A restore error replaces it, so only that later error is drawn.

---

_Fixed: 2026-12-07T06:25:11Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
