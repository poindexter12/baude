---
phase: 24
reviewers: [codex]
reviewed_at: 2026-12-02T22:12:04Z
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
