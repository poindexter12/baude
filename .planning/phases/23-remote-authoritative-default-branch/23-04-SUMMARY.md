---
phase: 23-remote-authoritative-default-branch
plan: "04"
subsystem: tui
tags: [tui, admission, background-worker, mpsc, remote-query, folder-context, tdd]

requires:
  - phase: 23-01
    provides: "RepositoryIdentity, repository_identity, propose_remote_default_branch, apply_default_branch_proposal, DefaultBranch::summary"
  - phase: 23-02
    provides: "the offline resolver: recorded HEAD, then main, then master, writing nothing"
  - phase: 23-03
    provides: "RemoteQuery::within, cancel_handle, the bounded and cancellable query, the ssh command double and process_is_gone"
provides:
  - "PendingPurpose::Add and PendingDefaultResolution, polled from tick like PendingClone"
  - "spawn_default_resolution, reusable by plan 23-06's refresh"
  - "begin_online_add: gated on persistence, no durable change, no suppression lift"
  - "complete_add: identity and persistence prelude, apply, lift at the validated completion, admit_with on the applied default; selection and focus captured before admission"
  - "refuse_add: the refused add saved as an Unavailable parent with the checked save and rollback"
  - "cancel_default_resolutions, called first by kill_all"
  - "admit_with taking a validated snapshot and DefaultChoice; admit_repository delegates offline"
  - "ensure_repository_row, cache_repository_origin, default_unavailable_message"
  - "default_add_pending, pending_add_names, remote_query_bound, pinned_in_context"
  - "ui.rs: transient resolving lines, also on an otherwise empty sidebar"
  - "hierarchy.rs: scoped_rows honors LocalRowId::Repository in the context set"
affects: [23-05, 23-06, 23-07, 24]

actuals:
  tokens: 17740
  tasks: 3
  commits: 6
plan_head_before: 6445f658ae5b021ec6c7ad18d1a4401cc9166245
plan_head_after: 03e58124173715f23a3e16c3c019a9a694d27f26

tech-stack:
  added: []
  patterns:
    - "Worker proposes, UI thread applies: the thread sends a read-only proposal over mpsc; the poll rechecks identity and persistence before any Git or state write"
    - "Identity, not path: a completion is matched by git::RepositoryIdentity captured at dispatch, so a byte-identical copy at the same path is refused"
    - "Capture selection and focus before an admission that ends in ensure_primary, restore after it when a pane had focus"
    - "Timing tests that prove non-blocking compare against the query's own bound, which a blocking call would have to spend"

key-files:
  created: []
  modified:
    - baude/src/app.rs
    - baude/src/ui.rs
    - baude/src/hierarchy.rs

key-decisions:
  - "PendingPurpose::Add carries common_dir beside identity, because RepositoryIdentity's fields are private to baude-core and this plan does not edit baude-core"
  - "complete_add records context use for the new runtime in both focus cases, not only with the sidebar focused, so the new default row stays inside a scoped folder context next to its pinned parent"
  - "The error arm lives in a refuse_add helper called from complete_add after the shared prelude; it marks a repository unavailable only when the add itself created the row"
  - "The responsiveness test asserts open returns before a 3 s query bound with the add still pending, not under a fixed 500 ms"

patterns-established:
  - "A pending add has no row: it renders as a transient, unselectable sidebar line outside the scoped hierarchy"
  - "Folder-context pins never turn scoping on by themselves; context_row_ids_raw still fails open first"

requirements-completed: [DEFR-02, DEFR-03, DEFR-04, DEFR-05, DEFR-01]

