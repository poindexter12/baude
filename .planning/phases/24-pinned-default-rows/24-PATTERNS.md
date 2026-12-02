# Phase 24: Pinned Default Rows - Pattern Map

**Mapped:** 2026-12-02
**Files analyzed:** 12
**Analogs found:** 12 / 12 (all in-repo; every analog path is git-tracked source)

## File Classification

| New/Modified File | Role | Data Flow | Closest Analog | Match Quality |
|-------------------|------|-----------|----------------|---------------|
| `baude-core/src/default_row.rs` (NEW) | service (pure decision + apply) | transform | `baude-core/src/lifecycle.rs` (`plan_reopen` 1241-1403, `record_checkout_reconciliation` ~600-635) | role-match |
| `baude-core/src/lib.rs` | config (module list) | n/a | itself, lines 8-28 | exact |
| `baude-core/src/lifecycle.rs` | service | transform | itself: `BranchBinding` 475-511 | exact (in-place edit) |
| `baude-core/src/git.rs` | utility (Git facts) | file-I/O / process | `ensure_default_worktree` 2761-2874; `resolve_with` 1417-1480 | exact |
| `baude-core/src/testing.rs` | test fixture | file-I/O | `cloned_topology` 419, `pushed_repo` 535 | exact |
| `baude/src/app.rs` | controller (TUI) | event-driven | `commit_restore_transition` 113-135; `derive_primary_row` 2920-2986; `set_message` 5430-5433; `tick` 5643-5760 | exact |
| `baude/src/hierarchy.rs` | component (projection) | transform | `LocalRow`/`LocalRowId` 12-16, 179-193; `selectable_local_ids` 213 | exact |
| `baude/src/ui.rs` | component (render) | transform | role label match 761-765 | exact |
| `bauded/src/manager.rs` | service (daemon) | request-response + pub-sub | `DaemonEvent` 182-201; `RepositoryRowView` 736-743; `rows()` ~2110 | exact |
| `bauded/src/api.rs` (tests) | test | request-response | `removal_fixture`, `rows_body`, `open_events`; SSE 1056-1081 | exact |
| `bauded/web/removal-controller.js` | component (PWA) | request-response | `roleLabel` 493-497, `renderRowsList` | exact |
| `bauded/web/tests/removal-controller.test.js` | test | n/a | itself (node:test, daemon-shaped fixtures) | exact |

## Pattern Assignments

### `baude-core/src/default_row.rs` (NEW; service, transform)

**Analog:** `baude-core/src/lifecycle.rs` for commit-or-refuse; `baude-core/src/suppression.rs` 1-30 for the module-doc convention (long `//!` header stating contract, what it never touches, and how tests pass roots explicitly).

**Commit-or-refuse on a clone** (lifecycle.rs 1325-1337) — apply every role change on ONE clone, then validate:
```rust
let mut next = state.clone();
next.checkouts[checkout_index].set_lifecycle(CheckoutLifecycle::Protected(cause.clone()));
if !matches!(request.runtime, ReopenRuntime::Live { .. }) {
    next.checkouts[checkout_index].set_owned_runtime(None);
}
// Both checks, as the save performs them: `validate` alone never
// looks at a checkout's lifecycle against its runtime record.
if next.validate_for_save().is_ok() {
    *state = next;
}
```
Note: `set_lifecycle`/`lifecycle` are `pub(crate)` (repository.rs 356-364, 414) — another reason the transition must live in baude-core. Never write `Protected` onto a row with a live runtime (repository.rs 739-757).

**Reuse query to split from the create arm** (git.rs 2767-2782):
```rust
if let Some(main) = snapshot.worktrees.first() {
    if main.branch.as_deref() == Some(default.local_ref.as_str()) {
        return Ok(DefaultWorktreeOutcome::Main(main.clone()));
    }
}
if let Some(linked) = snapshot.worktrees.iter().skip(1)
    .find(|record| record.branch.as_deref() == Some(default.local_ref.as_str()))
{
    if let Some(held) = scope.held_elsewhere(&default.local_branch, &linked.path) {
        return Err(EnsureDefaultWorktreeError::HeldByOtherWorkspace(held));
    }
    return Ok(DefaultWorktreeOutcome::ExistingLinked(linked.clone()));
}
```
Lift this into a non-mutating `find_default_holder -> {Main, Linked, Held, Vacant}`; `held_elsewhere` (git.rs ~3649) must become `pub(crate)`. Suppression facts come from `suppression::is_suppressed` / `removed_primary` as admission reads them (app.rs 2855-2858, 3105-3107).

**Tests:** model on `lifecycle.rs` 4022-4060 (`LifecycleFixture::new`, `drift_repo`, `drift_state`, `git_in(&repo, &["switch", ...])`, `reconcile_row`, final `assert!(state.validate_for_save().is_ok())`). Assert on resulting state/exit codes, never Git stderr text (differs 2.39 vs 2.54).

