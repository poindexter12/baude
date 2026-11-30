---
phase: 23
reviewers: [codex]
reviewed_at: 2026-11-30T15:49:30Z
plans_reviewed: [23-01-PLAN.md, 23-02-PLAN.md, 23-03-PLAN.md, 23-04-PLAN.md, 23-05-PLAN.md, 23-06-PLAN.md]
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

I reviewed all six plans against the current Rust source, fixtures, and phase documents. This is a review of proposed changes, not a report of passing tests. I ran read-only Git checks, but did not run either implementation gate.

## 23-01

**Summary.** The resolver split and real-Git tests are a good foundation. The part I would revise before implementation is the boundary between a remote answer, an exact local ref, and authorization to write the symref.

**Strengths**

- The pushed fixture exercises the right starting state. It initializes a real bare remote and ends with `push -u`, without manufacturing `origin/HEAD`. The existing shape guard independently checks that the symref is absent. `baude-core/src/testing.rs:614–624`, `baude-core/src/git.rs:4164–4186`.
- The plan retains the existing argument-vector write and checks the target before writing. Separating the query outcome from the selected branch also gives the UI something more useful to report than “success.” `baude-core/src/git.rs:921–937`, `baude-core/src/git.rs:1205–1229`.

**Concerns**

- **HIGH — Discovery and the planned write can address different repositories.** Discovery explicitly clears `GIT_DIR`, `GIT_COMMON_DIR`, and related overrides. `git_probe`, which the plan reuses for verification and recording, inherits them. The proposed raw `ls-remote` command does too. `-C` does not undo those overrides, so identifying a repository through discovery does not prove the subsequent commands operate on it. `baude-core/src/git.rs:103–122`, `baude-core/src/git.rs:834–847`, `baude-core/src/git.rs:1214–1228`.
- **HIGH — A valid ref name is not necessarily a valid write target.** The proposed validation accepts the fully qualified name `refs/remotes/origin/HEAD`, which I confirmed with read-only `git check-ref-format`. If the advertised branch is literally `HEAD` and the recorded symref already resolves, the commit probe can verify the old target through that alias. The proposed writer would then attempt to point the symref at itself. The existing probe proves that an expression peels to a commit, not that the named tracking ref is an independent target. `baude-core/src/git.rs:921–937`, `baude-core/src/git.rs:1042–1063`, `baude-core/src/git.rs:1214–1222`.
- **MEDIUM — The inherited preamble refuses detached main checkouts before reading a valid remote HEAD.** This is existing behavior with a test, but it conflicts with a literal reading of “whatever branch the main checkout or any worktree is on.” Decide whether detached and unborn main checkouts remain explicit exceptions rather than letting the old test decide the new contract. `baude-core/src/git.rs:944–1002`, `baude-core/src/git.rs:4360–4375`, `.planning/ROADMAP.md:109`.

**Suggestions**

- Reuse one repository-scoped command builder for discovery, lookup, query, and recording. Test with an inherited Git override pointing at a second fixture.
- Require exact tracking-ref existence before peeling to a commit, reject the symref destination as its own target, and add a no-write regression for that case.
- Keep the production online entry point private until it actually enforces the deadline. The temporary blocking tracer has no production caller, so there is no need to publish a `within` API in Wave 1.

**Risk assessment — HIGH.** The plan adds a new path that writes users’ Git metadata, and its repository and ref checks do not yet prove that the write is safe.

## 23-02

**Summary.** Removing #73 and keeping offline fallback read-only is the right change. The plan needs a single precedence contract across both remotes and a test fixture that survives the new fallback behavior.

**Strengths**

- The deletion targets the actual adoption mechanism. The current function first checks the main checkout’s tracked branch, then scans linked worktrees and can record the sole candidate. The proposed negative tests cover both routes. `baude-core/src/git.rs:1097–1143`, `baude-core/src/git.rs:4194–4198`.
- Testing offline and online against the same unreachable fixture isolates the intended difference in writes. The fixture creates the tracking ref without creating either the remote repository or its HEAD symref. `baude-core/src/git.rs:3888–3910`, `baude-core/src/git.rs:4164–4186`.

