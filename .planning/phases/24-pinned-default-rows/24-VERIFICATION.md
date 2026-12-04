---
phase: 24-pinned-default-rows
verified: 2026-12-03T11:47:44Z
status: passed
score: 5/5 must-haves verified
covered_files:
  - ".planning/phases/24-pinned-default-rows/24-01-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-01-SUMMARY.md"
  - ".planning/phases/24-pinned-default-rows/24-02-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-02-SUMMARY.md"
  - ".planning/phases/24-pinned-default-rows/24-03-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-03-SUMMARY.md"
  - ".planning/phases/24-pinned-default-rows/24-04-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-04-SUMMARY.md"
  - ".planning/phases/24-pinned-default-rows/24-05-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-05-SUMMARY.md"
  - ".planning/phases/24-pinned-default-rows/24-06-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-06-SUMMARY.md"
  - ".planning/phases/24-pinned-default-rows/24-07-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-07-SUMMARY.md"
  - ".planning/phases/24-pinned-default-rows/24-08-PLAN.md"
  - ".planning/phases/24-pinned-default-rows/24-08-SUMMARY.md"
  - "README.md"
  - "baude-core/src/default_row.rs"
  - "baude-core/src/git.rs"
  - "baude-core/src/lib.rs"
  - "baude-core/src/lifecycle.rs"
  - "baude-core/src/removal.rs"
  - "baude-core/src/suppression.rs"
  - "baude-core/src/testing.rs"
  - "baude/src/app.rs"
  - "baude/src/hierarchy.rs"
  - "baude/src/main.rs"
  - "baude/src/remote.rs"
  - "baude/src/ui.rs"
  - "bauded/src/api.rs"
  - "bauded/src/main.rs"
  - "bauded/src/manager.rs"
  - "bauded/src/web.rs"
  - "bauded/web/removal-controller.js"
  - "bauded/web/removal.js"
  - "bauded/web/style.css"
  - "bauded/web/sw.js"
  - "bauded/web/tests/removal-controller.test.js"
  - "bauded/web/tests/removal.test.js"
  - "scripts/gate.sh"
covered_digest: "v4:sha256:9e3bcb86e21eabd117fb4844bb511329d9a86335ff131230eae38c149ecb5599"
behavior_unverified: 0
overrides_applied: 0
human_verification:
  - test: "Live three-surface check from 24-08 Task 2 (6 steps): one clone admitted to both the TUI and the daemon with a paired phone. 1) clone on main: one `default` row in the TUI, phone labels the clone `default`, no worktree created, and the phone loads the new shell (sw.js cache baude-v11). 2) `git switch -c scratch` in the clone: with no key pressed the TUI row reads `main · scratch` with its session running and a `default · main · not created` row appears; after its next poll the phone shows the same default line, same state, branch and path. 3) Enter on the TUI's not-created row creates and opens the worktree; confirm GET /rows `default` names that path (daemon adopted it); `git switch -c other` in it gives the TUI message; GET /rows then shows it managed_branch, managed_by_baude false, on `other`; phone shows no toast (expected). 4) D on it in the TUI lists its folder under paths deleted; after confirm, branch `other` still exists. 5) POST /sessions from the phone with `worktree: main` makes a daemon-made default; TUI shows it as its default; `git switch -c other2` in it gives the phone toast with the same wording shape and no TUI message (expected). 6) after clearing whatever holds main, `git switch main` in the clone makes it the default row again on both surfaces and the not-created lines disappear."
    expected: "Every step behaves as written. The TUI sidebar, GET /rows `default` and the PWA name the same default row on the same branch after each switch. Notices appear only on the surface that made the worktree."
    why_human: "baude and bauded are separate binary crates with separate state files, so no automated test drives the TUI App, the daemon Manager and a real phone PWA together. The automated run proves each surface against the shared core rule plus one-topology comparisons in both directions, not the live three-surface agreement, the frame timing or the phone rendering."
  - test: "Read the README `### Default row` subsection (README.md:365) and the edited Offline, refresh, removal and endpoint sentences against the code (24-08 Task 1 human-check)."
    expected: "Every statement matches what the code does, no phase number appears, and no release or breaking-change note is written."
    why_human: "Documentation accuracy is a reading judgment. The verifier spot-checked the section and the stale-sentence greps but did not read every edited line against the code."
  - test: "Confirm the non-authoritative verdicts on the plan prohibitions (Prohibitions table below). They carry no `verification:` tier, so they are judgment-tier."
    expected: "Each prohibition is upheld. The verifier found an enforcing test or a code reading for each one and found no violation."
    why_human: "Under ADR-550 D4 a judgment-tier prohibition gets only a non-authoritative LLM verdict and must not be silently absorbed into a pass."
