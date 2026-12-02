# Phase 24: Pinned Default Rows - Research

**Researched:** 2026-12-02
**Domain:** baude-core lifecycle (checkout roles, reconciliation, default-worktree derivation), TUI sidebar projection, daemon `GET /rows` + PWA rendering
**Confidence:** HIGH for how the code works today (every claim read this session); MEDIUM for the recommended design (it is a design, built from verified facts, not yet proven by code)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Default worktree creation
- When the main checkout leaves the default branch and no worktree on the default branch exists, baude does NOT create one immediately. The default row shows on the default branch as not yet created, and the worktree is created only when the user opens it (Enter / activation). Until then, switching the main checkout back to the default branch makes it the default row again (PIN-01) and the not-yet-created row disappears. Reason (user's choice): Git refuses to check a branch out twice, so an eagerly created default worktree would make `git switch main` fail in the user's main checkout until they removed it with `D`.
- When a worktree on the default branch already exists (baude-made or the user's own, same workspace), it is reused as the default row immediately (PIN-02). When it is held where baude cannot use it, for example another workspace's managed worktree per #149, the default row shows that reason instead of a guessed branch (PIN-04).

#### Notices
- A visible notice is shown only when a baude-made default worktree is switched to another branch (PIN-03): the row became an ordinary managed branch row on that branch, removable with `D`, and the default row was re-established. A main-checkout switch (PIN-02) shows no notice; the sidebar change is the signal. User's choice, to stay quiet when agents switch branches often.

#### Decided autonomously
- [Placement] Q: "Where does the transition rule run?" → Selected: "In baude-core reconciliation, called by both the TUI and the daemon; the TUI-only ensure_default_worktree call at baude/src/app.rs:2920 moves behind that shared rule" — PIN-05 requires one rule; internal placement is cheap to move.
- [Detached] Q: "Does a detached HEAD in the main checkout count as off the default branch?" → Selected: "Yes: the main row follows the detached HEAD and the default row moves as for any other switch" — one match arm.
- [Detached] Q: "What happens when a baude-made default worktree is detached?" → Selected: "It becomes a managed row marked detached, removable with D, and the default row is re-established with the PIN-03 notice" — one match arm.
- [Concurrency] Q: "What if the TUI and the daemon both see the same switch?" → Selected: "The reuse rule resolves it: whichever acts second finds the existing worktree on the default branch and adopts it" — follows from PIN-02 reuse; no new locking.
- [User worktree] Q: "What happens when the user's own (not baude-made) worktree, reused as the default row, is switched away?" → Selected: "It becomes an ordinary unmanaged branch row baude does not own, and the default row is re-established" — role assignment only.
- [Release] Q: "Can Phase 24 ship on its own?" → Selected: "No: it changes how saved rows are interpreted, so it ships with Phase 25's migration and schema bump as v3.0.0; do not merge it to main under a feat or fix title before Phase 25 is ready" — release process only.

### Claude's Discretion
- How the not-yet-created default row is represented. Prefer deriving it at projection time from the repository's resolved default branch and the absence of a checkout on it, so nothing new is persisted before Phase 25's schema bump; if a persisted marker is unavoidable, the planner must say so and coordinate the schema with Phase 25.
- The notice's exact wording and where it renders (status line, sidebar badge, or both), within the existing message system, and how the daemon exposes it to the PWA.

### Deferred Ideas (OUT OF SCOPE)
- Migration of existing drifted state and the schema version bump: Phase 25.
- Collapsing an unused baude-made default worktree when the main checkout could return to the default branch: not requested; revisit after v3.0.0.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| PIN-01 | Main checkout on the default branch remains the repository's default row | Today that row is stored as role `PrimaryDefault` at the main-worktree path (Finding 1). The transition promotes a `Main` row back to `PrimaryDefault` when Git reports the main worktree on the default branch (decision table, case A) |
| PIN-02 | Main checkout switched off default keeps its row as main-checkout row; default moves to a worktree on default, reused or created | Role flip `PrimaryDefault` → `Main` on the same key (runtime untouched); reuse via the inventory scan `ensure_default_worktree` already does; creation deferred to open (locked) via a derived `NotCreated` default (cases B, C) |
| PIN-03 | Baude-made default worktree switched away becomes ordinary managed branch row, removable with `D`, default re-established, visible notice | Role flip `PrimaryDefault` → `ManagedBranch` keeping `managed_by_baude: true`, re-observed branch, available; notice via TUI `set_message` and a new `DaemonEvent` (Pattern 4) |
| PIN-04 | Never switches/resets/deletes; when default held where baude cannot use it, row shows why | Transition is state-only plus at most one `git worktree add` on explicit open; `ManagedScope::foreign_workspace` gives the `Held` reason (#149) |
| PIN-05 | TUI, daemon `/rows`, PWA show same default row and branch | One core function computes a `DefaultRow` per repository from one snapshot; TUI hierarchy and `Manager::rows()` both project it; `/rows` gains an additive `default` object; PWA renders it instead of folding `primary_default` into "main" |
</phase_requirements>

## Project Constraints (from CLAUDE.md)

- Run `scripts/gate.sh` before every push; it is the `check` job of `ci.yml` in order, with unpiped exit codes. Use `scripts/gate.sh --linux` (rust:1-bookworm, uid 1000, git 2.39.5) for anything touching platform code or file timing. Never judge a gate step by piping it to `tail`/`grep` and reading `$?`.
- The suite runs under cargo-nextest (CI pins 0.9.150) four at a time; doctests under `cargo test --doc`.
- release-please owns versions; `main` is protected, every change lands by PR. Never nest parentheses in a commit body, squash message or PR title (release-please silently skips it). `scripts/check-commit-message.sh` / `.githooks` catch it.
- Tests: escaped bugs come from friendly fixtures. Build fixtures in the shapes real users produce (cloned vs `git init` repos, stale runtime rows, command doubles that accept every appended argument) and assert on fixture output, never by grepping source.
- Estate/global: git stays on SSH; branch from `origin/<default>` after `git fetch`; state assumptions explicitly; never write files in plan mode.
- From CONTEXT (release): Phase 24 must not merge to `main` under a `feat`/`fix` title before Phase 25 is ready (it ships with Phase 25 as v3.0.0). The current branch is `gsd/v3.0-pinned-default-rows` (milestone branch) [VERIFIED: gitStatus at session start].
- STATE carry-over: `admit_repository_follows_a_git_switch_in_the_unmanaged_primary` in `baude/src/app.rs` "pins today's follow behavior and must be inverted, not deleted" [VERIFIED: .planning/STATE.md:374].

## Summary

Today a repository's default row is a single checkout row with role `PrimaryDefault`, and its branch FOLLOWS whatever Git reports, because `branch_binding` returns `Follows` for both `Main` and `PrimaryDefault`. When the main checkout is on the default branch at admission, the TUI stores it as `PrimaryDefault` at the main-worktree path and no separate `Main` row exists. When it is not, the TUI eagerly runs `git::ensure_default_worktree`, creating a managed `primary-<key>` worktree, and stores the main checkout separately as `Main`. The daemon never assigns `PrimaryDefault` at all: it stores the main checkout as `Main` and everything else as `ManagedBranch`, and the PWA folds `primary_default` and `main` into the same "main" label. So the three surfaces do not share a default-row concept today, and PIN-05 cannot be met by a role flip alone.

There is also no periodic reconciliation in either process. The TUI tick and the daemon poll refresh session metadata only. A row's branch changes only when admission, reopen, `r` refresh, removal or startup restore of an active row reconciles it. Success criteria 2, 3 and 5 say "after the user runs `git switch`", so the phase needs a trigger. A cheap stat fingerprint of `<common>/HEAD` and `<common>/worktrees/*/HEAD` detects every switch, because Git replaces HEAD with a new inode on each one (probed this session).

Every transition can be expressed with existing persisted fields (`role`, `observed_branch`, `session.branch`, `managed_by_baude`, `lifecycle`), plus, for an adopted existing worktree with no row, a new row of the shape admission already writes. The not-yet-created default row needs nothing persisted. It is a derived, memory-only value recomputed from one snapshot and the offline-resolved default branch. No schema change is needed before Phase 25.

**Primary recommendation:** Add one pure baude-core step, `plan_default_transition(state, repository, snapshot, default, scope, suppression facts) -> DefaultTransition`, which demotes, promotes or adopts roles and yields a `DefaultRow { Checkout | NotCreated | Held | Unresolved | Removed }`. Add an `apply` step that commits on a clone only when `validate_for_save` passes. Call it from every existing reconcile point in both the TUI and the daemon, and from a new HEAD-fingerprint check on the tick or poll. Cache the `DefaultRow` in memory per repository, project it in the TUI hierarchy and in `GET /rows` (an additive `default` object), and create the default worktree only from an explicit open of a `NotCreated` row.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Decide default row, demote/promote roles from Git facts | baude-core lifecycle (new `default_row` step) | — | PIN-05: one rule; both binaries already call core for `plan_reopen`/`record_checkout_reconciliation` |
| Gather Git facts (snapshot, offline default, foreign scope) | baude-core `git` | — | `discover_repository`, `resolve_default_branch`, `ManagedScope` already live there |
| Detect a `git switch` (HEAD fingerprint) | baude-core helper | TUI tick / daemon poll call it | Stat-only and shared, so both processes detect identically |
| Hold the derived `DefaultRow` per repository | TUI `App` / daemon `Manager` (memory only) | — | Not persisted before Phase 25; recomputed at startup and on change |
| Create the default worktree on open | baude-core (`git::ensure_default_worktree` + a core "record created default" step) | TUI Enter; daemon endpoint optional | Only an explicit user action may run `git worktree add` (locked) |
| Render default row, not-created, held reason | TUI `hierarchy.rs`/`ui.rs`; PWA `removal-controller.js` | daemon `RowsView` serializes | Presentation per surface, data from core |
| PIN-03 notice | TUI `set_message`; daemon `DaemonEvent` over `GET /events` → PWA toast | `/rows` optional `notice` | Existing message systems on each side |
| Persistence and rollback | existing `save_durable_status` / `save_checked` + BL-07 clone-validate pattern | — | Transitions mutate durable roles |

## Standard Stack

No new external dependencies. Everything is in-repo Rust plus the PWA's plain JS.

### Core (in-repo, verified this session)
| Component | Location | Purpose | Why use it |
|-----------|----------|---------|------------|
| `git::discover_repository` → `RepositorySnapshot { canonical_input, common_dir, main_worktree, selected_worktree, worktrees }` | baude-core/src/git.rs:25-31 | One inventory per repository; `worktrees.first()` is the main worktree | The only source of per-worktree branch/detached/locked/prunable facts |
| `git::resolve_default_branch(&snapshot)` (offline, writes nothing) | baude-core/src/git.rs:1309-1313 | Default branch `DefaultBranch { remote, remote_ref, local_branch, local_ref, source }` | Phase 23 authority; offline so it is safe on every reconcile |
| `git::ensure_default_worktree(snapshot, default, managed_path, scope)` → `DefaultWorktreeOutcome::{Main, ExistingLinked, CreatedManaged}` | baude-core/src/git.rs:2692-2696, 2761-2874 | Reuse or create the default checkout; refuses `HeldByOtherWorkspace` | Already implements reuse + #149 refusal; must become open-only for the create arm |
| `git::managed_default_worktree_path(physical_key, checkout_key)` | baude-core/src/git.rs:3541-3546 | `…/repository-{key}/primary-{checkout_key}` | Path of a baude-made default worktree |
| `git::ManagedScope::active().foreign_workspace(path)` | baude-core/src/git.rs:3606-3647 | Which other workspace owns a managed path | The PIN-04 "held elsewhere" reason |
| `git::reconcile_checkout` / `ReconciliationUnavailable::branch_drift` | baude-core/src/git.rs:713-772 | Per-row identity check, branch compared last | Still the per-row check; branch-only drift is what the transition consumes |
| `lifecycle::record_checkout_reconciliation`, `plan_reopen`, `branch_binding` | baude-core/src/lifecycle.rs:500-635, 1241-1403 | Today's follow/pin logic | The binding and both call sites change |
| `RepositoryState::validate_for_save` | baude-core/src/repository.rs:678-681 | Validation + lifecycle/runtime agreement | Every transition commits only if this passes (BL-07) |
| `RepositoryReservations::reserve` | baude-core/src/lifecycle.rs:2829-2885 | In-process per-repository mutex | Transition must not race removal/activation |

### Supporting
| Component | Location | When to use |
|-----------|----------|-------------|
| `testing::cloned_topology` (clone on `chore/workspace`, managed `default` worktree on `main`, managed `feature/kept`) | baude-core/src/testing.rs:389-470 | Core and daemon transition tests; needs an active `TestRedirect` |
| `testing::pushed_repo` / `committed_repo` | baude-core/src/testing.rs:527-537 | `git init` + bare origin + push shape (no `origin/HEAD` recorded) |
| `admission_repo` / `admission_repo_cloned` | baude/src/app.rs:10067, 10134 | TUI end-to-end tests with a real clone |
| `LifecycleFixture`, `drift_repo`, `drift_state`, `reconcile_row`, `reopen_row`, `persisted_protection` | baude-core/src/lifecycle.rs tests (~3960-4060) | Core role/binding tests |
| `ManagerFixture`, api.rs `removal_fixture`, `rows_body`, `open_events` | bauded/src/manager.rs:5277+, bauded/src/api.rs | Daemon `/rows` and SSE tests |
| `node --test bauded/web/tests/` via `scripts/check-web-suites.sh` | bauded/web/tests/*.test.js | PWA rendering of the new `default` object |

**Installation:** none.

## Package Legitimacy Audit

Not applicable: this phase installs no external packages (npm, PyPI or crates). Every component above is in-repo.

## Key Findings (verified against source this session)

### Finding 1: Where the "main checkout is a default row" fact lives

It is ONE row: role `PrimaryDefault` at the main-worktree path, `managed_by_baude: false`. There is no extra `Main` row.

- `derive_primary_row` calls `ensure_default_worktree`, maps `Main(record) | ExistingLinked(record) => (record, false)` and `CreatedManaged(record) => (record, true)`, then pushes `SavedCheckout::new(checkout_key, repository_key, CheckoutRole::PrimaryDefault, managed_by_baude, PersistedPath::from_path(&record.path), Some(default.local_ref.clone()), …)` [VERIFIED: baude/src/app.rs:2920-2986].
- `ensure_default_worktree` returns `Ok(DefaultWorktreeOutcome::Main(main.clone()))` when `main.branch.as_deref() == Some(default.local_ref.as_str())` [VERIFIED: baude-core/src/git.rs:2767-2771].
- `admit_existing_worktrees` then skips any path already owned: `.any(|checkout| checkout.observed_path == path)` → `continue`. Only an unowned main worktree gets `CheckoutRole::Main` when `!main_role_taken` [VERIFIED: baude/src/app.rs:3088-3115].
- When the main checkout is OFF default at admission, today's code eagerly creates `primary-<key>` (`CreatedManaged`) or reuses a linked worktree (`ExistingLinked`), and the main worktree becomes a separate `Main` row [VERIFIED: baude/src/app.rs:2920-2988, 3108-3115]. **This eager creation is what the locked decision removes.**
- The daemon never makes a `PrimaryDefault`. `admitted_checkout_role` returns `CheckoutRole::Main` if the selected worktree is the main worktree and no `Main` exists, else `CheckoutRole::ManagedBranch`; its doc says "`PrimaryDefault` is never assigned here." [VERIFIED: bauded/src/manager.rs:2752-2777]. The daemon's legacy reconcile likewise yields only `Main`/`ManagedBranch` [VERIFIED: bauded/src/manager.rs:695-708].
- TUI and daemon keep separate state files: daemon `const STATE_BASE: &str = "daemon-state";` [VERIFIED: bauded/src/manager.rs:42]; the TUI loads `"state"` [VERIFIED: baude/src/app.rs:1734]. So "TUI and daemon agree" means the same rule over the same Git facts, not shared rows.

### Finding 2: Roles, binding and validation

- `pub enum CheckoutRole { Main, PrimaryDefault, ManagedBranch, }`, serde `rename_all = "snake_case"` → wire values `main`, `primary_default`, `managed_branch` [VERIFIED: baude-core/src/repository.rs:282-288].
- `pub enum BranchBinding { Follows, Pinned, }` and `CheckoutRole::Main | CheckoutRole::PrimaryDefault => BranchBinding::Follows, CheckoutRole::ManagedBranch => BranchBinding::Pinned,` [VERIFIED: baude-core/src/lifecycle.rs:500-511]. The doc comment (lifecycle.rs:475-499) gives the guarantees to keep: a runtime is bound to the checkout's path, never its branch; activation finds a row by the path Git reports for the requested branch; `ManagedBranch` rows are found and removed by branch, so their drift stays a protecting refusal. It also names the reason following was chosen: "pinning a baude-made default to the default branch can be unreachable: when the main clone already holds that branch, Git refuses to check it out a second time". Phase 24 removes that reason: a pinned default no longer has to be reachable in place, because the default row MOVES to wherever the branch is.
- Validation enforces at most one `Main` and one `PrimaryDefault` per repository: `if matches!(checkout.role, CheckoutRole::Main | CheckoutRole::PrimaryDefault) && !unique_roles.insert((checkout.repository_key, checkout.role)) { return Err(ValidationError::DuplicateRole { … }) }` [VERIFIED: baude-core/src/repository.rs:1019-1028]. **A transition that promotes one row and demotes another must be applied atomically on a clone, then validated.** Duplicate paths inside one repository are NOT rejected (only cross-repository ownership is) [VERIFIED: repository.rs:1003-1013], so the transition must enforce path uniqueness itself.
- `lifecycle` and `active_intent` are `pub(crate)` on `SavedCheckout`, and `set_lifecycle` is `pub(crate)` [VERIFIED: repository.rs:356-364, 414]. Lifecycle changes must therefore live in baude-core, another reason the transition belongs there. `role`, `managed_by_baude`, `observed_branch` and `session` are `pub` (repository.rs:351-363).
- **Runtime/protection contradiction:** `validate_lifecycle_views` rejects any `(_, Some(_))` runtime pairing except `Launching|Running|Stopping` with a matching generation, or `Protected(UnavailableCause::TeardownPending { .. })` [VERIFIED: baude-core/src/repository.rs:739-757]. `record_checkout_reconciliation` sets `Protected(cause)` in its `Some(cause) if !saved.lifecycle().is_protected() …` arm with no runtime check [VERIFIED: lifecycle.rs:629-631]. A transition must never write `Protected` on a row with a live runtime.

### Finding 3: Reconciliation call sites (where a shared step must run)

| Site | File:line | When it runs |
|------|-----------|--------------|
| TUI `admit_with` → `reconcile_primary` | baude/src/app.rs:2817, 3612-3661 | Admission (`n`, launch dir, online add completion) |
| TUI `reopen_checkout` → `git::reconcile_checkout` + `plan_reopen` | baude/src/app.rs:3508-3532 | Enter/reopen; startup restore of ACTIVE rows only (`active_restore_checkouts`, app.rs:99-111) |
| TUI `recheck_refreshed_primary` → `reconcile_primary` | baude/src/app.rs:7539-7550 | `r` on a repository parent; its doc says "the row is never moved or rewritten here; moving it is Phase 24" |
| Daemon `reopen_checkout` → `reconcile_checkout` + `plan_reopen` | bauded/src/manager.rs:4285-4300 | Reopen/restart; `restore_loaded` for active rows (manager.rs:1180-1200) |
| Core removal | baude-core/src/removal.rs (startup reconcile of a missing managed child) | Removal |

The TUI `tick` (app.rs:5643-5760) and daemon `poll` (manager.rs:4703-4731) refresh session metadata only. Neither reconciles Git. `const META_POLL_MS: u64 = 1000;` [VERIFIED: baude/src/app.rs:40]; the daemon loop sleeps `META_POLL_MS` around `m.poll()` under the manager lock [VERIFIED: bauded/src/main.rs:249, 272].

The sidebar's branch text is durable state: `branch: checkout.session.branch.clone()` [VERIFIED: baude/src/hierarchy.rs:542]. `/rows` serves `short_branch_name(checkout.observed_branch.as_deref())` [VERIFIED: bauded/src/manager.rs:2146]. Neither re-reads Git.

### Finding 4: How each surface names a default row today

- TUI label: `CheckoutRole::Main => "main", CheckoutRole::PrimaryDefault => "default", CheckoutRole::ManagedBranch => "worktree",` [VERIFIED: baude/src/ui.rs:761-765].
- TUI default lookups fall back to `Main`: hierarchy `default_capability` finds `PrimaryDefault` `.or_else(|| … CheckoutRole::Main)` [VERIFIED: baude/src/hierarchy.rs:504-514]; `App::default_checkout` filters `CheckoutRole::PrimaryDefault | CheckoutRole::Main` with priority `PrimaryDefault => 0, Main => 1, ManagedBranch => 2` [VERIFIED: baude/src/app.rs:6169-6189]. Enter on a repository parent routes through `action_checkout` → `default_checkout` [VERIFIED: app.rs:6191-6197]. **With a `NotCreated` default, these fallbacks would open the main checkout instead of the default. They must change.**
- Daemon `CheckoutRowView` fields: `checkout_key, repository_key, display_name, branch, path, role, managed_by_baude, archived, session_id`; `RepositoryRowView`: `repository_key, display_name, path, health, checkouts` [VERIFIED: bauded/src/manager.rs:736-764]. Doc: "The field names are a wire contract read by the PWA and the TUI remote client" (manager.rs:722-725).
- PWA: `function roleLabel(role) { if (role === "main" || role === "primary_default") return "main"; if (role === "managed_branch") return "worktree"; return ""; }` [VERIFIED: bauded/web/removal-controller.js:493-497]. **The PWA cannot show a default row today.**
- TUI remote client tolerates added fields: `RemoteRows`/`RemoteRepositoryRow` derive plain `Deserialize` with `#[serde(default)]` and no `deny_unknown_fields`; `role` and `health` are `serde_json::Value` "so a variant this client has never heard of cannot fail the whole parse" [VERIFIED: baude/src/remote.rs:164-205]. An additive `default` field on `RepositoryRowView` is safe.

### Finding 5: Removal and `D`

- `D` maps to `SidebarAction::RemoveProject` for every `ActionKind` including `Unavailable` (no `can_remove` gate) [VERIFIED: baude/src/app.rs:366-382]. `X` (`SidebarAction::Remove`) needs `ActionKind::Managed if view.can_remove` (app.rs:384-401). `action_view` gives `can_remove = true` only for `managed_by_baude: true, available: true` non-`Main` checkouts (hierarchy.rs:94-120).
- Disk rule: `(CheckoutRole::Main, _) | (_, false) => DiskAction::KeepDirectory, (_, true) => DiskAction::RemoveManagedWorktree,` [VERIFIED: baude-core/src/removal.rs:1247-1252]. Managed removal is `git worktree remove --force --force` (git.rs:5140-5184): uncommitted work in a managed worktree is deleted; the branch is kept.
- A removed `PrimaryDefault` writes `suppress_primary`, every other role writes `suppress` [VERIFIED: baude-core/src/removal.rs:948-952]. While that entry stands, admission derives no default ("default checkout … was removed; open that folder to bring it back") [VERIFIED: baude/src/app.rs:2855-2873]. **The role at removal time decides suppression, so a PIN-03 demotion must land before the user presses `D`.**

### Finding 6: Detached main HEAD blocks default resolution today

`resolve_with` returns `Err(DefaultBranchUnavailable::DetachedMainHead)` when `main_record.detached`, and again when `symbolic-ref -q HEAD` exits 1 [VERIFIED: baude-core/src/git.rs:1417-1419, 1430-1433]. The main HEAD is then used only to verify the main branch's commit (`UnbornMainHead`) and to pick the upstream remote (`%(upstream:remotename)`, with `origin` appended) (git.rs:1448-1480). Under the locked "detached main counts as off default" decision, the resolver must stop refusing a detached main. Recommended: when detached, skip the main-HEAD steps and use `remotes = ["origin"]`. This is a Phase 23 code change and needs a test on both git versions. Flagged in STATE.md:373.

### Finding 7: Git behavior the design relies on (probed this session)

- A branch held in a linked worktree cannot be switched to in the main checkout; both versions exit 128 with DIFFERENT text:
  - git 2.54.0: `fatal: 'main' is already used by worktree at '<path>'`
  - git 2.39.5 (baude-gate image): `fatal: 'main' is already checked out at '/tmp/wt-main'`
  [VERIFIED: local probe and `docker run baude-gate`, output pasted from this session]. **Tests must assert exit status and resulting state, never stderr text.**
- `git worktree list --porcelain` reports a detached linked worktree as `detached` with no `branch` line (2.54.0 and 2.39.5), and `symbolic-ref -q HEAD` in it exits 1 [VERIFIED: same probes].
- Every `git switch` replaces the HEAD file with a new inode. Main `.git/HEAD` went from inode 233252318 to 233254846, and a linked worktree's `.git/worktrees/wt2/HEAD` from 233254862 to 233254873 on `switch --detach` [VERIFIED: local probe, git 2.54.0]. A stat fingerprint `(ino, mtime, size)` of `<common>/HEAD` plus `<common>/worktrees/*/HEAD` therefore detects switches cheaply. [ASSUMED] that 2.39 also renames a lockfile over HEAD (long-standing lockfile behavior, not probed on 2.39).

## Architecture Patterns

### System Architecture Diagram

```
 git switch / detach in any checkout ──▶ HEAD file replaced (new inode)
                                              │
   TUI tick (META_POLL_MS)    daemon poll ────┤ stat fingerprint per repository (no git process)
   admission / Enter / r      reopen / restore│ (+ every existing reconcile site)
                                              ▼
                          fingerprint changed, or explicit reconcile?
                                   │ yes                       │ no → nothing
                                   ▼
             reserve repository (RepositoryReservations; busy → retry next tick)
                                   ▼
             git::discover_repository(main_worktree)   ─┐  Git facts, no lock held
             git::resolve_default_branch(&snapshot)     ├─ (daemon: outside the
             ManagedScope::active(), suppression reads ─┘   Manager mutex)
                                   ▼
          core: plan_default_transition(state, repo, facts)  ── pure, no I/O
             ├─ choose default holder: main worktree on D? linked worktree on D?
             │     foreign workspace? suppressed? none?
             ├─ demotions: PrimaryDefault→Main (main path) / →ManagedBranch (linked)
             ├─ promotion: Main→PrimaryDefault, ManagedBranch→PrimaryDefault, or new row
             └─ DefaultRow = Checkout(key) | NotCreated{branch} | Held{branch,reason}
                             | Unresolved{reason} | Removed
                                   ▼
          core: apply on clone ─▶ validate_for_save ─▶ commit or refuse (state untouched)
                                   ▼
             save (TUI save_durable_status / daemon save_checked; rollback on pre-replacement failure)
                                   ▼
       ┌───────────────────────────┼──────────────────────────────┐
       ▼                           ▼                              ▼
 TUI: default_rows map      daemon: default_rows map       notices (PIN-03 only)
 hierarchy projection       RowsView.default (GET /rows)   TUI set_message;
 sidebar "default" row      PWA renders default label      daemon DaemonEvent → GET /events → PWA toast
                                   │
 Enter on NotCreated row ──▶ core open-default: ensure_default_worktree (create arm allowed
                              only here) ─▶ record PrimaryDefault managed row ─▶ reopen
```

### Recommended Project Structure
```
baude-core/src/
├── default_row.rs      # NEW: DefaultRow, DefaultTransition, plan_default_transition,
│                       #      apply_default_transition, record_opened_default, HeadFingerprint
├── lifecycle.rs        # branch_binding rewritten; record_checkout_reconciliation/plan_reopen
│                       #      stop adopting branch drift for PrimaryDefault
├── git.rs              # resolve_with: tolerate detached main; (optional) head_fingerprint()
└── testing.rs          # helper: switch-and-snapshot fixtures reused by all three crates
baude/src/
├── app.rs              # derive_primary_row stops creating; reconcile_primary → shared step;
│                       #      tick fingerprint check; Enter on NotCreated creates; notice
├── hierarchy.rs        # LocalRow::PendingDefault (or DefaultSlot) + selection id
└── ui.rs               # render pending/held default row
bauded/src/
├── manager.rs          # default_rows map; poll fingerprint check; RowsView.default; DaemonEvent
└── api.rs              # tests for GET /rows default + /events notice
bauded/web/
├── removal-controller.js  # roleLabel/renderRowsList use repository.default
└── tests/*.test.js        # node:test for the new rendering
```

### Pattern 1: The transition decision table (core, pure)

Inputs: the repository's rows, one fresh `RepositorySnapshot`, `Result<DefaultBranch, DefaultBranchUnavailable>` (offline), `ManagedScope`, `is_suppressed(path)`, `removed_primary` (bool). Let `D = default.local_ref`, `M = snapshot.worktrees[0]`.

| Case | Git facts | Default row result | Role changes (atomic, then `validate_for_save`) |
|------|-----------|--------------------|---------------------------------------------------|
| A (PIN-01) | `M.branch == D` | `Checkout(main row)` | main-path row → `PrimaryDefault` (re-observe branch); any OTHER `PrimaryDefault` row → demote (case E) |
| B1 (PIN-02 reuse) | `M` not on `D` (branch or detached); linked `W.branch == D`; `foreign_workspace(W)` is `None`; `W` not suppressed | `Checkout(row at W)` | main-path `PrimaryDefault` → `Main` (follows `M`); row at `W` → `PrimaryDefault` (keep its `managed_by_baude`); no row at `W` → new `PrimaryDefault` row, `managed_by_baude: false`, `Inactive` (today's `ExistingLinked` shape) |
| B2 (PIN-04) | linked `W` on `D` is in another workspace's managed dir | `Held { branch, reason: HeldBranch{workspace, path} }` | main-path row → `Main`; no promotion |
| B3 | linked `W` on `D` is suppressed in this workspace | `Held { reason: removed-from-baude, path }` [ASSUMED policy, see Open Q3] | as B2 |
| C (PIN-02 deferred create) | nothing on `D`; no `removed_primary` | `NotCreated { branch: D.local_branch }` (memory only) | main-path row → `Main`; nothing created |
| C' | nothing on `D`; `removed_primary` set | `Removed` (existing "stays removed" message) | main-path row → `Main` |
| E (PIN-03) | a `PrimaryDefault` row at a linked path whose worktree is not on `D` (branch or detached) | re-run A/B/C for the vacated default | that row → `ManagedBranch`, `managed_by_baude` unchanged, `observed_branch`/`session.branch` re-observed, lifecycle kept (runtime untouched; lift branch-shaped protection like `lifts_on_reconcile`). Notice iff `managed_by_baude == true` |
| F | default unresolvable (`Err`) | `Unresolved { reason: error.public_message() }` | NO role changes (never guess a branch, DEFR-04) |
| G | a `PrimaryDefault` row whose path is Missing/locked/prunable | keep it as the default row with its own protection cause | none (do not demote on non-branch failures) |

Rules that hold in every case:
1. Never call any Git command that mutates (`switch`, `reset`, `worktree remove`, `branch -d`). The only mutating command anywhere in Phase 24 is `git worktree add` from an explicit open of a `NotCreated` row (PIN-04, locked).
2. Never write `Protected` onto a row with an owned runtime (Finding 2). Role changes keep the lifecycle exactly.
3. One snapshot per repository per transition. Classify every row from the same inventory so demotion and promotion agree.
4. Branch-only drift on a `ManagedBranch` row that does NOT land on `D` stays a `Protected(BranchChanged)` refusal (SQ-14 kept). The SQ-14 test `managed_branch_worktree_recovers_on_switch_back_and_relabels_stale_identity` keeps passing.

### Pattern 2: Binding after Phase 24

```rust
// baude-core/src/lifecycle.rs — shape only; names are the planner's choice
pub enum BranchBinding {
    Follows,     // Main: the main checkout row follows Git (PIN-02 "stays … on its real branch")
    Transitions, // PrimaryDefault: drift is not adopted in place; the shared transition moves the default
    Pinned,      // ManagedBranch: drift protects (SQ-14), except landing on D with the default vacant (B1)
}
```
`adopted_branch` must return `None` for `PrimaryDefault`, so `record_checkout_reconciliation` and `plan_reopen` no longer drag the default row. Those two call sites, plus `admit_with`'s early return ("Every primary FOLLOWS its branch…", app.rs:2825-2846), must run the transition first. A reopen of a drifted `PrimaryDefault` reopens the row under its new role. Rewrite the `BranchBinding` doc comment; do not just delete it. It records SQ-5/SQ-14 and the activation-by-path guarantee, which still holds.

### Pattern 3: Not-yet-created row, derived and never persisted

- Core returns `DefaultRow`. TUI and daemon keep `HashMap<RepositoryKey, DefaultRow>`, rebuilt by every transition and dropped on repository removal.
- The TUI hierarchy needs a selectable entry with no `CheckoutKey`. Add a `LocalRow` variant (for example `PendingDefault { repository_key, branch, held_reason }`) and a matching `SelId`/`LocalRowId` arm. `selectable_local_ids` must include it. Render it first under its repository with label "default" and state "not created, enter to create" (or the held reason).
- Enter on it, or on the repository parent when the default is `NotCreated`: allocate a checkout key, run `ensure_default_worktree(snapshot, default, managed_default_worktree_path(physical_key, key), &ManagedScope::active())`, record a `PrimaryDefault` row (`managed_by_baude = matches!(outcome, CreatedManaged)`), save with the existing compensation (`compensate_created_default_worktree` on a pre-replacement save failure, as `save_admission_only` does at app.rs:3030-3054), then reopen. Move this "record created default" step into core so the daemon can call it later.
- Change `App::default_checkout` and hierarchy `default_capability` so they no longer fall back to `Main` when the default is `NotCreated`/`Held`.
- `D` on a `NotCreated` row: recommend a refusal ("nothing to remove; the default is not created yet") [ASSUMED, Open Q4].
- After a restart, before the first transition runs, the map is empty. Run the transition for every repository during restore (see Pitfall 6 for cost).

### Pattern 4: Notice (PIN-03 only)

- TUI: `App::set_message(String)` with `const MESSAGE_TTL_MS: u64 = 5000;` [VERIFIED: baude/src/app.rs:39, 5430-5433]. Suggested text, no nested parens: `"{repo}: the default worktree is now on {branch}; it stays as a worktree you can remove with D, and the default row is back on {default}"`.
- Daemon: `pub enum DaemonEvent { RowsRemoved(RemovalReport), }` with `name()`/`data()` mapping to SSE `event:`/`data:` on `GET /events` [VERIFIED: bauded/src/manager.rs:182-201, bauded/src/api.rs:1056-1081]. Add a variant such as `DefaultRowMoved { repository_key, checkout_key, branch, default_branch }` named `default_row_moved`. The PWA's removal controller already opens `/events` (removal-controller.js:58-90) and `app.js` has `toast(text)` (app.js:94-99). Because SSE drops events for lagging or disconnected clients, the authoritative state is `/rows` itself; the event is presentation only.

### Pattern 5: `/rows` wire shape (additive)

```jsonc
// RepositoryRowView gains one field; existing fields unchanged
"default": { "state": "checkout",    "checkout_key": 12, "branch": "main" }
         | { "state": "not_created", "branch": "main" }
         | { "state": "held",        "branch": "main", "reason": "<HeldBranch Display>" }
         | { "state": "unresolved",  "reason": "<DefaultBranchUnavailable::public_message>" }
         | { "state": "removed" }
```
`Manager::rows()` stays a pure read: it serializes the cached map, so no Git runs under the lock. The PWA renders the default row from this object and labels `role: "main"` rows "main" only. `primary_default` is no longer folded into "main"; the default label comes from `default.checkout_key`.

### Anti-Patterns to Avoid
- **Running git inside `Manager::rows()` or under the daemon mutex:** `rows()` is documented as "A pure read: it admits nothing, allocates no key and saves nothing" (manager.rs:2110-2111), and `run_refresh_default` deliberately holds the lock "only for the reservation" (api.rs:475). Gather facts outside the lock, then re-lock and reserve.
- **Persisting a placeholder `PrimaryDefault` row at a not-yet-existing `primary-N` path:** reconcile reports it `Missing`, removal tries to delete it, and it is a new interpretation of saved data that Phase 25 would have to migrate.
- **Calling `record_checkout_reconciliation` and then the transition separately on the live state:** an intermediate state with two `PrimaryDefault` rows or `Protected` with a runtime fails `validate_for_save`. Do everything on one clone.
- **Inferring "baude-made" from the path:** use `managed_by_baude`. The daemon and the TUI disagree on it for the same directory (see Pitfall 3).
- **Asserting on Git's refusal text:** it differs between 2.39 and 2.54 (Finding 7).

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Find the worktree on the default branch | A new inventory parser | `RepositorySnapshot.worktrees` from `discover_repository` | Already canonicalized, flags detached/locked/prunable |
| Decide "another workspace owns this" | Path string checks | `ManagedScope::foreign_workspace` / `HeldBranch` | Handles symlinked roots (`/var` vs `/private/var`) via `spellings` |
| Create the default worktree | A new `git worktree add` | `git::ensure_default_worktree` (create arm) + `compensate_created_default_worktree` | Verified creation, `--track -b` fallback, post-add verification |
| Default branch | Reading `observed_branch` of the old default row | `git::resolve_default_branch` (offline) | `observed_branch` is exactly what drifted; DEFR-04 forbids adopting a checkout's branch |
| Commit-or-refuse | Ad-hoc checks | Clone + `validate_for_save` (`commit_restore_transition` pattern, app.rs:113-140) | BL-07 / #92: a bad transition must cost one row, not every restored session |
| Cross-surface event | A new websocket | `DaemonEvent` + existing `GET /events` SSE | Subscriber and lag handling already exist |

**Key insight:** every Git fact and every guard this phase needs already exists. The phase is about ONE decision function and its call sites, not new Git plumbing.

## Runtime State Inventory

The phase changes how saved rows are interpreted, so the five categories are covered here.

| Category | Items Found | Action Required |
|----------|-------------|-----------------|
| Stored data | TUI `state-<ws>.json` and daemon `daemon-state-<ws>.json` (schema `pub const SCHEMA_VERSION: u32 = 3;`, baude-core/src/persist.rs:17). The 2026-11-29 audit found 8 `primary_default` rows on feature branches (REQUIREMENTS.md evidence) | Phase 24 code transitions them lazily, when a reconcile or fingerprint change touches a repository. The one-time migration and schema bump to 4 are Phase 25. Phase 24 writes only existing field values |
| Live service config | None. No external service stores row roles. Verified by reading `RowsView` (the only external projection) | None |
| OS-registered state | None. baude registers no launchd/systemd entries tied to roles (searched bauded/src/main.rs) | None |
| Secrets/env vars | None. No env var names a role or default branch | None |
| Build artifacts | None. Pure source change; the PWA assets are served from `bauded/web` | None |

Git-side state baude reads and must not touch: `refs/remotes/<remote>/HEAD` (Phase 23 writes it only on add/refresh, never offline) and `.git/worktrees/*`. Phase 24 adds only `git worktree add` on an explicit open.

## Common Pitfalls

### Pitfall 1: Duplicate-role or runtime contradiction mid-transition
**What goes wrong:** Promoting `Main`→`PrimaryDefault` before demoting the old default fails `DuplicateRole`. Protecting a running row fails `ContradictoryLifecycle`, and under restore's deferred save that stops every restored session (#92).
**How to avoid:** Plan on a clone, apply all role changes, run `validate_for_save`, commit or refuse that repository only.
**Warning signs:** `ValidationError::DuplicateRole` or `ContradictoryLifecycle` in a save error after a `git switch`.

### Pitfall 2: Eager creation sneaking back in
**What goes wrong:** `derive_primary_row` runs on admission (`PrimaryOpen::Reopen` and `SaveOnly`), on the `r` failed-add repair (app.rs:7436) and at launch-directory admission on every start. Any of these creating `primary-N` while the main checkout is off default re-creates the "cannot `git switch main`" trap.
**How to avoid:** Split `ensure_default_worktree` into a reuse-only query (Main/ExistingLinked/Held/None) used by every non-open path, and the create arm used only by an explicit open. Add a test that launch-dir admission and `r` on a repository whose main checkout is on a feature branch create no worktree (`git worktree list` unchanged).

### Pitfall 3: TUI and daemon disagree on "baude-made"
**What goes wrong:** The TUI creates `primary-N` under its own `physical_key` (TUI `ensure_repository_row` writes `physical_key: key.get().to_string()`, app.rs:2732; the daemon writes a digest, lifecycle.rs:1686-1721). The daemon later finds that worktree on `D` in the SAME workspace scope and adopts it with `managed_by_baude: false` (B1). Both name the same default row and branch, so PIN-05 holds, but when it is switched away the TUI shows the PIN-03 notice and makes it `D`-deletable, while the daemon treats it as the user's worktree.
**How to avoid:** Accept it as a consequence of separate state files (it matches the locked "[User worktree]" decision) and document it in the plan. PIN-05 tests compare row identity (path, branch, state), not `managed_by_baude`.

### Pitfall 4: Both processes create at once
**What goes wrong:** The TUI and the daemon (or two TUIs in different workspaces) both run `git worktree add … main`. The second fails with exit 128 ("already checked out" / "already used by worktree").
**How to avoid:** On a `GitCommand` failure from the create arm, rediscover once and re-run the reuse query. If it now finds `ExistingLinked`, adopt it (the locked concurrency rule). Never retry with `--force`.

### Pitfall 5: Detached HEADs
**What goes wrong:** (a) a detached main makes `resolve_default_branch` fail today (Finding 6), so the default row would show `Unresolved` instead of moving. (b) A demoted detached `ManagedBranch` row stores `observed_branch: None`; `reconcile_checkout` checks `detached` before comparing branches, so every later reconcile returns `Err(Detached)` and a pinned row goes `Protected(Detached)`. That is unopenable, and with a live runtime it is a save contradiction.
**How to avoid:** (a) relax `resolve_with` for a detached main (use `origin`); (b) in core, treat `Err(Detached)` on a `ManagedBranch` row whose `observed_branch` is `None` as consistent (it is what was recorded), so "marked detached" stays available and `D`-removable. `admit_existing_worktrees` skips detached records (app.rs:3078), which is correct for NEW rows only.

### Pitfall 6: Startup cost and the empty map
**What goes wrong:** Running discover+resolve for every repository during restore Phase A adds several git processes per repository to a first frame STATE.md already measures at 5,537 ms.
**How to avoid:** Run the transition in restore only for repositories with an active row (already being reconciled). Run the rest after the first frame, through the fingerprint path, whose first check always fires. Until then, project from roles (a `PrimaryDefault` row is the default). Planner decision; measure with the existing `startup_ms` timing (`/info`).

### Pitfall 7: Remote choice depends on the main checkout's branch
**What goes wrong:** `resolve_with` asks the main branch's upstream remote first, then `origin` (git.rs:1466-1480). After `git switch feature` where `feature` tracks a different remote, the resolved default can change remote, and in theory branch.
**How to avoid:** Note it in the plan. Add one test that switching the main checkout to a branch tracking `origin` keeps the same `DefaultBranch`. A fork-remote case is [ASSUMED] rare; flag rather than redesign Phase 23.

### Pitfall 8: Suppression interplay
**What goes wrong:** `D` on the default row writes `suppress_primary`, so the default "stays removed". `D` on a demoted row writes plain `suppress`. A transition that adopts a suppressed linked worktree as the default would undo the user's removal.
**How to avoid:** The transition consults `suppression::is_suppressed(path)` and `suppression::removed_primary(common_dir)` exactly as admission does (app.rs:2855-2858, 3105-3107). Both are advisory reads of `persist::config_dir()`.

### Pitfall 9: `D` deletes work in a demoted baude-made worktree
**What goes wrong:** After PIN-03 the user may have committed or left uncommitted work on `other` in that worktree. `D` force-removes the directory (`--force --force`) and keeps the branch.
**How to avoid:** The removal preview already lists deleted paths. The PIN-03 notice should say "remove with D" without implying it is safe, and must not auto-remove anything.

### Pitfall 10: Tests that encode today's follow behavior
`unmanaged_primary_follows_a_real_git_switch_and_stays_available` (lifecycle.rs:~4019), `baude_made_default_worktree_follows_and_stale_protection_lifts` (lifecycle.rs:~4364), `admit_repository_follows_a_git_switch_in_the_unmanaged_primary` (app.rs:13260) and the daemon's "restart on a main checkout follows a branch switch and returns 202" behavior (STATE.md:312) must be inverted to the new transitions. STATE.md:374 says invert, not delete. Keep the "stale protection lifts" half of the SQ-14 test. A row persisted at `IdentityChanged`/`BranchChanged`/`Detached` must still lift, then transition.

## Code Examples

### Today's binding (to be replaced)
```rust
// Source: baude-core/src/lifecycle.rs:506-511 (read this session)
pub fn branch_binding(checkout: &SavedCheckout) -> BranchBinding {
    match checkout.role {
        CheckoutRole::Main | CheckoutRole::PrimaryDefault => BranchBinding::Follows,
        CheckoutRole::ManagedBranch => BranchBinding::Pinned,
    }
}
```

### Reuse query split from the create arm (shape)
```rust
// Shape only. Values quoted from baude-core/src/git.rs:2767-2782 (read this session).
pub enum DefaultHolder { Main(WorktreeRecord), Linked(WorktreeRecord), Held(HeldBranch), Vacant }
pub fn find_default_holder(snapshot: &RepositorySnapshot, default: &DefaultBranch, scope: &ManagedScope)
    -> DefaultHolder
{
    // main first: worktrees.first() with branch == Some(default.local_ref)
    // then worktrees.skip(1) with branch == Some(default.local_ref):
    //   scope.held_elsewhere(&default.local_branch, &linked.path) → Held, else Linked
    // else Vacant  (ensure_default_worktree's create arm runs only from an explicit open)
}
```
`held_elsewhere` is private today (git.rs:3649); make it `pub(crate)` or keep the helper inside `git.rs`.

### Commit-or-refuse (existing pattern to reuse)
```rust
// Source: baude-core/src/lifecycle.rs:1325-1337 (plan_reopen protected path, read this session)
let mut next = state.clone();
// … mutate next …
if next.validate_for_save().is_ok() {
    *state = next;
}
```

## State of the Art

| Old Approach | Current Approach (Phase 24) | When Changed | Impact |
|--------------|-----------------------------|--------------|--------|
| SQ-5/SQ-14: `Main`+`PrimaryDefault` follow `git switch` | Default row transitions; main row follows; default pinned to D | v3.0 (this phase) | Fixes the 8 drifted rows' root cause |
| Eager `primary-N` creation at admission when main is off default | Derived `NotCreated` row, created on open | this phase | `git switch main` in the main checkout keeps working |
| Daemon has no default concept; PWA shows "main" for both | `/rows` `default` object; PWA labels the default | this phase | PIN-05 |
| Detached main refuses resolution (`DetachedMainHead`) | Detached main resolves via `origin` | this phase | Detached counts as off default (locked) |

**Deprecated/outdated:** `BranchBinding::Follows` for `PrimaryDefault`; `default_checkout`/`default_capability` falling back to `Main`; the `admit_with` early return that "stays the primary" after a switch (app.rs:2825-2846).

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | git 2.39 also replaces HEAD by lockfile rename, so the stat fingerprint detects switches there | Finding 7 / Pattern | Linux misses switches until another reconcile. Mitigate with a Linux-gate test that switches and asserts the fingerprint changes |
| A2 | Admission and launch-directory admission should open the main-checkout row, not create the default, when the main checkout is off default | Pitfall 2 / Open Q1 | If the user expects `n <repo>` to land on the default, it needs one more Enter. Needs confirmation |
| A3 | A suppressed linked worktree on D yields `Held` rather than re-adoption | Decision table B3 | Could surprise a user who removed it. Low frequency |
| A4 | `D` on a `NotCreated` row is refused | Pattern 3 | A user who wants to hide the pending row has no gesture. Alternative: write `suppress_primary` |
| A5 | Fork-remote default flips are rare enough to flag, not redesign | Pitfall 7 | The default row could jump remotes after a switch |
| A6 | The PWA does not need to CREATE a not-yet-created default in Phase 24 (display only) | Open Q2 | If required, a new daemon endpoint is in scope |
| A7 | Deferring non-active repositories' first transition until after the first frame is acceptable | Pitfall 6 | A brief window where the sidebar shows the old role-based default |

## Open Questions

1. **What does admission open when the main checkout is off default?** Today `admit_with` always ends in `ensure_primary(default row)`. With no default checkout, the honest options are opening the main-checkout row (recommended: it is the folder the user named, and it creates nothing) or creating the default (which contradicts "never eagerly" at every launch). Recommendation: open the row for the admitted path; leave the default `NotCreated`.
2. **Can the PWA open a `NotCreated` default?** PIN-05 requires the same NAME and branch, not the same actions. Recommendation: display only in Phase 24. `POST /sessions {repo, worktree: "<default>"}` already creates a `ManagedBranch` worktree on the default branch, which the reuse rule (B1) then adopts as the default, so a phone user has a path today.
3. **Suppressed worktree on D:** `Held` with an "open that folder to bring it back" reason (recommended), or re-adopt.
4. **`D` on a not-yet-created row:** refuse (recommended) or record `suppress_primary`.
5. **Fingerprint cadence:** every tick (1 s, stat only) is cheap. The full transition runs only on change. Recommendation: check every tick in the TUI, and every poll in the daemon with git work done outside the mutex.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| git (macOS) | fixtures, transitions | ✓ | 2.54.0 (Apple Git-157) | — |
| git (Linux gate) | `gate.sh --linux` | ✓ (image `baude-gate:latest`) | 2.39.5 | — |
| Docker | `gate.sh --linux` | ✓ | 29.10.1 | — (STATE.md notes a bind-mount race; prior workaround `CARGO_TARGET_DIR=/tmp/linux-gate/target`) |
| node | PWA node:test suites | ✓ | v26.14.0 (CI node-version 26) | — |
| cargo | build/test | ✓ | 1.100.1 | — |
| cargo-nextest | suite | ✓ | 0.9.152 locally; CI pins 0.9.150 | `mise use -g github:nextest-rs/nextest@cargo-nextest-0.9.150` to match CI |

**Missing dependencies with no fallback:** none.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `#[test]` under cargo-nextest; PWA `node --test` |
| Config file | `scripts/gate.sh`, `scripts/check-web-suites.sh`, `.github/workflows/ci.yml` |
| Quick run command | `cargo nextest run -p baude-core default_row` (and `-p baude`, `-p bauded` with a filter) |
| Full suite command | `scripts/gate.sh` (macOS) and `scripts/gate.sh --linux` (git 2.39.5) |

### Phase Requirements → Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| PIN-01 | Clone on `main`: one `PrimaryDefault` row at the main path; no worktree added; switch away and back restores `PrimaryDefault` on the same key | core + TUI integration (real clone, real `git switch`) | `cargo nextest run -p baude-core default_row::main_on_default` | ❌ Wave 0 |
| PIN-02 | Switch main to `feature` with a running session: same key now `Main` on `feature`, runtime kept; default = existing linked worktree when present, else `NotCreated`; `git worktree list` unchanged; Enter creates `primary-N` | core + TUI + daemon | `cargo nextest run -p baude default_row` | ❌ Wave 0 |
| PIN-03 | `git switch other` (and `--detach`) inside a baude-made default worktree: row becomes `ManagedBranch`, available, `managed_by_baude` true, `D` removes it; default re-established; TUI message and `default_row_moved` SSE event present; a user-owned worktree demotes without notice and with `KeepDirectory` | core + TUI + daemon SSE | `cargo nextest run -p bauded default_row_moved` | ❌ Wave 0 |
| PIN-04 | Branch HEAD/oid of every worktree identical before and after each transition; default held by another workspace's managed worktree shows `Held` with `HeldBranch` text; unresolvable default changes no roles | core (real git, two workspace scopes) | `cargo nextest run -p baude-core default_row::held` | ❌ Wave 0 (reuse git.rs:9372-9392 scope test shape) |
| PIN-05 | For the same fixture after each switch, TUI hierarchy default and `GET /rows` `default` name the same path and branch; PWA renders "default" for it | TUI unit + api integration + node:test | `cargo nextest run -p bauded rows_default && bash scripts/check-web-suites.sh` | ❌ Wave 0 |
| Pitfall 5a | Detached main resolves the default via `origin` on both git versions | core real git | `cargo nextest run -p baude-core detached_main_resolves` | ❌ (inverts git.rs:6420-6421 expectation) |

### Sampling Rate
- **Per task commit:** the crate-filtered nextest command for the touched module.
- **Per wave merge:** `scripts/gate.sh`.
- **Phase gate:** `scripts/gate.sh` and `scripts/gate.sh --linux` green before `/gsd-verify-work`. Platform-relevant because of file-timing and Git-version behavior.

### Wave 0 Gaps
- [ ] `baude-core/src/testing.rs`: a helper that builds a clone whose main checkout is on `main`, and that switches the main checkout or a linked worktree with real `git switch`, returning a fresh snapshot (extends `cloned_topology`; must use the real `git clone` shape AND the `pushed_repo` shape with no `origin/HEAD`).
- [ ] `baude-core/src/default_row.rs` test module with the decision table cases A–G on real Git.
- [ ] Invert the three follow tests named in Pitfall 10.
- [ ] `bauded/web/tests/`: cases for `renderRowsList` with each `default.state`.

## Security Domain

`security_enforcement: true`, ASVS level 1.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | Phase adds no auth surface (daemon auth unchanged) |
| V3 Session Management | no | — |
| V4 Access Control | yes, limited | Managed-root confinement: `managed_root_contains` and `ManagedScope` keep baude from adopting or removing another workspace's worktrees (#127/#149) |
| V5 Input Validation | yes | Branch names and paths come only from Git porcelain via `discover_repository`; the PWA escapes every daemon string through `removal.escapeHtml` (removal-controller.js) and must do the same for `default.branch`/`default.reason` |
| V6 Cryptography | no | — |
| V12 Files/Resources | yes | No path is built from user text. `managed_default_worktree_path` joins fixed components under `worktrees_base()` |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A role flip makes `D` delete a directory baude does not own | Tampering | Demotions never set `managed_by_baude: true`; `disk_action_for` keeps `Main` and unmanaged rows' directories; test that a demoted user worktree previews as `KeepDirectory` |
| Default reason leaks Git stderr (credential URLs) into `/rows` or the PWA | Information disclosure | Use `DefaultBranchUnavailable::public_message()` and `HeldBranch` Display only, as Phase 23 does (api.rs:378 refusal mapping) |
| XSS through branch name in the PWA | Tampering | `escapeHtml` on every new field; node:test with a `<script>`-shaped branch name |
| Transition races a removal and resurrects a removed row | Tampering | Take the repository reservation; skip the repository when busy |

## Sources

### Primary (HIGH confidence, read this session)
- baude-core/src/lifecycle.rs:455-635, 1080-1403, 1655-1792, 2370-2780 (binding, reconcile, reopen, activation)
- baude-core/src/repository.rs:180-449, 500-800, 930-1105 (roles, lifecycle views, validation)
- baude-core/src/git.rs:640-830, 1290-1560, 2692-2874, 3541-3691, 5130-5225 (snapshot, reconcile, resolver, default worktree, scope, forced removal)
- baude/src/app.rs:99-205, 1722-1870, 2696-3145, 3293-3661, 5430-5433, 5643-5760, 6160-6257, 6928-7060, 7130-7560 (admission, restore, reopen, tick, Enter, refresh)
- baude/src/hierarchy.rs:80-580; baude/src/ui.rs:745-790; baude/src/remote.rs:155-230
- bauded/src/manager.rs:42, 160-240, 680-800, 1158-1206, 1994-2176, 2386-2600, 2740-2800, 4244-4330, 4703-4731; bauded/src/api.rs:410-560, 1056-1081
- bauded/web/removal-controller.js:460-604; bauded/web/app.js:94-99, 710-770
- baude-core/src/removal.rs:930-952, 1095-1125, 1230-1252; baude-core/src/testing.rs:380-560
- Git probes run this session on git 2.54.0 (macOS) and 2.39.5 (`baude-gate` image), output quoted in Finding 7

### Secondary
- .planning/REQUIREMENTS.md, .planning/STATE.md (lines 311-314, 355-356, 373-375), .planning/ROADMAP.md Phase 25 entry, Phase 23 PLAN/SUMMARY notes on git 2.39 vs 2.48+

### Tertiary
- None (no web sources were needed; every external behavior was probed locally)

## Metadata

**Confidence breakdown:**
- Current code behavior: HIGH. Every cited value was read this session.
- Recommended design (decision table, derived row, fingerprint trigger): MEDIUM. It follows from verified constraints, but no code exists yet.
- Pitfalls: HIGH for 1, 2, 4, 5, 8 and 10 (traced in code or probed); MEDIUM for 3, 6, 7 and 9.

**Research date:** 2026-12-02
**Valid until:** 2027-01-02 (in-repo code; re-check line numbers if Phase 24 work lands before planning)
