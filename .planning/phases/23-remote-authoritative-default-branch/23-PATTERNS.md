# Phase 23: Remote-Authoritative Default Branch - Pattern Map

**Mapped:** 2026-11-30
**Files analyzed:** 9 (7 modified source files, 2 doc surfaces)
**Analogs found:** 9 / 9 (one is a shape-only analog: the bounded spawn has no production precedent)

> **Override of RESEARCH:** RESEARCH Pitfall 7 and Open Question 2 recommend a synchronous query on the UI thread. CONTEXT "Settled after research" reverses this: the query on add and on refresh runs **in the background**, and the row shows that it is resolving until the answer arrives. The analog for that is `PendingClone` / `poll_pending_clones` in `baude/src/app.rs`, below.

## File Classification

| New/Modified File | Role | Data Flow | Closest Analog | Match Quality |
|-------------------|------|-----------|----------------|---------------|
| `baude-core/src/git.rs` (split resolver: offline `resolve_default_branch`, online `ask_remote_default_branch`; delete #73) | service | request-response (git child process) | same file: `resolve_default_branch` 941-1081, `record_remote_head` 1205-1238 | exact (in place) |
| `baude-core/src/git.rs` (new private `query_remote_head`, `REMOTE_QUERY_BOUND`, `parse_symref_head`, `configured_remote`) | utility | bounded child process, process-group kill | `baude-core/src/meta.rs` 2117-2140 (setsid pre_exec, test code) + `baude-core/src/session.rs` 846-858 (`kill(-pgid)`) | shape only (no production bounded spawn exists) |
| `baude-core/src/git.rs` `DefaultBranchUnavailable` / `DefaultBranch` (drop `AmbiguousTrackedDefault`, add `UnfetchedRemoteDefault`, add `source`) | model | transform (Display) | same enum 759-830 | exact |
| `baude-core/src/git.rs` tests `mod tests::default_branch` (4135-4420) | test | real git fixtures | `GitFixture::remote_tracking` / `remote_head` 3891-3930; `testing::pushed_repo` (testing.rs:535) | exact |
| `baude/src/app.rs` background resolve on add + refresh (new `PendingDefaultRefresh`-style struct + poll in `tick`) | store / worker | event-driven (thread -> mpsc -> polled on tick) | `PendingClone` (app.rs:462-466), spawn at 6469-6476, `poll_pending_clones` 6648-6685, called from tick 5323 | exact |
| `baude/src/app.rs` `sidebar_action` `r` on repository parent row + dispatch in `handle_sidebar_key` | controller (keymap) | request-response | `sidebar_action` 337-445 (`r` arm 409-416), dispatch 6095-6135 | exact |
| `baude/src/hierarchy.rs` `ActionView` / `action_view` (distinguish repository parent from checkout when `Unavailable`) | model | transform | `ActionView` 74-81, `action_view` 83-110 | exact |
| `baude/src/app.rs` `admit_repository` / `open_repo_session_via` (online only for `Open`/`CloneCompletion` and new-to-state) | service | request-response | `admit_repository` 2515-2585, `open_repo_session_via` 6591-6640, `LocalAdmissionRoute` 55-59 | exact |
| `bauded/src/api.rs` `POST /repositories/{key}/refresh-default` | route / controller | request-response, spawn_blocking without the lock across network | `execute_removal` + `run_removal` api.rs:195-240, router api.rs:29-55 | exact |
| `bauded/src/manager.rs` (read main path, then write health + save) | service | CRUD on daemon state | `repository_path` 1871-1878, `save_checked` 1223ff, `begin_removal`/`finish_removal` | role-match |
| `baude/src/remote.rs` `refresh_default(key)` (optional per RESEARCH Q3) | client | request-response | `restart` remote.rs:1186-1192 | exact |
| `baude/src/ui.rs` help line + `README.md` key table | config/docs | n/a | ui.rs:2497, README.md:147, README.md:506 | exact |

## Pattern Assignments

### `baude-core/src/git.rs` resolver split (service, request-response)

**Analog:** same file. All git calls go through `git_probe` (834-848), which maps spawn failure to `UnsupportedCommand`:
```rust
fn git_probe(repo: &Path, args: &[&OsStr], operation: &'static str)
    -> std::result::Result<Output, DefaultBranchUnavailable> {
    Command::new("git").arg("-C").arg(repo).args(args).output()
        .map_err(|error| DefaultBranchUnavailable::UnsupportedCommand { operation, detail: error.to_string() })
}
```
Commit verification (921-938) always uses `--end-of-options`; use it for every network-supplied branch before recording:
```rust
let commit = format!("{reference}^{{commit}}");
git_probe(repo, &[OsStr::new("rev-parse"), OsStr::new("--verify"), OsStr::new("--quiet"),
                  OsStr::new("--end-of-options"), OsStr::new(&commit)], operation)
```
Preamble to keep unchanged in both resolvers (941-1000): main-record/inventory check, `symbolic-ref -q HEAD`, `verify main branch commit` -> `UnbornMainHead`. Factor it into the shared core (`resolve_with`) rather than duplicating.

**Write path to generalize** (1205-1238): change signature from `tracked: TrackedUpstream` to `(snapshot, remote: &str, local_branch: &str)`, rename operation label `"adopt tracked remote HEAD"` (used twice) to `"record remote HEAD"`. Body shape stays:
```rust
let remote_head = format!("refs/remotes/{remote}/HEAD");
let written = git_probe(&snapshot.main_worktree,
    &[OsStr::new("symbolic-ref"), OsStr::new("--"), OsStr::new(&remote_head), OsStr::new(&remote_ref)],
    "adopt tracked remote HEAD")?;
if !written.status.success() { return Err(unsupported_from_output("adopt tracked remote HEAD", &written)); }
```
**Delete:** `adopt_tracked_remote_head` (1097-1144), `TrackedUpstream` (1147-1151), `tracked_upstream` (1156-1201), the call at 1077-1079.

### `baude-core/src/git.rs` `query_remote_head` (utility, bounded process)

**Analog (setsid idiom):** `baude-core/src/meta.rs` lines 2122-2131 (test code, copy shape and SAFETY comment):
```rust
use std::os::unix::process::CommandExt;
// SAFETY: setsid is async-signal-safe; it makes the shell a session
// leader exactly as portable-pty does for every pane.
unsafe {
    cmd.pre_exec(|| {
        if libc::setsid() == -1 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    });
}
```
**Analog (group kill):** `baude-core/src/session.rs` 846-858 (private and identity-checked, so do not reuse; copy the call):
```rust
// SAFETY: a negative pgid addresses the exact process group.
let result = unsafe { libc::kill(-identity.process_group, signal) };
if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error().to_string()) }
```
With setsid, pgid == `child.id()`, so `libc::kill(-(child.id() as i32), libc::SIGKILL)` then `child.wait()` (reap; BL-10 zombie history, session.rs:1453-1461). Env/args, drain threads and one-deadline-per-resolve: RESEARCH "Pattern 2" and Q2. Guard every queried name with `configured_remote` (`git remote get-url -- <name>`), RESEARCH Pitfall 3.

### `DefaultBranchUnavailable` / `DefaultBranch` (model)

**Analog:** git.rs 750-830. Struct variants with owned `String` fields and one Display arm each using backtick-quoted git commands. New arm to copy the `NoCandidate` shape:
```rust
Self::NoCandidate { remotes } => write!(f,
    "no verified local remote HEAD was found (tried {}) and the main branch tracks no verified remote branch; run `git remote set-head {} -a`",
    remotes.join(", "), remotes.first().map_or("origin", String::as_str)),
```
Remove the "main branch tracks no verified remote branch" clause; keep the `set-head` hint (test at ~4305 asserts it). `DefaultBranch` is constructed only in git.rs (1058, 1232), so adding `source` is local.

### `git.rs` tests (test, real git)

**Analog:** `GitFixture::remote_tracking` (3891-3912): remote URL `{remote}-remote.git` is never created, so it is the unreachable fixture for free. `remote_head` (3915-3928) adds the recorded HEAD. For reachable remotes use `baude_core::testing::pushed_repo(origin, repo, spec)` (testing.rs:535). Zombie-tolerant liveness for the group-kill test: `live_rows` (testing.rs:1468-1484), filters `stat.starts_with('Z')`. Keep the guard `remote_tracking_fixture_records_no_remote_head` (4168). Rewrite/delete list: RESEARCH Q5 table.

### `baude/src/app.rs` background resolve worker (event-driven)

**Analog:** `PendingClone`. Struct (462-466):
```rust
/// A `git clone` running on a background thread; polled from `tick`.
struct PendingClone {
    name: String,
    dest: PathBuf,
    rx: std::sync::mpsc::Receiver<Result<(), String>>,
}
```
Field `pending_clones: Vec<PendingClone>` (777), init `Vec::new()` (1084). Spawn (6469-6476):
```rust
let (tx, rx) = std::sync::mpsc::channel();
let thread_dest = dest.clone();
std::thread::spawn(move || {
    let res = git::clone_repo(&url, &thread_dest).map_err(|e| e.to_string());
    let _ = tx.send(res);
});
self.set_message(format!("cloning {name}…"));
self.pending_clones.push(PendingClone { name, dest, rx });
```
Poll (6648-6685), called once per tick at 5323 (`self.poll_pending_clones();`):
```rust
let res = match self.pending_clones[i].rx.try_recv() {
    Err(TryRecvError::Empty) => { i += 1; continue; }
    Ok(res) => res,
    Err(TryRecvError::Disconnected) => Err("clone worker died".into()),
};
let pc = self.pending_clones.remove(i);
```
plus the heartbeat message when the list is non-empty and no message is showing. For Phase 23: key the pending entry by `RepositoryKey` (one in flight per repository; a second `r` while pending is a no-op/message), send `Result<git::DefaultBranch, git::DefaultBranchUnavailable>` (both `Clone`), carry the `RepositorySnapshot` into the thread (git.rs types have no UI deps). On receive: update `RepositoryHealth`, `save_durable()`, and for a fresh add with no `PrimaryDefault` re-run offline `admit_repository` (HEAD is now recorded). The "resolving" row indicator needs a lookup like `pending.iter().any(|p| p.key == key)` consumed by the sidebar renderer. Test-side: tests must drive `tick`/poll until the receiver yields (deadline loop), not assume synchronous completion.

### `baude/src/app.rs` keymap `r` on repository row (controller)

**Analog:** `sidebar_action` `r` arm (409-416):
```rust
KeyCode::Char('r') => match view.kind {
    ActionKind::Remote => SidebarAction::RemoteRestart,
    _ => match view.capability {
        Some(lifecycle::LifecycleCapability::RetryReopen) => SidebarAction::RetryReopen,
        Some(lifecycle::LifecycleCapability::RetryRecovery) => SidebarAction::RetryRecovery,
        None => SidebarAction::Refuse(SidebarRefusal::RetryNotAuthorized),
    },
},
```
Add `SidebarAction::RefreshDefault` (enum at ~313-335, documented variants like `RemoveProject`) and match a repository-parent view before the capability fallback. Problem: `action_view` (hierarchy.rs 87-94) maps `Repository { available: false }` and unavailable checkouts both to `ActionKind::Unavailable`; add a flag to `ActionView` (e.g. `repository_parent: bool`) set in the `ActionSelection::Repository { .. }` arm, so `sidebar_action` stays the single unit-testable keymap. Dispatch in `handle_sidebar_key` (6119-6135) as `SidebarAction::RefreshDefault => self.refresh_selected_repository_default()`, and add `RefreshDefault` to the `PERSISTENCE_ACTION_REFUSAL` gate list (6106-6117):
```rust
if (self.persistence_blocked || self.persistence_dirty)
    && matches!(action, SidebarAction::Branch | SidebarAction::Close | SidebarAction::RetryReopen | SidebarAction::Remove)
    && !standalone_close_retry
{ self.set_message(PERSISTENCE_ACTION_REFUSAL.into()); return; }
```
Existing keymap test anchor: app.rs ~8519 and ~9549 (`KeyCode::Char('r')`).

### `admit_repository` / `open_repo_session_via` (service)

**Analog:** app.rs 2515-2585. New-to-state is already computed: the `None =>` arm of the `observed_common_dir == common` lookup (2531-2546) is exactly "not yet in state". The route arrives in `open_repo_session_via(path, route)` (6591) via `LocalAdmissionRoute { LaunchDirectory, Open, CloneCompletion }` (55-59); pass an online flag only for `Open | CloneCompletion` (RESEARCH Pitfall 6). Refusal shape to update (2566-2585):
```rust
let default = match git::resolve_default_branch(&snapshot) {
    Ok(default) => default,
    Err(error) => {
        // set RepositoryHealth::Unavailable(UnavailableCause::Other(error.to_string()))
        self.save_durable()?;
        self.set_message(format!(
            "default checkout unavailable: {error}; repair local remote HEAD metadata and reopen"));
        return Ok(None);
    }
};
```
Suffix becomes a "press r on the repository row" hint. For the online add, the repository row is pushed and saved first, then the worker is spawned and `admit_repository` returns `Ok(None)` with a "resolving default branch…" message; the poll completes derivation.

### `bauded/src/api.rs` `POST /repositories/{key}/refresh-default` (route)

**Analog:** `execute_removal` (195-226) + `run_removal` (229-241):
```rust
#[cfg(test)]
let redirects = baude_core::testing::capture();
let joined = tokio::task::spawn_blocking(move || {
    #[cfg(test)]
    let _redirect = baude_core::testing::TestRedirect::install(redirects);
    run_removal(&state, &previewed)
}).await;
match joined {
    Ok(response) => response,
    Err(join) => (StatusCode::INTERNAL_SERVER_ERROR, format!("removal task failed: {join}")).into_response(),
}
```
```rust
let mut inflight = { let mut manager = lock(state); /* stage 1 under lock */ };
let stage2 = inflight.stop_and_delete();          // no lock held
let mut manager = lock(state);                    // stage 3 under lock
```
Map: stage 1 = `manager.repository_path(key)` (manager.rs 1871-1878, already exists) -> 404 if `None`; stage 2 = `discover_repository` + `ask_remote_default_branch` with no lock; stage 3 = set health + `save_checked`. Copy the doc-comment style ("No `MutexGuard` crosses an await"). Register beside `.route("/removals", post(execute_removal))` (api.rs:54). Error-to-status style: `restart` handler api.rs:437-460 (`SERVICE_UNAVAILABLE` for persistence, `CONFLICT` for domain). Do NOT follow `create_session`, which holds the lock for the whole call (api.rs:341-343).

### `baude/src/remote.rs` `refresh_default` (client, optional)

**Analog:** remote.rs 1186-1192:
```rust
pub fn restart(&self, id: u64) -> Result<(), String> {
    ureq::post(&format!("{}/sessions/{id}/restart", self.base))
        .timeout(REQUEST_TIMEOUT).call().map(|_| ()).map_err(|e| short_err(&e))
}
```
`REQUEST_TIMEOUT` must exceed the 8 s bound for this call, or the client should not call it on the UI thread. CONTEXT defers the remote TUI binding; endpoint + method only.

### Docs: `baude/src/ui.rs` help, README

ui.rs:2497 `Line::raw("  r           restart exited claude"),` -> add repository-row meaning in the same column format. README.md:147 key-table row and a "how baude picks the default branch" paragraph near README.md:506.

## Shared Patterns

### Git child-process contract
**Source:** git.rs `git_probe` 834-848, `verify_commit` 921-938. **Apply to:** all new git calls. Explicit args, `--end-of-options` before user/network-derived refs, verify before write, typed `DefaultBranchUnavailable` on failure.

### Background work polled from `tick`
**Source:** app.rs `PendingClone` 462-466, 6469-6476, 6648-6685, tick 5323. **Apply to:** online add and `r` refresh in the TUI.

### Lock-split blocking work in the daemon
**Source:** api.rs 195-241 (`execute_removal`/`run_removal`) with `TestRedirect` capture. **Apply to:** refresh-default endpoint.

### Persistence gate on mutating actions
**Source:** app.rs 6106-6117 `PERSISTENCE_ACTION_REFUSAL`. **Apply to:** `RefreshDefault`.

### Fixture realism
**Source:** git.rs 3888-3928 fixture docs; testing.rs `pushed_repo` 535; `live_rows` 1468-1484. **Apply to:** all new tests (real `ls-remote` against local bare repos, ssh double accepting every arg and `-G`).

## No Analog Found

| File | Role | Data Flow | Reason |
|------|------|-----------|--------|
| `git.rs` `query_remote_head` timeout loop + pipe-drain threads | utility | bounded process | No production `try_wait` deadline helper; pty.rs:649/853 poll PTY children only. Use RESEARCH Pattern 2 and Q2, with setsid/kill shapes above. |
| `git.rs` `parse_symref_head` | utility | transform | New pure parser; use RESEARCH "Code Examples". |

## Metadata

**Analog search scope:** baude-core/src (git.rs, meta.rs, session.rs, testing.rs), baude/src (app.rs, hierarchy.rs, remote.rs, ui.rs), bauded/src (api.rs, manager.rs)
**Files scanned:** 11
**Pattern extraction date:** 2026-11-30