**Concerns**

- **HIGH — Multi-remote precedence is still ambiguous.** Current resolution scans recorded HEADs before considering weaker evidence. The new online loop can instead choose a live `upstream` answer before it knows that `origin` has a verified recorded HEAD. A malformed preferred HEAD can also short-circuit the loop. Separate tests for “upstream comes first” and “keep recorded when silent” do not decide which authority wins when they disagree. `baude-core/src/git.rs:1005–1075`, `.planning/ROADMAP.md:101–113`.
- **MEDIUM — The Wave 1 non-UTF-8 test can fail when Wave 2 adds fallback.** It expects no recorded HEAD after an invalid answer, but its pushed shape retains a valid name-fallback ref if built on `main`. Treating the answer as `NoSymref` then permits exactly the write the test prohibits. `baude-core/src/testing.rs:614–624`, `.planning/phases/23-remote-authoritative-default-branch/23-01-PLAN.md:160`, `.planning/phases/23-remote-authoritative-default-branch/23-02-PLAN.md:97`.
- **MEDIUM — Offline lookup success does not imply worktree activation success.** The new fallback can verify `origin/main` or `origin/master`, but activation of a new branch still requires the corresponding local branch. The pushed-on-`main` fixture already has that local branch, so it will not expose the gap. `baude-core/src/git.rs:1866–1879`, `baude-core/src/testing.rs:614–624`.

**Suggestions**

- Specify outcomes for `upstream` live vs. `origin` recorded, `upstream` malformed vs. `origin` recorded, and `upstream/master` vs. `origin/main`. Turn those cases into one table-driven test.
- Use a pushed `trunk` fixture for the non-UTF-8 no-write case, or assert that only the valid name fallback is recorded.
- Test activation with a tracking ref but no local default branch. Either support that shape deliberately or document the refusal and which phase owns the change.

**Risk assessment — HIGH.** The unresolved precedence can alter the selected default, and the test suite can pass on fixtures that already have the local branch real users may lack.

## 23-03

**Summary.** The separate session and shared deadline are sound. The proposed cleanup order and pipe ownership need revision before the plan can promise bounded execution and safe process teardown.

**Strengths**

- `setsid` has a direct in-tree analogue, and the zombie-aware liveness check follows the existing test convention. Requiring the Linux gate is appropriate for this change. `baude-core/src/meta.rs:2117–2133`, `baude-core/src/testing.rs:1468–1483`, `CLAUDE.md:6–10`.

**Concerns**

- **HIGH — Normal-exit cleanup signals a numeric group after reaping its leader.** On Unix, `Child::try_wait()` reaps on `Some`. The next planned step sends `SIGKILL` to the old numeric PGID. If the original group has emptied, the ID is no longer pinned. This is weaker than the repo’s existing process-group code, which checks identity before signaling. `.planning/phases/23-remote-authoritative-default-branch/23-03-PLAN.md:106–109`, `baude-core/src/session.rs:846–864`.
- **HIGH — Timing out on the receiver does not stop the reader.** Two detached `read_to_end` threads can remain blocked if an escaped descendant holds a pipe. The buffers also have no size limit. The proposed stderr-holder double stays inside the original group, so it proves group cleanup but not the escaped-descriptor case. `.planning/phases/23-remote-authoritative-default-branch/23-03-PLAN.md:101–109`.
- **MEDIUM — The no-TTY test can pass without actually detaching.** The plan acknowledges that CI may start with no controlling terminal. The environment assertions prove the flags were passed, not that a process launched from a real controlling PTY lost access to it. `.planning/phases/23-remote-authoritative-default-branch/23-03-PLAN.md:139–142`, `baude-core/src/meta.rs:2117–2133`.

**Suggestions**

