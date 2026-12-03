---
phase: 24
reviewers: [codex]
reviewed_at: 2026-12-02T22:42:29Z
plans_reviewed: [24-01-PLAN.md, 24-02-PLAN.md, 24-03-PLAN.md, 24-04-PLAN.md, 24-05-PLAN.md, 24-06-PLAN.md, 24-07-PLAN.md, 24-08-PLAN.md]
models:
  codex: "gpt-6.2-sol (reasoning=high)"
model_sources:
  codex: "banner"
---

# Cross-AI Plan Review — Phase 24

<!-- gsd:plan-revision-conflicts:begin -->
## Plan-Revision Conflicts
<!-- gsd:plan-revision-conflicts:end -->

## Codex Review

## 24-01

**Summary.** A shared default slot and a clone-validated transition are the right foundation. The holder rule still needs to distinguish where Git records the branch from whether baude can use that checkout.

**Strengths**

- Clone-and-validate fits the existing state model. Validation rejects a second `Main` or `PrimaryDefault` and checks that lifecycle and runtime records agree. Applying the whole transition before validation preserves checkout and runtime identity without exposing a half-applied role swap. `baude-core/src/repository.rs:678`, `baude-core/src/repository.rs:754`, `baude-core/src/repository.rs:1019`

**Concerns**

- **HIGH — The holder lookup can promote a checkout that reopen will refuse.** The proposed helper copies the existing branch-match checks, which do not reject locked or prunable records. The TUI inventory sweep skips both, and `reconcile_checkout` rejects both before looking at branch drift. A locked worktree can therefore become the authoritative default in the shared projection without a reason, while reopen refuses it. `baude-core/src/git.rs:2767`, `baude-core/src/git.rs:764`, `baude/src/app.rs:3074`
- **MEDIUM — The missing-row fallback can advertise a stale branch as the default.** Case G keeps the old checkout when the resolved branch is vacant. Task 3 then takes its displayed branch from the old row's `observed_branch`. If the default changed from `main` to `release` and the old worktree disappeared, the plan can still label `main` as the default. `24-01-PLAN.md:233`, `24-01-PLAN.md:270`, `bauded/src/manager.rs:2141`

**Suggestions**

- Give the shared holder classifier an explicit unavailable outcome for locked, prunable, and missing checkouts. Keep the retained row and its recovery state, but project the resolved default branch and a reason separately. Test a locked holder with no saved row and a missing former default after the remote default changes.

**Risk Assessment — HIGH.** An ambiguous holder contract would carry the same wrong answer to all three surfaces.

## 24-02

**Summary.** Separating `Main` following from `PrimaryDefault` transitions preserves the right behavior for each role. The plan should tighten the evidence required to lift protection and distinguish a worktree switch from a remote default change.

**Strengths**

- Preserving ownership during demotion matches actual removal behavior. `D` deletes managed non-main worktrees and keeps unmanaged directories. Preventing reconciliation from writing ordinary protection beside an owned runtime also addresses a real validation conflict. `baude-core/src/removal.rs:1228`, `baude-core/src/lifecycle.rs:612`, `baude-core/src/repository.rs:754`

**Concerns**

- **HIGH — The transition weakens the evidence needed to lift `IdentityChanged`.** Existing lifecycle code lifts it only after verifying the common directory, selected path, and lock state. The planned transition lifts it on re-observation from an inventory record. Inventory canonicalizes paths when it can, but does not establish that a listed checkout still points back to the saved repository. `baude-core/src/lifecycle.rs:536`, `baude-core/src/git.rs:344`, `baude-core/src/git.rs:741`
- **MEDIUM — The notice can claim a switch that did not happen.** Task 1 emits when the linked checkout's current branch differs from the newly resolved default. A refresh from `main` to `release` meets that condition even when the checkout never moved. Its wording also says the default is “back” without distinguishing a usable checkout from a held or not-created slot. `24-02-PLAN.md:128`, `baude-core/src/git.rs:1490`, `bauded/src/api.rs:496`
- **MEDIUM — The inverted main test cannot prove the planned transition on its existing fixture.** `drift_repo` creates a repository and linked worktree but configures no remote. The offline resolver cannot resolve a default there, so the shared rule should return `Unresolved` instead of performing the expected role change. `baude-core/src/lifecycle.rs:3930`, `baude-core/src/git.rs:1521`, `24-02-PLAN.md:196`

**Suggestions**

- Reuse the verified reconciliation contract before lifting identity or lock-related protection. Compare the checkout's previous and current HEAD facts before emitting a switch notice, and make the wording match the resulting default state. Move the inverted test to a real clone or supply explicit verified default facts.

**Risk Assessment — HIGH.** The demotion changes what users can remove, so the evidence that makes the row available matters.

## 24-03

**Summary.** Explicit-open creation and a process-free polling hint are useful. The plan needs a stable remote selection rule, a broader invalidation contract, and cleanup at the actual Git write boundary.

**Strengths**

- The existing creation helper already attempts a non-forced add. Rediscovering after a failed add is a sensible way to adopt the winning checkout without relying on Git-version-specific error text. The Linux gate is appropriate for the new filesystem observation code. `baude-core/src/git.rs:2812`, `baude-core/src/git.rs:2837`, `scripts/gate.sh:30`

**Concerns**

- **HIGH — A checkout switch can still change which remote defines the default.** Attached resolution puts the current branch's upstream remote before `origin`, then takes the first verified answer. The proposed detached path chooses `origin` only. A switch to a branch tracking a fork, or detaching from a checkout that uses a non-`origin` authority, can move the default without any remote changing its HEAD. The proposed `origin`-to-`origin` test cannot detect this. `baude-core/src/git.rs:1466`, `baude-core/src/git.rs:1490`, `baude-core/src/git.rs:1513`
- **HIGH — Cleanup starts too late.** `ensure_default_worktree` performs discovery, canonicalization, and verification after a successful add, but before returning `CreatedManaged`. Compensating only after that outcome misses errors inside the helper and can leave a worktree the next attempt adopts as unmanaged. Branch activation already has a post-add compensation pattern that covers this interval. `baude-core/src/git.rs:2837`, `baude-core/src/git.rs:2847`, `baude-core/src/git.rs:3422`
- **MEDIUM — The fingerprint misses inputs the default rule reads.** A tracking ref can appear or disappear while the remote HEAD file stays unchanged. Suppression is also stored separately from Git. HEAD-only polling can therefore leave an unresolved or held result cached after the underlying reason changes. `baude-core/src/git.rs:1575`, `baude-core/src/git.rs:1786`, `baude-core/src/suppression.rs:80`

**Suggestions**

- Define repository-level remote authority and test two remotes with different defaults, including detach. Treat the fingerprint as a polling hint and specify invalidation or bounded rechecks for suppression, tracking refs, and health changes. Put compensation at the successful-add boundary and inject a failure inside the helper, not only after it returns.

**Risk Assessment — HIGH.** The plan can pin a row to the wrong remote's branch or leave a worktree behind after a failed open.

## 24-04

**Summary.** The plan targets the right TUI entry points and correctly synchronizes live branch metadata. As written, it can update internal state without repainting, saving, or reaching later repositories.

**Strengths**

- Syncing the live session branch before saving is necessary. `save_durable_status` rebuilds the retained session from the live session, so changing only the durable row would let the old branch overwrite the new one on save. Deferring idle-repository work is also consistent with the first-frame design. `baude/src/app.rs:2279`, `baude/src/app.rs:2291`, `baude/src/main.rs:808`

**Concerns**

- **HIGH — A silent switch may never redraw.** The proposed apply path updates state and cache but does not explicitly set `dirty` when the projection changes. The terminal only draws when `dirty` is set, and the notice path marks it only for switches that produce a notice. The tracer reads `hierarchy_rows()` directly, so it can pass without proving the screen changed. `24-04-PLAN.md:127`, `24-04-PLAN.md:131`, `baude/src/main.rs:808`, `baude/src/app.rs:5430`
- **HIGH — Role changes are not a reliable save predicate.** A re-observation or protection lift can change durable state without changing a role. The admission sweep can also append rows before the transition helper captures its rollback baseline. Skipping on empty `changes` and no adoption is not enough to decide that nothing needs saving. `24-04-PLAN.md:133`, `24-04-PLAN.md:181`, `baude/src/app.rs:3120`, `baude-core/src/lifecycle.rs:596`
- **HIGH — A busy or broken first repository can starve the rest.** The plan restarts in `first_seen_order` and stops at the first dirty candidate, while failure leaves its cache unchanged. A persistently failing first repository can consume every pass. Also, the tracer's porcelain equality is specified across the user's switch, even though that output contains the branch. `24-04-PLAN.md:127`, `24-04-PLAN.md:138`, `baude-core/src/git.rs:290`

**Suggestions**

- Use a fair cursor or bounded queue, and distinguish durable changes from projection-only changes. Test an actual second frame after a quiet switch and a later repository progressing while the first repeatedly fails. Compare Git output immediately after the user's switch and again after the tick. Explicitly hand off or release the admission reservation before `ensure_primary` calls `reserve_reopen`. `baude/src/app.rs:3469`, `baude/src/app.rs:3486`

**Risk Assessment — HIGH.** The state can be correct in a unit test while the terminal or saved file remains stale.

## 24-05

**Summary.** A selectable projection-only row is a good fit. The new Enter path now performs a Git write, so it needs its own authorization and commit behavior rather than inheriting ordinary reopen behavior.

**Strengths**

- A pending row without a checkout key avoids inventing a removal target. Explicitly refusing `D` is necessary because the current dispatcher routes every local kind to project removal before checking normal removal capabilities. `baude/src/app.rs:366`, `baude/src/hierarchy.rs:213`

**Concerns**

- **HIGH — Enter can create a worktree while persistence is blocked or dirty.** The existing key gate blocks branch creation and refresh, but not `SidebarAction::Open`. The planned path does the Git add before trying to save, depending on compensation after a failure. Existing branch activation checks persistence before making topology changes. `baude/src/app.rs:6440`, `baude/src/app.rs:3298`, `24-05-PLAN.md:127`
- **MEDIUM — The proposed navigation test conflicts with the existing selection rule.** A repository parent is not selectable while it has an available concrete checkout. The test expecting `j` and `k` to traverse parent, pending row, and available checkouts needs either a deliberate navigation change or a different expected order. `baude/src/hierarchy.rs:211`, `24-05-PLAN.md:167`

