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
