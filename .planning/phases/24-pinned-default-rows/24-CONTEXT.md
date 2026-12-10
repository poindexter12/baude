# Phase 24: Pinned Default Rows - Context

**Gathered:** 2026-12-02
**Status:** Ready for planning

<domain>
## Phase Boundary

A repository's default row stays on the default branch through any `git switch` in any checkout or worktree. Today `Main` and `PrimaryDefault` rows use `BranchBinding::Follows` (baude-core/src/lifecycle.rs:506), so a switch drags the default row onto a feature branch. This phase replaces following with transitions: the switched checkout keeps its row on its real branch, and the default row is re-established on the default branch. baude never switches, resets or deletes anything in any checkout or worktree. The rule lives in shared `baude-core` lifecycle code so the TUI, the daemon `GET /rows` and the PWA agree (PIN-01 to PIN-05).

Out of scope: the one-time migration of existing drifted state and the schema bump (Phase 25), live-state validation and the v3.0.0 release (Phase 26).

</domain>

<decisions>
## Implementation Decisions

### Default worktree creation
- When the main checkout leaves the default branch and no worktree on the default branch exists, baude does NOT create one immediately. The default row shows on the default branch as not yet created, and the worktree is created only when the user opens it (Enter / activation). Until then, switching the main checkout back to the default branch makes it the default row again (PIN-01) and the not-yet-created row disappears. Reason (user's choice): Git refuses to check a branch out twice, so an eagerly created default worktree would make `git switch main` fail in the user's main checkout until they removed it with `D`.
- When a worktree on the default branch already exists (baude-made or the user's own, same workspace), it is reused as the default row immediately (PIN-02). When it is held where baude cannot use it, for example another workspace's managed worktree per #149, the default row shows that reason instead of a guessed branch (PIN-04).

### Notices
- A visible notice is shown only when a baude-made default worktree is switched to another branch (PIN-03): the row became an ordinary managed branch row on that branch, removable with `D`, and the default row was re-established. A main-checkout switch (PIN-02) shows no notice; the sidebar change is the signal. User's choice, to stay quiet when agents switch branches often.

### Research follow-ups (accepted 2026-12-02)
- When the main checkout is off the default branch, admission (including launch-directory admission on every start) opens the row for the admitted path and creates no worktree.
- The PWA only displays the not-yet-created default row in Phase 24. Creation from the PWA happens indirectly: `POST /sessions` on the default branch makes a worktree that the reuse rule then adopts.
- A suppressed (user-removed) worktree on the default branch is shown as held, with the reason, and is not re-adopted.
- `D` on a not-yet-created default row is refused.
- Switch detection for repositories with no active row runs after the first frame, through a stat check of `<common>/HEAD` and `<common>/worktrees/*/HEAD`.

### Decided autonomously
- [Placement] Q: "Where does the transition rule run?" → Selected: "In baude-core reconciliation, called by both the TUI and the daemon; the TUI-only ensure_default_worktree call at baude/src/app.rs:2920 moves behind that shared rule" — PIN-05 requires one rule; internal placement is cheap to move.
- [Detached] Q: "Does a detached HEAD in the main checkout count as off the default branch?" → Selected: "Yes: the main row follows the detached HEAD and the default row moves as for any other switch" — one match arm.
- [Detached] Q: "What happens when a baude-made default worktree is detached?" → Selected: "It becomes a managed row marked detached, removable with D, and the default row is re-established with the PIN-03 notice" — one match arm.
- [Concurrency] Q: "What if the TUI and the daemon both see the same switch?" → Selected: "The reuse rule resolves it: whichever acts second finds the existing worktree on the default branch and adopts it" — follows from PIN-02 reuse; no new locking.
- [User worktree] Q: "What happens when the user's own (not baude-made) worktree, reused as the default row, is switched away?" → Selected: "It becomes an ordinary unmanaged branch row baude does not own, and the default row is re-established" — role assignment only.
- [Release] Q: "Can Phase 24 ship on its own?" → Selected: "No: it changes how saved rows are interpreted, so it ships with Phase 25's migration and schema bump as v3.0.0; do not merge it to main under a feat or fix title before Phase 25 is ready" — release process only.

### Claude's Discretion
- How the not-yet-created default row is represented. Prefer deriving it at projection time from the repository's resolved default branch and the absence of a checkout on it, so nothing new is persisted before Phase 25's schema bump; if a persisted marker is unavoidable, the planner must say so and coordinate the schema with Phase 25.
- The notice's exact wording and where it renders (status line, sidebar badge, or both), within the existing message system, and how the daemon exposes it to the PWA.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `git::ensure_default_worktree` (baude-core/src/git.rs:2761) creates or reuses a default worktree under a `ManagedScope` (git.rs:3606) and already refuses another workspace's worktrees (#149).
- `git::reconcile_checkout` (git.rs:736) reports branch drift through `ReconciliationUnavailable::branch_drift`, consumed by `adopted_branch` and `reobserve_branch` in lifecycle.rs.
- Phase 23's resolver (`resolve_default_branch`, `DefaultBranch`) gives the authoritative default branch; offline resolution writes nothing.

### Established Patterns
- `BranchBinding` (lifecycle.rs:501) decides follow vs pin per `CheckoutRole` (`Main`, `PrimaryDefault`, `ManagedBranch`, repository.rs:284). Its doc comment records why following was chosen (SQ-5, SQ-14): this phase reverses that for the default row and must keep the activation-by-path and removal guarantees it describes.
- Pinned rows that drift become `Protected(BranchChanged)` refusals; `lifts_on_reconcile` lifts drift causes after a fresh reconcile.
- The TUI reconciles the default checkout in `App::reconcile_primary` (baude/src/app.rs:3612); the daemon reconciles in bauded/src/manager.rs:4285 and projects rows in `Manager::rows` (manager.rs:2112).

### Integration Points
- baude-core lifecycle: the binding rule and a new transition step.
- baude TUI: `reconcile_primary`, the default-worktree creation at app.rs:2920 (becomes on-open), sidebar rendering of a not-yet-created row, and the notice.
- bauded: reconcile loop and `GET /rows`, so the PWA renders the same default row.

</code_context>

<specifics>
## Specific Ideas

- The 2026-11-29 live-state audit found 8 drifted default rows (for example maxwells-wallet on claude/deps-sweep-in-range, ai-scorecard on gsd/v2.3-milestone-close, 2 of them baude-made worktrees). They are the motivating cases; Phase 25 migrates them.
- Test fixtures must use real cloned repositories with a pushed default branch and real `git switch` in both the main checkout and a linked worktree, per the repo's fixture-realism rule.

</specifics>

<deferred>
## Deferred Ideas

- Migration of existing drifted state and the schema version bump: Phase 25.
- Collapsing an unused baude-made default worktree when the main checkout could return to the default branch: not requested; revisit after v3.0.0.

</deferred>