**Suggestions**

- Gate pending creation before Git on blocked or dirty persistence and pending lifecycle ownership. Specify both sides of the save replacement boundary, including whether to launch, how to retain ownership after failed compensation, and when to publish the new cache entry. Test both Enter routes and the real selection path.

**Risk Assessment — HIGH.** The ordinary Open action would bypass safeguards already used for worktree creation.

## 24-06

**Summary.** The additive API and unlocked polling design fit the daemon. The plan does not yet make unlocked facts safe to commit after concurrent requests.

**Strengths**

- Keeping `/rows` a pure projection and publishing notices through the existing named SSE stream preserves useful boundaries. The route already serves manager-owned state under a short lock, and the event stream releases its lock before awaiting messages. `bauded/src/api.rs:537`, `bauded/src/manager.rs:2110`, `bauded/src/api.rs:1056`

**Concerns**

- **HIGH — A reservation acquired after discovery cannot rule out stale facts.** A child removal can finish after poll discovery but before apply, leaving the same parent key and common dir. The poll can then acquire the released reservation and re-adopt a just-removed unmanaged checkout from its old inventory and suppression snapshot. Checking that the parent still exists does not prevent this. `24-06-PLAN.md:141`, `bauded/src/manager.rs:1541`, `bauded/src/manager.rs:1647`, `baude-core/src/removal.rs:928`
- **HIGH — Admission placement must cover both early-return paths.** Worktree admission returns from `admit` before the plain path runs. The plain path can already hold the reservation, and `create` lifts suppression only after `admit` returns. A transition inserted at a plain save site can miss the phone's creation route, re-reserve and get `Busy`, or cache facts from before the suppression lift. The POST response also uses the `SessionInfo` returned by `create`, so updating only later GET responses does not sync that response. `bauded/src/manager.rs:2386`, `bauded/src/manager.rs:2454`, `bauded/src/manager.rs:2545`, `bauded/src/api.rs:561`
- **MEDIUM — The tracer depends on a later task.** Task 1 expects the checkout to be `primary_default` immediately after POST, before calling the poll pass. Task 2 owns the admission transition that would make that assertion pass. `24-06-PLAN.md:136`, `24-06-PLAN.md:189`

**Suggestions**

- Hold the repository reservation across collection and apply while releasing the manager lock for Git, or discard facts if a mutation generation changed. Add a paused-poll test that completes a child removal before apply. Specify the common post-admission hook, cache invalidation order, and response construction, then move the first POST assertion into the task that wires admission.

**Risk Assessment — HIGH.** The current race can reverse a committed user removal. The proposed busy test only covers a reservation that is still held.

## 24-07

**Summary.** The rendering and escaping strategy is sound. The implementation needs to honor the default slot when durable roles disagree with it, and the event handler needs to account for an already-running fetch.

**Strengths**

- Existing HTML helpers escape dynamic row content, and the injected toast uses `textContent`. The remote Rust client can ignore the additive object because its repository struct does not deny unknown fields. These are good seams to reuse. `bauded/web/removal-controller.js:473`, `bauded/web/app.js:94`, `baude/src/remote.rs:173`

**Concerns**

- **HIGH — The role fallback can produce two default labels.** The proposed `roleLabel("primary_default")` still emits `default` even when an authoritative `unresolved` object asks for a pending line. The core plan explicitly retains old roles on resolution failure, so this is a valid payload, not just malformed data. The existing render loop labels every checkout independently. `24-01-PLAN.md:232`, `24-07-PLAN.md:113`, `bauded/web/removal-controller.js:558`
- **MEDIUM — The event-triggered reload can reuse a stale request.** `loadRows` returns the existing in-flight promise. If that GET was taken before the move, the user can receive the toast and then see the old rows until the next visible-page poll. The proposed event test has no in-flight request. `bauded/web/removal-controller.js:135`, `bauded/web/app.js:931`

**Suggestions**

- When the `default` object is present, use it as the sole label authority. Test `unresolved` alongside a retained `primary_default` checkout. Add a deferred-fetch event test and queue a fresh read after any request that predates the event.

**Risk Assessment — MEDIUM.** The changes are presentation-only, but both gaps undermine the parity this plan is meant to deliver.

## 24-08

**Summary.** Both platform gates and a real terminal-and-phone check are worth keeping. The proposed verification does not yet prove parity, and one smoke-test step contradicts the planned ownership behavior.

**Strengths**

- The gate actually runs the web suites and Rust checks, then runs nextest under isolated roots with leftover checks. Keeping the Linux run is warranted for filesystem behavior. The README also has concrete stale statements that need correction. `scripts/gate.sh:79`, `scripts/gate.sh:168`, `README.md:392`, `README.md:435`

**Concerns**

- **HIGH — The phone-toast step switches a worktree the daemon does not own.** The check creates the worktree in the TUI and then expects a daemon event. Plan 24-06 explicitly adopts a TUI-made worktree as unmanaged in daemon state and emits no notice on unmanaged demotion. The TUI and daemon also load separate state files. The smoke test can fail even when both implementations do exactly what their plans say. `24-08-PLAN.md:149`, `24-06-PLAN.md:74`, `24-06-PLAN.md:220`, `baude/src/app.rs:1734`, `bauded/src/manager.rs:42`
- **MEDIUM — One nextest invocation is not a cross-surface comparison.** It runs separate tests, each with its own fixtures, and does not drive PWA rendering. The gate runs the web tests separately, which still does not compare what the three surfaces show for the same switch. `24-08-PLAN.md:134`, `scripts/gate.sh:79`, `scripts/gate.sh:171`
- **LOW — Several README claims remain out of date under the listed edits.** The PWA section says `primary_default` is tagged `main`. The removal section also says opening another worktree starts no session, which needs to be reconciled with the admitted-path rule. `README.md:620`, `README.md:1165`, `24-04-PLAN.md:181`

**Suggestions**

- Use one Git topology admitted to both clients and compare the default's state, branch, and path after each switch. Run separate notice checks for a TUI-owned worktree and a daemon-owned worktree created through `POST /sessions`. Either make the shared-fixture comparison automated or record it explicitly as human verification, not as a property proved by the nextest filter.

**Risk Assessment — HIGH for phase sign-off.** The strongest parity claim is unproved, and the current manual sequence expects an event the design suppresses.

**Overall recommendation.** Revise before execution. Keep the shared default slot, deferred creation, and wave structure. Resolve remote authority, holder usability, and stale-fact handling in the core and daemon plans first, then make the UI and end-to-end tests exercise those contracts. Replace source-grep acceptance checks with behavior assertions where they purport to prove safety or correctness, as the repository's test guidance already requires. `CLAUDE.md:27`

Reviewed all eight plans against source at `f015bde`. The existing web suite passed all 77 tests. I did not run the Rust or Linux gates or claim verification of the proposed implementation.

---

## Consensus Summary

Single reviewer (Codex, source-grounded with `file:line` citations against `f015bde`; web suite run, 77/77 passing). No cross-reviewer consensus is possible; every finding below is single-reviewer. Codex reviewed all 8 plans and recommends revising before execution: keep the shared default slot, deferred creation and wave structure, but settle remote authority, holder usability, and stale-fact handling in the core and daemon plans (24-01, 24-02, 24-03, 24-06) before the UI and end-to-end plans build on them.

Counts: 12 HIGH, 8 MEDIUM, 1 LOW.

### Agreed Strengths
- (single reviewer) Clone-and-validate transition over the existing state model (24-01).
- (single reviewer) Ownership preserved through demotion; projection-only pending row with no checkout key (24-02, 24-05).
- (single reviewer) `/rows` stays a pure projection; notices ride the existing named SSE stream; HTML escaping reuses existing helpers (24-06, 24-07).

### Agreed Concerns
Not applicable with one reviewer. Highest-priority single-reviewer themes:
- Holder and identity evidence: locked/prunable holders can be promoted (24-01); `IdentityChanged` lifted on weaker evidence than lifecycle requires (24-02).
- Remote authority: detached path picks `origin` only while attached resolution prefers the upstream remote (24-03).
- Write-boundary safety: compensation starts after the helper returns (24-03); Enter on a pending row runs `git worktree add` without the persistence gate (24-05); daemon poll applies unlocked facts after a concurrent removal (24-06).
- TUI liveness: no `dirty` on silent switch, role-change-only save predicate, first-repo starvation (24-04).
- Verification: PWA can show two default labels on `unresolved` (24-07); phone-toast smoke step expects a notice the design suppresses (24-08).

### Divergent Views
None (single reviewer).

---

## Review Response (cycle 1)

Every concern was checked against the source at `f27dd90` before a disposition was given. All 21 hold and are addressed in the plans; none is rejected. Each plan carries a `## Review Dispositions Ledger` with its rows. Concern 6 reinterprets a ratified Phase 23 decision and is flagged for the user below the table.

