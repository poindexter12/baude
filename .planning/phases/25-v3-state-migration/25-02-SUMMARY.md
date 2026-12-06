---
phase: 25-v3-state-migration
plan: "02"
subsystem: persistence
tags: [state-migration, schema-4, default-rows, golden-file, tdd]
status: complete

requires:
  - phase: 25-v3-state-migration
    provides: "plan 25-01: migrate_default_rows, Schema3Source, MigrationReport, the v2 fixture helpers"
  - phase: 24-pinned-default-rows
    provides: "apply_default_transition, reverify_transitioned_rows, record_reverified_rows, open_default_worktree, describe_default"
provides:
  - "MigrationReport::message in four forms, with a `; left {name}: {reason}` clause per left repository in (first_seen_order, key) order"
  - "classify: Moved only for a demoted PrimaryDefault whose default is Checkout or NotCreated; Left with the row for Unresolved, and for Held or Removed after a demotion; Unchanged otherwise"
  - "left_reason, worded as DefaultNotice::message's resulting clauses, public text only"
  - "refuse_record_for_test and RecordRefusalGuard::evidence_seen, a test-support seam at the record stage after the reverify"
  - "baude-core/testdata/schema3-golden.json, written by the v2.8.1 tag itself, and persist::tests::schema3_golden_bytes_are_what_v2_8_1_wrote"
  - "15 new migration tests over real clones: isolation_*, shape_*, count_*, message_*, parity_*"
affects: [25-03, 25-04, 25-05, 25-06, 25-07]

actuals:
  tokens: 16422
  tasks: 3
  commits: 6
plan_head_before: d6e6af702532960fa07196da045d9e7af04c9e8d
plan_head_after: b2ad9471fbea17b50be7457cf39c1de6f0ebfcb3

tech-stack:
  added: []
  patterns:
    - "One record-stage helper that every refusal flows through, so the snapshot restore has a single site a mutation can remove"
    - "A golden produced by the released tag in a scratch worktree with its own target dir, never by the tree under test"

key-files:
  created:
    - baude-core/testdata/schema3-golden.json
  modified:
    - baude-core/src/migration.rs
    - baude-core/src/persist.rs

key-decisions:
  - "An Unresolved default counts as left whether or not anything was demoted, because the rule changes nothing for it; Held and Removed count as left only after a PrimaryDefault demotion, so an already-held default with nothing to move stays Unchanged"
  - "The left clauses sit in the one shared message, so the TUI shows the same names and reasons the daemon logs"
  - "The injected record refusal names the first reverified row, else the first changed row, as ContradictoryLifecycle"

requirements-completed: [MIGR-01, MIGR-03]

coverage:
  - id: D1
    description: "A failing repository is left byte-equal and the next one still moves, with one message naming what was left and why"
    requirement: MIGR-03
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(migration::tests::isolation_)'"
        status: pass
    human_judgment: false
  - id: D2
    description: "Every v2 audit shape and every unmovable default ends per the Phase 24 rule and is counted one way, with no worktree created and Git unchanged"
    requirement: MIGR-01
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude-core -E 'test(migration::)'"
        status: pass
    human_judgment: false
  - id: D3
    description: "The schema 3 bytes v3 writes equal what the v2.8.1 tag wrote for a main and a linked checkout row"
    requirement: MIGR-01
    verification:
      - kind: unit
        ref: "cargo nextest run -p baude-core -E 'test(persist::tests::schema3_golden)'"
        status: pass
    human_judgment: false

duration: "53 min"
completed: 2026-12-06
---

# Phase 25 Plan 02: Migration Outcomes and Message Summary

**Every way a repository can end after the v3 migration is now classified and counted one way. Held and removed defaults after a demotion, and unresolved defaults, are left with their row. A gather, apply or record refusal is left byte-equal. Both binaries get one deterministic four-form message that names each left repository with a public reason. The schema 3 shape is pinned by a golden the v2.8.1 tag wrote itself.**

## Performance

- **Duration:** 53 min, from 2026-12-06T21:42:53Z to 2026-12-06T22:36:15Z. Load averages ran from 18 to 47.
- **Tasks:** 3 of 3, each as TDD RED then GREEN.
- **Files modified:** 3, one of them new.

## Accomplishments

