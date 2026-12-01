---
phase: 23
reviewers: [codex]
reviewed_at: 2026-11-30T17:10:15Z
plans_reviewed: [23-01-PLAN.md, 23-02-PLAN.md, 23-03-PLAN.md, 23-04-PLAN.md, 23-05-PLAN.md, 23-06-PLAN.md, 23-07-PLAN.md]
cycle: 3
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

**Summary.** The proposal/apply split is sound, and the non-commit case from cycle 2 is resolved in the plan. The stale-write finding is only partially resolved. The new tests catch changes made before apply starts, but the proposed transaction does not always compare the immediate ref type once Git takes the lock.

**Strengths**

- `ObservedHead` distinguishes absence, a direct OID, and a first-link symbolic target. That fixes the original ambiguity in the recursive `symbolic-ref -q` read. The absent-to-direct and alias-swap tests exercise the right apply-time cases, and the non-commit fixture covers both keep and refuse without writing. `baude-core/src/git.rs:1024–1069`, `23-01-PLAN.md:165`, `23-01-PLAN.md:214–221`, `23-01-PLAN.md:263–268`

**Concerns**

- **HIGH — Git’s expected-old OID is not an expected-old ref type.** With the files backend, `symref-update … oid …` can compare the *resolved OID* of a symbolic ref even with `--no-deref`. A direct ref replaced by a symref to the same commit after the apply reread can still be overwritten. The planned transaction test covers expected-symbolic and expected-absent, not expected-direct. `23-01-PLAN.md:268`, `23-01-PLAN.md:280`. [Git 2.54 files backend](https://github.com/git/git/blob/v2.54.0/refs/files-backend.c#L2556-L2580)
- **MEDIUM — The decision and its baseline can disagree.** The proposal reads the recursively resolved target, then separately reads the immediate ref. An edit between those commands can pair an old decision with a new baseline. A downstream alias can also move while the first link and the previously selected tracking ref both remain unchanged, letting a no-write proposal return a branch the offline resolver no longer selects. `baude-core/src/git.rs:1024–1056`, `23-01-PLAN.md:165`, `23-01-PLAN.md:276–280`

**Suggestions**

- Add a transaction-level direct-to-symbolic same-OID case. If Git cannot enforce that type transition, refuse conversion of an existing direct HEAD or explicitly narrow the guarantee. Tie the decision to the observed state and revalidate any resolved alias target the proposal relies on. `23-01-PLAN.md:165`, `23-01-PLAN.md:268`, `23-01-PLAN.md:280`

**Risk assessment — HIGH.** The plan still overstates when a concurrent Git edit is protected.

## 23-02

**Summary.** Cycle 2’s precedence finding is resolved. P1, P7, and P8 have an explicit decision that matches the revised roadmap, and the independent fixtures avoid contaminating the offline case. The activation finding is resolved for the normal tracking-ref-only case. Automatic repair is explicitly deferred to Phase 24.

**Strengths**

- Independent online and offline fixtures plus a separate post-apply round trip distinguish precedence from convergence. This is a meaningful improvement over using the same mutated repo for both expectations, and it covers the change from the old recorded-HEAD loop and adoption call. `.planning/ROADMAP.md:101–113`, `baude-core/src/git.rs:1021–1079`, `23-02-PLAN.md:200–213`
- The new repair test executes the command it tells the user to run. The old reopen advice could leave the retained primary on its prior branch. `baude/src/app.rs:2612–2624`, `baude-core/src/git.rs:1866–1879`, `23-02-PLAN.md:151`

**Concerns**

- **MEDIUM — The new repair command does not work in every accepted shape.** Activation maps an unsuccessful commit check to “missing,” even if the local ref exists but its commit cannot be read. Creating the same branch will not repair that. Also, a verified ref under `refs/remotes/` need not be mapped by a configured fetch refspec, which Git requires for explicit `--track`. `baude-core/src/git.rs:1866–1879`, `23-02-PLAN.md:110`, `23-02-PLAN.md:160`. [Git branch validation](https://github.com/git/git/blob/v2.39.5/branch.c#L484-L519)

**Suggestions**

- Separate a missing local ref from an existing but unverifiable one. Keep `--track` for mapped tracking refs and give truthful advice for unmapped refs. Also update the old recorded-first wording still in `23-CONTEXT.md:9` and `23-02-PLAN.md:261`. `baude-core/src/git.rs:921–937`, `23-02-PLAN.md:160`

**Risk assessment — MEDIUM.** The default-selection contract is ready. The remaining gap is what users are told when activation refuses.

## 23-03

**Summary.** Cycle 2’s pipe-starvation and late-exit findings are resolved in the proposed loop and tests. The plan now distinguishes the network deadline from local command time. The offline transport concern remains partially resolved because the proposed Git configuration is not a hard transport deny.

**Strengths**

- One bounded read per pipe per iteration, cancellation and deadline checks before accepting exit, and a capped final drain address distinct failure modes. The flood and delayed-first-observation tests exercise the boundaries the previous sleeping-child test missed. `baude-core/src/git.rs:834–847`, `23-03-PLAN.md:130–138`, `23-03-PLAN.md:225–228`

**Concerns**

- **HIGH — `protocol.allow=never` is only a default.** On the Linux gate’s Git 2.39.5, a protocol-specific allow rule takes precedence, as does an inherited `GIT_ALLOW_PROTOCOL`. The proposed fixture tests neither override, and its `cat-file` check should not rely on `GIT_NO_LAZY_FETCH` alone on that baseline. An offline commit lookup could still contact a promisor outside the deadline. `baude-core/src/git.rs:921–937`, `23-03-PLAN.md:179–185`. [Git 2.39.5 transport policy](https://github.com/git/git/blob/v2.39.5/transport.c#L930-L981), [Git 2.39.5 command documentation](https://github.com/git/git/blob/v2.39.5/Documentation/git.txt)

**Suggestions**

- Set an explicitly empty `GIT_ALLOW_PROTOCOL` for local resolver children and retain `GIT_NO_LAZY_FETCH=1` for Git versions that honor it. Test against a protocol-specific allow rule, and make the missing-object assertion itself unable to fetch. Keep `ls-remote` on the transport-enabled builder. `23-03-PLAN.md:179–197`. [Git 2.39.5 allow-list implementation](https://github.com/git/git/blob/v2.39.5/transport.c#L894-L910)

**Risk assessment — HIGH.** The explicit query is much better bounded, but the central offline guarantee still has a gap on a supported Git version.

## 23-04

**Summary.** Cycle 2’s same-path replacement, premature suppression lift, and completion-time persistence findings are resolved in the design. Both result arms now share the identity and persistence prelude. The focused verification misses the new failure-arm regression, and the planned focus guard is too late.

**Strengths**

- A device/inode check on both result arms, followed by admission using the validated snapshot, closes the original path-only gap. Deferring suppression also matters because a lift can independently write to disk before the normal save-then-kill sequence. `baude/src/app.rs:2508–2521`, `baude-core/src/suppression.rs:109–122`, `baude/src/main.rs:619–623`, `23-04-PLAN.md:139–145`

**Concerns**

- **MEDIUM — Completion can still steal focus.** The plan checks focus around its own post-admission behavior, but `admit_with` still ends in `ensure_primary`. The reopen spawn path changes selection and restores pane focus before it returns. The existing clone poll avoids this by capturing and restoring *both* values around the whole call. `baude/src/app.rs:2722–2724`, `baude/src/app.rs:3254–3274`, `baude/src/app.rs:6663–6669`, `23-04-PLAN.md:143`
- **LOW — The focused filter skips `stale_failed_add_completion_records_nothing`.** `test(stale_add_completion)` does not match that name. The minimum count is not a reliable substitute for selecting the named regression. `23-04-PLAN.md:185–186`, `23-04-PLAN.md:200–206`. [Nextest filter matching](https://nexte.st/docs/filtersets/reference/#default-matchers)

**Suggestions**

- Preserve selection and focus across the entire asynchronous admission when a pane is focused, and test completion while typing in an existing pane. Add the failed-add test explicitly to the focused run and assert the seeded suppression and both copies’ refs on that arm too. `baude/src/app.rs:6663–6669`, `23-04-PLAN.md:185–187`

**Risk assessment — MEDIUM.** The main mutation guards are materially stronger. The open issues affect interactive behavior and confidence in the error arm.

## 23-05

**Summary.** Both cycle 2 behavioral concerns are resolved in the design. The handler refuses duplicate and excess work before scheduling it, and the commit stage checks removal before reporting any resolution error. The fixture-propagation suggestion was adopted, but the prescribed test implementation will not compile.

**Strengths**

- Acquiring a slot before scheduling, moving the guard into the worker, and taking the existing repository reservation only at commit gives each guard a clear purpose. The real removal overlap and the scheduled counter test the claims directly. `bauded/src/api.rs:230–244`, `bauded/src/manager.rs:1422–1428`, `23-05-PLAN.md:117–118`, `23-05-PLAN.md:187–192`

**Concerns**

- **HIGH — The concurrency tests retain a `!Send` guard across `.await` inside `tokio::spawn`.** `TestRedirect` deliberately contains `PhantomData<Rc<()>>`. `tokio::spawn` requires a `Send` future even on a current-thread runtime. Thread-local guards held across awaits also do not isolate interleaved tasks on that thread. `baude-core/src/testing.rs:118–132`, `baude-core/src/testing.rs:177–203`, `23-05-PLAN.md:187`, `23-05-PLAN.md:208`. [Tokio spawn contract](https://docs.rs/tokio/latest/tokio/task/fn.spawn.html)

**Suggestions**

- Install the captured redirect only for each poll of the request future, or use local tasks with a single fixture scope shared by all requests. Keep the existing blocking-closure capture/install pattern. `bauded/src/api.rs:210–219`, `23-05-PLAN.md:187`. [Tokio local tasks](https://docs.rs/tokio/latest/tokio/task/fn.spawn_local.html)

**Risk assessment — MEDIUM.** The endpoint design is sound, but its required concurrency proofs cannot run as written.

## 23-06

**Summary.** Cycle 2’s nested reservation is resolved structurally. The revised plan also explicitly allows reconciliation to observe external branch drift, asserts the Git ref on save failure, and drives the real `r` → `w` → repair sequence. The replacement save-only path still has a lifecycle mismatch that defeats its promised Enter behavior.

**Strengths**

- One reservation through apply and checked save, followed by a separate Enter action, avoids the proven `reserve_reopen` conflict. Testing the saved row and pressing Enter is the right level of verification. The drift test also matches what `reconcile_primary` actually does. `baude/src/app.rs:3140–3163`, `baude/src/app.rs:3319–3331`, `baude-core/src/lifecycle.rs:586–605`, `23-06-PLAN.md:208–210`, `23-06-PLAN.md:218`

**Concerns**

- **HIGH — Save-only inherits `Active`, which Enter will not reopen.** Admission creates a `PrimaryDefault` with `CheckoutLifecycle::Active`. Skipping reopen leaves it without a runtime, but Enter requires `RetryReopen`, which is granted to `Inactive`, not `Active`. A restart can then auto-launch the same row because restore selects `Active` checkouts. The plan’s own Enter test should fail unless the saved lifecycle changes. `baude/src/app.rs:2700–2708`, `baude/src/app.rs:5887–5918`, `baude-core/src/lifecycle.rs:398–413`, `baude/src/app.rs:80–90`, `23-06-PLAN.md:218`
- **MEDIUM — Save-only rollback can lose ownership of a newly created worktree.** Derivation can create a managed worktree before saving. Rolling back only `repository_state` leaves that worktree registered. On retry it can be classified as `ExistingLinked` and saved as unmanaged. The current save-failure fixture starts with an existing primary, so it cannot catch this. `baude/src/app.rs:2660–2671`, `baude-core/src/git.rs:1322–1331`, `23-06-PLAN.md:167`, `23-06-PLAN.md:218`

**Suggestions**

- Persist a newly derived save-only checkout as `Inactive` and assert that state before pressing Enter. Add a pre-replacement save-failure test that forces managed worktree creation, then prove cleanup or retry preserves ownership. The existing activation compensation path is a useful pattern. `baude/src/app.rs:3070–3108`, `baude-core/src/lifecycle.rs:1452–1465`

**Risk assessment — HIGH.** The repair can durably report success while leaving a checkout the user cannot open as instructed.

## 23-07

**Summary.** Cycle 2’s documentation and focused help-test concerns are resolved in the proposed edits. The text now separates resolver writes from admission effects, assigns no default checkout to daemon/PWA first adds, and qualifies the reopen repair. The help test now covers the new full-height layout, but not the previously supported height.

**Strengths**

- The daemon description matches the PWA’s `/sessions` call and the manager’s role assignment. The plan also includes `help_overlay_lists_shift_enter` in the focused filter and keeps the closing-line assertion. `bauded/web/app.js:588`, `bauded/src/manager.rs:2580–2598`, `baude/src/ui.rs:3221–3228`, `23-07-PLAN.md:95–103`, `23-07-PLAN.md:132–134`

**Concerns**

- **LOW — Moving both tests to 46 rows hides the regression at 45.** `centered` clamps to terminal height. With one more content line, the existing closing instruction can now clip at a height where it previously fit. `baude/src/ui.rs:1611–1619`, `baude/src/ui.rs:2470–2477`, `baude/src/ui.rs:3221–3228`, `23-07-PLAN.md:95–97`
- **LOW — The online paragraph bundles different interfaces.** A resolving row and cancellation on quit apply to the local TUI. The daemon plan moves the slot into a blocking closure and does not wire client disconnect to cancellation. `23-05-PLAN.md:117–118`, `23-07-PLAN.md:134`

**Suggestions**

- Keep a 45-row render case and fit the help text there or provide a short-height layout. Describe the TUI indicator and quit behavior separately from the HTTP endpoint, and remove the superseded first-add and reopen wording from the plan’s must-haves. `baude/src/ui.rs:1611–1619`, `23-07-PLAN.md:23–28`, `23-07-PLAN.md:134`

**Risk assessment — LOW.** These are narrow layout and documentation fixes.

## Overall recommendation

**Revise before execution.** Keep the wave structure, shared proposal/apply API, real-Git fixtures, and daemon lock split. The priority fixes are the exact ref-state guarantee in **23-01**, the offline transport deny in **23-03**, the runnable concurrency tests in **23-05**, and the saved lifecycle and worktree ownership in **23-06**. None requires reopening the ratified remote precedence or pulling Phase 24 pinning into this phase.

I reviewed all seven plans against the repository at `554342a` and the cycle 2 review at `fd91f8d`. This was a read-only review. I did not modify the repository or run the build or test gates.

---

## Consensus Summary

This is convergence cycle 3. The cycle 2 review is in git history at `fd91f8d` and the plans were revised at `554342a`. One reviewer, Codex, ran this cycle, so there is no cross-reviewer consensus. The review is source-grounded: it reads the repo, cites `file:line` throughout and covers all 7 plan ids. Its verdict is still **revise before execution**. Codex marks most cycle 2 findings resolved: the 23-01 non-commit case, the 23-02 precedence and activation hint, the 23-03 pipe starvation and late exit, the 23-04 same-path replacement and suppression lift, both 23-05 behavioral concerns, the 23-06 nested reservation, and the 23-07 docs and help test. The cycle 2 23-01 stale-write HIGH is only partially resolved and comes back narrower. The other HIGHs are new and sit one level deeper in the mechanisms the plans added last cycle.

### Agreed Strengths
Only one reviewer ran, so this is not cross-reviewer agreement:
- `ObservedHead` separates absent, direct and first-link symbolic, and the absent-to-direct and alias-swap apply tests cover the right cases (23-01).
- Independent online and offline fixtures, plus a repair test that runs the command it tells the user to run (23-02).
- One bounded read per pipe per iteration, with cancel and deadline checks before an exit is accepted, and flood tests (23-03).
- A device and inode identity check on both result arms, and suppression lifted only after completion (23-04).
- A slot taken before scheduling and a reservation taken only at commit (23-05).
- One reservation through apply and checked save, then a separate Enter (23-06).

### Agreed Concerns
No concern was raised by two or more reviewers, because only one ran. The HIGH concerns are:
- 23-01: for an expected `Direct` HEAD, the planned write is `symref-update <ref> <target> oid <oid>`, which compares the resolved OID, not the ref type. A direct ref swapped for a symref to the same commit after the reread can still be overwritten, and no transaction test covers the expected-direct case.
- 23-03: `-c protocol.allow=never` is only a default. A protocol-specific `protocol.<name>.allow` or an inherited `GIT_ALLOW_PROTOCOL` overrides it, and on Git 2.39.5 `GIT_NO_LAZY_FETCH` is not honored, so an offline lookup in a partial clone can still reach a promisor.
- 23-05: `spawn_request` installs `TestRedirect`, which is `!Send` through `PhantomData<Rc<()>>`, at the top of a future passed to `tokio::spawn`. That function requires `Send` even on a current-thread runtime, so the concurrency tests will not compile as written.
- 23-06: save-only admission pushes the new `PrimaryDefault` as `CheckoutLifecycle::Active`. Enter requires `RetryReopen`, which only `Inactive` grants, so the promised Enter-to-open fails, and a restart may auto-launch the row.

### Divergent Views
None (single reviewer).

### Verification coverage (orchestrator source-grounding spot check)
I checked each HIGH against the plans and the source and confirmed all four:
- 23-01: `23-01-PLAN.md:280` writes `symref-update <ref> <target> oid <oid>` for `Direct`. `23-01-PLAN.md:268` tests only expected-`Symbolic` and expected-`Absent`. The claim about how Git's files backend compares `oid` is cited to upstream Git source, and I did not probe it locally.
- 23-03: `23-03-PLAN.md:185` defines `local_git` as `GIT_NO_LAZY_FETCH=1` plus `-c protocol.allow=never` only. Neither the plan nor its tests at `:180` set or override `GIT_ALLOW_PROTOCOL` or a `protocol.<name>.allow` rule.
- 23-05: `baude-core/src/testing.rs:127-132` makes `TestRedirect` hold `PhantomData<Rc<()>>`. `23-05-PLAN.md:187` installs it at the top of the spawned future, and `:208` routes every `tokio::spawn` through `spawn_request`.
- 23-06: `baude/src/app.rs:2700-2708` admission pushes `CheckoutLifecycle::Active`. `baude-core/src/lifecycle.rs:398-413` grants `RetryReopen` only to `Inactive`. `23-06-PLAN.md:236,294` require Enter to open the saved row.

I did not trace the MEDIUM and LOW citations.