---

### `baude-core/src/lib.rs` (config)
Add `pub mod default_row;` alphabetically between `pub mod bridge;` and `pub mod folder_workspace;` (lines 10-11).

---

### `baude-core/src/lifecycle.rs` (binding change)

**Current** (475-511):
```rust
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BranchBinding {
    Follows,
    Pinned,
}

pub fn branch_binding(checkout: &SavedCheckout) -> BranchBinding {
    match checkout.role {
        CheckoutRole::Main | CheckoutRole::PrimaryDefault => BranchBinding::Follows,
        CheckoutRole::ManagedBranch => BranchBinding::Pinned,
    }
}
```
Add a third variant for `PrimaryDefault` (e.g. `Transitions`), make `adopted_branch` return `None` for it, and REWRITE (not delete) the doc comment at 475-499 — keep the SQ-5/SQ-14 history and the activation-by-path guarantee; record that the "pinned default unreachable" reason is gone because the default row now moves.

**Tests to invert, not delete:** `unmanaged_primary_follows_a_real_git_switch_and_stays_available` (4022), `baude_made_default_worktree_follows_and_stale_protection_lifts` (4365; keep the stale-protection-lifts half).

---

### `baude-core/src/git.rs` (utility)
- `resolve_with` 1417-1419 and 1430-1433 return `DetachedMainHead`; relax for detached main (skip main-HEAD steps, `remotes = ["origin"]`). Inverts the expectation at ~6420.
- `ensure_default_worktree` 2761-2874: create arm runs only from explicit open; keep `PathCollision` / `HeldByOtherWorkspace` errors.
- Optional `head_fingerprint(common_dir)`: stat `(ino, mtime, size)` of `<common>/HEAD` and `<common>/worktrees/*/HEAD`, no git process.
- Scope test shape for PIN-04: git.rs ~9372-9392.

---

### `baude-core/src/testing.rs` (fixture)
Extend beside `cloned_topology` (419) and `pushed_repo` (535) with a helper that clones with main on `main` and performs real `git switch` in the main checkout or a linked worktree, returning a fresh snapshot. Provide both shapes: real `git clone` and `pushed_repo` (no `origin/HEAD`). Requires an active `TestRedirect`.

---

### `baude/src/app.rs` (TUI controller)

**BL-07 commit helper to reuse** (113-135):
```rust
fn commit_restore_transition<T>(
    state: &mut RepositoryState,
    row: &str,
    mutate: impl FnOnce(&mut RepositoryState) -> T,
) -> Result<T> {
    let mut next = state.clone();
    let value = mutate(&mut next);
    if let Err(invalid) = next.validate_for_save() {
        anyhow::bail!("{row} was refused: {invalid}");
    }
    *state = next;
    Ok(value)
}
```

**Notice** (5430-5433):
```rust
pub fn set_message(&mut self, msg: String) {
    self.message = Some((msg, now_ms() + MESSAGE_TTL_MS));
    self.dirty = true;
}
```
PIN-03 only; text with no nested parens.

**Sites to change:**
- `derive_primary_row` 2920-2986: stop calling the create arm; reuse-only query. Create path moves to Enter on `NotCreated`, with the existing `compensate_created_default_worktree` compensation used by `save_admission_only` (3030-3054).
- `admit_with` early return 2825-2846 ("Every primary FOLLOWS…"): run the shared transition first; admission opens the admitted path when main is off default (accepted follow-up).
- `reconcile_primary` 3612-3661 and `recheck_refreshed_primary` 7539-7550: call the core transition.
- `reopen_checkout` 3508-3532: transition before `plan_reopen`.
- `tick` 5643-5760: HEAD fingerprint check after first frame (accepted follow-up).
- `default_checkout` 6169-6189: drop `Main` fallback when default is `NotCreated`/`Held`.
- `D` mapping 366-382: refuse on a `NotCreated` row.
- Test fixtures: `admission_repo` (10067), `admission_repo_cloned` (10134). Invert `admit_repository_follows_a_git_switch_in_the_unmanaged_primary` (13260).

---

### `baude/src/hierarchy.rs` (projection)

**Enums to extend** (12-16, 179-193):
```rust
pub enum LocalRowId {
    Repository(RepositoryKey),
    Checkout(CheckoutKey),
    Standalone(StandaloneKey),
}
pub enum LocalRow {
    Repository(LocalRepositoryRow),
    Checkout(LocalCheckoutRow),
    Standalone(LocalStandaloneRow),
}
impl LocalRow {
    pub fn id(&self) -> LocalRowId {
        match self {
            Self::Repository(row) => LocalRowId::Repository(row.key),
            Self::Checkout(row) => LocalRowId::Checkout(row.key),
            Self::Standalone(row) => LocalRowId::Standalone(row.key),
        }
    }
}
```
Add a `PendingDefault { repository_key, branch, held_reason }` arm (id keyed by repository, since no `CheckoutKey` exists). `selectable_local_ids` (213+) must include it. `default_capability` (504-514) must stop `.or_else` falling back to `Main`. Branch text comes from `checkout.session.branch` (542).

