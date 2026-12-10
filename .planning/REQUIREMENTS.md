# Requirements: baude

**Defined:** 2026-11-30
**Core Value:** You can see at a glance which of your many coding-agent sessions needs you next, and act on it, whether you're at the terminal or on your phone.

**Milestone:** v3.0 Default Branch Fidelity. A repository's default row always sits on the remote's default branch, and existing state moves there automatically. Breaking change, released as v3.0.0.

**Evidence:** a 2026-11-29 audit of live state found 8 `primary_default` rows on feature branches (for example maxwells-wallet on `claude/deps-sweep-in-range`, ai-scorecard on `gsd/v2.3-milestone-close`, two of them baude-made worktrees). The cause is `BranchBinding::Follows` for `Main` and `PrimaryDefault` rows in `baude-core/src/lifecycle.rs`: a `git switch` in the checkout drags the default row with it. Separately, `adopt_tracked_remote_head` in `baude-core/src/git.rs` (#73) adopts the main checkout's current branch as the default whenever `refs/remotes/<remote>/HEAD` is missing. The same audit found 55 of 58 recorded remote HEADs matching their remote, so that rule has done little damage yet but is the wrong authority.

## v1 Requirements

### Default-row pinning

- [x] **PIN-01**: When the user's main checkout is on the default branch, it remains the repository's default row.
- [x] **PIN-02**: When the user's main checkout is switched off the default branch, it keeps its row as the main-checkout row on its real branch, and the default row moves to a worktree on the default branch, reused if one exists, created otherwise.
- [x] **PIN-03**: When a baude-made default worktree is switched to another branch, it becomes an ordinary baude-managed branch row on that branch, removable with `D`, and the default row is re-established on the default branch with a visible notice.
- [x] **PIN-04**: Re-establishing the default never switches, resets or deletes anything in any checkout or worktree; when the default branch is held where baude cannot use it (for example by another workspace, per #149), the row shows why.
- [x] **PIN-05**: The TUI, the daemon `/rows` API and the PWA show the same default row and branch for a repository, because the rule lives in shared `baude-core` lifecycle code.

### Migration

- [x] **MIGR-01**: On first load under v3, every default row whose checkout is not on the default branch is transitioned per PIN-02 and PIN-03 without user action, and state is saved at a new schema version.
- [x] **MIGR-02**: Migration is idempotent and crash-safe: a crash part-way through reloads and finishes with the same result, and the v2 state file is kept as a backup.
- [x] **MIGR-03**: A default row that cannot be transitioned (default branch unresolvable, branch held elsewhere, repository missing) is left as it is with the reason shown, and every other row still loads.
- [x] **MIGR-04**: An older baude binary refuses v3 state with a clear message rather than misreading it.

### Default-branch resolution

- [x] **DEFR-01**: A recorded, commit-verified `refs/remotes/<remote>/HEAD` is used as the default branch.
- [x] **DEFR-02**: When `refs/remotes/<remote>/HEAD` is missing, baude asks the remote with a bounded, non-interactive `git ls-remote --symref <remote> HEAD` and records a verified answer as `refs/remotes/<remote>/HEAD`.
- [x] **DEFR-03**: When the remote cannot be reached in time, baude uses `refs/remotes/<remote>/main`, then `refs/remotes/<remote>/master`, if present, and records it.
- [x] **DEFR-04**: Otherwise adding the repository is refused with a message naming `git remote set-head <remote> -a`; baude never takes the branch any checkout or worktree happens to be on as the default, and the #73 adoption rule is removed.
- [x] **DEFR-05**: A recorded `refs/remotes/<remote>/HEAD` that no longer matches the remote's own default (for example nexia-fulfillment recording `Fulfillment-17.18-Release` while the remote defaults to `Fulfillment-17.20-Release`) is corrected when the repository is added or refreshed.

### Release

- [ ] **REL-03**: v3.0.0 ships through release-please as a major release merged by hand, with release notes stating the breaking changes: the state schema, default-row behavior and default-branch resolution.

## Future Requirements

None deferred; every proposed requirement was taken into v3.0.

## Out of Scope

| Feature | Reason |
|---------|--------|
| Cutting the two git calls `discover_repository` makes | Test and startup performance work, unrelated to default-branch behavior; planned as its own phase |
| Switching, resetting or fetching into the user's checkouts to put them back on the default branch | baude never moves the user's own branches; it re-establishes the default beside them instead |
| Choosing a default branch other than the remote's own (per-repo override in config) | Nobody has asked for it; the remote's HEAD is the single authority |

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| PIN-01 | Phase 24 | Complete |
| PIN-02 | Phase 24 | Complete |
| PIN-03 | Phase 24 | Complete |
| PIN-04 | Phase 24 | Complete |
| PIN-05 | Phase 24 | Complete |
| MIGR-01 | Phase 25 | Complete |
| MIGR-02 | Phase 25 | Complete |
| MIGR-03 | Phase 25 | Complete |
| MIGR-04 | Phase 25 | Complete |
| DEFR-01 | Phase 23 | Complete |
| DEFR-02 | Phase 23 | Complete |
| DEFR-03 | Phase 23 | Complete |
| DEFR-04 | Phase 23 | Complete |
| DEFR-05 | Phase 23 | Complete |
| REL-03 | Phase 26 | Pending |

**Coverage:**
- v1 requirements: 15 total
- Mapped to phases: 15
- Unmapped: 0

---
*Requirements defined: 2026-11-30*
*Last updated: 2026-11-30 after v3.0 roadmap creation (phases 23-26)*