| # | Plan | Severity | Concern | Verified against | Disposition |
|---|------|----------|---------|------------------|-------------|
| 1 | 24-01 | HIGH | Holder lookup can promote a locked or prunable checkout that reopen refuses | git.rs `ensure_default_worktree` reuse checks ignore `locked` and `prunable`; `reconcile_checkout` refuses both; the TUI sweep skips both | Addressed in 24-01 Task 1, `DefaultHolder::Unusable` and `EnsureDefaultWorktreeError::HolderUnavailable`, and Task 2, Held with `HeldReason::Unusable`, a retained PrimaryDefault keeps its recovery state, locked and prunable tests |
| 2 | 24-01 | MEDIUM | Missing-row fallback can advertise a stale branch after the default changes | 24-01 Case G kept the row on any Vacant holder; the description took the row's observed_branch | Addressed in 24-01 Task 2: Case G keeps the row only while its recorded branch is the resolved default; `holder_missing_former_default_after_the_remote_default_changes` |
| 3 | 24-02 | HIGH | Transition lifts IdentityChanged on weaker evidence than lifecycle requires | lifecycle.rs `lifts_on_reconcile` is called only after a verified reconcile; inventory canonicalizes paths but proves no identity | Addressed in 24-01 Task 1, no lifecycle write in any transition, and 24-02 Tasks 1 and 2: `demote_keeps_protection_until_a_verified_reconcile`, `demote_never_lifts_identity_on_inventory_alone` |
| 4 | 24-02 | MEDIUM | Notice can claim a switch that did not happen; wording says back | 24-02 emitted on any record off the resolved default | Addressed in 24-02 Task 1: a notice needs the worktree's own HEAD to differ from its recorded branch, and the closing clause follows the resulting DefaultState; `demote_default_change_without_a_switch_gives_no_notice` |
| 5 | 24-02 | MEDIUM | Inverted main test cannot resolve a default on drift_repo | lifecycle.rs `drift_repo` runs `git init` with no remote | Addressed in 24-02 Task 3: both inverted tests move to a real clone and assert resolution first |
| 6 | 24-03 | HIGH | A checkout switch can change which remote defines the default | git.rs `resolve_with` puts the main HEAD's upstream remote before origin; Phase 23 test `main_upstream_remote_wins_and_slash_branch_is_preserved` encodes it from the non-default `topic` branch | Addressed in 24-03 Task 1: `authority_remotes` reads no HEAD, keeping Phase 23's order with the main branch read as the default local branch; two-remote, fork and detach tests; the Phase 23 test inverted under a new name. Rated costly, see the note below |
| 7 | 24-03 | HIGH | Cleanup starts after ensure_default_worktree returns | git.rs: discovery, canonicalize and verification run after a successful add and return errors with the worktree left behind | Addressed in 24-03 Task 3: compensation at the add boundary inside `ensure_default_worktree`, `Uncompensated` variant, post-add hook tests that inject failures inside the helper |
| 8 | 24-03 | MEDIUM | Fingerprint misses tracking refs, suppression and health inputs | `name_fallback` and `recorded_head` read tracking refs; suppression is a file under the config dir | Addressed in 24-03 Task 2, wider stat set and `DEFAULT_RECHECK_MS`, 24-04 Tasks 1 and 3 and 24-06 Tasks 1 and 2, invalidation on suppression, removal and refresh writes plus recheck tests |
| 9 | 24-04 | HIGH | A silent switch may never redraw | baude/src/main.rs draws only when `app.dirty`; `set_message` is the only setter the plan used | Addressed in 24-04 Task 1: dirty on any projected or durable change; `default_row_tick_quiet_switch_draws_a_second_frame` drives `step_with` |
| 10 | 24-04 | HIGH | Role changes are not a reliable save predicate; admission reservation versus `reserve_reopen` | `RepositoryState` derives PartialEq; `reserve_reopen` returns Busy while a Mutation guard is held and `ensure_primary` maps Busy to `Ok(None)` | Addressed in 24-04 Tasks 1 and 2: save on state difference, one pre-sweep baseline, guard dropped before the open rule; three tests |
| 11 | 24-04 | HIGH | A failing first repository starves the rest; porcelain compared across the user's switch | the plan restarted in first_seen_order and left the cache unchanged on failure | Addressed in 24-04 Tasks 1 and 3: round-robin cursor, failure memo, `default_row_failing_repository_does_not_starve_the_next`; porcelain compared after the user's switch in 24-01, 24-04, 24-05 and 24-06 |
| 12 | 24-05 | HIGH | Enter can create a worktree while persistence is blocked or dirty | the app.rs key gate omits `SidebarAction::Open`; `activate_branch_worktree` gates first | Addressed in 24-05 Tasks 1 and 3: gate before any Git on both Enter routes; both sides of the save boundary specified, with Rename and DirectorySync seam tests and a compensation-failure test |
| 13 | 24-05 | MEDIUM | Navigation test conflicts with the selection rule | hierarchy.rs `selectable_local_ids` hides a parent with an available checkout | Addressed in 24-05 Task 2: tests follow the existing rule; the parent route is exercised with the Main row unavailable |
| 14 | 24-06 | HIGH | Reservation after discovery cannot rule out stale facts | `begin_removal` reserves the repository; the plan gathered before reserving | Addressed in 24-06 Task 1, reserve before gather and hold through apply with the lock released, the Arc-backed guard outliving the lock, and Task 2, `default_row_paused_poll_blocks_a_removal_until_apply`; the TUI side in 24-04 Task 1 |
| 15 | 24-06 | HIGH | Admission placement must cover both early-return paths and the POST response | manager.rs `admit` returns from the worktree route first; `create` lifts suppression after `admit`; api.rs returns `create`'s SessionInfo | Addressed in 24-06 Task 2: one hook in `Manager::create` after the lift, response re-read; `default_row_post_response_matches_rows_after_admission` |
| 16 | 24-06 | MEDIUM | Tracer depends on a later task | the 24-06 Task 1 assertion came before Task 2's admission hook | Addressed in 24-06 Task 1: one poll pass before the first assertion; Task 2 asserts it straight after POST |
| 17 | 24-07 | HIGH | Role fallback can produce two default labels | removal-controller.js labels every checkout by role; 24-01 retained roles on Unresolved | Addressed in 24-01 Task 3, an Unresolved description names the retained checkout and is the sole label authority, and 24-07 Task 1, two one-label tests |
| 18 | 24-07 | MEDIUM | Event-triggered reload can reuse a stale in-flight request | `loadRows` returns the in-flight promise; `refetchRows` already exists for this | Addressed in 24-07 Task 2: `refetchRows`; deferred-fetch test |
| 19 | 24-08 | HIGH | Phone-toast step switches a worktree the daemon does not own | 24-06 adopts a TUI-made worktree as unmanaged; separate state files | Addressed in 24-08 Task 2: one clone admitted to both clients; separate TUI and phone notice checks, with the expected absences recorded |
| 20 | 24-08 | MEDIUM | One nextest invocation is not a cross-surface comparison | baude and bauded are binary-only crates, so no test can drive both | Addressed: one-topology comparisons in both directions, 24-05 Task 3 and 24-06 Task 2; 24-08 Task 2 narrows its claim; the live three-surface comparison is recorded human verification, as the reviewer allowed |
| 21 | 24-08 | LOW | README PWA tag and removed-default claims out of date | README "The page tags a default checkout `main`" and "starts no session" in the removal section | Addressed in 24-08 Task 1, steps 4 and 6 with two grep gates, and 24-04 Task 2, a removed default follows CONTEXT [FU-1] |

Counts: 21 addressed, 0 rejected.

**For the user, concern 6:** Phase 23 locked "Keep today's order: the main branch's upstream remote, then origin", and the code reads "the main branch" as whatever the main checkout has checked out. With the default row pinned, that lets a `git switch` to a branch tracking another remote move the default. Plan 24-03 keeps the order but reads "the main branch" as the repository's default local branch: origin's candidate branch, then that branch's upstream. Both readings agree whenever the main checkout is on its default branch. The Phase 23 test that set the upstream on a non-default branch is inverted, not deleted. If you prefer the Phase 23 behavior as it is, the alternative is to accept and document that such a switch can move the default.

---

# Cycle 2 Review (plans at 4aced23)

## Codex Review (cycle 2)

## 24-01

**Summary.** The shared transition and clone-validated apply are a sound foundation. Cycle‑1 #2 is closed for missing worktrees, but #1 is only partly closed. The revised plan prevents promotion of a new locked or prunable holder without making an already-retained holder’s reason visible.

**Strengths**

- The new holder classification matches the refusal in `reconcile_checkout`, and the Case G branch check prevents a missing former default from continuing to advertise the old branch. Clone validation is appropriate because state permits multiple rows at one path but rejects duplicate `Main` and `PrimaryDefault` roles. `baude-core/src/git.rs:736`, `baude-core/src/git.rs:764`, `baude-core/src/repository.rs:1003`, `baude-core/src/repository.rs:1019`

**Concerns**

- **HIGH · REPEAT #1, with a related #2 edge.** A retained locked or prunable `PrimaryDefault` becomes `Checkout(key)` without a verified health check or a reason. The daemon projects no checkout health, and the planned description takes its branch from the saved row. If that locked worktree now holds `release` but its row still records `main`, the API can label `main` as default. The missing-worktree regression test does not cover this arm. `baude-core/src/git.rs:764`, `bauded/src/manager.rs:2141`
- **MEDIUM · NEW.** Suppression blocks only adoption. If the daemon suppresses a holder that the TUI already has a row for, the next TUI recheck can still promote or retain it as default. The planned TUI test removes its own row before writing the other client’s suppression entry, bypassing the separate-state case. Suppression is keyed by checkout path, not by whether either client still has a row. `baude-core/src/suppression.rs:84`, `baude/src/app.rs:1734`, `bauded/src/manager.rs:42`

**Suggestions**

- Separate “retained checkout” from “usable default.” Keep the checkout key and lifecycle for recovery, but project the resolved branch and refusal reason. Test a locked retained row whose saved branch is stale, and test another client suppressing a holder without deleting the local row.

**Risk assessment.** **HIGH.** The core result can still tell all three clients the wrong branch or omit why the default is unavailable.

## 24-02

**Summary.** The revisions close #3 at the core transition boundary, #4 for a remote-default change without a checkout switch, and #5 for the inverted fixtures. The remaining gap is between the protection contract and the automatic callers.

**Strengths**

- Keeping lifecycle writes out of the transition preserves the evidence needed to lift protection. Inventory canonicalizes paths, while `reconcile_checkout` separately verifies the common directory, selected path and lock status. The real-clone replacement for `drift_repo` is also necessary because that fixture configures no remote. `baude-core/src/git.rs:331`, `baude-core/src/git.rs:736`, `baude-core/src/lifecycle.rs:549`, `baude-core/src/lifecycle.rs:3930`
- The notice predicate compares the worktree’s observed branch with its saved branch, so changing only the remote default does not imply that someone switched the worktree. This depends on `Transitions` preventing the existing follow path from overwriting the old observation first. `baude-core/src/lifecycle.rs:506`, `baude-core/src/lifecycle.rs:596`

**Concerns**

- **HIGH · NEW.** The plan demonstrates protection recovery by manually calling verified reconciliation after the transition, but neither automatic poll path specifies that second step for the affected rows. A demoted row can remain protected after the tick that says it became an ordinary worktree. Task 3 also says the main row’s protection is lifted by `apply_default_transition` before the fresh reconcile, contradicting the #3 fix. `baude-core/src/lifecycle.rs:606`, `baude/src/hierarchy.rs:521`, `baude/src/app.rs:3648`

**Suggestions**

- Make the assertions sequential and explicit. Apply leaves protection untouched, then verified reconciliation can lift it. Either wire that verification for affected rows into the automatic paths or make the notice and UI promise match the row’s actual recovery state. Test through a real caller, not only the core helper.