coverage:
  - id: D1
    description: "n on a new pushed repository returns with nothing in state, the worker proposes, and the poll records origin/HEAD and derives the default row on main"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude/src/app.rs#app::tests::online_add_records_the_remote_default_before_deriving_the_primary"
        status: pass
    human_judgment: false
  - id: D2
    description: "A pending add shows a resolving line, also on an empty sidebar and under folder scoping; open does not wait for a silent remote; the ssh double is gone after the bound"
    requirement: DEFR-02
    verification:
      - kind: integration
        ref: "baude/src/app.rs#pending_add_shows_a_resolving_line_and_keeps_the_tui_responsive, pending_add_line_renders_on_an_empty_sidebar"
        status: pass
    human_judgment: false
  - id: D3
    description: "Launch-directory admission and reopening a known repository never run the ssh double; a second open while pending starts no second query"
    verification:
      - kind: integration
        ref: "baude/src/app.rs#launch_directory_admission_never_contacts_the_remote, reopening_a_known_repository_never_contacts_the_remote, second_open_while_resolving_starts_no_second_query"
        status: pass
    human_judgment: false
  - id: D4
    description: "Quit as main.rs does it, save then kill_all, saves no row, keeps the suppression and reaps the query within 2 s"
    verification:
      - kind: integration
        ref: "baude/src/app.rs#quitting_mid_add_saves_no_row_and_reaps_the_query"
        status: pass
    human_judgment: false
  - id: D5
    description: "Stale completions for a byte-identical copy, on both arms, and completions after persistence became unsafe record nothing, and dispatch is refused while persistence is dirty"
    verification:
      - kind: integration
        ref: "baude/src/app.rs#stale_add_completion_records_nothing, stale_failed_add_completion_records_nothing, add_completion_discards_its_answer_when_persistence_blocks_meanwhile, add_dispatch_is_refused_while_persistence_is_dirty"
        status: pass
    human_judgment: false
  - id: D6
    description: "A completed add never steals pane focus, and takes it when the sidebar is focused"
    verification:
      - kind: integration
        ref: "baude/src/app.rs#add_completion_never_steals_focus_from_a_pane, add_completion_takes_focus_when_the_sidebar_has_it"
        status: pass
    human_judgment: false
  - id: D7
    description: "Every resolution outcome on add: fallback recorded, refusal saved unavailable and visible under scoping, feature-branch clone, kept recorded default, corrected stale HEAD"
    requirement: DEFR-03
    verification:
      - kind: integration
        ref: "baude/src/app.rs#online_add_falls_back_to_main_when_the_remote_is_unreachable, online_add_refuses_a_repository_with_no_resolvable_default, failed_add_parent_stays_visible_under_folder_scoping, online_add_of_a_clone_on_a_feature_branch_uses_the_default_not_the_checkout, online_add_keeps_the_recorded_default_when_the_remote_is_unreachable, online_add_corrects_a_stale_recorded_head"
        status: pass
    human_judgment: false
  - id: D8
    description: "In a real terminal with a 1Password-backed SSH remote: the resolving line, j and k responsive, resolution after about 8 s with no prompt drawn, and quit within about a second while an add is pending"
    human_judgment: true
    rationale: "Task 2 human-check, deferred to the end of the phase by human_verify_mode end-of-phase; it needs a real SSH agent approval dialog"

duration: 34min
completed: 2026-11-30
status: complete
---

# Phase 23 Plan 04: Background Online Add Summary

**`n` or a finished clone on a repository new to state now asks the remote on a worker thread and returns at once. The sidebar shows a transient `resolving…` line. When the proposal lands, the UI thread checks the path still holds the same repository (`git::RepositoryIdentity`) and that persistence is still safe. Only then does it apply the proposal, lift suppression and derive the default row from the applied default. Quit cancels and reaps the query. A refused add is saved as an unavailable parent that folder scoping keeps visible.**

## Performance

- **Duration:** 34 min
- **Started:** 2026-11-30T20:00:10Z
- **Completed:** 2026-11-30T20:33:55Z
- **Tasks:** 3
- **Files modified:** 3

## Accomplishments

- `open_repo_session_via` keeps the discovered snapshot. For `Open` and `CloneCompletion` on a repository not in state, it calls `begin_online_add` and returns. Every other case goes through `admit_repository` offline, including `LaunchDirectory` for a new repository.
- `begin_online_add` refuses while persistence is blocked or dirty. Otherwise it captures the identity and spawns `propose_remote_default_branch` on a named thread, keeping the query's `RemoteQueryCancel`. It writes nothing and lifts nothing.
- `poll_default_resolutions` runs from `tick` right after the clone poll. It joins each finished worker and keeps an `asking the remote for …` heartbeat.
- `complete_add` captures selection and focus first. Its prelude, identity then persistence and pending activation, returns with nothing applied on any failure. On `Ok` it applies, lifts suppression, reports `DefaultBranch::summary()` and calls `admit_with(fresh, DefaultChoice::Resolved(default))`. On `Err`, `refuse_add` lifts suppression and saves an `Unavailable` parent under the checked save and rollback.
- `admit_repository` is now discover, lift, then `admit_with(snapshot, Offline)`, with unchanged behavior. `admit_with` never discovers again.
- A second open while pending says `still asking …` and derives nothing. `kill_all` calls `cancel_default_resolutions` first, which cancels and joins every worker.
- `ui.rs` draws one unselectable `resolving…` line per pending add, after the local rows. The empty-sidebar heading shows only when no add is pending either.
- Each add pins its repository in `pinned_in_context`. `context_row_ids_raw` adds the pins only after it has already failed open, and `scoped_rows` keeps a parent whose `LocalRowId::Repository` is in the set.

