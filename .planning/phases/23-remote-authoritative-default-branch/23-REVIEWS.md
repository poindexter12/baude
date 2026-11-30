---
phase: 23
reviewers: [codex]
reviewed_at: 2026-11-30T16:30:39Z
plans_reviewed: [23-01-PLAN.md, 23-02-PLAN.md, 23-03-PLAN.md, 23-04-PLAN.md, 23-05-PLAN.md, 23-06-PLAN.md, 23-07-PLAN.md]
cycle: 2
models:
  codex: "gpt-6.2-sol (reasoning=high)"
model_sources:
  codex: "banner"
---

# Cross-AI Plan Review — Phase 23

<!-- gsd:plan-revision-conflicts:begin -->
## Plan-Revision Conflicts
<!-- gsd:plan-revision-conflicts:end -->

## Codex Review

## 23-01

**Summary.** The read-only proposal and guarded apply are the right split. The write guard needs to distinguish the exact state of `refs/remotes/<remote>/HEAD`, not just the target Git resolves through it.

**Strengths**

- A shared Git command builder fixes a real inconsistency. Discovery strips repository overrides, while `git_probe` inherits them and is used for the symref write. The decoy-repository test checks the ref in both repositories, which is stronger evidence than checking command construction. `baude-core/src/git.rs:103`, `baude-core/src/git.rs:834`, `baude-core/src/git.rs:1214`

**Concerns**