**Risk assessment.** **MEDIUM.** The core safeguard is right, but the automatic behavior that depends on it is not fully specified.

## 24-03

**Summary.** The detached-main path and in-helper compensation are practical improvements. The proposed authority rule removes dependence on `git switch`, but makes authority depend on a ref that refresh itself can rewrite.

**Strengths**

- Cycle‑1 #7’s original hole is closed. The plan moves compensation inside the helper, covering the discovery and verification failures after Git succeeds. The existing compensation uses plain removal, and the revised tests exercise both successful cleanup and a cleanup refusal. `baude-core/src/git.rs:2837`, `baude-core/src/git.rs:2847`, `baude-core/src/git.rs:5332`
- For #8, expanding the stat inputs and treating them as a hint is justified. The resolver verifies the target behind the remote HEAD, so watching only the HEAD file cannot cover every change. `baude-core/src/git.rs:1754`, `baude-core/src/git.rs:1786`

**Concerns**

- **HIGH · REPEAT #6, partially closed.** Checkout switching no longer selects the remote, but refresh can. Suppose `origin/HEAD` initially points to `main`, local `main` tracks origin, and local `release` tracks a fork whose default is `develop`. The online refresh chooses origin and records `origin/HEAD → origin/release`. The next offline pass now uses `release` to select the fork and returns `develop`. The TUI applies the refresh result directly while the daemon polls offline, so they can disagree on unchanged topology. This is also a real change to Phase 23’s ratified precedence, not just a refactor. `.planning/phases/23-remote-authoritative-default-branch/23-CONTEXT.md:34`, `baude-core/src/git.rs:1363`, `baude-core/src/git.rs:1683`, `bauded/src/api.rs:496`
- **MEDIUM · NEW.** Task 3 handles failed compensation inside `ensure_default_worktree`, but does not specify what `open_default_worktree` returns if its own later compensation fails. Returning only the original transition error leaves the caller without a reliable path or ownership disposition. The existing helper explicitly returns errors when removal fails or the path remains. `baude-core/src/git.rs:5308`, `baude-core/src/git.rs:5314`

**Suggestions**

- Resolve the authority policy before implementation. Use a repository-level authority input that recording a new remote HEAD cannot change, or specify and test deliberate reselection. Add an online-proposal → apply → offline-resolution parity test with two remotes.
- Carry a typed uncompensated result through both cleanup layers and test the outer failure independently.

**Risk assessment.** **HIGH.** The authority rule can violate PIN‑05 after a successful refresh.

## 24-04

**Summary.** The revisions close #9 and #11 and address the main mechanisms in #10. The frame test, state-difference save and round-robin cursor are all improvements. The remaining problems are transaction ordering and the behavior of actions between polls.

**Strengths**

- Testing an actual second frame closes #9 because `step_with` calls `tick` but will draw only when `dirty` is set. Rotating past a busy or failed repository closes #11’s starvation path. Comparing porcelain after the fixture’s switch also isolates the operation under test. `baude/src/main.rs:801`, `baude/src/main.rs:808`, `baude-core/src/git.rs:331`
- Comparing the full state catches re-observations without role changes. Releasing the mutation guard before reopen addresses #10’s silent `Busy` path, and syncing the live branch matters because saving overlays metadata from the live session. `baude-core/src/lifecycle.rs:2856`, `baude/src/app.rs:2279`

**Concerns**

- **HIGH · REPEAT #10, partially closed.** Task 2 says to keep `ensure_repository_row` and then capture the baseline before the sweep. The existing helper has already allocated keys and inserted the parent by then. A save failure can leave that new parent in memory, and a no-op sweep can skip saving it. Also, restore’s `save_durable_status()` can return `Ok` without replacing the file. A cache update or notice that treats that return as a commit gets ahead of the real write. `baude/src/app.rs:2768`, `baude/src/app.rs:2724`, `baude/src/app.rs:2270`, `baude/src/app.rs:1860`
- **HIGH · NEW.** `D` can run after `git switch` but before the next tick. Confirmation recomputes deletion paths from saved state, but does not update the stale role. Removing what is now an ordinary managed worktree can therefore write `suppress_primary` and hide the replacement default. The proposed test always ticks first, so it cannot catch this. `baude/src/app.rs:4841`, `baude-core/src/removal.rs:927`
- **MEDIUM · REPEAT #8, partially closed.** One gather per one-second check cannot guarantee a 30-second recheck for every repository once more than 30 are due. Gather itself runs on the thread that draws and handles input. `baude/src/app.rs:5656`, `baude/src/main.rs:801`, `baude-core/src/git.rs:566`

**Suggestions**

- Take the baseline before any admission mutation. Specify cache, branch and notice behavior for an apply refusal, pre-replacement failure, deferred restore write and committed save.
- Add a switch-then-`D` test with no intervening tick. Reconcile before committing removal, or explicitly refuse and retry if the relevant Git facts changed. Describe 30 seconds as an eligibility threshold unless the scheduler actually guarantees it.

**Risk assessment.** **HIGH.** A failed save or a normal user action between ticks can leave the default slot inconsistent with durable state.

## 24-05

**Summary.** The derived sidebar row and pre-Git persistence gate fit the user’s decisions. Cycle‑1 #12 is closed for gating both Enter routes, but the persistence tests do not cover every outcome. The replacement fixture for #13 still cannot perform its asserted action.

**Strengths**

- The guard belongs in `open_pending_default` because the central key gate does not cover ordinary Open. Tests at Rename and DirectorySync distinguish a failed replacement from a replacement that already happened. `baude/src/app.rs:3293`, `baude/src/app.rs:6440`, `baude/src/app.rs:3030`

**Concerns**

- **MEDIUM · REPEAT #13.** Moving the main folder does make the parent selectable, but the Enter handler then gathers facts from that same missing folder. Discovery starts by canonicalizing it, so the test cannot reach `worktree add`. `baude/src/hierarchy.rs:213`, `baude-core/src/git.rs:556`
- **HIGH · REPEAT #12, partially closed.** The pre-replacement rollback is specified for `created: Some` only. An Enter that races with the main checkout returning, or that adopts another actor’s worktree, can change roles and rows with `created: None`. A failed save still needs to roll those changes back. `baude-core/src/git.rs:2767`, `baude-core/src/git.rs:2781`, `baude/src/app.rs:3030`
- **MEDIUM · NEW.** The “every variant” invariant omits `Unresolved` with a retained checkout. The proposed parent dispatch handles the reason only when `checkout` is absent. With a key, it can route to the ordinary open path, which can even focus a live runtime before checking availability. `baude/src/app.rs:6214`, `baude/src/app.rs:6221`

**Suggestions**

- Keep the Git folder intact and make the concrete row unavailable through its lifecycle fixture. Add a failed-save test after adoption without creation. Dispatch the parent action by description state before using its checkout key, and test both unresolved shapes.

**Risk assessment.** **HIGH.** Two reachable Enter paths fall outside the revised verification.

## 24-06

**Summary.** The revised poll reservation closes #14 for in-process mutations. The post-admission hook covers both POST routes and rereads the response, closing #15. Running a first poll in the tracer closes #16. The apply boundary still needs to verify which repository actually supplied the facts.

**Strengths**

- The reservation guard owns an `Arc`, so it can span unlocked Git reads while excluding the same repository’s removal. The POST hook is also placed after the worktree route’s early return and the suppression lift, which a plain-admission-only hook would miss. `baude-core/src/lifecycle.rs:2839`, `baude-core/src/lifecycle.rs:2886`, `bauded/src/manager.rs:1530`, `bauded/src/manager.rs:2386`, `bauded/src/manager.rs:2454`, `bauded/src/api.rs:561`

**Concerns**

- **HIGH · NEW.** Comparing the candidate’s common directory with the saved row rereads the same stored value. It does not prove that discovery at the main path found that repository. A different clone placed at that path could provide the branches and holders for the old row. Existing refresh code explicitly compares the discovered common directory with the saved identity. `baude-core/src/git.rs:596`, `bauded/src/api.rs:467`, `bauded/src/api.rs:491`
- **HIGH · NEW.** Task 1 says to restore state and live branches after a pre-replacement failure, then says to store the outcome in the cache. Unless the failure exits before that publication, `/rows` can expose a default key or role that was rolled back and suppress a retry for the same fingerprint. Task 3’s event rule does not protect the cache. `bauded/src/manager.rs:1342`, `bauded/src/manager.rs:2112`
- **MEDIUM · NEW.** The paused-removal test accepts Held or NotCreated after removing a still-`PrimaryDefault` checkout. This removal writes `suppress_primary`, so 24‑01’s rule predicts **Removed** for that path. The preview also lives at `POST /removals/preview`, not `POST /removals`. `baude-core/src/removal.rs:927`, `bauded/src/api.rs:54`, `bauded/src/api.rs:184`

**Suggestions**

- Match `facts.snapshot.common_dir` to the saved identity before applying in both clients. Test replacement of the main folder with a different clone.
- Publish the cache only when it describes the kept state. Add a failed-save poll test that checks both `/rows` and retry behavior. Tighten the paused-removal test to the exact endpoint and expected state.

**Risk assessment.** **HIGH.** Reservation ordering is sound, but it does not protect against filesystem replacement or publication of rolled-back state.

## 24-07

**Summary.** Cycle‑1 #17 is closed for label uniqueness and #18 is closed for event-triggered freshness. The PWA still does not render the description as the authority for the branch and refusal reason.

**Strengths**

- One label authority resolves the original role-fallback problem. `refetchRows` waits out a request that predates the event and then loads again, which the deferred-request test actually exercises. The remote TUI compatibility test is appropriate because its repository struct ignores unknown fields. `bauded/web/removal-controller.js:136`, `bauded/web/removal-controller.js:155`, `bauded/web/removal-controller.js:546`, `baude/src/remote.rs:173`

**Concerns**

- **HIGH · NEW.** For a named checkout, the plan changes only its badge. The plain row uses `checkout.branch`, and a live card uses the independently fetched `/sessions` branch. In the revised unresolved case, the description has `branch: null` and a reason, but the card can still show the old branch next to `default` and omit the reason. The new one-label tests do not check either assertion. `bauded/web/removal-controller.js:473`, `bauded/web/removal-controller.js:529`, `bauded/web/app.js:722`, `bauded/web/app.js:741`
- **MEDIUM · NEW.** Task 1 requires the unresolved-without-checkout pending line to appear, but Task 2 adds `defaultLine` and inserts it in the render loop. The current loop has no such line, so the Task 1 green gate depends on later work. `bauded/web/removal-controller.js:546`