- **Message.** `MigrationReport::message` has four forms:
  - `moved {n} default row{s} to their default branch; backup at {path}`;
  - `moved {n} default row{s}, left {k} as it was|as they were; backup at {path}`;
  - `state upgraded to schema 4; no default rows moved; backup at {path}`;
  - `state upgraded to schema 4; no default rows moved, left {k} as it was|as they were; backup at {path}`.

  Each form with k > 0 then adds `; left {name}: {reason}` per left repository in `(first_seen_order, key)` order. No form has a parenthesis.
- **Classification.** `classify` sorts each applied and recorded outcome:
  - `Moved`: a PrimaryDefault row was demoted and the default is `Checkout` or `NotCreated`.
  - `Left` with the row: the default is `Unresolved`, or a demotion left it `Held` or `Removed`. The row is kept so `describe_default` can show the reason on the default line.
  - `Unchanged`: everything else.

  `left_reason` reuses `DefaultNotice::message`'s resulting clauses.
- **Seam.** `refuse_record_for_test` refuses one repository's record stage after `reverify_transitioned_rows` has returned. The refusal goes through the same restore as a real refusal. `evidence_seen()` reports how many reverified rows the stage was handed.
- **Golden.** `baude-core/testdata/schema3-golden.json` was produced by the v2.8.1 tag, commit 0c64963, in a scratch worktree with its own target dir. It holds a PrimaryDefault main checkout row on `claude/deps-sweep-in-range`, a ManagedBranch baude-made linked row on `gsd/v2.3-milestone-close` and a standalone session. Every path is a fake `/w/...` path. v3 serializes the same state byte-equal, parses it back equal, and the loader reports it as `NeedsDefaultMigration`.

## Task Commits

| Task | RED | GREEN |
|------|-----|-------|
| 1 Tracer: a failing repository beside a healthy one, one message | `780d136` | `ac08389` |
| 2 Every v2 shape and every unmovable default, counted one way | `6354bd3` | `91b86fe` |
| 3 Schema 3 golden from the v2.8.1 tag | `128c728` | `b2ad947` |

No REFACTOR commits; nothing needed one. Task 3's GREEN is the produced file only, as the plan directs.

## TDD Gate Compliance

All three RED records are under `.gsd/tdd-evidence/25-02/`, which is gitignored, so this section is the durable record. Each run used nextest JUnit output, and `gsd_run check tdd-red-evidence` returned `RED_EVIDENCE_OK`, reason `target_test_failed`, for every one.

- **Task 1 RED, `t1`:** 1 of 1 failed, exit 100, at migration.rs:797, the message assertion. Every earlier assertion passed: the first repository was Left with no row and byte-equal, the second Moved to NotCreated main, and the file was raw schema 4. `message()` still returned plan 25-01's one-form text.
- **Task 2 RED, `t2`:** 5 of 19 failed, exit 100, each on its planned assertion:
  - held: `Unchanged(Held OtherWorkspace)` where Left was expected;
  - unresolvable: `Unchanged(Unresolved)` where Left was expected;
  - every-left: a left count of 1 where 2 was expected;
  - message order: charlie was never named;
  - record refusal: `evidence_seen` was 0, because the seam was compile-only.

  The 14 that passed were the 4 plan 25-01 tests, the Task 1 test, and 9 pins of behaviour plan 25-01 already built: shapes b, c, d, g and h, the unchanged count, the empty and standalone-only states, the refused apply, and parity.
- **Task 3 RED, `t3`:** 1 of 1 failed, exit 100, at persist.rs:3653, the byte comparison, against the empty placeholder golden.

## Tests Added, Before and After

| Test | RED | GREEN |
|------|-----|-------|
| `migration::tests::isolation_a_missing_main_folder_is_left_and_the_next_repository_moves` | FAIL | PASS |
| `migration::tests::shape_default_held_by_another_workspace_is_demoted_and_left` | FAIL | PASS |
| `migration::tests::shape_unresolvable_default_is_left_byte_equal` | FAIL | PASS |
| `migration::tests::count_every_repository_left_still_saves_schema_4` | FAIL | PASS |
| `migration::tests::message_order_follows_first_seen_order` | FAIL | PASS |
| `migration::tests::isolation_a_refused_record_rolls_back_the_applied_roles_and_moves_the_next` | FAIL | PASS |
| `migration::tests::shape_baude_made_default_that_followed_becomes_a_managed_branch_row` | PASS, a pin | PASS |
| `migration::tests::shape_baude_made_default_that_followed_with_main_off_default_is_not_created` | PASS, a pin | PASS |
| `migration::tests::shape_user_owned_linked_default_that_followed_keeps_its_ownership` | PASS, a pin | PASS |
| `migration::tests::shape_missing_main_folder_is_left_byte_equal` | PASS, a pin | PASS |
| `migration::tests::shape_protected_identity_changed_row_is_lifted_only_by_the_verified_reconcile` | PASS, a pin | PASS |
| `migration::tests::count_a_default_already_on_its_branch_is_unchanged_and_not_counted` | PASS, a pin | PASS |
| `migration::tests::count_empty_and_standalone_only_states_upgrade_with_no_gather` | PASS, a pin | PASS |
| `migration::tests::isolation_a_refused_apply_leaves_its_repository_and_moves_the_next` | PASS, a pin | PASS |
| `migration::tests::parity_tui_and_daemon_shaped_files_migrate_to_the_same_default` | PASS, a pin | PASS |
| `persist::tests::schema3_golden_bytes_are_what_v2_8_1_wrote` | FAIL | PASS |