- **HIGH — The stale check misses changes that preserve the resolved target.** Task 3 compares an `Option<String>` from `git symbolic-ref -q`. Exit 1 also means the ref exists but is not symbolic, so a direct ref created while a query is pending can look identical to absence. The default recursive read also hides changes to the immediate target when both chains end at the same ref. These are gaps in the observed state, separate from the acknowledged race between checking and writing. `baude-core/src/git.rs:1023`, `baude-core/src/git.rs:1042`, `baude-core/src/git.rs:1214`. [Git symbolic-ref documentation](https://git-scm.com/docs/git-symbolic-ref)
- **MEDIUM — The decision table omits an exact tracking ref that does not peel to a commit.** It handles a missing or symbolic ref and a verified commit, but not an existing direct ref with a missing or wrong-type object. The current verification helper returns a command result, not a typed distinction between those cases. `baude-core/src/git.rs:921`, `baude-core/src/git.rs:1052`

**Suggestions**

- Capture the immediate ref state as absent, direct, or symbolic, and add apply-time tests for `absent → direct` and an alias change with the same final target. Where the supported Git version permits it, use an expected-old-value symref transaction. Describe the Git 2.39 fallback as best-effort. [Git update-ref documentation](https://git-scm.com/docs/git-update-ref)
- Give an exact but non-commit target an explicit no-write outcome and add a real-Git test for it.

**Risk assessment — HIGH.** The proposed guard can overwrite an intervening Git change even before the acknowledged check-to-write race is considered.

## 23-02

**Summary.** Removing #73 and pinning precedence in a single table is a good design. The table makes real product choices, though, and those choices are not quite what the roadmap currently says.

**Strengths**

- The plan removes both adoption routes. The current implementation checks the main checkout’s tracked branch first, then consults linked worktrees, and either route can write `remote/HEAD`. The inverted tests target both behaviors. `baude-core/src/git.rs:1077`, `baude-core/src/git.rs:1097`, `baude-core/src/git.rs:1140`

**Concerns**

- **MEDIUM — The table and the phase contract read differently.** P1 lets a live preferred remote beat a verified recorded `origin/HEAD`, while P7 lets `upstream/master` beat `origin/main`. The current resolver scans recorded HEADs before calling adoption, and the roadmap presents a single recorded-then-live, `main`-then-`master` order. The new ordering may be right, but it needs an explicit decision. `baude-core/src/git.rs:1021`, `baude-core/src/git.rs:1074`, `.planning/ROADMAP.md:101`, `.planning/ROADMAP.md:109`
- **MEDIUM — The activation test proves a helper can repair the ref, not that the named UI action can.** After refresh corrects HEAD to a branch with no local branch, `w` will refuse. Parent Enter reopens the retained checkout, and ordinary re-admission can preserve that old primary instead of deriving the new one. Calling `ensure_default_worktree` directly in the test skips the gap. `baude-core/src/git.rs:1868`, `baude/src/app.rs:2612`, `baude/src/app.rs:5880`, `baude/src/app.rs:5917`

**Suggestions**

- Ratify P1, P7 and P8 against DEFR-01 and DEFR-03. Build independent online and offline fixtures, or run offline first, so an online apply cannot change the evidence the offline case is meant to test.
- Test the actual `r` → `w` → repair sequence. If repairing this through baude belongs to Phase 24, give users an accurate interim hint instead of promising that reopening the retained primary creates the new branch.

**Risk assessment — MEDIUM.** The adoption removal is well scoped. The open issues affect which branch wins and what users can do when activation refuses.

## 23-03

**Summary.** Process-group isolation, a real controlling-PTY test and bounded storage are solid choices. The proposed loop does not yet enforce the deadline it advertises.

**Strengths**

- The PTY test proves its parent can open `/dev/tty` before checking that Git’s SSH child cannot. The signal-before-reap design also builds on existing process-group and signal-ordering code rather than relying on a child-only kill. `baude-core/src/meta.rs:2122`, `baude-core/src/session.rs:846`, `baude-core/src/session.rs:879`

**Concerns**

- **HIGH — The loop can miss both the deadline and cancellation.** Task 1 drains every available byte before checking the leader or time. A continuously readable pipe can delay those checks even though the buffer stops growing. The `Exited` branch also accepts output before testing the deadline, so an answer first observed after expiry can win. The proposed two-second-late test exercises a sleeping child, not either boundary. `baude-core/src/git.rs:834`, `baude-core/src/git.rs:921`, `23-03-PLAN.md:126`, `23-03-PLAN.md:207`
- **MEDIUM — The explicit query is bounded, but other resolver subprocesses are not.** `verify_commit` runs `rev-parse …^{commit}` through a blocking command. In a partial clone, missing-object lookup can trigger a promisor fetch outside the query deadline, including on a route described as offline. The plan needs to verify no-lazy-fetch behavior on its supported Git versions. `baude-core/src/git.rs:834`, `baude-core/src/git.rs:921`. [Git partial-clone design](https://git-scm.com/docs/partial-clone), [Git no-lazy-fetch option](https://git-scm.com/docs/git#Documentation/git.txt---no-lazy-fetch)

**Suggestions**

- Limit pipe reads per iteration, check cancellation and time before accepting an exit result, and add tests for continuous output and an exit first observed after the deadline.
- Test the no-network contract with a missing-object promisor fixture. State separately what is bounded for the network query and what is bounded for a full resolution or quit.

**Risk assessment — HIGH.** The deadline is a phase requirement and a dependency of the TUI quit path. The current tests could pass without proving it.

## 23-04

**Summary.** A transient add row and a proposal-only worker fit the TUI. Completion still needs a stronger identity check and a clear policy for writes outside the main state file.

**Strengths**

- Polling alongside pending clones fits the existing event loop. Checking the actual state file after `save()` and `kill_all()` follows the production quit sequence and tests more than the transient UI. `baude/src/app.rs:5323`, `baude/src/app.rs:6648`, `baude/src/main.rs:619`

**Concerns**

- **HIGH — The stale-add fixture replaces the repository at the same path, which the proposed identity guard cannot distinguish.** Discovery returns a canonical common-directory *path*. A fresh `git init` at the original location typically gives the same `.git` path. The fixture may reject the result only because the replacement lacks the target ref. If the worker returns a resolution error, the proposed error arm can instead save an unavailable parent for the replacement. The success arm also passes a path to admission, which discovers again. `baude-core/src/git.rs:525`, `baude-core/src/git.rs:565`, `baude/src/app.rs:2515`, `23-04-PLAN.md:134`, `23-04-PLAN.md:224`
- **MEDIUM — A pending add can already change durable suppression.** `begin_online_add` lifts suppression before the worker starts. That calls a locked write when an entry exists, so quitting leaves no repository row but can still leave a removal decision cleared. This may be intentional, but “nothing durable until completion” is not accurate. `baude/src/app.rs:2508`, `baude-core/src/suppression.rs:109`, `baude/src/main.rs:621`

**Suggestions**

- Test a same-path replacement with the same branch and tracking refs, on both successful and failed query completions. Carry an identity that distinguishes directory replacement, and pass the validated snapshot into admission instead of resolving the path again.
- Either defer the suppression lift until validated completion or document the immediate effect and assert it in the quit test. Also add a completion test where persistence becomes blocked after dispatch, before the Git write.

**Risk assessment — HIGH.** The existing stale-path test does not prove that a proposal belongs to the repository that receives it.

## 23-05

**Summary.** The lock split and commit reservation fit the daemon. The capacity check limits running queries, but it is too late to limit scheduled blocking work.

**Strengths**

- The daemon already runs slow removal work outside the manager lock. Reusing its reservation for the short commit stage provides real coordination with removal and plain admission, while letting removal proceed during the network wait. `bauded/src/api.rs:230`, `bauded/src/manager.rs:1422`, `bauded/src/manager.rs:2367`

**Concerns**

- **MEDIUM — Duplicate and excess requests are scheduled before they are refused.** Task 1 calls `spawn_blocking` and acquires the slot inside that closure. The four-slot limit caps Git queries, but every rejected request still submits blocking work. The PID-file test proves a second SSH process did not start, not that the request was refused before scheduling. `bauded/src/api.rs:206`, `23-05-PLAN.md:112`, `23-05-PLAN.md:113`
- **MEDIUM — The removal result is pinned only when the query produces a proposal.** If the remote instead returns an unfetched branch, returning the resolution error before commit admission can yield `409` for a repository already removed, despite the promised `404`. The planned overlap fixture takes only the successful fallback path. `bauded/src/manager.rs:1422`, `23-05-PLAN.md:113`

**Suggestions**

- Acquire the slot before `spawn_blocking` and move its guard into the closure. Specify whether removal takes precedence over resolution errors and test the unfetched/removal overlap.
- When spawning request tasks in tests, explicitly propagate fixture redirects into the spawned task. Capturing them inside the handler only preserves what is already installed on that thread. `baude-core/src/testing.rs:86`, `baude-core/src/testing.rs:101`, `bauded/src/api.rs:210`

**Risk assessment — MEDIUM.** The mutation model is sound, but the scheduling guarantee and the stale-error response are stronger than the proposed implementation.

## 23-06

**Summary.** The `r` binding and the completion-time persistence gate fit the existing TUI. The failed-add repair path contains a concrete reservation conflict, and the health reconciliation does more than the plan claims.

**Strengths**

- A separate repository-parent flag is the right discriminator. Parent rows inherit a child capability, so using `ActionKind::Unavailable` or the capability alone would also change `r` for some checkout rows. `baude/src/hierarchy.rs:490`, `baude/src/hierarchy.rs:549`, `baude/src/app.rs:6097`

**Concerns**

- **HIGH — Failed-add repair blocks its own reopen.** `complete_refresh` holds a mutation reservation through `admit_with`. Admission ends in `ensure_primary`, which calls `reopen_checkout`, which requests a reopen reservation for the same repository. The registry rejects that while the mutation guard is held. The proposed repair test can still pass if it inspects only the in-memory row and health, not the saved row or the reopen outcome. `baude/src/app.rs:2722`, `baude/src/app.rs:3140`, `baude/src/app.rs:3157`, `baude-core/src/lifecycle.rs:2844`, `baude-core/src/lifecycle.rs:2861`
- **MEDIUM — `reconcile_primary` is not health-only.** `PrimaryDefault` rows currently follow branch drift. Reconciliation can rewrite `observed_branch` and the retained session branch after an external switch. The no-switch tracer does not prove the plan’s stronger promise that refresh never rewrites the existing row. `baude/src/app.rs:3310`, `baude-core/src/lifecycle.rs:506`, `baude-core/src/lifecycle.rs:529`, `baude-core/src/lifecycle.rs:596`

**Suggestions**

- Separate checkout derivation and checked persistence from reopening, or pass the existing reservation through a dedicated path without reacquiring it. Reload state in the repair test and assert the intended runtime outcome.
- Add a switch-during-refresh case and decide explicitly whether Phase 23 refresh should observe the drift or leave the saved branch untouched. In the save-failure test, assert the Git ref as well as memory so the test documents which effects can remain committed.

**Risk assessment — HIGH.** The prescribed repair path can leave the user looking at an in-memory success that was not saved.

## 23-07

**Summary.** The documentation and hint work is worthwhile. It should describe what each entry point actually does and directly verify the rendered help, not just the returned strings.

**Strengths**

- Separating offline and online behavior will make the feature easier to predict. The status hint already has distinct remote and narrow-layout branches, and the existing help render test checks the closing line for clipping. The phase gates also exercise more than Rust unit tests, including PWA suites and test-leftover checks. `baude/src/ui.rs:1524`, `baude/src/ui.rs:3215`, `scripts/gate.sh:79`, `scripts/gate.sh:168`

**Concerns**

- **MEDIUM — The proposed README overstates the offline behavior.** Plain daemon/PWA admission creates a session without assigning `PrimaryDefault`. Local offline admission and branch activation can create worktrees and save rows. “Writes nothing” applies to **default resolution**, not those whole operations. Likewise, remote silence keeps a verified recorded HEAD before falling back to `main` or `master`. `bauded/web/app.js:588`, `bauded/src/manager.rs:2580`, `baude/src/app.rs:2661`, `baude-core/src/git.rs:1883`
- **LOW — The focused verification misses the existing help clipping test.** The modal has a fixed height of 45 rows, and `test(help_modal)` does not select `help_overlay_lists_shift_enter`. Adding a line without adjusting the fixed height can clip the closing instruction and only be caught later by the full gate. `baude/src/ui.rs:2470`, `baude/src/ui.rs:3221`, `23-07-PLAN.md:97`

**Suggestions**

- Describe daemon/PWA first adds as not querying or assigning a default in Phase 23. Describe the resolver’s ref writes separately from the caller’s worktree and state writes. Use the ratified precedence table for the README, and name detached and unborn main checkouts as Phase 23 exceptions. `baude-core/src/git.rs:956`, `baude-core/src/git.rs:993`
- Update the modal height and render fixture together, and include the existing closing-line test in the focused command.

**Risk assessment — LOW.** The remaining risks are inaccurate expectations and a readily testable layout regression.

## Overall recommendation

**Revise before execution.** Keep the wave structure, the proposal/apply split and the real-Git fixtures. The priority fixes are the exact ref-state guard in 23-01, the deadline loop in 23-03, same-path repository replacement in 23-04, and the nested reservation in 23-06. Ratify the two-remote precedence before implementing the table or documenting the order.

I reviewed all seven plans against the current source. I did not modify the repository or run the build and test gates.

---

## Consensus Summary

This is convergence cycle 2. The cycle 1 review is in git history at `5f41fd3`. One reviewer, Codex, ran this cycle, so there is no cross-reviewer consensus. The review is source-grounded: it reads the repo, cites `file:line` throughout and covers all 7 plan ids. Its verdict is still **revise before execution**, but the findings are narrower than in cycle 1. None of the cycle 1 HIGHs came back. These cycle 1 contracts are now in the plans: `scoped_git` and the decoy test, `exact_tracking_ref`, one precedence table, the `waitid(WNOWAIT)` signal-before-reap step with no reader threads, the proposal and apply split, keeping pending adds out of durable state, the commit-time reservation in the daemon, and health coming from `reconcile_primary`. Codex named several of them as strengths. The new HIGHs are second-order gaps inside those mechanisms.

### Agreed Strengths
Only one reviewer ran, so this is not cross-reviewer agreement:
- `scoped_git` plus the decoy-repository child-process test (23-01).
- Both #73 adoption routes are removed, and inverted tests cover both (23-02).
- A real controlling-PTY test, and signal-before-reap built on existing process-group code (23-03).
- Tick polling beside pending clones, and the quit test checks the real state file (23-04).
- The commit-stage reservation reuses removal's coordination (23-05).
- A separate repository-parent discriminator for `r` (23-06).
- The README keeps offline and online modes apart (23-07).

### Agreed Concerns
No concern was raised by two or more reviewers, because only one ran. The HIGH concerns are:
- 23-01: the apply-time stale check compares `symbolic-ref -q` output, which reports exit 1 for both an absent ref and a direct (non-symbolic) ref. It also follows symref chains, so an intervening `absent → direct` change or an alias change that keeps the same final target goes undetected.
- 23-03: the poll loop drains every available byte before it checks the leader or the deadline, so a continuously readable pipe can starve both the deadline and cancellation. The `Exited` branch accepts an answer without checking the deadline first.
- 23-04: the stale-add identity guard compares canonical common-dir paths. A `git init` at the same path yields the same path, so `stale_add_completion_records_nothing` does not prove what it claims. The success path also passes a path to admission, which runs discovery again.
- 23-06: on failed-add repair, `complete_refresh` holds a `reserve()` mutation reservation through `admit_with` → `ensure_primary` → `reopen_checkout`, whose `reserve_reopen` returns `Busy` for that repository. `ensure_primary` maps `Busy` to `Ok(None)`, so the reopen silently never happens.

### Divergent Views
None (single reviewer).

### Verification coverage (orchestrator source-grounding spot check)
I checked each HIGH against the plans and the source and confirmed all four:
- 23-01: `baude-core/src/git.rs:1024-1036`. The recorded-HEAD read is `symbolic-ref -q`, and exit 1 is treated as Missing. `23-01-PLAN.md:147,249` keep that handling and compare only the observed target in apply.
- 23-03: `23-03-PLAN.md:126` says "read every available byte from each still-open pipe" before `observe_leader`. On Exited it drains, cleans up and stops, with no deadline check.
- 23-04: `baude-core/src/git.rs:525-570`. The common dir is the canonicalized path from `rev-parse --git-common-dir`. `23-04-PLAN.md:174` builds the stale fixture by renaming aside and running `git init` at the same path.
- 23-06: `23-06-PLAN.md:121,205` hold `reserve(repository)` to the end of `complete_refresh` and call `admit_with` there. `baude/src/app.rs:2724` calls `ensure_primary`. `baude/src/app.rs:3140-3157` calls `reserve_reopen`, and `baude-core/src/lifecycle.rs:2855-2866` returns `Busy` while any other reservation is held. `ensure_primary` maps `Busy` to `Ok(None)` at `baude/src/app.rs:3143`.

I did not trace the MEDIUM and LOW citations.