**Suggestions**

- Pass the default description through to the named row’s renderer. Test a live card whose session branch disagrees with `/rows`, and an unresolved retained row that shows the reason without presenting its saved branch as authoritative. Move the pending renderer or its test into the same task.

**Risk assessment.** **MEDIUM.** The phone gets the right badge but can still show the wrong branch or no explanation.

## 24-08

**Summary.** The verification plan now distinguishes automated evidence from human UAT. Cycle‑1 #19’s ownership mix-up and #20’s overstated test claim are addressed. The two specific stale sentences in #21 are addressed, but other nearby statements would still contradict the release.

**Strengths**

- Separate TUI-owned and daemon-owned notice checks now use the right creation routes. The phone form already passes its branch field as `worktree`. The final gate covers the web suites and the Rust workspace, which supports the narrower automated claim without pretending to exercise a real phone and terminal together. `bauded/web/app.js:581`, `bauded/src/manager.rs:2454`, `scripts/gate.sh:74`, `scripts/gate.sh:171`

**Concerns**

- **MEDIUM · NEW.** The README still has two daemon-admission passages saying it never resolves or assigns a default checkout, and a removal passage saying opening a repository eagerly creates one. Task 1’s replacement steps and grep gates miss those passages. Its new detached copy also promises `origin` even though 24‑03 permits a sole non-origin remote or a preferred upstream. `README.md:403`, `README.md:558`, `README.md:1098`, `README.md:365`
- **LOW · NEW.** The negative toast test does not require the daemon to have adopted the TUI-created holder before the switch. No toast is expected both when the daemon correctly sees an unmanaged demotion and when it never saw the holder. SSE has no replay. `bauded/src/api.rs:1056`, `bauded/src/api.rs:1072`

**Suggestions**

- Sweep every affected README passage, including the remote-selection explanation, against the final behavior. In UAT, capture `/rows.default` naming the TUI-created path before switching it, then verify the daemon’s post-switch row and the absence of a toast. Allow for the phone’s own three-second refresh interval. `bauded/web/app.js:931`

**Risk assessment.** **MEDIUM.** The release gates are useful, but the current documentation and negative UAT could both pass while missing a real discrepancy.

## Cycle‑2 verdict

**Revise before execution.** Reviewed all eight plans against source at `4aced23`. Of the 21 cycle‑1 concerns, **15 are closed as originally framed**. **Six remain partial or open** — #1, #6, #8, #10, #12 and #13. This was a source review of the plans, not a test run of the proposed implementation.

I’d resolve the remote-authority policy first, then make the state, cache and notice publication rules explicit. Finally, make each surface consume the same branch and reason for a retained default. Those three changes address the risks most likely to survive the current test plan.

---

## Consensus Summary (cycle 2)

Single reviewer (Codex, gpt-6.2-sol, reasoning=high), source-grounded with `file:line` citations against `4aced23`. All 8 plans covered. No cross-reviewer consensus is possible; every finding is single-reviewer. Verdict: revise before execution. Codex judged 15 of the 21 cycle-1 concerns closed as framed; #1, #6, #8, #10, #12 and #13 remain partial or open.