## Task Commits

1. **Task 1: background add tracer**: RED `11c43f7`, GREEN `caa627c`
2. **Task 2: resolving line, offline routes, one query, quit, stale completions**: RED `37e0f81`, GREEN `426835a`
3. **Task 3: every resolution outcome, refused parent saved and pinned**: RED `c73ab5d`, GREEN `03e5812`

No REFACTOR commits. After `caa627c`, the tracer feedback gate (auto mode) re-ran Task 1's verify end to end. It passed with 3 of 3, so expansion went ahead.

## TDD Gate Compliance

Each RED run was recorded from a nextest JUnit report under `.gsd/tdd-evidence/23-04/` and classified with `gsd_run check tdd-red-evidence`. All three returned `RED_EVIDENCE_OK`. The RED commit of Task 1 carried compile-only stubs: a no-op poll, a `default_add_pending` that returned false, and a zero pending count. The same was done in 23-01 to 23-03.

- **Task 1 RED (1 run, 1 failed):** the tracer failed its first assertion, `the add is pending right after n; message: None`. The stub path still admitted synchronously, offline.
- **Task 2 RED (12 run, 4 failed):** the target `pending_add_shows_a_resolving_line_and_keeps_the_tui_responsive` passed its timing assertion and then failed with no resolving line in the frame. The empty-sidebar test showed the heading. `second_open_while_resolving_starts_no_second_query` saw 2 pending queries. `quitting_mid_add_saves_no_row_and_reaps_the_query` found the double still alive after `kill_all`. As the plan anticipated, 8 tests passed as guards on Task 1 code:
  - both `never_contacts_the_remote` tests
  - both stale tests; `stale_failed_add_completion_records_nothing` keeps Task 3's error arm behind the prelude
  - both focus tests; `add_completion_never_steals_focus_from_a_pane` keeps the capture ahead of `admit_with`
  - both persistence tests
- **Task 3 RED (7 run, 2 failed):** the target `online_add_refuses_a_repository_with_no_resolvable_default` failed its first assertion: no repository row existed, though the message already named `git remote set-head origin -a`. `failed_add_parent_stays_visible_under_folder_scoping` failed on the same missing row. The fallback, feature-branch, kept-recorded and corrected tests passed as guards on Task 1 code.

## Files Created/Modified

- `baude/src/app.rs`: the types, worker, poll, completion, refusal, cancellation, `admit_with` split and pins, 20 new tests and their helpers (`drain_default_resolutions`, `online_add_app`, `recorded_origin_head`, `hang_double`, `pushed_sibling`, `scope_to`, `replace_with_identical_copy`, `saved_common_dirs`, `render_frame`). It also updates `launch_dir_and_clone_completion_routes_lift_suppression` and rewrites the provisioning-shapes comment.
- `baude/src/ui.rs`: `pending_add_row` and the empty-sidebar condition.
- `baude/src/hierarchy.rs`: `scoped_rows` and its doc comment.

## Decisions Made

See `key-decisions` in the frontmatter.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Test design] The responsiveness test measures open against the query bound, not 500 ms**
- **Found during:** Task 3, the whole-crate run
- **Issue:** `open_repo_session_via` took 911 ms in the full suite at a load average of about 35. The 500 ms assertion failed. That time is all local: canonicalize, three discovery git starts, the identity read and a thread spawn. 23-03 measured single git starts at 45 to 436 ms on this host. In isolation the same test had passed under 500 ms.
- **Fix:** the test's bound is 3 s. It asserts `open_took < BOUND` and that the add is still pending right after open. The double never answers, so an open that waited for the remote would take at least the bound. No retry was added.
- **Must-have and acceptance wording affected:** T-23-09 and the acceptance line "asserted under 500 ms" now read "under the query bound, with the add pending".
- **Files modified:** baude/src/app.rs
- **Commit:** `03e5812`

**2. [Rule 3 - Blocking] PendingPurpose::Add also carries common_dir**
- **Found during:** Task 1
- **Issue:** `default_add_pending(common_dir)` needs the common dir, and `RepositoryIdentity` keeps its fields private in baude-core, which this plan does not edit.
- **Fix:** the variant is `Add { path, common_dir, identity }`. The identity is still what the completion compares.
- **Commit:** `caa627c`