- Observe exit without releasing the leader’s identity, clean up the owned group, then reap. Define cleanup for cancellation and wait errors, not only the happy path and timeout.
- Use bounded, deadline-aware pipe reads that actually stop. Test an out-of-group pipe holder with fixture-owned cleanup, a late answer, and a query launched from a controlling PTY.

**Risk assessment — HIGH.** The proposed implementation can return within the caller’s deadline while leaving resources behind, and its post-reap signal is unsafe to treat as identity-checked.

## 23-04

**Summary.** Reusing the background-clone pattern is a good fit for `n` and `c`. The worker should return evidence for admission to apply. It should not mutate the repository and then ask admission to rediscover what to do.

**Strengths**

- The route split is at the right seam. The current code discovers the repository, forwards to the daemon if configured, and only then admits locally. The existing clone worker and tick provide a workable model for keeping network work off the UI thread. `baude/src/app.rs:5314–5324`, `baude/src/app.rs:6610–6627`, `baude/src/app.rs:6645–6673`.

**Concerns**

- **HIGH — A discarded result can already have changed Git, and a second lookup can select a different branch.** The worker records HEAD before the poll checks whether the row still exists. On success the poll calls admission with the original path, which rediscovers the repository and chooses a default again. Removal, path replacement, or a switch that changes the preferred upstream can make the completion stale or make the displayed summary disagree with the row. `.planning/phases/23-remote-authoritative-default-branch/23-04-PLAN.md:113–115,154–155`, `baude/src/app.rs:2515–2535,2568–2570`, `baude-core/src/git.rs:1005–1019`.
- **HIGH — Normal quit can persist a half-admission and leave its query alive.** The pending parent is inserted into the durable state vector. On exit, `main` unconditionally calls `app.save()`, which clones that state, and `kill_all()` only visits runtime sessions. The plan’s “no saved row” and “at most eight seconds” assumptions therefore do not follow from the code. `baude/src/main.rs:619–623`, `baude/src/app.rs:2070–2103,5517–5521`, `.planning/phases/23-remote-authoritative-default-branch/23-04-PLAN.md:234`.
- **MEDIUM — Folder scoping can hide the resolving row and the failed-add repair target.** The renderer only sees visible rows, and scoped parents are included through an in-context checkout child. The pending and failed-add parents are intentionally childless. `baude/src/ui.rs:424–430,450–466`, `baude/src/hierarchy.rs:249–277`.

**Suggestions**

- Return a read-only resolution proposal, revalidate repository identity and request ownership, then record and derive from that result. Exercise real `D` removal while a query is pending and assert both durable state and Git refs.
- Keep pending adds out of durable state until completion, or model a restartable pending state explicitly. Cancel and reap on orderly quit. Test the resolving and refused rows with folder scoping enabled.

**Risk assessment — HIGH.** The single-remote happy path is well covered, but the planned handoff can create state or mutate Git after the original admission is no longer valid.

## 23-05

**Summary.** The endpoint is a reasonable Phase 23 deliverable and does not need a PWA control. The lock split is necessary, but the plan copies the unlocked portion of removal without copying the reservation that makes it safe.

**Strengths**

- `/rows` uses the manager lock, so a concurrent `/rows` request is a meaningful check for this design. The endpoint also uses the existing durable repository key from `/rows` rather than taking a caller-supplied path. `bauded/src/api.rs:200–217,313–317`, `bauded/src/manager.rs:1932–1959`.

**Concerns**