The pins were green at RED because plan 25-01 already moved demotions to `Checkout` or `NotCreated` and already restored the snapshot on gather and apply errors. Each still asserts its shape's end state, byte equality where a repository is left, and unchanged Git.

All baude-made defaults go through `default_row::open_default_worktree`, and every drift comes from a real `git switch` followed by `testing::drift_like_v2`. Every `shape_*` test compares `worktree_porcelain` and `branch_heads` before and after migration. In case (g) the clone no longer exists, so the test asserts that no folder appears at its path and that the upstream's porcelain and refs are unchanged.

## Verify Commands Run

Every exit code was captured directly. No command was piped into tail or grep.

| Command | Exit | Result |
|---------|------|--------|
| `cargo nextest run -p baude-core -E 'test(migration::tests::isolation_)'`, Task 1 at ac08389 | 0 | 1 run, 1 passed |
| Tracer feedback gate: the same filter re-run at ac08389 | 0 | 1 passed, `Tracer verified end-to-end — expanding` |
| `cargo nextest run -p baude-core -E 'test(migration::)'`, Task 2 at 91b86fe | 0 | 19 run, 19 passed |
| `cargo nextest run -p baude-core -E 'test(default_row::)'`, Task 2 at 91b86fe | 0 | 51 run, 51 passed |
| `cargo nextest run -p baude-core -E 'test(persist::tests::schema3_golden)'`, Task 3 at b2ad947 | 0 | exactly 1 run, 1 passed |
| The plan's three verification commands, re-run together at b2ad947, the final tree | 0, 0, 0 | migration 19 of 19, default_row 51 of 51, golden 1 of 1; `cargo build -p baude-core --tests` exit 0 with no warnings from this crate |

`cargo build -p baude-core --features test-support` and the plain library build both exit 0 with no warnings from this crate.

## Guard Mutations

Each mutation was applied by `mut-0252.sh`, which refuses unless its anchor matches exactly once. The script then ran the guarding test and restored the file with a per-file `git checkout`. Every guarding test failed with exit 100, and the file ended clean each time.

| Mutation | Guarding test | Failed on |
|----------|---------------|-----------|
| A demoted `Held` default classified as `Moved` | `shape_default_held_by_another_workspace_is_demoted_and_left` | the outcome was `Moved(Held ..)` where Left was expected |
| The snapshot restore after a refused record removed | `isolation_a_refused_record_rolls_back_the_applied_roles_and_moves_the_next` | the first repository's byte comparison: its row's role was `main`, demoted by the apply, where the source held `primary_default` |
| The seam consulted with no reverify results, the effect of consulting it before `reverify_transitioned_rows` | the same test | `the refused record had reverified rows to write, saw 0` |

On the restore mutant, the role is what differs. The protection is the same on both sides, because the refusal fires before `record_reverified_rows` writes anything, and so the lift never happens. The test's later assertions on role and protection would also catch it, but the byte comparison fails first.

## Golden Regeneration Record

- **Tag:** v2.8.1, commit `0c649639d3b75bdbd97e1ab765a27cd625509ccb`.
- **Precondition:** `git diff --quiet v2.8.1 HEAD -- baude-core/src/repository.rs` exited 0.
- **Worktree:** `git worktree add --detach <scratch>/v281 v2.8.1`, with `<scratch>` from `mktemp -d` under the session scratchpad.
- **Change:** in that worktree only, the builder below and the capture test were appended to `baude-core/src/persist.rs`'s tests module.
- **Run:** `CARGO_TARGET_DIR=<scratch>/target cargo test --locked --offline -p baude-core --lib persist::tests::capture_schema3_golden -- --ignored --exact` exited 0 with 1 passed.
- **Cleanup:** the output was copied to `baude-core/testdata/schema3-golden.json`. `git worktree remove --force <scratch>/v281` exited 0, the scratch directory was deleted, and `git worktree list --porcelain` names only the main checkout.
- **Builder parity:** a script compared `schema3_golden_state` in the v3 test with the copy the tag compiled, and the two are identical.