**3. [Rule 2 - Correctness] Context use is recorded for the new runtime with a pane focused too**
- **Found during:** Task 3
- **Issue:** the plan records context use only when the sidebar had focus. The pin added in Task 3 covers the repository parent, not its children. Under folder scoping, a derived add made while a pane was focused would have shown its parent without its new default row.
- **Fix:** `record_context_use_for_runtime` runs on `Ok(Some(runtime))` in both cases. Selection and focus are still restored for a focused pane. This records use and moves nothing.
- **Commit:** `caa627c`

**4. [Rule 2 - Correctness] The refused add marks only a row it created**
- **Found during:** Task 3
- **Issue:** if the repository had entered state by another route while the add was pending, setting its health to `Unavailable` would break a working repository. While an add is pending, a second open says "still asking", so this cannot happen today.
- **Fix:** `refuse_add` sets health and saves only when `ensure_repository_row` reports a new row. Otherwise it only sets the message. The refused add also caches the origin, as admission's own refusal always did.
- **Commit:** `03e5812`

**5. [Rule 3 - Blocking] Sibling repositories instead of two admission fixtures**
- **Found during:** Task 2
- **Issue:** the focus and scoping tests need a second and third repository. Two `admission_repo` fixtures each install a thread-local redirect.
- **Fix:** `pushed_sibling` creates `<root>/<name>` pushed to `<root>/<name>.git` inside the one fixture root, so every path stays under one redirect. It is still the real pushed shape.
- **Commit:** `37e0f81`

---

**Total deviations:** 5 auto-fixed: 1 test design, 2 correctness, 2 blocking.
**Impact on plan:** none on the planned behavior. One acceptance criterion names a different bound, as listed in deviation 1.

## Issues Encountered

- The host load average was 28 to 38 throughout, from other sessions. Several app tests took over 60 s, and the first whole-crate run stopped fail-fast on deviation 1. The second run used `--no-fail-fast` and passed 386 of 386.
- Task 1's GREEN commit `caa627c` built with two dead-code warnings, `cancel` and `pending_add_names`. Task 2 uses both, so they are gone from `426835a` on. Clippy is clean on the final tree.
- Of the existing tests, only `launch_dir_and_clone_completion_routes_lift_suppression` needed a change: a drain after its CloneCompletion. No other test relied on a synchronous add.

## Verification

- `cargo nextest run -p baude --no-fail-fast` on macOS, git 2.54.0, load about 35: 386 passed, exit 0.
- Task 1 verify: 3 passed. Task 2 verify: 12 passed, naming `stale_failed_add_completion_records_nothing`, `add_completion_never_steals_focus_from_a_pane` and `add_completion_takes_focus_when_the_sidebar_has_it`. Task 3 `online_add | failed_add_parent`: 7 passed.
- `cargo fmt --check` exit 0. `cargo clippy --all-targets -- -D warnings` exit 0, captured unpiped.
- Grep criteria:

  | Criterion | Count |
  |---|---|
  | `struct PendingDefaultResolution` | 1 |
  | `self.poll_default_resolutions()` | 1 |
  | `propose_remote_default_branch` | 2 |
  | `apply_default_branch_proposal` | 1 |
  | `fn admit_with` | 1 |
  | `repository_identity` | 2 |
  | `prev_focus` inside `complete_add` | 4 |
  | `resolving` in ui.rs | 2 |
  | `fn cancel_default_resolutions` | 1 |
  | `cancel_default_resolutions` inside `kill_all` | 1 |
  | `fn default_unavailable_message` | 1 |
  | `pinned_in_context` | 5 |
  | `Resolve-level adoption` | 0 |
  | `LocalRowId::Repository` inside `scoped_rows` | 1 |

- Not run: `scripts/gate.sh --linux`. This plan adds no platform code; the process handling it depends on was gated on Linux in 23-03. The phase gate should still run it before push.

## User Setup Required

None.

## Next Phase Readiness

- Plan 23-06 adds `PendingPurpose::Refresh` and reuses `spawn_default_resolution`, the poll, cancellation and the "still asking" guard. It changes the refusal suffix only in `default_unavailable_message`.
- The Task 2 human check runs at the end of the phase: a real 1Password SSH remote, the resolving line, responsive j and k, and a quit within about a second.

---
*Phase: 23-remote-authoritative-default-branch*
*Completed: 2026-11-30*

## Self-Check: PASSED

- Commits found on this branch: 11c43f7, caa627c, 37e0f81, 426835a, c73ab5d, 03e5812
- Files found: baude/src/app.rs, baude/src/ui.rs, baude/src/hierarchy.rs
- Plan verification: the whole baude crate, fmt and clippy exit 0