- **HIGH — Refresh can race removal, activation, and other refreshes.** The proposed handler copies a path and releases the lock before a mutating resolver runs. Existing removal holds a repository reservation through its unlocked stage precisely to exclude competing mutations. The planned lookup also omits the saved common-dir identity, so a replaced path can redirect refresh to a different repository. `.planning/phases/23-remote-authoritative-default-branch/23-05-PLAN.md:101–102`, `bauded/src/manager.rs:1400–1428,1871–1877`, `baude-core/src/repository.rs:338`.
- **MEDIUM — The proposed error response does not meet its own redaction claim.** Discovery errors can include raw stderr, and resolver `UnsupportedCommand` formats `detail` populated from stderr. Sanitizing the success summary does not sanitize the planned `409` bodies. `baude-core/src/git.rs:54–77,824–827,871–881`, `.planning/phases/23-remote-authoritative-default-branch/23-05-PLAN.md:102,169`.
- **MEDIUM — The concurrency test can pass before the query has started.** The fixed 200 ms sleep is not proof that refresh reached the SSH child. `/rows` could return while the task is still queued. `bauded/src/api.rs:313–317`, `.planning/phases/23-remote-authoritative-default-branch/23-05-PLAN.md:134`.

**Suggestions**

- Capture the saved identity and use a per-repository reservation or an equivalent stale-result check at commit. Coalesce or refuse duplicate refreshes and bound aggregate work before scheduling it.
- Wait for the fixture’s SSH-start signal before issuing `/rows`. Add removal-overlap and redaction tests, and map public errors to safe typed messages.
- Explicitly document that daemon/PWA first add remains offline in this phase. The PWA uses `POST /sessions`, and plain daemon admission assigns `Main` or `ManagedBranch`, never `PrimaryDefault`. `bauded/web/app.js:581–591`, `bauded/src/api.rs:337–345`, `bauded/src/manager.rs:2573–2599`.

**Risk assessment — HIGH.** Releasing the manager lock solves responsiveness, but it does not by itself preserve the authority to write after the lock is released.

## 23-06

**Summary.** `r` on repository parents is a good fit and preserves child retry and remote restart. The plan correctly leaves existing row movement to Phase 24. It needs to distinguish a successful metadata refresh from a repaired checkout.

**Strengths**

- The proposed parent discriminator solves a real keymap problem. `ActionKind::Unavailable` merges unavailable parents, checkouts, and standalones, but `ActionSelection` still knows which is which. The current `r` dispatch provides a clear place to preserve child retry and remote restart. `baude/src/hierarchy.rs:54–115`, `baude/src/app.rs:409–416`.

**Concerns**

- **HIGH — A verified remote ref does not make an existing checkout healthy.** The plan sets the parent `Available` whenever the worker succeeds and a `PrimaryDefault` exists. Today `reconcile_primary` derives parent health from the checkout’s actual repository and path reconciliation. A missing or protected checkout can therefore still be unusable after a successful metadata refresh. `.planning/phases/23-remote-authoritative-default-branch/23-06-PLAN.md:115`, `baude/src/app.rs:3307–3331`.
- **MEDIUM — The persistence guard is checked at dispatch, but the mutation finishes later.** The flags can change during the query. The planned completion mutates health before saving, and `save_durable(&self)` does not set `persistence_dirty` or roll back changed memory on failure. Existing lifecycle paths explicitly handle both. `baude/src/app.rs:6106–6117,2180–2182,2945–2959`, `.planning/phases/23-remote-authoritative-default-branch/23-06-PLAN.md:113–115,152`.
- **MEDIUM — Refresh can lift removal suppression as a side effect.** On success without a primary, refresh calls ordinary admission with the main path. Admission explicitly lifts suppression before checking whether a primary was removed. That is right for deliberately reopening a path, but `r` is presented as refreshing metadata. `baude/src/app.rs:2515–2521,2627–2649`, `.planning/phases/23-remote-authoritative-default-branch/23-06-PLAN.md:114–115`.

**Suggestions**

- Preserve checkout-derived health unless reconciliation actually clears it. Test successful metadata correction with an existing missing or protected primary, and verify the row stays put and remains unavailable.
- Recheck persistence and repository ownership before applying a completion. Reuse the checked save and rollback convention. Distinguish a failed add that `r` may repair from a deliberately removed primary that `r` must leave alone.
- Describe the two modes separately in the README. Offline uses local evidence only. Online checks the remote even with a recorded HEAD, can correct it, and can report a correction without moving an existing row in Phase 23.