The builder appended at the tag, identical to the one in `persist.rs`'s tests:

```rust
    fn schema3_golden_state() -> crate::repository::RepositoryState {
        use std::path::PathBuf;
        let mut state = crate::repository::RepositoryState::default();
        let repository = state.allocate_repository_key().unwrap();
        let repository_order = state.allocate_first_seen_order().unwrap();
        let main = PathBuf::from("/w/maxwells-wallet");
        let linked =
            PathBuf::from("/w/.baude-worktrees/claude/maxwells-wallet/gsd-v2.3-milestone-close");
        state.repositories.push(SavedRepository {
            key: repository,
            observed_common_dir: PersistedPath::from_path(&main.join(".git")),
            observed_main_worktree: PersistedPath::from_path(&main),
            first_seen_order: repository_order,
            health: RepositoryHealth::Available,
            physical_key: repository.get().to_string(),
        });
        let main_key = state.allocate_checkout_key().unwrap();
        let main_order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            main_key,
            repository,
            CheckoutRole::PrimaryDefault,
            false,
            PersistedPath::from_path(&main),
            Some("refs/heads/claude/deps-sweep-in-range".into()),
            main_order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: "maxwells-wallet".into(),
                cwd: PersistedPath::from_path(&main),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("claude/deps-sweep-in-range".into()),
                is_worktree: false,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
        let linked_key = state.allocate_checkout_key().unwrap();
        let linked_order = state.allocate_first_seen_order().unwrap();
        state.checkouts.push(SavedCheckout::new(
            linked_key,
            repository,
            CheckoutRole::ManagedBranch,
            true,
            PersistedPath::from_path(&linked),
            Some("refs/heads/gsd/v2.3-milestone-close".into()),
            linked_order,
            CheckoutLifecycle::Inactive,
            RetainedSessionState {
                name: "maxwells-wallet:gsd/v2.3-milestone-close".into(),
                cwd: PersistedPath::from_path(&linked),
                repo_root: PersistedPath::from_path(&main),
                branch: Some("gsd/v2.3-milestone-close".into()),
                is_worktree: true,
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
            },
        ));
        let standalone = state.allocate_standalone_key().unwrap();
        let standalone_order = state.allocate_first_seen_order().unwrap();
        state.standalone_sessions.push(SavedStandaloneSession::new(
            standalone,
            PersistedPath::from_path(&PathBuf::from("/w/scratch")),
            standalone_order,
            StandaloneLifecycle::Inactive,
            None,
            RetainedStandaloneSessionState {
                name: "scratch".into(),
                shell_open: false,
                archived: false,
                archived_by_user: false,
                resume_id: None,
                ever_launched: false,
            },
        ));
        state
    }
```

The capture test, with `<scratch>` standing for the literal `mktemp -d` path that was written into the file:

```rust
    #[test]
    #[ignore]
    fn capture_schema3_golden() {
        let bytes = serde_json::to_vec_pretty(&StateFile::new(schema3_golden_state())).unwrap();
        assert_eq!(StateFile::new(schema3_golden_state()).schema_version, 3);
        std::fs::write("<scratch>/schema3-golden.json", bytes).unwrap();
    }
```

## Acceptance Greps

- `as they were`: 4 matches. `fn left_reason`: 2, because the test helper `left_reason_of` also matches. `pub fn refuse_record_for_test`: 1. `fn evidence_seen`: 1. `u64::MAX - 1`: 3.
- `"schema_version": 3` in the golden: 1 match. `gsd/v2.3-milestone-close`: 3.
- `git ls-files --error-unmatch baude-core/testdata/schema3-golden.json` exits 0.
- `git worktree list --porcelain` exits 0 and names no path under the scratch directory.

## Decisions Made

