---
phase: 24-pinned-default-rows
plan: "04"
subsystem: baude TUI default-row wiring
status: complete
tags: [rust, tui, git-worktree, default-branch, fingerprint, persistence, tdd]

requires:
  - phase: 24-pinned-default-rows
    provides: "24-01 default_row rule and describe_default; 24-02 demotion, notices, reverify pair; 24-03 offline authority, head_fingerprint, DEFAULT_RECHECK_MS, open_default_worktree"
provides:
  - "App::default_rows cache with failure memo, round-robin default_check_cursor and last_default_check_ms"
  - "check_default_rows on tick: after the first frame, never during restore or blocked persistence, one gather per META_POLL_MS"
  - "transition_default reserves before it gathers; apply_default_facts_reserved and commit_default_transition run the transition, the verified re-check and one save"
  - "publish_default as the one publication point; restore Phase A memo published after its write or reverted"
  - "admit_with without eager creation: sweep, transition, one save against the pre-ensure baseline, then the CONTEXT FU-1 open rule"
  - "reopen_checkout, complete_refresh and confirm_remove_project run the transition before they reconcile or recompute"
  - "DefaultFacts::read_verified in baude-core, used by gather_default_facts, admission and refresh"
affects: [24-05, 24-06, 24-07, 24-08]

plan_head_before: a6e25dac27dfb5c1e3e40030f24b6b5e5a476d97
plan_head_after: 7179b7f353ba0e84ec91f77aff840f687771d382
actuals:
  tokens: 48820
  tasks: 3
  commits: 6

tech-stack:
  added: []
  patterns:
    - "Stage, verify, record, save once, then publish: one helper owns cache entries and notices"
    - "Restore-local publication memo keyed by repository, merged staging records, reverted in reverse on a failed Phase A write"
    - "Default-row timing on Unix milliseconds, because pty::now_ms starts at zero per process and cannot be set back by DEFAULT_RECHECK_MS in a test"

key-files:
  created: []
  modified:
    - baude/src/app.rs
    - baude/src/main.rs
    - baude-core/src/default_row.rs

key-decisions:
  - "Default-row check timing uses meta::now_unix_ms, not pty::now_ms: the monotonic clock starts near zero in each nextest process, so last_default_check_ms = 0 and an entry aged by DEFAULT_RECHECK_MS would not read as due"
  - "DefaultChoice::Resolved became DefaultChoice::Recorded with no payload: the online answer only gates the refusal path and the message, and the transition always resolves offline over the recorded refs"
  - "A suppression lift that removed an entry clears every cached default, because the entry's repository is recorded by common directory, which the App does not read back"
  - "The main checkout's swept row carries the bare repository name, as the old derived default did; linked rows keep repo:branch"
  - "Admission shows the held and unresolved reasons whatever row it opens; not created is said only when nothing opens"
  - "Refresh resets health to Available when the transition leaves no default checkout, and rechecks a PrimaryDefault the transition retained for Held or Unresolved"
  - "reopen_checkout treats a restore memo with the same fingerprint as an entry, so restore gathers one repository once, not once per active row"