**Risk assessment — HIGH.** The key binding is low risk. The completion path can misreport health, bypass a removal decision, or leave memory and durable state out of sync.

## Overall recommendation

**Revise before execution.** Keep the six-plan scope and the parallel TUI and daemon wave, but settle three contracts first:

1. **Authority.** Define multi-remote precedence and what counts as an exact, writable tracking ref.
2. **Process ownership.** Make the deadline cover query cleanup and cancellation without detached readers or signaling a reaped group.
3. **Commit ownership.** Return the network answer without writing, then let the caller revalidate identity and apply it under the appropriate reservation and persistence rules.

Those changes preserve the background UI and lock-split daemon design while addressing the failures the current happy-path fixtures would miss.

---

## Consensus Summary

One reviewer (Codex) ran this cycle, so there is no cross-reviewer consensus. Its review is source-grounded (it cites `file:line` throughout and reads the repo) and covered all 6 plan ids. Its overall verdict is **revise before execution**, and it rated every plan HIGH risk. Three contracts need settling first: (1) authority, meaning multi-remote precedence and what counts as an exact, writable tracking ref; (2) process ownership, meaning a deadline that covers query cleanup with no detached readers and no signal to a reaped group; (3) commit ownership, meaning the worker returns a read-only proposal and the caller revalidates identity, then writes under the right reservation and persistence rules.

### Agreed Strengths
Single reviewer, so these are not cross-reviewer agreement:
- The resolver split, real-Git fixtures and the argument-vector write are kept (23-01).
- #73 adoption is deleted at the real mechanism (23-02).
- `setsid` follows the in-tree `meta.rs` analogue, and the Linux gate is required (23-03).
- Reusing the background-clone worker pattern for `n`/`c` fits (23-04).
- `/rows` takes the manager lock and the endpoint uses the durable repository key (23-05).
- The `r` parent discriminator preserves child retry and remote restart (23-06).

### Agreed Concerns
No concern was raised by two or more reviewers, because only one ran. The HIGH concerns are:
- 23-01: `git_probe` and raw `ls-remote` inherit `GIT_DIR`/`GIT_COMMON_DIR` while discovery strips them, so the write can target a different repository.
- 23-01: validation accepts `refs/remotes/<r>/HEAD` as a target, which allows a self-referential symref write.
- 23-02: multi-remote precedence between a live `upstream` answer and a recorded `origin` HEAD is undefined.
- 23-03: after `try_wait` reaps the leader, the plan sends SIGKILL to the numeric PGID; detached unbounded pipe readers can outlive the deadline.
- 23-04: the worker records HEAD before staleness is checked, and admission rediscovers the default, so a stale or divergent completion is possible. The pending parent is written to durable state and saved on quit.
- 23-05: refresh releases the lock without a repository reservation, so it can race removal or activation, and it omits the common-dir identity check.
- 23-06: a successful refresh marks the parent `Available` even when the checkout is missing or protected.

### Divergent Views
None (single reviewer).

### Verification coverage (orchestrator source-grounding spot check)
I checked these claims against the source and confirmed each one:
- `baude-core/src/git.rs:103-122`: `git_bytes` strips the `GIT_*` overrides.
- `baude-core/src/git.rs:834-847`: `git_probe` does not strip them (23-01 HIGH).
- `.planning/phases/23-remote-authoritative-default-branch/23-03-PLAN.md:108`: after a normal exit the plan sends SIGKILL to the same negative pgid once `try_wait` has reaped the leader (23-03 HIGH).
- `baude/src/main.rs:619-621`: `app.save()` runs unconditionally on quit.
- `23-04-PLAN.md:113`: `begin_online_add` calls `ensure_repository_row` (23-04 HIGH).
- `bauded/src/manager.rs:1400-1428`: removal holds a repository reservation across its unlocked stage (23-05 HIGH).
- `baude/src/app.rs:3307-3331`: parent health derives from checkout reconciliation (23-06 HIGH).

I did not trace the remaining MEDIUM citations.