---

### `baude/src/ui.rs` (render)
Role labels at 761-765:
```rust
CheckoutRole::Main => "main",
CheckoutRole::PrimaryDefault => "default",
CheckoutRole::ManagedBranch => "worktree",
```
Render the pending row as "default" with "not created, enter to create" or the held reason.

---

### `bauded/src/manager.rs` (daemon)

**Event enum to extend** (182-201):
```rust
pub enum DaemonEvent {
    /// One committed `POST /removals`, carrying the report that call returned.
    RowsRemoved(RemovalReport),
}
impl DaemonEvent {
    pub fn name(&self) -> &'static str {
        match self { DaemonEvent::RowsRemoved(_) => "rows_removed" }
    }
    pub fn data(&self) -> serde_json::Result<String> {
        match self { DaemonEvent::RowsRemoved(report) => serde_json::to_string(report) }
    }
}
```
Add `DefaultRowMoved { .. }` named `default_row_moved`, payload a `#[derive(Serialize)]` struct.

**Wire view** (736-743) — additive field only (doc 722-725: field names are a wire contract; remote.rs 164-205 tolerates added fields):
```rust
#[derive(Serialize, Clone)]
pub struct RepositoryRowView {
    pub repository_key: u64,
    pub display_name: String,
    pub path: String,
    pub health: RepositoryHealth,
    pub checkouts: Vec<CheckoutRowView>,
}
```
Add `pub default: DefaultRowView` (serde tag `state`: `checkout|not_created|held|unresolved|removed`). `rows()` (~2110) stays a pure read of a cached `HashMap<RepositoryKey, DefaultRow>`; Git facts gathered outside the mutex, as `run_refresh_default` does (api.rs ~475). Other sites: `reopen_checkout` 4285-4300, `restore_loaded` 1180-1200, `poll` 4703-4731 (fingerprint), `admitted_checkout_role` 2752-2777 (doc "PrimaryDefault is never assigned here" changes). Tests: `ManagerFixture` (5277+).

---

### `bauded/src/api.rs` (tests)
Reuse `removal_fixture`, `rows_body`, `open_events`; SSE framing at 1056-1081. Error text through `DefaultBranchUnavailable::public_message()` and `HeldBranch` Display only (api.rs ~378 pattern).

---

### `bauded/web/removal-controller.js` (PWA)
Current (493-497):
```js
function roleLabel(role) {
  if (role === "main" || role === "primary_default") return "main";
  if (role === "managed_branch") return "worktree";
  return "";
}
```
Stop folding `primary_default` into "main"; label "default" from `repository.default.checkout_key`; render `not_created`/`held` rows from `repository.default`. Escape every new string through `removal.escapeHtml`. `/events` subscription already at 58-90; toast via `app.js` `toast(text)` 94-99.

### `bauded/web/tests/removal-controller.test.js`
`test("snake_case_name", async () => {...})` with daemon-shaped `/rows` fixtures (header lines 1-15, examples at 259, 291, 309). Add one case per `default.state` plus a `<script>`-shaped branch name. Run by `scripts/check-web-suites.sh`.

## Shared Patterns

### Commit-or-refuse (BL-07)
**Source:** `baude/src/app.rs` 113-135; `baude-core/src/lifecycle.rs` 1325-1337
**Apply to:** every transition in core, TUI and daemon. Clone, mutate all roles, `validate_for_save`, commit or leave state untouched (DuplicateRole at repository.rs 1019-1028 makes ordering otherwise fail).

### Repository reservation
**Source:** `RepositoryReservations::reserve` (lifecycle.rs 2829-2885)
**Apply to:** transition and open-default in both binaries; busy means retry next tick.

### Safe error text
**Source:** `DefaultBranchUnavailable::public_message()`, `HeldBranch` Display
**Apply to:** TUI held/unresolved labels, `/rows` `default.reason`, PWA.

### Fixture realism
**Source:** `testing::cloned_topology`, `pushed_repo`; lifecycle test 4022-4060
**Apply to:** all new tests. Real clone, real `git switch`, assert state and exit codes, not stderr.

## No Analog Found

| File | Role | Data Flow | Reason |
|------|------|-----------|--------|
| HEAD fingerprint helper (in `git.rs` or `default_row.rs`) | utility | file-I/O (stat) | No stat-polling code exists; use RESEARCH Finding 7. Needs a Linux-gate test (assumption A1) |

## Metadata

**Analog search scope:** baude-core/src, baude/src, bauded/src, bauded/web
**Files scanned:** 12
**Pattern extraction date:** 2026-12-02