Counts: 9 HIGH (4 repeat cycle-1 concerns as partially closed: #1, #6, #10, #12; 5 new), 8 MEDIUM, 1 LOW.

### Agreed Strengths
- (single reviewer) In-helper compensation closes the original #7 hole (24-03).
- (single reviewer) Second-frame test and round-robin cursor close #9 and #11 (24-04).
- (single reviewer) Arc-backed poll reservation and post-admission hook close #14, #15, #16 (24-06).
- (single reviewer) One label authority and `refetchRows` close #17 and #18 (24-07).

### Agreed Concerns
Not applicable with one reviewer. Highest-priority single-reviewer themes:
- Remote authority: offline resolution can be re-steered by a refreshed `origin/HEAD`, so TUI and daemon disagree on unchanged topology (24-03, repeat #6).
- State, cache and notice publication ordering: baseline taken after admission mutates state, `save_durable_status` Ok without a write, cache published after rollback, `created: None` rollback unspecified (24-04, 24-05, 24-06).
- Retained default truthfulness: a retained locked/prunable holder or unresolved default can show a stale branch and no reason on every surface (24-01, 24-07).
- Between-tick actions: `D` after a switch but before a tick can write `suppress_primary` and hide the replacement default (24-04).
- Repository identity: poll apply compares the stored common dir with itself instead of the discovered one (24-06).

### Divergent Views
None (single reviewer).

---

## Review Response (cycle 2)

Every cycle 2 concern was checked against the source at `e13b8bd` before a disposition was given. All 18 hold and are addressed in the plans; none is rejected. Each plan's `## Review Dispositions Ledger` gained a `Round 2 — 4aced23` section with its rows, new threats are T-24-45 to T-24-61, and 24-VALIDATION.md follows the changed tasks.

**Orchestrator ruling on concern C2-4, recorded.** The user's Phase 23 decision is that the remote is authoritative for the default branch. An explicit refresh that rewrites `<remote>/HEAD`, and thereby changes the default, including by changing which remote the authority order consults next, is intended behavior and is not prevented. PIN-05 requires convergence instead: the TUI and the daemon read the same recorded refs, so after a refresh both resolve the same default on their next check, and a `git switch` alone never changes which remote decides. The cycle 1 reading, the default local branch's upstream remote and then origin, is kept.

| # | Plan | Severity | Concern | Verified against | Disposition |
|---|------|----------|---------|------------------|-------------|
| C2-1 | 24-01 | HIGH | A retained locked or prunable PrimaryDefault becomes Checkout with no reason and its saved, possibly stale, branch | git.rs `reconcile_checkout` refuses locked or prunable before branch facts; 24-01 Task 2 retained it as `Checkout(key)` and Task 3 took the branch from `observed_branch` | Addressed in 24-01 Tasks 2 and 3: `DefaultRow::Held` gains `retained: Option<CheckoutKey>`; a retained Unusable row and the Case G missing row yield `Held { retained: Some }` with the resolved branch and the reason, never Checkout; describe_default and the shared render rule make the named checkout show the description's branch and reason; carried to every surface in 24-05 Task 2, 24-06 Task 2 and 24-07 Task 1 |
| C2-2 | 24-01 | MEDIUM | Suppression blocks only adoption, so the other client's removal is overridden by a row this client kept | suppression.rs: one per-workspace store under `persist::config_dir`, keyed by path, written by both clients | Addressed in 24-01 Task 2: a suppressed path is never promoted whatever row exists, a PrimaryDefault there is demoted; `holder_other_client_suppression_keeps_a_local_row_from_the_default`; 24-04 Task 3's recheck test now keeps the TUI's own row |
| C2-3 | 24-02 | HIGH | No automatic path runs the verified reconcile after a demotion; Task 3 said the transition lifts the main row's protection | app.rs `tick` reconciles nothing; reconcile runs only at reopen and refresh; 24-02 Task 3 text contradicted the no-lift rule | Addressed in 24-02 Task 3: the inverted tests now assert protection kept after the transition and lifted only by the following reconcile; new `reverify_transitioned_rows` and `record_reverified_rows`; called after every automatic transition in 24-04 Task 1 and, with the lock released, in 24-06 Task 1; tested through the real tick and poll |
| C2-4 | 24-03 | HIGH | A refresh can re-steer authority, so the TUI and daemon disagree on unchanged topology | app.rs `complete_refresh` and `admit_with` apply the online `DefaultBranch`; api.rs `run_refresh_default` records and the daemon polls offline | Addressed per the ruling above: 24-03 Task 1 states the convergence contract, every transition resolves offline over the refs as recorded, and adds `remote_authority_converges_after_a_refresh`; 24-04 Task 2 moves the TUI's post-refresh and post-add transitions onto the offline resolver; 24-06 Task 2 drops the cache after refresh; client tests in both |
| C2-5 | 24-03 | MEDIUM | open_default_worktree's own compensation failure is unspecified | git.rs `compensate_created_default_worktree` returns errors when removal fails or the path remains | Addressed in 24-03 Task 3: `OpenDefaultError::Uncompensated { path, cause }`, the inner Uncompensated mapped to it; `open_default_reports_an_uncompensated_worktree_when_its_own_cleanup_fails` |
| C2-6 | 24-04 | HIGH | Admission baseline taken after `ensure_repository_row`; a deferred restore save treated as a commit | app.rs `admit_with` takes `state_before` on its first line, before `ensure_repository_row`; `save_durable_status` returns Ok without writing while `deferring_saves` | Addressed in 24-04 Tasks 1 and 2: the existing pre-ensure `state_before` is the only baseline; one `publish_default` helper with an explicit rule; restore Phase A publications wait for `finish_restore_phase_a`'s write; three tests |
| C2-7 | 24-04 | HIGH | D between a switch and the next tick writes `suppress_primary` and hides the replacement default | app.rs `confirm_remove_project` recomputes from saved roles; removal.rs picks `suppress_primary` by stored role | Addressed in 24-04 Task 3: the transition runs under the removal's guard at confirm and returns Recheck on change, removal proceeds when facts cannot be read; applied to the daemon's `begin_removal` in 24-06 Task 2; a test in each |
| C2-8 | 24-04 | MEDIUM | One gather per check cannot guarantee a 30-second recheck | app.rs tick cadence META_POLL_MS; the TUI budget is one gather per check | Addressed in 24-03 Task 2, 24-04 Task 1 and 24-06: DEFAULT_RECHECK_MS documented as an eligibility threshold; worst case DEFAULT_RECHECK_MS plus N checks in the TUI and plus one pass in the daemon |
| C2-9 | 24-05 | MEDIUM | The parent-route test moves the main folder, so Enter's own discovery fails | git.rs `discover_repository` canonicalizes the path first | Addressed in 24-05 Task 2: the Main row is made unavailable through the lifecycle fixture with its folder and Git intact |
| C2-10 | 24-05 | HIGH | Pre-replacement rollback specified only for `created: Some` | 24-03 open_default_worktree changes roles and rows on Main or Linked holders with `created: None` | Addressed in 24-05 Tasks 1 and 3: rollback of memory, Session branches and cache for every outcome, compensation only for this Enter's own worktree; `pending_default_save_failure_after_adoption_rolls_back` with adoption and main-return cases |
| C2-11 | 24-05 | MEDIUM | The invariant omits Unresolved with a retained checkout; parent Enter can reach the runtime-focus branch | app.rs `open_local_target` focuses a live runtime before checking availability | Addressed in 24-05 Tasks 2 and 3: parent Enter dispatches by DefaultState first, `default_checkout` returns a key only for Checkout; the invariant covers both unresolved shapes and a retained Held; `pending_default_parent_enter_on_a_retained_default_shows_the_reason` |
| C2-12 | 24-06 | HIGH | Apply compares the candidate's stored common dir with the same stored value | git.rs `reconcile_checkout` checks the discovered common dir and path; api.rs refresh compares the discovered common dir | Addressed in 24-01 Task 1: `gather_default_facts(main_worktree, common_dir)` compares what discovery found with the saved repository row and returns `GatherDefaultError::IdentityChanged`; 24-04 and 24-06 gather only through it, the stored-value recheck is dropped; tests in all three plans. Residual, documented: a new clone at the very same path has the same common-directory path, the identity the rest of baude uses |
| C2-13 | 24-06 | HIGH | Cache published after a rollback | 24-06 Task 1 restored state, then stored the outcome | Addressed in 24-06 Task 1: publication only through `publish_default` after an unchanged state, a real write or a post-replacement failure; a pre-replacement failure keeps the old entry and fingerprint; no pass while persistence is blocked; `default_row_poll_save_failure_publishes_nothing`; Task 3 events follow the same rule |
| C2-14 | 24-06 | MEDIUM | Paused-removal test accepts Held or NotCreated; preview endpoint misnamed | removal.rs writes `suppress_primary` for a stored PrimaryDefault; api.rs routes `POST /removals/preview` | Addressed in 24-06 Tasks 2 and 3: the test expects exactly Removed and names `POST /removals/preview`; every preview reference corrected |
| C2-15 | 24-07 | HIGH | The named checkout keeps its own branch and shows no reason | removal-controller.js `plainLine` uses `row.branch`; app.js cards use the `/sessions` branch | Addressed in 24-07 Task 1: the description drives the named row's tag branch, plain-line branch and reason line; three tests, one with a live card whose session branch disagrees; the TUI side in 24-05 Task 2 |
| C2-16 | 24-07 | MEDIUM | Task 1's green gate depends on Task 2's `defaultLine` | removal-controller.js `renderRowsList` has no pending line today | Addressed in 24-07: the unresolved-without-checkout one-label test moved to Task 2 |
| C2-17 | 24-08 | MEDIUM | README daemon-admission passages, the eager-creation removal passage and the remote-order and detached copy are stale | README lines 367, 403, 558 and 1098 | Addressed in 24-08 Task 1: steps 1a, 2, 3, 4a and 5; gates on three literals with baselines measured at `e13b8bd` |
| C2-18 | 24-08 | LOW | The negative toast check does not prove the daemon adopted the TUI-created holder | api.rs SSE has no replay; app.js refreshes every three seconds | Addressed in 24-08 Task 2: step 3 records GET /rows naming the worktree before the switch and waits a poll plus the phone's refresh; step 5 does the same for the TUI |

Counts: 18 addressed, 0 rejected.

**For the user.** Two choices go slightly beyond the reviewer's wording and are worth a look. C2-2: a path either client removed now keeps the default off a row the other client still has, so removing the default on the phone also takes the default label off that row in the TUI until the folder is opened again. C2-12: telling a new clone at the very same path apart from the old repository needs a persisted identity, which is Phase 25 schema territory; the plans document it as a residual rather than adding a field.

---

# Cycle 3 Review (plans at f82b1bc)

Reviewed 2026-12-03T00:08:12Z by codex (`gpt-6.2-sol (reasoning=high)`, model source: banner). All 8 plans covered.

## Codex Review (cycle 3)

## 24-01

**Summary.** The shared decision and projection are a sound foundation. The revision fixes what a retained unusable checkout says, but it still needs to prove that a linked checkout is usable before advertising it as the default, and to define when suppression takes precedence.

**Strengths**

- Applying role changes together on a clone matches the actual validator. It permits multiple rows at one path within a repository, but rejects duplicate `Main` or `PrimaryDefault` roles and invalid lifecycle/runtime pairings. `baude-core/src/repository.rs:1003–1028`, `baude-core/src/repository.rs:754–773`
- C2-1’s core fix landed. Tasks 2 and 3 return `Held` with the resolved branch and reason for a retained locked, prunable, or missing default. This matches the order in which Git reconciliation checks usability and branch, and avoids treating the daemon checkout’s saved branch as authoritative. The remaining rendering conflict is in 24-07. `baude-core/src/git.rs:741–774`, `bauded/src/manager.rs:2141–2150`

**Concerns**

- **C3-01 · HIGH · NEW.** A linked holder can still be promoted or adopted as an available `Checkout` on inventory evidence alone. The inventory reads and canonicalizes paths but does not establish that the folder at a listed path still belongs to that repository. Only `reconcile_checkout` verifies the selected folder’s common directory and path. The new recheck covers already-protected rows, not an unrowed or previously healthy holder, so the plan can label a checkout usable even though reopening it will refuse. `baude-core/src/git.rs:331–350`, `baude-core/src/git.rs:736–765`
- **C3-02 · MEDIUM · REPEAT C2-2.** Suppression now wins for ordinary `Main` and `Linked` holders, including one this client already has. But the `Unusable` arm can still retain a suppressed locked row, and Case G can retain a missing row when the other client deleted it and wrote `suppress_primary`. The plan reads path suppression only for inventory entries. The retained-row client can therefore report `Held` while the removing client reports `Removed`. `.planning/phases/24-pinned-default-rows/24-01-PLAN.md:254–258`, `baude-core/src/suppression.rs:84–88`, `baude-core/src/suppression.rs:125–136`, `baude-core/src/removal.rs:928–934`

**Suggestions**

- Gather verified membership for the prospective linked holder before making it usable. Keep that I/O outside the pure planner.
- Define suppression precedence before retention. Add paired-state tests for a suppressed locked holder and an owned default removed by one client while the other still retains its row.

**Risk assessment.** **HIGH.** All surfaces can agree on an unusable holder, or disagree after a removal, because both decisions originate here.

## 24-02

**Summary.** The lifecycle split is well designed. A transition changes roles and observations, while only verified reconciliation lifts protection. The remaining issue is when the daemon commits those two steps.

**Strengths**

- C2-3’s core correction landed. The inverted tests now require protection to survive the transition and lift only after a fresh reconcile. That preserves the source’s existing recovery boundary and avoids creating an invalid protection beside a live runtime. `baude-core/src/lifecycle.rs:549–556`, `baude-core/src/lifecycle.rs:596–631`, `baude-core/src/repository.rs:754–773`
- Notice eligibility compares the worktree’s observed branch with its own prior observation, not with the newly resolved default. That distinguishes an actual switch from a default change that leaves the checkout untouched. `baude-core/src/git.rs:767–774`, `bauded/src/api.rs:490–498`

**Concerns**

- **REPEAT C2-3, counted under C3-10 in 24-06.** The recheck only selects rows named in the current transition outcome. If a caller durably demotes a linked row before saving its protection lift, the next scan need not select that row again. A later periodic pass is therefore not a substitute for committing demotion and verified recovery together. `.planning/phases/24-pinned-default-rows/24-02-PLAN.md:216`, `baude-core/src/lifecycle.rs:606–610`

**Suggestions**

- Document that the automatic caller must stage role changes, verify the affected rows, and commit once. If a caller deliberately uses separate commits, require an explicit pending-recheck record and a retry test.

**Risk assessment.** **MEDIUM.** The core primitives preserve the right safeguards, but depend on the caller’s commit ordering.

## 24-03

**Summary.** The resolver and compensation changes are well specified. The execution blocker is the placement of the full Linux gate before the plans that update tests for the new binding.

**Strengths**

- C2-4 landed under the recorded ruling. The TUI add and refresh plans now resolve the row offline after recording, and the daemon invalidates its cache and resolves offline on the next pass. The existing online paths show exactly where the answer is recorded and where it was previously consumed. An explicit refresh changing the default is intended. `baude/src/app.rs:7161–7175`, `baude/src/app.rs:7395–7405`, `bauded/src/api.rs:490–498`
- C2-5 landed. Both cleanup layers return a typed error naming the leftover path. That is necessary because compensation can fail in the removal command or in the subsequent check that the path is gone. `baude-core/src/git.rs:2837–2873`, `baude-core/src/git.rs:5314–5345`

**Concerns**

- **C3-03 · HIGH · NEW.** Task 2 requires a green full Linux gate in wave 3. That gate runs nextest for the whole workspace. At that point 24-02 has stopped `PrimaryDefault` from following drift, but 24-04 has yet to wire the transition or invert the TUI tests. For example, the existing refresh test requires the switched row to remain `PrimaryDefault` on `feature`. Wave 3 cannot satisfy that gate as written. `.planning/phases/24-pinned-default-rows/24-03-PLAN.md:200–213`, `scripts/gate.sh:168–177`, `baude/src/app.rs:15318–15359`

**Suggestions**

- Run the targeted fingerprint tests in the Linux image in wave 3. Keep the full workspace Linux gate in 24-08, after the TUI and daemon changes land.

**Risk assessment.** **HIGH for execution order.** The implementation can be correct for wave 3 and still fail its required gate.

## 24-04

**Summary.** The real-frame test, pre-admission baseline, and round-robin polling are useful improvements. Restore and confirmation still need explicit transaction rules for cases the single-row and successful-save fixtures do not cover.

**Strengths**

- The redraw tracer exercises the real render gate. `step_with` calls `tick` and draws only when `dirty` is set, so a hierarchy-only assertion would not prove that a quiet switch becomes visible. `baude/src/main.rs:801–813`
- The admission half of C2-6 landed. The baseline is the existing clone from before `ensure_repository_row`, which is the right boundary because that helper allocates keys and inserts the parent. `baude/src/app.rs:2724–2734`, `baude/src/app.rs:2768–2772`

**Concerns**

- **C3-04 · HIGH · REPEAT C2-6.** The publication rule still says to publish when a transition leaves state unchanged, even during deferred restore. With two active rows in one repository, the first reopen can queue a changed default and the second can recompute a no-op against that already-staged state, then publish it before the write. Clearing the queue on failure also does not undo staged roles that role-based fallback can read. The source loops over active rows, also admits the launch directory, and on an unisolated save failure stops gated children without restoring the old repository state. `.planning/phases/24-pinned-default-rows/24-04-PLAN.md:158–161`, `baude/src/app.rs:1767–1783`, `baude/src/app.rs:1814–1848`, `baude/src/app.rs:1860–1901`
- **C3-05 · HIGH · REPEAT C2-7.** Confirm-time reconciliation landed for both clients, but the plans do not distinguish a readable transition whose save failed before replacement from a gather refusal that allows cleanup. If confirmation falls through after that rollback, the row again looks like `PrimaryDefault` and removal can write the very `suppress_primary` entry this fix was meant to prevent. The existing preview comparison cannot detect that role difference. `.planning/phases/24-pinned-default-rows/24-04-PLAN.md:266`, `.planning/phases/24-pinned-default-rows/24-06-PLAN.md:218`, `baude/src/app.rs:4841–4854`, `bauded/src/manager.rs:1561–1571`, `baude-core/src/removal.rs:928–934`
- **C3-06 · MEDIUM · REPEAT C2-8.** The 30-second threshold is now correctly described as eligibility, but the revised “worst-case age” still treats one check as exactly `META_POLL_MS`. Busy repositories can miss turns, Git runs synchronously on the TUI loop, and the daemon sleeps after its work rather than starting each pass at a fixed interval. `baude/src/main.rs:801–813`, `baude/src/app.rs:5653–5657`, `bauded/src/main.rs:246–272`
- **C3-07 · LOW · NEW.** Task 3 requires 25 `default_row_` tests. The three behavior blocks specify 24 distinct matching tests, and the existing follow test is renamed to `admit_repository_…`, which does not match. `.planning/phases/24-pinned-default-rows/24-04-PLAN.md:271–274`, `baude/src/app.rs:13260`

**Suggestions**

- Keep a restore-local memo separate from the published cache, including for no-op outcomes. Test two active rows in one repository, a pre-replacement failure, and the existing isolated retry.
- Make confirm-time persistence failure an explicit refusal in both clients. Test a switched worktree with a one-shot save failure and assert that nothing is deleted or suppressed.
- State the scheduling estimate in completed checks or passes, conditional on the repository becoming runnable. Fix the test floor or add the missing case.

**Risk assessment.** **HIGH.** The nominal paths work on paper, but the failure paths can publish uncommitted state or suppress the wrong default.

## 24-05

**Summary.** The pending-row interaction and rollback cases are substantially clearer. The Enter path needs to carry the transition result through the save, and parent dispatch needs to be verified through the actual key handler.

**Strengths**

- C2-9 landed. Protecting the Main row makes the parent selectable without moving the folder that Enter must discover. C2-10 also landed. The save plan now restores memory and cache for adoption and main-return outcomes and compensates only a worktree this Enter created. `baude/src/hierarchy.rs:213–235`, `baude-core/src/git.rs:556–564`, `baude-core/src/git.rs:2767–2782`, `baude/src/app.rs:3030`

**Concerns**

- **C3-08 · HIGH · NEW.** `OpenedDefault` exposes only the checkout key and optional created path, but 24-05 then calls a recheck that requires `DefaultOutcome`. The plan captures live branches for rollback without saying how it updates them on success. When a running Main checkout returns to the default between the tick and Enter, the save can overwrite the newly observed retained session branch with the stale live branch. `.planning/phases/24-pinned-default-rows/24-03-PLAN.md:118–120`, `.planning/phases/24-pinned-default-rows/24-05-PLAN.md:139–140`, `baude/src/app.rs:2279–2295`
- **C3-09 · MEDIUM · REPEAT C2-11.** The state-first dispatch landed inside `open_local_target`, but an unavailable repository parent is mapped to `ActionKind::Unavailable` and can be refused by `sidebar_action` before that function runs. Also, the planned protected fixture has no live runtime, so it cannot establish the claimed runtime-focus mutation by itself. `baude/src/hierarchy.rs:94–101`, `baude/src/hierarchy.rs:575–580`, `baude/src/app.rs:404–414`, `baude/src/app.rs:6214–6231`, `baude-core/src/repository.rs:754–773`

**Suggestions**

- Return the outcome from core and use its reobservations and affected keys before saving. Add a successful main-return test with a live session and read the saved branch back from disk.
- Specify parent behavior at the key-routing boundary. Test an unavailable parent through the real Enter dispatch and test the live-runtime guard separately.

**Risk assessment.** **HIGH.** Creation and rollback are covered, but the successful reuse path can persist stale metadata and some parent actions may never reach the proposed dispatch.

## 24-06

**Summary.** Reserving before Git gathering and keeping `/rows` read-only are good choices. The daemon’s current task instructions split what should be one transition into two observable commits.

**Strengths**

- C2-12’s identity check now compares discovery with the saved paths, not one saved value with itself. This matches the existing reconciliation boundary. A new clone at the exact same path remains the documented residual of path-based durable identity. `baude-core/src/git.rs:596–608`, `baude-core/src/git.rs:746–762`, `bauded/src/api.rs:467–494`
- C2-14 landed. The paused-removal test requires exactly `Removed` for its still-primary, unsuppressed holder after removal, and uses `POST /removals/preview`. The route and the primary suppression write both match the source. `bauded/src/api.rs:54–55`, `bauded/src/api.rs:184–195`, `baude-core/src/removal.rs:928–934`

**Concerns**

- **C3-10 · HIGH · REPEAT C2-3 and C2-13.** Task 1 saves and publishes in `apply_default_facts`, unlocks for verification, then relocks and saves protection changes separately. `/rows` reads live manager state, and each save serializes the entire workspace. Readers and SSE can see a demoted row before recovery finishes. If the second save fails, the committed demotion can prevent the next pass from selecting that linked row for verification again. The first-save rollback rule landed, but its regression test uses a main switch, which cannot show whether a real PIN-03 event leaked. `.planning/phases/24-pinned-default-rows/24-06-PLAN.md:156–160`, `bauded/src/manager.rs:1342–1356`, `bauded/src/manager.rs:1413–1420`, `bauded/src/manager.rs:2110–2117`

**Suggestions**

- Stage the transition without updating the live manager. Release the lock for verification under the repository reservation, then apply the verified changes to the latest manager state under lock. Save and publish once so writes to unrelated repositories are preserved.
- Pause a poll during verification and read `/rows`. Inject a pre-replacement failure on a linked demotion that would emit an event, then assert the old rows and no event until the successful retry.

**Risk assessment.** **HIGH.** The proposed ordering can announce a completed move while the row remains protected.

## 24-07

**Summary.** The description now drives the named checkout’s default branch and reason, and the event handler is designed to fetch fresh rows. One contradictory render instruction remains.

**Strengths**

- C2-15 landed. The plan separately handles the plain row, which currently uses `row.branch`, and the live card, which uses `/sessions`. The default tag gets the description’s branch in both cases and the row gets its reason. `bauded/web/removal-controller.js:473–481`, `bauded/web/removal-controller.js:529–534`, `bauded/web/app.js:722–746`
- C2-16 landed. The pending-line-dependent test now belongs to Task 2, where `defaultLine` is implemented. The event reload also uses `refetchRows`, which waits for an older request before fetching again. `bauded/web/removal-controller.js:135–158`, `bauded/web/removal-controller.js:546–561`

**Concerns**

- **C3-11 · MEDIUM · REPEAT C2-1.** The interface still says every `held` state gets a pending line, while Task 1 labels the retained checkout and Task 2 implements the pending line. The retained-Held Task 1 test runs before that renderer exists, so it can pass even if Task 2 adds a second `default` label. The render loop is where the two paths meet. `.planning/phases/24-pinned-default-rows/24-07-PLAN.md:81`, `.planning/phases/24-pinned-default-rows/24-07-PLAN.md:120`, `.planning/phases/24-pinned-default-rows/24-07-PLAN.md:164`, `bauded/web/removal-controller.js:546–561`

**Suggestions**

- Use one predicate in the 24-05 and 24-07 interface text: pending only for NotCreated, Held, or Unresolved **with no named checkout**. In Task 2, assert exactly one default label, the resolved branch, and the reason for a retained Held payload.

**Risk assessment.** **MEDIUM.** A payload the daemon is planned to produce can still render differently on the phone and in the TUI.

## 24-08

**Summary.** The revised documentation scope and human check are credible. The plan now distinguishes automated cross-shape comparisons from live three-surface verification, and the negative toast check requires evidence of adoption.

**Strengths**

- C2-17 landed. Task 1 names both daemon-admission passages, the eager-creation passage, and the remote-order and detached copy. Those are the stale statements in the current README. `README.md:365–383`, `README.md:403–405`, `README.md:558–562`, `README.md:1098–1101`
- C2-18 landed. Step 3 requires `/rows` to name the TUI-created worktree before it is switched and records the daemon’s demotion afterward. This matters because SSE has no replay and the foreground phone refresh runs every three seconds. `bauded/src/api.rs:1052–1076`, `bauded/web/app.js:930–935`

**Concerns**

- **C3-12 · LOW · NEW.** Task 1’s shorthand says opening the repository again shows NotCreated after a deleted default. The existing paragraph makes that conditional on first removing the **repository row**, which clears child suppression. Reopening a sibling or the main checkout alone does not clear the deleted worktree’s exact-key entry. Preserve that prerequisite explicitly. `.planning/phases/24-pinned-default-rows/24-08-PLAN.md:108`, `README.md:630–637`, `baude-core/src/suppression.rs:91–120`, `baude-core/src/removal.rs:896`

**Suggestions**

- State both recovery routes plainly. Either remove the repository row and re-add it, or restore and explicitly admit the exact removed checkout path. In the live check, wait for the observed demotion before recording a negative notice result.

**Risk assessment.** **LOW for this plan.** The remaining documentation issue is narrow. The final gates and live check still depend on the implementation plans being executable.

## Cycle‑3 verdict

**Not ready to execute as written.** There are **6 HIGH, 4 MEDIUM, and 2 LOW** findings across all eight plans. The immediate blockers are holder verification, the wave-3 full gate, and the save boundaries for restore, confirmation, Enter, and daemon polling.

| Cycle-2 disposition | Cycle-3 judgment |
|---|---|
| C2-1 | **Partial.** Core, TUI, and API description changes landed. The PWA pending-line contract still conflicts for retained Held. |
| C2-2 | **Partial.** Ordinary suppressed holders are covered. Locked and missing retained rows still need explicit precedence. |
| C2-3 | **Partial.** The core recheck and TUI wiring landed. The daemon can publish before the recheck commits. |
| C2-4 | **Closed per ruling.** Both clients are directed to resolve offline over the same recorded refs. Refresh-driven default changes are intended. |
| C2-5 | **Closed.** Both compensation layers report an uncompensated path. |
| C2-6 | **Partial.** The admission baseline is correct. Deferred restore can still publish a no-op based on staged state. |
| C2-7 | **Partial.** Both confirm paths recheck on a normal save. The pre-replacement failure path is unspecified. |
| C2-8 | **Partial.** The eligibility threshold is fixed. The wall-clock worst-case wording still omits skipped turns and work duration. |
| C2-9 | **Closed.** The parent-route fixture preserves the checkout folder and Git discovery. |
| C2-10 | **Closed.** Pre-replacement rollback now covers `created: None` as well as creation. The successful live-branch update is a separate gap. |
| C2-11 | **Partial.** Both retained shapes and state-first dispatch are specified. The outer key gate and live-focus regression need coverage. |
| C2-12 | **Closed within saved-path identity.** The gather compares discovered paths with the saved paths. Same-path replacement is explicitly residual. |
| C2-13 | **Partial.** The first-save rollback is fixed in the text. Publication can still precede the second, verified save. |
| C2-14 | **Closed.** The test requires exactly `Removed` and names the correct preview endpoint. |
| C2-15 | **Closed.** The named checkout’s tag, plain branch, and reason are explicitly driven by the description. |
| C2-16 | **Closed.** The pending-line-dependent test moved with `defaultLine` to Task 2. |
| C2-17 | **Closed.** The revised edit list covers all four areas identified in cycle 2. |
| C2-18 | **Closed.** The negative toast check now proves adoption before the switch and observes the daemon’s resulting demotion. |

Reviewed `f82b1bc` against the repository source and the revised validation map. These are plan-review findings, not implementation test results.

---

## Consensus Summary (cycle 3)

Single reviewer (Codex, gpt-6.2-sol, reasoning=high), source-grounded with `file:line` citations against `f82b1bc`. All 8 plans covered. No cross-reviewer consensus is possible; every finding is single-reviewer. Verdict: not ready to execute as written. Codex judged 10 of the 18 cycle-2 dispositions closed (C2-4 closed per the recorded ruling) and 8 partial: C2-1, C2-2, C2-3, C2-6, C2-7, C2-8, C2-11, C2-13.

Counts: 6 HIGH (3 repeat cycle-2 concerns: C3-04 of C2-6, C3-05 of C2-7, C3-10 of C2-3 and C2-13; 3 new: C3-01, C3-03, C3-08), 4 MEDIUM (all repeats: C3-02 of C2-2, C3-06 of C2-8, C3-09 of C2-11, C3-11 of C2-1), 2 LOW (both new: C3-07, C3-12). The 24-02 note is a cross-reference to C3-10, not a separate finding.

### Agreed Strengths
- (single reviewer) C2-4 closed under the ruling: TUI and daemon both resolve offline over the same recorded refs after a refresh (24-03, 24-04, 24-06).
- (single reviewer) Core protection survives the transition and lifts only on a verified reconcile (24-02).
- (single reviewer) The identity gather now compares discovered paths with saved ones (24-06, C2-12).
- (single reviewer) The PWA named checkout is driven by the description (24-07, C2-15).

### Agreed Concerns
Not applicable with one reviewer. Highest-priority single-reviewer themes:
- Commit and publication boundaries are still the weak point: deferred restore can publish a no-op computed over staged state (C3-04), confirm-time save failure can fall through to `suppress_primary` (C3-05), the daemon saves and publishes a demotion before the verified protection lift commits (C3-10), and a successful Enter can persist a stale live branch (C3-08).
- Holder usability: a linked holder can be advertised as an available Checkout on inventory evidence without verifying it belongs to the repository (C3-01).
- Execution order: 24-03's full Linux gate in wave 3 cannot pass before 24-04 inverts the TUI tests (C3-03).

### Divergent Views
None (single reviewer).

---

## Review Response (cycle 3)

Final targeted revision, approved by the user; execution starts from this commit with no further review. Every cycle 3 concern was checked against the source at `3269441` before a disposition was given. All 12 hold and are addressed; none is rejected. Each plan's ledger gained a `Round 3 — f82b1bc` section, new threats are T-24-62 to T-24-72, and 24-VALIDATION.md follows the changed tasks.

**One publication rule, now stated in 24-02, 24-04, 24-05 and 24-06 alike:** nothing is published, cached or broadcast until the single final save for that transition, including the protection lift, has written. Every caller stages the transition, the verified re-check and any lift, then commits with one save. C3-04, C3-05 and C3-10 are closed against that rule.

| # | Plan | Severity | Concern | Verified against | Disposition |
|---|------|----------|---------|------------------|-------------|
| C3-01 | 24-01 | HIGH | A linked holder can be advertised as a usable Checkout on inventory evidence alone | git.rs inventory canonicalizes paths only; only `reconcile_checkout` verifies the common dir, path, lock state and branch | Addressed in 24-01 Tasks 1 and 2: `gather_default_facts` verifies the linked holder into `DefaultFacts.holder_check`, the pure planner promotes, adopts or names it only on Ok, and `HeldReason::Unverified` holds it otherwise; `holder_unverified_linked_worktree_is_held_not_promoted` |
| C3-02 | 24-01 | MEDIUM | The Unusable arm and Case G retain a row the other client suppressed | 24-01 read suppression only for inventory paths; removal.rs writes `suppress_primary` for a removed PrimaryDefault | Addressed in 24-01 Tasks 1 and 2: `suppression::paths_for` fills `suppressed` with every store path of the repository, and suppression is checked before retention; `holder_suppressed_locked_retained_row_is_not_retained`, paired-state `holder_owned_default_removed_by_one_client_reads_removed_in_both` |
| C3-03 | 24-03 | HIGH | The full Linux gate in wave 3 cannot pass before 24-04 inverts the TUI tests | gate.sh runs the whole workspace and has no filter; the Phase 23 refresh test still expects PrimaryDefault on `feature` | Addressed in 24-03 Task 2: a new `scripts/gate.sh --linux-tests <filterset>` mode runs only the fingerprint tests in the same image, and no plan before 24-04 runs `gate.sh` or `gate.sh --linux`; both stay in 24-08; 24-VALIDATION sampling now says full gates start after wave 4 |
| C3-04 | 24-04 | HIGH | Deferred restore can publish a no-op computed over staged state, and a failed restore write leaves staged roles | app.rs `save_durable_status` returns Ok while deferring; restore loops active rows; `finish_restore_phase_a` stops gated children without restoring state | Addressed in 24-04 Tasks 1 and 2: while restore defers, every outcome including a no-op goes to a restore-local memo with its staged fields; it is published after the restore write or its isolated retry succeeds, and dropped with the staged default-row fields reverted on failure; two tests |
| C3-05 | 24-04, 24-06 | HIGH | A confirm-time save failure falls through to `suppress_primary` | app.rs `confirm_remove_project` and manager.rs `begin_removal` recompute from stored roles; removal.rs picks the suppression by role | Addressed in 24-04 Task 3 and 24-06 Task 2: a readable transition whose one save failed before replacement refuses the removal, Blocked in the daemon, deleting and suppressing nothing; unreadable facts and validation refusal still proceed; one test per client |
| C3-06 | 24-03, 24-04, 24-06 | MEDIUM | The worst case still counted wall-clock checks | app.rs tick runs Git synchronously; bauded/src/main.rs sleeps after its work | Addressed: the bound is stated in completed checks or passes in which the repository is not busy, with no wall-clock promise, in all three plans |
| C3-07 | 24-04 | LOW | The 25-test floor does not match the listed tests | at `f82b1bc` the three behavior blocks list 25 distinct `default_row_` names counting the main.rs frame test, so the floor matched; the renamed `admit_repository_` test is correctly excluded | Addressed by restating the floor from the enumerated list, now 28 after this cycle's three tests, with the main.rs test counted and the renamed test excluded |
| C3-08 | 24-03, 24-05 | HIGH | The Enter path has no outcome for its re-check and live-branch update, so a successful reuse can save a stale live branch | app.rs `save_durable_status` overlays each live Session's branch onto its row | Addressed in 24-03 Task 3, `OpenedDefault.outcome`, and 24-05 Task 1: live branches from `outcome.reobserved` and the re-check on it, staged before one save; `pending_default_enter_after_the_main_checkout_returned_saves_the_live_branch` reads the branch back from disk |
| C3-09 | 24-05 | MEDIUM | An unavailable parent is refused in `sidebar_action` before the dispatch, and the protected fixture has no live runtime | hierarchy.rs maps an unavailable repository to `ActionKind::Unavailable`; app.rs refuses it before `open_local_target` | Addressed in 24-05 Task 2: the routing boundary is specified, an Unavailable parent keeps today's refusal, every parent test drives the real key handler, and a separate live-runtime guard test |
| C3-10 | 24-06 | HIGH | The daemon saves and publishes the demotion before the verified lift commits | manager.rs `rows` reads live state; each `save_checked` writes the whole workspace | Addressed in 24-06 Task 1: stage on a clone, verify with the lock released under the reservation, re-apply to the latest live state and commit with one save; Task 2 adds a verification-paused `/rows` test and moves the failed-save test to a linked demotion that would emit an event |
| C3-11 | 24-07, 24-05 | MEDIUM | The interface text gave every held state a pending line, and the retained-Held test ran before `defaultLine` existed | removal-controller.js render loop; 24-07 interfaces line | Addressed: one predicate, pending only when no checkout is named, in both 24-05 and 24-07; `default_row_held_with_a_retained_checkout_renders_exactly_one_label` runs in Task 2 after `defaultLine` |
| C3-12 | 24-08 | LOW | The recovery shorthand drops the prerequisite of removing the repository row | README lines 630-637; suppression.rs lifts only the exact admitted path | Addressed in 24-08 Task 1 step 4: both routes with their prerequisites, and a sibling or main-checkout admission lifts nothing |

Counts: 12 addressed, 0 rejected.
