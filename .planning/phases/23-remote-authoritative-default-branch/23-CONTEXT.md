# Phase 23: Remote-Authoritative Default Branch - Context

**Gathered:** 2026-11-30
**Status:** Ready for planning

<domain>
## Phase Boundary

baude takes a repository's default branch from its remote, in a fixed two-tier order (ratified 2026-11-30 in plan 23-01, the same order as the ROADMAP Phase 23 goal): remotes are consulted one at a time, the main branch's upstream remote before `origin`, and the first remote with evidence decides, that evidence being the remote's own answer from a bounded non-interactive `git ls-remote --symref <remote> HEAD` when the repository is added or refreshed, else its recorded and commit-verified `refs/remotes/<remote>/HEAD`; only when no remote has evidence does baude fall back to `<remote>/main`, then `<remote>/master`, remote by remote. It refuses when none resolves and never adopts the branch a checkout or worktree is on (the #73 rule in `adopt_tracked_remote_head` is removed). A recorded HEAD that disagrees with the remote is corrected when the repository is added or explicitly refreshed. Covers DEFR-01 to DEFR-05. Default-row pinning (Phase 24) and state migration (Phase 25) are out of this phase.

</domain>

<decisions>
## Implementation Decisions

### When baude contacts the remote
- baude asks the remote only when a repository is added, and when the user explicitly refreshes that repository's row. Startup and ordinary re-admission (opening a row, launching inside the folder) never contact the remote, so the first frame stays offline. DEFR-05 "refreshed" means this explicit refresh.
- The refresh is user-facing and the owner wants minimal key bindings (no new prefix keys): prefer folding it into an existing row action or a single plain key in control mode, and name the binding in the plan for review.

### SSH remotes and agent prompts
- Allow it: asking an SSH remote may show the 1Password SSH agent approval dialog, which BatchMode and GIT_TERMINAL_PROMPT=0 cannot suppress. If the user does not approve within the time limit, resolution falls back to `<remote>/main` then `<remote>/master` as for an unreachable remote. baude never prompts on the terminal itself.

### Remote names a branch not fetched locally
- Refuse with a fetch hint: when the remote's HEAD names a branch with no local `refs/remotes/<remote>/<branch>`, adding the repository fails with a message naming `git fetch <remote>`. baude does not guess and does not fetch. This keeps the v2.0 rule that opening never fetches.

### Settled after research (2026-11-30)
- Asking the remote (on add and on refresh) runs in the background, not on the UI thread: the row shows that it is resolving and updates when the answer arrives, so a pending 1Password approval or slow remote never freezes the TUI.
- On refresh, when the remote names a branch that is not fetched locally while a verified recorded HEAD exists, keep the recorded HEAD unchanged and warn that the remote moved to that branch and to run `git fetch <remote>` then refresh. On add with no recorded HEAD, the CONTEXT refusal with the fetch hint still applies.
- The offline resolver (startup restore, launch-directory admission, branch activation) uses recorded HEAD, then `<remote>/main`, then `<remote>/master`, and writes nothing; only the online add and refresh paths contact the remote and record.
- "Add" means a repository not yet in state reached through the Open or CloneCompletion routes; launch-directory admission stays offline even for a new repository.
- The refresh is `r` on a repository parent row (no new key); the daemon gets `POST /repositories/{key}/refresh-default`. The remote TUI client binding is deferred.

### Decided autonomously
- [Remote query] Q: "Which remote is asked?" → Selected: "Keep today's order: the main branch's upstream remote, then origin" — unchanged existing logic in one function
- [Remote query] Q: "How is the time bound enforced?" → Selected: "Standard library only: spawn git ls-remote, poll try_wait, kill after a fixed bound of about 8 seconds, with GIT_TERMINAL_PROMPT=0 and stdin null; no new dependency" — one private helper and a constant
- [Remote query] Q: "What happens to an answer?" → Selected: "Record it as refs/remotes/<remote>/HEAD with git symbolic-ref only after the target commit verifies, reusing record_remote_head" — reuses the existing write path
- [Fallback] Q: "Is a main or master fallback recorded?" → Selected: "Yes, per DEFR-03; a later explicit refresh corrects it" — same write path, refresh repairs it
- [Stale HEAD] Q: "Remote unreachable while checking a recorded HEAD?" → Selected: "Keep the recorded HEAD and never downgrade it to a guess" — read-only branch of the logic
- [Tests] Q: "Fixture shape" → Selected: "Pushed-shape fixtures (git init plus push -u to a local bare origin.git, no origin/HEAD) resolve through real ls-remote against the bare repo, no mock; the #73 adoption tests are removed or rewritten to assert non-adoption" — tests only

### Claude's Discretion
- Exact wording of the refusal messages, provided they name `git remote set-head <remote> -a` (none resolves) and `git fetch <remote>` (unfetched remote default).

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `resolve_default_branch`, `adopt_tracked_remote_head`, `tracked_upstream`, `record_remote_head`, `verify_commit`, `git_probe`, `upstream_field` in `baude-core/src/git.rs`; `DefaultBranchUnavailable` carries `NoCandidate`, `DanglingTarget`, `MalformedTarget`, `AmbiguousTrackedDefault` (the last becomes dead with #73 removed).
- `git::ManagedScope` and `HeldByOtherWorkspace` from #149 for the cross-workspace refusal.
- Fixture helpers: `GitFixture::remote_head`, `remote_tracking`, `set_main_upstream`, `linked_worktree` in the `git.rs` tests; `baude_core::testing::pushed_repo` and `admission_repo` / `admission_repo_cloned` in `baude/src/app.rs` tests.

### Established Patterns
- Every git call runs as a child `Command` with explicit args and `--end-of-options` where a ref is user-derived; results are commit-verified before use; failures fail closed with a typed error.
- Tests assert on fixture output from real git, never by grepping source (CLAUDE.md).

### Integration Points
- `App::admit_repository` in `baude/src/app.rs` and the daemon admission path in `bauded/src/manager.rs` call `resolve_default_branch`; the explicit refresh action lands in the TUI row actions and, for parity, the daemon API.

</code_context>

<specifics>
## Specific Ideas

- Live audit 2026-11-29: 55 of 58 recorded remote HEADs match the remote; nexia-fulfillment records `Fulfillment-17.18-Release` while the remote says `Fulfillment-17.20-Release`; nexia-fulfillment-database records `main` while the remote says `release-17-20-01`; inbox-zero-local has none recorded. These are the real-world cases DEFR-05 and DEFR-02 must handle.

</specifics>

<deferred>
## Deferred Ideas

None — discussion stayed within phase scope

</deferred>