---

# Phase 24: Pinned Default Rows Verification Report

**Phase Goal:** A repository's default row stays on the default branch through any `git switch` in any checkout or worktree, without baude ever moving the user's branches, and the TUI, the daemon and the PWA show the same default row because the rule lives in shared `baude-core` lifecycle code.
**Verified:** 2026-12-03T11:47:44Z
**Status:** passed, human verification approved 2026-12-04T00:56:43Z
**Re-verification:** No, initial verification
**Tree:** HEAD 16a0d77. Its only change after e07b668, where both gates passed, is `24-REVIEW-FIX.md` (checked with `git diff --stat e07b668..HEAD`).

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | While the main checkout is on the default branch it is the default row and baude creates no extra worktree | ✓ VERIFIED | `plan_default_transition` (`default_row.rs:577-584`) fills the slot from `DefaultHolder::Main`. Only `open_pending_default` (`app.rs:9985`, explicit Enter) calls `open_default_worktree`, and bauded has no call site. Tests run here and passing: `tracer_main_checkout_switch_moves_the_default_and_back` (real clone, porcelain and for-each-ref unchanged), `default_row_admission_on_default_creates_no_worktree` (TUI), `default_row_rows_follow_a_main_checkout_switch` (daemon, `default` = `{state: checkout, branch: main}`). |
| 2 | After `git switch feature` in the main checkout, that row stays (with any running session) as the main row on `feature`, and the default row appears on the default branch in an existing worktree if one exists, else in a new baude-managed worktree | ✓ VERIFIED | Demotion of the main row to `Main` with re-observation (`default_row.rs:693-764`). TUI `default_row_tick_moves_the_default_when_the_main_checkout_switches` asserts the same key, role Main, `refs/heads/feature`, the same runtime still running, the live session branch `feature`, the saved file, the cached `NotCreated{main}`, porcelain unchanged, `dirty` set, and no notice. Daemon `default_row_rows_follow_a_main_checkout_switch` asserts the same `session_id`, role main, branch feature, `default.state = not_created`. Reuse: `holder_existing_linked_row_becomes_the_default_row`, `holder_unrowed_linked_worktree_is_adopted_as_the_default_row`, `default_row_admission_reuses_a_worktree_on_default`, `default_row_rows_reuse_an_existing_worktree_on_default`. Creation: `pending_default_enter_creates_the_default_worktree_and_opens_it`, `open_default_creates_a_managed_worktree_on_explicit_open`. Creation is on Enter, not eager. This is the user's recorded CONTEXT decision ("[Default worktree creation]": Git refuses a second checkout of the branch, so an eager worktree would break `git switch main`). It refines "created otherwise" rather than dropping it. |
| 3 | After `git switch other` in a baude-made default worktree, that row becomes an ordinary managed row on `other` that `D` can remove, a default row is re-established by the same rules, and a visible notice says what happened | ✓ VERIFIED | Case E in `plan_default_transition` (`default_row.rs:708-738`) demotes to ManagedBranch, keeps `managed_by_baude`, and notifies only when the worktree's own HEAD moved. TUI `default_row_baude_made_default_switched_away_notifies_and_d_removes_it` asserts ManagedBranch, managed_by_baude, `refs/heads/other`, Available, a message equal to `DefaultNotice::message`, D deletes the folder, `refs/heads/other` kept, no removed-primary fact, default `NotCreated{main}`. Daemon `default_row_moved_event_names_the_switched_worktree` asserts exactly one SSE `default_row_moved` frame with the shared wording, plus `default_row_demoted_worktree_previews_its_directory_removal`. PWA `default_row_moved_frame_notifies_and_reloads` (node). |
| 4 | No transition switches, resets or deletes anything anywhere; a default branch held where baude cannot use it (e.g. another workspace's managed worktree, #149) shows that reason instead of a guessed branch | ✓ VERIFIED | `default_row.rs:1-1687` (non-test code) issues no Git command directly. Gather uses discovery, offline resolution and `reconcile_checkout` only. `invariant_no_transition_moves_any_branch_or_head` runs main switch, adoption, linked switch, switch back, detach, held elsewhere and switch back on a real clone, and asserts that for-each-ref, `worktree list --porcelain` and every worktree's `rev-parse HEAD` are identical before and after every apply. Held: `holder_default_held_by_another_workspace_is_held_with_its_reason`, `pending_default_held_by_another_workspace_renders_its_reason` (TUI), `default_row_rows_held_reason_is_public` (daemon, no stderr). Unresolved carries `public_message()`, never a guessed branch (`default_row.rs:499-512`). The only `worktree remove` is compensation of a worktree the same Enter just created (`open_default_compensates_when_its_own_commit_fails`). |
| 5 | For every repository and after each switch, the TUI sidebar, daemon `GET /rows` and the PWA name the same default row on the same branch | ✓ VERIFIED (automated links). The live run is a human item. | One rule: both clients call `gather_default_facts`, `apply_default_transition` and `describe_default` from baude-core. Daemon `default_row_rows_match_the_tui_shaped_description_after_each_switch` compares GET /rows `default` state, path and branch with `describe_default` over a TUI-shaped state after none, feature and main. TUI `pending_default_matches_the_daemon_shaped_description` is the reverse direction. Core `parity_tui_and_daemon_state_shapes_describe_the_same_default`. PWA renders only from `repository.default` (`removal-controller.js`, 17 `default_row_*` node tests incl. one default label, escaping). The live three-surface comparison is the 24-08 human check. |

**Score:** 5/5 truths verified (0 present, behavior-unverified)

Plan-level must-haves: there are about 100 plan frontmatter truths across 24-01 to 24-08. All of them restate or refine the five criteria above. I sampled them against named tests (listing in the Behavioral Spot-Checks section). Every sampled truth had a matching, passing test built on a real clone. I did not trace each of the 100 one by one.

### Required Artifacts

`verify.artifacts` returned exit 0 for all 8 plans, 21/21 artifacts passing.

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `baude-core/src/default_row.rs` | the shared rule: gather, plan, apply, reverify, open, describe, fingerprint | ✓ VERIFIED | 4825 lines, about 1690 of them production code. Substantive. Wired from app.rs, hierarchy.rs and manager.rs |
| `baude-core/src/lifecycle.rs` | `BranchBinding::Transitions` | ✓ VERIFIED | present, and `unmanaged_primary_is_not_dragged_by_a_git_switch` passes |
| `baude-core/src/git.rs` | `find_default_holder`, `authority_remotes`, HolderUnavailable, Uncompensated | ✓ VERIFIED | shared by `ensure_default_worktree` and the planner |
| `baude-core/src/testing.rs` | real clone and pushed fixtures | ✓ VERIFIED | `default_row_clone` is a real `git clone` with `origin/HEAD`. `default_row_pushed` is the `gh repo create` shape |
| `baude/src/app.rs` | tick, admission, reopen, refresh and restore transitions, Enter-to-create, D refusal | ✓ VERIFIED | `open_pending_default`, `apply_default_facts_reserved`, `revert_deferred_defaults` |
| `baude/src/hierarchy.rs`, `baude/src/ui.rs` | PendingDefault row from `describe_default` | ✓ VERIFIED | key link verified |
| `bauded/src/manager.rs`, `bauded/src/main.rs`, `bauded/src/api.rs` | `poll_default_rows`, GET /rows `default`, `default_row_moved` | ✓ VERIFIED | own poll thread (WR-05 iteration 1) |
| `bauded/web/removal-controller.js`, `removal.js`, `sw.js` | default labels, pending lines, toast, cache bump | ✓ VERIFIED | `CACHE = "baude-v11"`, no `baude-v10` left |
| `README.md` | `### Default row` | ✓ VERIFIED | README.md:365. Endpoint docs name `default` and `default_row_moved`. No release or BREAKING note |

### Key Link Verification

`verify.key-links` returned exit 0 for all 8 plans, 17/17 links verified. The links that matter most I also traced by hand:

| From | To | Via | Status |
|------|----|----|--------|
| default_row.rs | git.rs | `find_default_holder` shared by the planner and `ensure_default_worktree` | WIRED |
| default_row.rs | repository.rs | apply on a clone, `validate_for_save` before commit (`default_row.rs:846-910`) | WIRED |
| app.rs | default_row.rs | `gather_default_facts` then `open_default_worktree` / `apply_default_transition` under the reservation | WIRED |
| manager.rs | default_row.rs | `poll_default_rows`, plus `describe_default` in `Manager::rows` | WIRED |
| removal-controller.js | GET /rows | `repository.default` is the sole authority for the label | WIRED |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| TUI sidebar default row | `DefaultDescription` | `describe_default(state, repo, cache)`. The cache is filled by `apply_default_transition` over `gather_default_facts` (real Git discovery) | yes, and the tick test reads it back from `hierarchy_rows()` | ✓ FLOWING |
| GET /rows `default` | `DefaultRowView` | the same `describe_default` over the daemon state and cache filled by `poll_default_rows` | yes, the API tests read it over HTTP after a real `git switch` | ✓ FLOWING |
| PWA default line | `repository.default` | GET /rows body | yes. The node tests use the served wire shape, and `remote_rows_parse_the_default_object` pins it | ✓ FLOWING |

### Behavioral Spot-Checks

All runs were targeted, with exit codes captured directly and no pipes. I did not rerun the full gates. Both passed at e07b668 per 24-REVIEW-FIX.md, and HEAD changes no code since.

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Core rule: tracer, holder, demote, invariant, parity, open, fingerprint, reverify | `cargo nextest run -p baude-core default_row::tests::` | exit 0, 51/51 passed | ✓ PASS |
| Daemon SC1-SC5 over HTTP | `cargo nextest run -p bauded -E 'test(default_row_rows_follow_a_main_checkout_switch) \| ...'` (6 tests) | exit 0, 6/6 passed | ✓ PASS |
| TUI SC1-SC5, incl. quiet-switch redraw and every-variant Enter | `cargo nextest run -p baude -E 'test(default_row_tick_moves_...) \| ...'` (9 tests) | exit 0, 9/9 passed | ✓ PASS |
| WR-01 iteration 3 (138f5a1) restore revert | `cargo nextest run -p baude default_row_restore` | exit 0, 7/7 passed, incl. both new swap tests | ✓ PASS |
| IN-01 iteration 3 (e07b668) and PWA default rendering | `node --test bauded/web/tests/removal.test.js bauded/web/tests/removal-controller.test.js` | exit 0, 98/98 passed | ✓ PASS |

### Unreviewed Fixes (iteration 3), checked in code

- **WR-01, 138f5a1** (`baude/src/app.rs`, `revert_deferred_defaults` and `revert_staged_row`). Each memo is now reverted on a clone of `repository_state` and swapped in only when every staged row reverts (`.all(...)`). If any row fails, the clone is discarded, so a demotion and promotion from one transition can no longer split. `revert_staged_row` checks only the field groups the staging changed (role, branch, or lift), so an unrelated lifecycle change no longer blocks a role-only revert. Reverse order handles merged memos. The live session branch is reverted only for rows whose branch group changed. A kept transition keeps its adopted rows and sets `persistence_dirty`, and its departure from the review's sketch is reasoned in 24-REVIEW-FIX.md. The core `revert_reverified_lifecycle` returns false without writing on a mismatch. `default_row_restore_failed_write_keeps_a_swap_whole_when_the_promoted_row_changed` and `..._reverts_a_swap_past_an_untouched_change` assert `validate_for_save() == Ok`. By reading the old per-row code, the first test would have produced `DuplicateRole`. **Correct.**
- **IN-01, e07b668** (`bauded/web/removal.js`). One `withBranch` mapping serves both "rows dropped" and "default checkout removed". Lines stay raw and `renderConfirmation` escapes every line through `escapeHtml`. `confirmation_view_escapes_the_removed_default_branch` proves a hostile branch renders inert and an unresolvable row reads `checkout 99`. `sw.js` is at `baude-v11` and `web.rs` asserts that `baude-v10` is gone. **Correct.**

### Requirements Coverage

| Requirement | Source Plans | Description | Status | Evidence |
|-------------|--------------|-------------|--------|----------|
| PIN-01 | 24-01, 04, 05, 06, 08 | main checkout on default stays the default row | ✓ SATISFIED | SC1 |
| PIN-02 | 24-01, 03, 04, 05, 06, 08 | switched main keeps its row, default moves to a reused or created worktree | ✓ SATISFIED | SC2 (created on Enter per CONTEXT) |
| PIN-03 | 24-02, 04, 06, 07, 08 | baude-made default switched away becomes removable with a notice | ✓ SATISFIED | SC3 |
| PIN-04 | 24-01, 02, 03, 04, 05, 06, 07, 08 | never switch, reset or delete, held reason shown | ✓ SATISFIED | SC4 |
| PIN-05 | all | same default on TUI, /rows and PWA via baude-core | ✓ SATISFIED (automated). The live check is a human item | SC5 |

No orphaned requirements. REQUIREMENTS.md maps only PIN-01 to PIN-05 to Phase 24, and every plan declares a subset of them.

### Prohibitions (judgment-tier, non-authoritative verdicts, flagged for human review)

The plan prohibitions carry no `verification:` tier, so each verdict below is an LLM judgment, not an authoritative pass.

| Prohibition (grouped) | Verdict | Evidence |
|-----------------------|---------|----------|
| No transition runs a mutating Git command (24-01, 24-02, 24-04) | upheld | `invariant_no_transition_moves_any_branch_or_head`. No Git command in default_row production code |
| Adoption/demotion never sets `managed_by_baude` true on a user worktree | upheld | adoption hardcodes `false` (`default_row.rs:887`). `demote_user_owned_default_worktree_gives_no_notice`, `default_row_user_worktree_switched_away_publishes_no_event` (paths_kept) |
| A removed worktree is never re-adopted. Another client's removal is honored | upheld | `holder_suppressed_worktree_on_default_is_held_not_readopted`, `holder_other_client_suppression_keeps_a_local_row_from_the_default` |
| A transition never lifts a protection | upheld | `demote_keeps_protection_until_a_verified_reconcile`, `demote_never_lifts_identity_on_inventory_alone` |
| Locked, prunable or missing holders are never used or described as usable | upheld | `holder_locked_*`, `holder_prunable_*`, `holder_missing_*` |
| No transition from a main folder of another repository | upheld | `holder_gather_refuses_a_main_folder_from_another_repository`, TUI and daemon equivalents |
| No notice on a main switch, no notice for a switch the worktree did not make | upheld | `demote_main_switch_gives_no_notice`, `demote_default_change_without_a_switch_gives_no_notice`, `default_row_main_switch_shows_no_message` |
| open_default never forces and never switches main. Fingerprint runs no Git. No HEAD picks the remote. No add is left uncompensated | upheld | `open_default_*` tests, `head_fingerprint` is stat-only (`default_row.rs:1129`), `default_branch_survives_main_switch_to_a_tracking_branch` |
| Admission, launch admission and refresh repair never create a worktree | upheld | `default_row_admission_*_creates_no_worktree`, `default_row_refresh_repair_creates_no_worktree` |
| Parent Enter never opens Main in place of the default. D on not-created removes nothing. No add while persistence is blocked or dirty | upheld | `pending_default_parent_enter_never_opens_the_main_row`, `pending_default_d_is_refused`, `pending_default_enter_is_refused_while_persistence_is_dirty` |
| `Manager::rows` runs no Git and saves nothing. No stderr in bodies. Daemon never creates a default on its own | upheld | no `open_default_worktree` or `ensure_default_worktree` call in bauded. `default_row_rows_held_reason_is_public`, `..._unresolved_reason_is_public` |
| PWA offers no create or remove on a not-created line. No unescaped daemon string | upheld | `default_row_strings_are_escaped`, `confirmation_view_escapes_the_removed_default_branch` |
| README announces no release | upheld | no `v3.0.0` or `BREAKING` text in README.md |

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (phase diffs) | none | `TBD`, `FIXME`, `XXX`, `todo!`, `unimplemented!` | none found | the debt-marker gate is clean |
| (phase diffs) | none | `#[ignore]`, `.skip`, `.todo` added | none found | no disabled requirement tests |
| `baude/src/app.rs` | `finish_restore_phase_a` | iteration 2 IN-02 still open: when restore's write fails *after* replacement, the all-stop arm still calls `revert_deferred_defaults`, so memory reverts while the file holds the staged transition | ℹ️ Info | Latent. It needs a post-rename failure, the next save rewrites the file from memory, and the next tick re-applies the transition. Memory always validates. The reviewer chose to leave it. It does not affect any success criterion |
| `baude-core/src/removal.rs` | 199-204 | iteration 2 IN-03: a remote TUI older than eda938d drops `primary_suppressed` on re-post and can never remove a PrimaryDefault row from a newer daemon | ℹ️ Info | A version-skew limitation. It belongs in the Phase 26 release notes |
| `baude-core/src/lifecycle.rs` | 2929-2966 | iteration 2 IN-04: `reserve_unchanged_since` relies on the daemon granting under the manager lock, which is undocumented | ℹ️ Info | Correct today. Hardening only |

### Test Quality Audit

| Area | Linked Req | Fixture realism | Assertion level | Verdict |
|------|-----------|-----------------|-----------------|---------|
| core tracer, invariant | PIN-01, 02, 04 | real `git clone` with `origin/HEAD`, real `git switch` and `worktree add` | value plus Git-state equality before and after | strong |
| TUI tick and PIN-03 | PIN-02, 03 | real clone, real running runtime, saved file read back | behavioral (multi-step, frame, saved state) | strong |
| daemon GET /rows and SSE | PIN-02, 03, 05 | real admission through POST /sessions, HTTP and SSE wire | value on the wire JSON | strong |
| parity | PIN-05 | one topology, both state shapes | value (state, path, branch) | adequate. The expected side is `describe_default`, the same function each surface uses, so the tests prove one shared rule rather than independent agreement. That matches what PIN-05 asks for |
| PWA | PIN-03, 05 | served wire shape | value plus escaped HTML | strong |

Disabled tests on requirements: 0. Circular patterns: none that matter. The parity tests' shared oracle is the requirement itself.

### Decision Coverage

`check.decision-coverage-verify`: skipped, "No trackable decisions in CONTEXT.md." CONTEXT records its decisions as prose bullets. I checked the main ones by hand: creation on open, notice only for PIN-03, suppressed reads as held, D refused on not-created, stat fingerprint, detached main and detached default arms, no merge to main before Phase 25. Each is in code and tests.

### Human Verification Required

#### 1. Live three-surface check (24-08 Task 2, 6 steps)

**Test:** The six steps in `human_verification[0]` above, on one clone admitted to both the TUI and the daemon, with a paired phone.
**Expected:** After each switch, the TUI, GET /rows and the PWA name the same default row and branch. Notices appear only on the surface that made the worktree. The phone loads the baude-v11 shell.
**Why human:** No automated test drives the TUI, the daemon and a real phone together.

#### 2. README accuracy read (24-08 Task 1)

**Test:** Read README.md `### Default row` and the edited sentences against the code.
**Expected:** Every statement is accurate, with no phase numbers and no release note.
**Why human:** Documentation judgment.

#### 3. Prohibition verdicts

**Test:** Review the Prohibitions table.
**Expected:** Every prohibition is upheld.
**Why human:** These are judgment-tier verdicts, so they are not authoritative (ADR-550 D4).

### Gaps Summary

There are no gaps. Every roadmap success criterion and every PIN requirement traces to real baude-core code that both clients call, and to passing tests built on real clones with real `git switch`. The two unreviewed iteration 3 fixes, WR-01 (138f5a1) and IN-01 (e07b668), are correct in code and pinned by tests that pass. The status is human_needed only because of the planned live three-surface check, the README read and the judgment-tier prohibition verdicts. Three Info items from the iteration 2 review (IN-02 to IN-04) remain open by choice, and none of them blocks the goal. Phase 24 must not reach main before Phase 25, per CONTEXT [Release].

---

_Verified: 2026-12-03T11:47:44Z_
_Verifier: Claude (gsd-verifier)_