requirements-completed: []
# The TUI half of PIN-01 to PIN-05 is wired here; rendering of the not-created
# row, Enter-to-create and the D refusal are 24-05, the daemon is 24-06 and the
# PWA 24-07, so the requirements stay Pending until those land.
requirements-advanced: [PIN-01, PIN-02, PIN-03, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "A real main-checkout switch is noticed on a tick, saved, cached as not created and redrawn, with no Git change"
    requirement: PIN-02
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(default_row_tick_)'"
        status: pass
  - id: D2
    description: "Admission, launch, reopen, refresh and restore run the shared transition and create nothing"
    requirement: PIN-01
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(default_row_) | test(admit_repository_) | test(refresh_default_)'"
        status: pass
  - id: D3
    description: "PIN-03 notice, D removal of a switched baude-made default, retries, protections and the confirm-time transition"
    requirement: PIN-03
    verification:
      - kind: integration
        ref: "cargo nextest run -p baude -E 'test(default_row_)'"
        status: pass

duration: 51min
completed: 2026-12-03
---

# Phase 24 Plan 04: The Default Row in the TUI Summary

**The TUI now runs the shared default-row rule everywhere it reconciles and on a quiet tick: a real `git switch` in the main checkout moves the default row with no key pressed and no Git change, admission and repair never create a worktree, a switched baude-made default worktree shows the one PIN-03 notice and is removable with D, and nothing is cached or announced until the one save that covers the transition, its re-check and any lift has written.**

## Performance

- **Duration:** about 51 min
- **Started:** 2026-12-03T06:59Z
- **Completed:** 2026-12-03T07:50Z
- **Tasks:** 3
- **Files modified:** 3

## Accomplishments

- `check_default_rows`, called from `tick` after `poll_default_resolutions`, runs only after the first frame, never during restore or while persistence is blocked, at most once per META_POLL_MS. It walks repositories in `first_seen_order` from a round-robin cursor, skips any with an online add or refresh pending, stats each with `head_fingerprint`, and gathers the first one that has no entry, a changed fingerprint, or an entry older than DEFAULT_RECHECK_MS. The cursor moves past it whatever happens. The doc comment states the eligibility threshold in completed checks, with no wall-clock bound.
- `transition_default` reserves the repository, then gathers through `gather_default_facts(observed_main_worktree, observed_common_dir)`. A busy repository returns with the cache untouched. A gather error, IdentityChanged included, becomes a failure memo and one message per new fingerprint.
- `apply_default_facts_reserved` and `commit_default_transition` run `apply_default_transition`, sync each re-observed live Session branch, run `reverify_transitioned_rows` and `record_reverified_rows`, and save whenever `repository_state` differs from the baseline. `publish_default` is the only place an entry or a notice becomes visible, and it sets `dirty` when the row changes. A save that fails before replacement rolls memory and live branches back, marks persistence dirty, names the repository and leaves the old entry with its old fingerprint. While restore defers saves, every outcome goes to `deferred_default_publications`; `finish_restore_phase_a` publishes them after its write or isolated retry succeeds, or reverts the staged role, observed branch and session branch in reverse and drops adopted rows when it fails for good.
- `admit_with` keeps `ensure_repository_row`, the origin cache and the offline refusal path, then reserves, sweeps, applies the transition over `DefaultFacts::read_verified(snapshot, offline resolve)` and saves once against the `state_before` taken before `ensure_repository_row`. It drops the reservation and opens the default row when it is the main path's row, else the admitted path's row, else the default checkout, else nothing with a message. A removed default follows the same rule and shows the removed message. `derive_primary_row`, `abandon_save_only_derivation`, `save_admission_only` and `require_same_checkout_path` are gone; app.rs calls no creation function.
- `admit_existing_worktrees` admits a detached main worktree as its Main row with no branch.
- `reopen_checkout` transitions under its reopen guard before `reconcile_checkout`, when the fingerprint, age or a missing entry says so, then re-reads the row.
- `complete_refresh` transitions under its own reservation over the refs it just recorded, resolved offline, then rechecks the default checkout or resets health when there is none. The message appends `; the default row follows {branch} from {remote}` when the offline default differs from the remote's answer. A repository with no rows, the failed add, is repaired through `admit_with` with `SaveOnly`.
- `confirm_remove_project` transitions a checkout's repository under the removal guard before `preview_removal` is recomputed and returns Recheck on any state change. A transition save that failed before replacement returns `RemoveProjectError::Persistence` with nothing deleted or suppressed. Unreadable facts and a refused transition let the removal proceed.
- Cache invalidation: a suppression lift that removed an entry clears the cache, a committed removal forgets its repository, and a refresh forgets and republishes its own.

## Task Commits

1. **Task 1, tracer: a main-checkout switch noticed on a tick**
   - RED `13c1524` test(24-04): add failing tests for noticing a main-checkout switch on a tick
   - GREEN `bd42bdf` feat(24-04): notice a main-checkout switch on a tick and publish the default only after its save
2. **Task 2: admission, reopen, refresh and restore run the transition; admission creates nothing**
   - RED `6a546a4` test(24-04): add failing admission, reopen, refresh and restore tests and invert the follow test
   - GREEN `bef9813` feat(24-04): run the shared transition at admission, reopen, refresh and restore and create nothing at admission
3. **Task 3: notice, D removal, retries and protections**
   - RED `eec07f3` test(24-04): add PIN-03 notice, removal recheck, retry and protection tests
   - GREEN `7179b7f` feat(24-04): run the default-row transition at removal confirm and refuse a removal whose transition save failed

## TDD Gate Compliance

- **Task 1 RED:** `cargo nextest run -p baude --profile red -E 'test(default_row_tick_)'`, exit 100, 2 of 2 failed. The target failed on its first post-tick assertion, role PrimaryDefault where Main was expected, after the admission, the linked worktree and the switch all succeeded. The main.rs frame test settled to idle and hit its deadline: no second frame. Classifier `RED_EVIDENCE_OK`. A first RED attempt was a fixture fault, `feature/kept` beside `feature`, and was fixed before the recorded run; see Deviations.
- **Tracer feedback gate:** auto mode is on, so the Task 1 verify was re-run after GREEN, exit 0, 2 tests, before expanding. A dirty-flag mutation, no `dirty` in `publish_default` or after the save, failed the frame test.
- **Task 2 RED:** filter `test(default_row_) | test(admit_repository_) | test(refresh_default_)`, exit 100, 47 run, 17 failed. Target `default_row_admission_off_default_opens_the_admitted_path` failed on "the main row has the live session": the old admission created and opened a managed default. Classifier `RED_EVIDENCE_OK`. Guards on old code: `default_row_admission_saves_swept_rows_when_the_default_is_unchanged` and `default_row_restore_two_active_rows_publish_nothing_until_the_write`.
- **Task 3 RED:** filter `test(default_row_)`, exit 100, 28 run, 2 failed. Target `default_row_d_after_a_switch_without_a_tick_rechecks_and_keeps_the_replacement_default`: the first confirm removed the row from its stale role instead of asking again. The refusal test saw the removal's own save error, not the transition's. Classifier `RED_EVIDENCE_OK`. The other ten Task 3 tests are guards, each proven by a mutation below.
- Evidence records are under `.gsd/tdd-evidence/24-04/`, which is ignored; this section is the durable record.

### Guard mutations, each applied alone and reverted

| Mutation | Test that failed | Result |
|---|---|---|
| Admission baseline taken after `ensure_repository_row` | default_row_admission_save_failure_rolls_back_the_new_repository_row | 1 failed, exit 100 |
| Deferred restore outcomes published at once | default_row_restore_publishes_only_after_the_restore_write | 1 failed, exit 100 |
| Refresh facts built from the online DefaultBranch | default_row_refresh_converges_with_the_offline_resolution | 1 failed, exit 100 |
| No `dirty` when a default is published or saved | default_row_tick_quiet_switch_draws_a_second_frame | 1 failed, exit 100 |
| No confirm-time transition | default_row_d_after_a_switch_without_a_tick_rechecks_and_keeps_the_replacement_default | 1 failed, exit 100 |
| Cache entry inserted before a failed save | default_row_save_failure_publishes_nothing_and_retries | 1 failed, exit 100 |
| Verified re-check skipped | default_row_demoted_row_stale_protection_lifts_on_the_tick | 1 failed, exit 100 |
| Notices dropped in `publish_default` | default_row_baude_made_default_switched_away_notifies_and_d_removes_it | 1 failed, exit 100 |
| Busy reservation ignored | default_row_busy_repository_is_retried_next_tick | 1 failed, exit 100 |
| Cursor left on the failing repository | default_row_failing_repository_does_not_starve_the_next | 1 failed, exit 100 |
| Failure message on every gather | default_row_failing_repository_does_not_starve_the_next | 1 failed, exit 100 |
| Save only when a role changed | default_row_reobservation_only_change_is_saved | 1 failed, exit 100 |
| No DEFAULT_RECHECK_MS age check | default_row_other_client_suppression_is_seen_after_the_recheck | 1 failed, exit 100 |
| Gather from a raw discovery with no identity check | default_row_main_folder_from_another_repository_is_not_applied | 1 failed, exit 100 |
| A notice added for a main-checkout switch | default_row_main_switch_shows_no_message | 1 failed, exit 100 |
| A notice added for any role change | default_row_user_worktree_switched_away_gives_no_message | 1 failed, exit 100 |

The cursor and message-once mutations first passed against the starvation test as written, because a fresh failure memo alone keeps the failing repository from being due. The test now ages the memo before the second check, so only the cursor lets the other repository through, and gathers the aged memo again with the same fingerprint, so only the once-per-fingerprint rule keeps it quiet. Both mutations then failed.

## Tests inverted, rewritten or restated, none deleted for behavior

Inverted under new names:
- `admit_repository_follows_a_git_switch_in_the_unmanaged_primary` became `admit_repository_keeps_a_switched_main_checkout_as_main_and_moves_the_default`.
- `removed_primary_stays_removed_on_sibling_relaunch` became `removed_primary_stays_removed_and_the_sibling_opens_on_relaunch`: one session, the sibling's.
- `removed_primary_managed_is_not_recreated_on_sibling_relaunch` became `removed_primary_managed_is_not_recreated_and_the_sibling_opens_on_relaunch`.
- `removed_primary_returns_through_open_route` became `removed_primary_returns_through_open_route_after_the_siblings_open`: the relaunch and `n` each open their sibling.
- `removed_primary_managed_returns_after_repository_readmission` became `removed_primary_managed_is_not_created_again_after_repository_readmission`: no primary, no new worktree, default NotCreated.
- `admit_repository_refuses_a_default_held_by_another_workspace` became `admit_repository_reports_a_default_held_by_another_workspace`: the main row opens, the message names workspace smoke, the default is Held, no row points into smoke. The held worktree is now made with `git worktree add`, because admission no longer creates one.

Phase 23-06 refresh tests restated:
- `refresh_default_corrects_a_stale_recorded_head` became `refresh_default_corrects_a_stale_recorded_head_and_moves_the_default`: the main checkout stays on main as its Main row and the default is NotCreated on release.
- `refresh_default_observes_an_external_switch_like_any_reconcile` became `refresh_default_observes_an_external_switch_through_the_transition`.
- `refresh_default_derives_the_default_row_after_a_failed_add` became `refresh_default_repairs_a_failed_add_without_creating_the_default`; Enter on the parent opens the main row.
- `refresh_default_repair_save_failure_removes_the_worktree_it_created` became `refresh_default_repair_save_failure_creates_no_worktree`; its compensation half moves to 24-05.
- `refresh_default_repair_failure_before_its_save_rolls_memory_back` became `refresh_default_repair_leaves_a_folder_at_the_managed_default_path_untouched`.
- `production_admission_retains_intent_without_runtime_on_save_failure` became `production_admission_rolls_back_without_runtime_on_save_failure`.

Rewritten in place, same names:
- `managed_primary_app` and `removed_primary_with_a_reconcile_cause` make the baude-made default with core `open_default_worktree` through a new `open_default_for_test` helper, the call 24-05 wires to Enter, so every refresh test built on them keeps its subject. `remove_managed_primary` and the managed sibling test do the same and open the row.
- `refresh_default_leaves_a_missing_primary_unavailable_and_in_place` no longer moves origin's default, which would now move the default row too.
- `refresh_default_repair_is_not_launched_on_restart` follows the repaired Main row. `refresh_default_saves_a_recording_failure_on_a_failed_add` expects NotCreated after the lock goes.
- `online_add_of_a_clone_on_a_feature_branch_uses_the_default_not_the_checkout`, and through the `primary_default_branch` helper `online_add_keeps_the_recorded_default_when_the_remote_is_unreachable` and `online_add_corrects_a_stale_recorded_head`, read the NotCreated branch.
- `admit_repository_assigns_main_role_to_unselected_main_worktree`: the admitted main row is opened, the default worktree Inactive.
- `production_admission_retains_saved_intent_on_spawn_failure`: two saves, admission's and the activation's.
- `activation_recovery_reuses_unchanged_preexisting_worktree_after_pending_save_crash`: reopening the recovered row adopts the main checkout as the default row, so two rows.

Deleted: `managed_checkout_ownership_cannot_move_to_an_external_path`, the unit test of `require_same_checkout_path`, whose only caller was `derive_primary_row`. The plan deletes dead creation code; the helper and its test went with it.

## Verification

- `cargo nextest run -p baude -E 'test(default_row_tick_)'`: exit 0, 2 tests.
- `cargo nextest run -p baude -E 'test(default_row_) | test(admit_repository_) | test(refresh_default_)'`: exit 0 after Task 2.
- `cargo nextest run -p baude -E 'test(default_row_)'`: exit 0, 28 tests, the plan's floor, the main.rs frame test included.
- `cargo nextest run -p baude --no-fail-fast`: exit 0, 443 passed, against a baseline of 416 with 2 expected failures.
- `cargo nextest run -p baude-core -E 'test(default_row::)'`: exit 0, 50 tests, after the `read_verified` extraction.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. `cargo fmt --check`: exit 0. Every exit was captured unpiped.
- `scripts/gate.sh` and `--linux` were not run, per the orchestrator; 24-08 runs both. Nothing here is platform-specific beyond what 24-03 already ran on Linux.
- Acceptance greps: non-comment `ensure_default_worktree(` in app.rs 0, the old follow test name 0, the new name 1, `apply_default_transition`, `head_fingerprint` and `default_rows` each at least 1.
- Every admission and launch test reads `git worktree list --porcelain` right before and right after the action, never across its own Git commands. No test asserts on Git stderr, and no test or double prints the environment.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Fixture branch names Git refuses**
- **Found during:** Task 1 and Task 2 RED
- **Issue:** the plan's tracer puts a linked worktree on `feature/kept` and then runs `git switch -c feature`, which Git refuses because `refs/heads/feature/kept` exists. `relaunch_fixture` already has `feature/linked`, so the restore tests hit the same refusal.
- **Fix:** the tracer's linked worktree is on `kept/feature`; the restore tests switch to `topic`. Each failing run was a fixture fault and was rerun before the RED evidence was recorded.
- **Commits:** 13c1524, 6a546a4

**2. [Rule 1 - Bug] The frame test needed a source of redraws removed and a wider screen**
- **Found during:** Task 1 GREEN
- **Issue:** a waiting row redraws at 1 Hz, so the first frame after the switch could come from its timer, and the sidebar does not render a checkout's branch, which shows only on the status line for the selected session, cut off at 120 columns.
- **Fix:** the test archives the running session and shows the archive, so it stays live and renders but has no timer, uses a 400-column TestBackend, and asserts `⎇ feature` and the `main ·` role label in the first frame drawn after the switch.
- **Commit:** bd42bdf

**3. [Rule 1 - Bug] Default-row timing on the Unix clock**
- **Found during:** Task 1 design
- **Issue:** `pty::now_ms` counts from the first call in each process, so in a nextest process it can be below META_POLL_MS, and an entry set back by DEFAULT_RECHECK_MS saturates to zero.
- **Fix:** `last_default_check_ms` and `checked_at_ms` use `meta::now_unix_ms`.
- **Commit:** bd42bdf

**4. [Rule 3 - Blocking] `DefaultFacts::read_verified` in baude-core**
- **Found during:** Task 2
- **Issue:** the plan builds admission facts with `DefaultFacts::read`, which leaves `holder_check` empty, so the planner calls every linked holder Unverified and `default_row_admission_reuses_a_worktree_on_default` could not pass.
- **Fix:** `gather_default_facts`' holder check is extracted into `DefaultFacts::read_verified`, which admission and refresh call on the snapshot they already identity-checked. 24-06 can use it too.
- **Commit:** bef9813

**5. [Rule 2 - Missing critical] Restore's launch admission refusal also restores the memo**
- **Found during:** Task 2
- **Issue:** when `keep_restore_transition` refuses the launch-directory admission and puts the earlier state back, any default the admission staged would still have been published after the restore write.
- **Fix:** restore snapshots `deferred_default_publications` before the admission and puts it back with the state.
- **Commit:** bef9813

**6. [Rule 1 - Bug] Starvation test could not see the cursor**
- **Found during:** Task 3 guard mutations
- **Issue:** see the mutation table note.
- **Fix:** the test ages the memo between checks.
- **Commit:** 7179b7f

**7. [Rule 1 - Bug] Clippy `unneeded_struct_pattern`**
- **Found during:** Task 3 verification
- **Fix:** `UnavailableCause::IdentityChanged` is a unit variant; the test pattern dropped `{ .. }`.
- **Commit:** 7179b7f

### Scope adjustments

- **`apply_default_facts_reserved` returns `DefaultApplied { outcome, changed }` or `DefaultApplyError`**, not `Result<DefaultOutcome>`: the removal confirm needs to tell a state change from a no-op, and a save failure from a refusal. `commit_default_transition` is the same body against a caller's baseline, which admission passes.
- **Admission shows a held or unresolved reason even when it opens a row**, because the user has to act on it; not created is said only when nothing opens.
- **The removal refusal's text** is `state not saved: {error}; ` followed by the existing PERSISTENCE_ACTION_REFUSAL sentence.
- **Requirements left Pending:** PIN-01 to PIN-05 also promise rendering, Enter, daemon and PWA behavior from 24-05 to 24-07, so `requirements.mark-complete` was not run, as in 24-01 to 24-03.

## Gaps handed to later plans

- **24-05:** the not-created row is cached as `DefaultRow::NotCreated` but not drawn; `default_row(repository)` and `describe_default` are ready for the renderer. Enter on it should call `open_default_worktree`, update live branches from `OpenedDefault.outcome`, run the reverify pair, save once, compensate with `OpenedDefault.created` on a failed save, and publish through `publish_default`. `open_default_for_test` shows the minimal sequence without compensation. The compensation half of the old repair save-failure test belongs there.
- **24-06:** the daemon should reuse `DefaultFacts::read_verified` after its own identity check, and mirror the publication rule, the round-robin fairness and the cache drops documented on DEFAULT_RECHECK_MS.
- **24-08:** README's removal and admission sections still describe eager creation and "a sibling admission starts nothing" after a removed default; both are now the CONTEXT FU-1 behavior above.
- **Behavior notes:** reopening any row of a repository whose main checkout is on the default branch with no row adopts it as the default row, which `activation_recovery_reuses_unchanged_preexisting_worktree_after_pending_save_crash` now asserts. A suppression lift clears every cached default rather than one, which costs at most one extra gather per repository.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. No endpoint, file format or auth path was added. The notice text is `DefaultNotice::message` only; failure messages use the GatherDefaultError, DefaultTransitionError and SaveError Displays, none of which carries Git stderr or the environment.

## Issues Encountered

No timing flakes. Every full suite run passed on its first attempt.

## Next Phase Readiness

24-05 can render the cached default, wire Enter to `open_default_worktree` and refuse D on a not-created row. 24-06 can wire the daemon's poll the same way.

## Self-Check: PASSED

All three modified source files and this SUMMARY exist, and all six commits, 13c1524, bd42bdf, 6a546a4, bef9813, eec07f3 and 7179b7f, are ancestors of HEAD. `git rev-list --count a6e25da..HEAD` is 6.