- **Unresolved is always left.** An `Unresolved` default counts as left even when nothing was demoted, because the rule never changes its rows. `Held` and `Removed` count as left only after a demotion, as the plan's truth states, so a repository with nothing to move stays `Unchanged`.
- **Refusal key.** The injected record refusal names the first reverified row's key, else the first changed row's. The test asserts the exact Display text built from the first repository's row key.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Git refuses `feature/x` and `feature/kept` beside a `feature` branch**
- **Found during:** Task 2 RED, on the first run.
- **Issue:** Case (d) and the parity test, as written, switch the main checkout to `feature` and then create `feature/x` or `feature/kept`. Git cannot hold `refs/heads/feature` together with `refs/heads/feature/...`: "cannot lock ref ... 'refs/heads/feature' exists".
- **Fix:** In those two tests the main checkout switches to `topic` instead. The linked branches keep the plan's names, and each changed line has a comment saying why.
- **Files modified:** `baude-core/src/migration.rs`, tests only.
- **Commit:** `6354bd3`.

**2. [Rule 1 - Bug in the fixture] Case (h)'s second fixture did not exercise IdentityChanged**
- **Found during:** Task 2 RED, on the first run.
- **Issue:** The first version deleted the clone and ran `git init` at the same path. That repository's common directory is the same path the saved row records, so `gather_default_facts` accepted it, and the outcome was `Unresolved`, not an identity refusal. This is the accepted T-24-47 residual: a new repository at the same path cannot be told apart.
- **Fix:** The fixture now uses the shape of Phase 24's `holder_gather_refuses_a_main_folder_from_another_repository`. The clone is moved aside and another repository's worktree is added at its main folder. Gather refuses with `repository identity changed`, the repository is left byte-equal, and the other repository's porcelain and refs are unchanged.
- **Files modified:** `baude-core/src/migration.rs`, tests only.
- **Commit:** `6354bd3`.

**3. [Plan detail] Case (g) Git comparison**
- **Issue:** The plan asks every `shape_*` test to compare porcelain and refs. Case (g) deletes the clone, so neither can be read from it.
- **Fix:** The test asserts that no folder appears at the clone's path and that the upstream's porcelain and refs are unchanged.

**Total deviations:** 2 fixture fixes and 1 plan-detail adaptation. **Impact:** none on scope or product behaviour. All three changes are in tests.

## Issues Encountered

- **Host load.** Load averages ran from 18 to 47, which slowed the default_row run to 77 s. No timing-bound test outside this plan's files was run, so `deferred-items.md` has nothing new.
- **Clippy not run.** No full gate ran, as the plan directs. `cargo fmt` ran before every commit. Plan 25-07's `scripts/gate.sh` is the first clippy pass over this code.

## Known Stubs

None. The RED compile-only seam was replaced in `91b86fe`.

## Threat Flags

None beyond the plan's threat model. The seam is gated on `cfg(any(test, feature = "test-support"))`. Clause reasons come only from `GatherDefaultError`, `DefaultTransitionError`, `HeldReason` Display and `public_message`, and the tests assert that no message carries `fatal:` or `(` (T-25-09).

## Next Phase Readiness: What Plans 25-03 to 25-07 Need to Know

- **25-03.** The golden is the canonical schema 3 bytes. Any backup classification test can load `include_bytes!("../testdata/schema3-golden.json")` as a known-good v2.8.1 file.
- **25-04 and 25-05.**
  - Show `report.message()` verbatim: as the TUI's one status message and as the daemon's one log line. No surface should re-word it.
  - `RepositoryMigration::Left { row: Some(..) }` carries a `DefaultRow` for Held, Removed and Unresolved. Seed each binary's default-row cache with `outcome.row()` so `describe_default` draws the reason on the default line.
  - `Left { row: None }` covers gather, apply and record refusals and has no default line, which is why plan 25-04 makes the reason inspectable on the row.
- **25-06.** On kill-safety, the record-stage seam proves the snapshot restore inside the staged state. Nothing is written until the one `save_migrated`, so a kill at any point in classification leaves the schema 3 file and its backup.
- **25-07.**
  - Run clippy and fmt-check over `migration.rs`, which grew by about 1,260 lines, mostly tests.
  - The `test-support` build of `RecordRefusalGuard` holds an `Rc`, so the guard is `!Send` by design, the same as the other thread-local seams.

## Self-Check: PASSED

- All 4 key files exist on disk: migration.rs, persist.rs, the golden and this SUMMARY.
- All 6 commits are ancestors of HEAD: `780d136`, `ac08389`, `6354bd3`, `91b86fe`, `128c728` and `b2ad947`.
- `git rev-list --count d6e6af7..b2ad947` is 6.
