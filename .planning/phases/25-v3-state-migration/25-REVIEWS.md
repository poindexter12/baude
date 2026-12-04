---
phase: 25
reviewers: [codex]
reviewed_at: 2026-12-04T16:51:18Z
cycle: 2
plans_reviewed: [25-01-PLAN.md, 25-02-PLAN.md, 25-03-PLAN.md, 25-04-PLAN.md, 25-05-PLAN.md, 25-06-PLAN.md, 25-07-PLAN.md]
models:
  codex: "gpt-6.2-sol (reasoning=high)"
model_sources:
  codex: "banner"
---

# Cross-AI Plan Review — Phase 25

<!-- gsd:plan-revision-conflicts:begin -->
## Plan-Revision Conflicts
<!-- gsd:plan-revision-conflicts:end -->

## Codex Review

## 25-01

**Summary.** The revision puts the schema-4 commit under core control and closes the original backup overwrite bug. The new direct-write fallback still violates automatic crash recovery on filesystems without hard links.

**Strengths and cycle 1 dispositions**

- **HIGH — Unusable backup accepted: RESOLVED.** Task 2 rejects directories, symlinks, corrupt files, and wrong schemas instead of treating their presence as sufficient. That closes the downgrade gap because v2.8.1 refuses schema 4 before loading state. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:306`, `v2.8.1:baude-core/src/persist.rs:416`
- **HIGH — Rename can clobber a racing backup and reuse skips directory sync: RESOLVED.** Both proposed publication paths refuse to replace an existing name, and the kept path syncs the directory. The test that inserts a backup between inspection and publication targets the race the ordinary state writer’s replacing rename would lose. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:299`, `baude-core/src/persist.rs:681`
- **MEDIUM — Caller save can defer or change the payload: RESOLVED.** The exact staged file now goes to the atomic writer. This bypasses the TUI’s early success on deferral and the daemon’s runtime-metadata merge. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:228`, `baude/src/app.rs:2553`, `bauded/src/manager.rs:1782`

**New concerns**

- **HIGH — A kill during fallback backup publication requires manual repair.** The fallback writes directly to `.schema3.bak`. Its own test expects a killed write to leave a torn final entry that the next startup refuses. The primary is safe, but relaunch cannot finish without the user moving the backup aside. That contradicts the crash criterion. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:301`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:318`, `.planning/ROADMAP.md:188`
- **MEDIUM — Post-commit read-back failure is mislabeled as a pre-commit failure.** The read-back runs after the writer may have successfully renamed schema 4 into place. If the read fails, both callers would nevertheless say the file is still schema 3 and the next launch will retry. The existing writer explicitly distinguishes errors before and after replacement. `baude-core/src/persist.rs:681`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:229`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:256`, `.planning/phases/25-v3-state-migration/25-05-PLAN.md:230`
- **MEDIUM — The source type does not enforce the lock precondition.** The proposed non-locking reader can return the same publicly constructible `Schema3Source` as the locked loader. Migration would then touch the backup before reaching the writer’s lock acquisition. The two planned startup callers are correctly ordered, but the shared API does not guarantee that ordering. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:214`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:223`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:363`, `baude-core/src/persist.rs:360`, `baude-core/src/persist.rs:645`

**Suggestions.** Publish a fully synced temp with an atomic no-replace operation. If the filesystem offers none, refuse before creating the final backup name and give an actionable error. Reserve the schema-3 retry message for confirmed pre-replacement errors. Give the scanner a read-only result type and make the migration input constructible only by the locked loader.

**Risk assessment — HIGH.** The normal hard-link path is sound in design, but the fallback fails the unattended restart requirement.

## 25-02

**Summary.** The revised allocation, rollback, and historical-format tests now target the paths they claim to prove.

**Strengths and cycle 1 dispositions**

- **HIGH — Allocation fixture and rollback proof: RESOLVED.** `u64::MAX - 1` passes aggregate validation but fails the next checkout allocation. Moving the rollback test to after a successful apply makes the restore observable because apply assigns its clone back only after validation succeeds. `baude-core/src/repository.rs:820`, `baude-core/src/repository.rs:937`, `baude-core/src/repository.rs:1744`, `baude-core/src/default_row.rs:908`, `.planning/phases/25-v3-state-migration/25-02-PLAN.md:191`
- **MEDIUM — Self-generated golden: RESOLVED.** Task 3 captures the expected bytes at v2.8.1 using a main checkout, a linked checkout, and a standalone. The tagged writer stamps schema 3 and pretty-serializes the typed state, so this is an independent baseline for that shape. `.planning/phases/25-v3-state-migration/25-02-PLAN.md:251`, `v2.8.1:baude-core/src/persist.rs:320`, `v2.8.1:baude-core/src/persist.rs:640`

**New concerns**

- **LOW — The revised refusal test still does not exercise a nonempty record.** The two plain demotion fixtures prove snapshot rollback, but reverify filters out rows without a liftable protection. The actual record function returns immediately on empty input. The injected error therefore tests migration’s rollback branch, not a refusal while recording reconciliation evidence. `baude-core/src/default_row.rs:993`, `baude-core/src/default_row.rs:1017`, `.planning/phases/25-v3-state-migration/25-02-PLAN.md:192`

**Suggestions.** Keep the allocation fixture. Use the protected-row shape for the record-stage test and assert that reverify produced evidence before injecting the refusal.

**Risk assessment — LOW.** The remaining issue is test precision, not a demonstrated flaw in the transition rules.

## 25-03

**Summary.** The shared backup reader is the right boundary. It keeps downgrade references visible without giving the scanner write access.

**Strengths and cycle 1 dispositions**

- **MEDIUM — Dangling symlinks count as absent, valid symlinks are followed, and schema 4 is accepted: RESOLVED.** The new reader checks the directory entry without following symlinks, requires schema 3, and maps unusable entries to `StateUnreadable`. Task 2 tests all three regressions. The old reader follows links and maps `NotFound` to `Missing`. `baude-core/src/persist.rs:461`, `.planning/phases/25-v3-state-migration/25-03-PLAN.md:107`, `.planning/phases/25-v3-state-migration/25-03-PLAN.md:140`
- **MEDIUM — Writer/scanner agreement and requested fixtures: RESOLVED in design.** Both use `read_schema3_backup`, and the revision adds the legacy-name and backup-only cases. Prune re-runs the same inventory, so usable backup references protect worktrees during both preview and execution. `.planning/phases/25-v3-state-migration/25-03-PLAN.md:110`, `baude-core/src/worktree_scan.rs:1451`

**New concerns**

- **MEDIUM — A backup that disappears between listing and reading becomes a clean absence.** The listing branch retains only the workspace, and every later `Ok(None)` is ignored. That loses the distinction between a derived name that was never present and an observed backup the scanner could not read. `baude-core/src/worktree_scan.rs:369`, `baude-core/src/worktree_scan.rs:440`, `.planning/phases/25-v3-state-migration/25-03-PLAN.md:109`
- **LOW — The backup-only fixture does not prove backup-driven workspace discovery.** Its `opencode` worktree also puts `opencode` in the independent worktree-directory union. The test can pass even if the new listing arm never adds that workspace. `baude-core/src/worktree_scan.rs:406`, `.planning/phases/25-v3-state-migration/25-03-PLAN.md:148`

**Suggestions.** Retain exact listed backup names and treat a missing listed entry as uncertainty for that scan. Add a backup-only fixture with no matching worktree directory and assert `workspaces_checked` and `files_checked`.

**Risk assessment — MEDIUM.** The stable-entry cases are well covered. The remaining distinction matters because a complete inventory can authorize deletion.

## 25-04

**Summary.** The revised test reaches a real frame and the info modal gives left reasons a usable home. The announcement still uses a shared message slot that can be overwritten before drawing.

**Strengths and cycle 1 dispositions**

- **HIGH — Phase B overwrites the announcement before the next draw: PARTIALLY RESOLVED.** Holding the text until the final release fixes the original clean-restore sequence, and the `step_with` test observes the right boundary. But the proposed helper consumes the pending announcement before the next draw. That draw is preceded by `tick` and size sync, and event handling can also run between release and the next frame. Both the tick and resize paths can set messages. `.planning/phases/25-v3-state-migration/25-04-PLAN.md:151`, `baude/src/main.rs:801`, `baude/src/main.rs:835`, `baude/src/app.rs:5972`, `baude/src/app.rs:6089`
- **MEDIUM — Missing-folder reason can be clipped: RESOLVED.** The modal gets a reason independently of `default_description`, which returns no description for a cache entry without a row. The 120-column test targets that case. `baude-core/src/default_row.rs:1598`, `baude/src/ui.rs:2242`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:222`
- **MEDIUM — Phase A failure discards a committed migration’s announcement: RESOLVED for the reported all-stop path.** The separate fault seams distinguish the committed migration from the failed Phase A save. The rendered test checks the error first, then the retained announcement after expiry. `baude/src/app.rs:2173`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:248`

**New concerns**

- **MEDIUM — The error flag tracks history, not the error being displayed.** A successful Phase B release overwrites an earlier launch error with progress. In the isolated Phase A failure case, the very first Phase B release can do so in the same loop pass. The flag can then delay the announcement behind ordinary progress instead of preserving the actual error. `baude/src/app.rs:2153`, `baude/src/app.rs:2300`, `baude/src/main.rs:824`, `baude/src/main.rs:835`
- **LOW — One planned mutation no longer tests what it claims.** Moving `deferring_saves` ahead of migration does not make the core-owned writer ignore its injected rename failure. That flag only controls the ordinary TUI save path. `baude/src/app.rs:2553`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:228`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:276`

**Suggestions.** Keep the announcement pending until a draw actually renders it. Track the restore error separately from progress. Add a two-release frame test with an early failed release and a later successful one. Replace the deferral mutation with a test that triggers a real save-capable recovery before migration.

**Risk assessment — HIGH.** A successful migration can still lose its only TUI announcement, and the next launch will see schema 4 and not repeat it.

## 25-05

**Summary.** The revision correctly separates the migration commit, ordinary reopen, and the first HTTP response. One class of left reasons remains visible only in server logs.

**Strengths and cycle 1 dispositions**

- **MEDIUM — Degraded state tested too late: RESOLVED.** The boundary record captures dirty status before reopen or the closing `save_at` can clear it. The test then verifies that the successful save clears it. `bauded/src/manager.rs:1522`, `bauded/src/manager.rs:1776`, `.planning/phases/25-v3-state-migration/25-05-PLAN.md:234`
- **MEDIUM — Inactive missing-folder fixture and incorrect gather metric: RESOLVED.** The fixture now enters ordinary reopen, where reconciliation may legitimately set health and detach a stale runtime record. The migration-boundary check measures row preservation separately. The `Gathering` hook runs before the Git call and counts entries even if released in advance, unlike the publication counter. `bauded/src/manager.rs:1562`, `baude-core/src/lifecycle.rs:1354`, `bauded/src/manager.rs:441`, `bauded/src/manager.rs:722`, `bauded/src/manager.rs:790`

**New concerns**

- **MEDIUM — A gather failure still has no daemon row reason.** `Left { row: None }` produces `default: null`. Active reopen may separately populate repository health, but an inactive checkout does not enter that path. The daemon log is useful, but it does not meet the row-level requirement for a phone-only user in that case. `bauded/src/manager.rs:1549`, `bauded/src/manager.rs:2558`, `baude-core/src/default_row.rs:1598`, `.planning/phases/25-v3-state-migration/25-CONTEXT.md:23`
- **LOW — Zero gathers needs the stated scope.** The immediate poll skips fresh migrated entries, but it still enumerates every repository. No-`PrimaryDefault` repositories are intentionally not seeded, and changed fingerprints are supposed to trigger gathering. `bauded/src/manager.rs:849`, `bauded/src/manager.rs:5421`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:224`

**Suggestions.** Expose a public reason in the read-only projection for an inactive repository left without a default row, and assert it on the first response. Phrase the poll guarantee as zero repeat gathers for unchanged, freshly seeded repositories.

**Risk assessment — MEDIUM.** The cache handoff and failure tests are credible. The remaining gap affects remote visibility of skipped rows.

## 25-06

**Summary.** The three real kill points now exercise the intended primary-file commit windows. The plan still needs to reconcile its replay claim with the backup writer and the atomic writer’s temp-name retry behavior.

**Strengths and cycle 1 dispositions**

- **HIGH — Neither child parks inside the writer: RESOLVED.** The revised parks straddle the actual rename between temp sync and directory sync. The mid-write case checks the leftover file and scanner verdict, which an injected error cannot prove because the existing writer cleans up on error. `baude-core/src/persist.rs:676`, `baude-core/src/persist.rs:681`, `baude-core/src/persist.rs:699`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:219`
- **MEDIUM — Replay does not exercise adoption: RESOLVED.** The new fixture adopts an unrepresented worktree and compares its key and both counters. That reaches the branch that allocates and appends a checkout. `baude-core/src/default_row.rs:872`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:162`

**New concerns**

- **MEDIUM — The kept-backup path can bypass orphan cleanup.** Task 2 of 25-01 returns `Kept` before creating a temp, but puts the stale-temp sweep only before temp creation. A kill after the link leaves both names, so a relaunch can keep the valid backup and leave a permanent scanner blocker. The revised test expects cleanup, but the action order does not implement it. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:298`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:314`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:325`, `baude-core/src/worktree_scan.rs:2843`
- **MEDIUM — A temp-name collision can escape the migration namespace.** Plan 25-01 passes `first_temp`, but the existing writer consumes it once. On `AlreadyExists`, the next candidate uses the ordinary `.tmp-*` name, which migration deliberately will not sweep. The planned SIGKILL test does not force that retry. `baude-core/src/persist.rs:647`, `baude-core/src/persist.rs:659`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:221`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:212`

**Suggestions.** Sweep owned backup temps under the lock on both `Kept` and `Written` paths. Make the migration temp namespace apply to every writer attempt and add a collision-plus-kill case. Keep the process-crash claim distinct from power-loss durability.

**Risk assessment — HIGH.** The primary-file evidence is strong as designed, but leftover handling and the direct-write fallback in 25-01 prevent a phase-wide crash-recovery signoff.

## 25-07

**Summary.** The Linux fallback and released-binary handoff are now explicit and executable. Tighten what the final evidence proves so the checks cannot pass on a stale artifact or an idle old binary.

**Strengths and cycle 1 dispositions**

- **MEDIUM — Host override never reaches Docker: RESOLVED in the revised instructions.** Both Linux modes share `linux_container`, whose explicit environment value is why the old host assignment failed. Forwarding `GATE_LINUX_TARGET_DIR` there fixes both modes. `scripts/gate.sh:39`, `scripts/gate.sh:67`, `scripts/gate.sh:79`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:367`
- **MEDIUM — Schema-5 proxy is not released-binary acceptance and “stops” is unclear: RESOLVED as a handoff.** The plan adds a Phase 26 acceptance item for both released binaries and correctly defines refusal as blocking state load and persistence without exiting. The tagged TUI returns from restore and the tagged daemon still binds its listener. This is planned acceptance, not an executed v2.8.1 run. `v2.8.1:baude/src/app.rs:1599`, `v2.8.1:bauded/src/main.rs:223`, `v2.8.1:bauded/src/main.rs:277`, `.planning/phases/25-v3-state-migration/25-07-PLAN.md:88`

**New concerns**

- **LOW — Directory existence alone is weak override evidence.** The new proof checks for a fixed `override-proof/debug` directory. A previous attempt can leave it behind. The handoff similarly says to prove every save is refused without specifying a save-inducing action. An unchanged file after idle startup does not test the save guard. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:375`, `.planning/phases/25-v3-state-migration/25-07-PLAN.md:88`, `v2.8.1:bauded/src/manager.rs:1223`

**Suggestions.** Use a fresh override path or assert the effective environment inside the container. In Phase 26, trigger a normal save-inducing action in each released binary against a writable, isolated copy, then compare bytes and capture the refusal. If a Linux fix changes the final commit, rerun the focused workspace filter as well as both full gates on that commit.

**Risk assessment — LOW.** The gate sequence and Phase 26 ownership are clear. The remaining changes make the evidence harder to misread.

## Overall assessment

**Revise before execution.** Cycle 2 substantially improves the core commit boundary, historical compatibility fixture, daemon checks, and real crash tests. The two blockers are the backup fallback that cannot recover unattended and the TUI announcement that can still be consumed without appearing in a frame. Fix those before treating the phase as converged.

Reviewed all seven plans against repository source at `3754132` and the local `v2.8.1` tag. This was a read-only review. The proposed implementation, tests, and gates were not run.

---

## Consensus Summary

Single reviewer (Codex) this cycle, so there is no cross-reviewer consensus. Every finding is source-grounded with `file:line` citations against `3754132` and the local `v2.8.1` tag, and the orchestrator spot-checked the new 25-01 HIGH against `25-01-PLAN.md:296-326` (the `TornAfterCreate` test expects a rerun to refuse and require manual repair, and the `Kept` return in step 3 precedes the step 5 temp sweep). Verdict: **revise before execution**.

### Cycle 1 resolution status
- 25-01 HIGH unusable backup accepted as `Kept`: **resolved**.
- 25-01 HIGH rename fallback clobbers racing backup, `Kept` skips dir sync: **resolved**.
- 25-01 MEDIUM caller save substitutes payload: **resolved**.
- 25-02 HIGH `u64::MAX` allocation fixture and unobservable rollback: **resolved**.
- 25-02 MEDIUM self-generated golden: **resolved**.
- 25-03 MEDIUM dangling symlink counted as absent, schema 4 accepted: **resolved**.
- 25-04 HIGH Phase B overwrites announcement: **partially resolved** (pending text is consumed before the draw; tick and resize can still overwrite it).
- 25-04 MEDIUM missing-folder reasons clipped / Phase A failure drops announcement: **resolved**.
- 25-05 MEDIUM degraded-save asserted too late / inactive fixture / gather metric: **resolved**.
- 25-06 HIGH SIGKILL parks miss writer temp window: **resolved**.
- 25-06 MEDIUM replay does not exercise adoption: **resolved**.
- 25-07 MEDIUM Linux target-dir override / schema-5 proxy vs v2.8.1: **resolved** (as Phase 26 handoff).

### Agreed Strengths
- (single reviewer) Core-owned atomic write of the exact staged `StateFile` closes the payload-substitution gap.
- (single reviewer) `read_schema3_backup` is a single usable-backup rule shared by the writer and the scanner.
- (single reviewer) Real SIGKILL parks now straddle the rename inside the atomic writer; replay covers adoption.

### Agreed Concerns
Highest-priority items from the single reviewer:
1. **25-01 HIGH (new):** the no-hard-link `create_new` fallback writes the final backup name directly, so a kill mid-write leaves a torn backup that the next launch refuses, requiring manual repair. Contradicts unattended crash recovery.
2. **25-04 HIGH (partially resolved from cycle 1):** the pending announcement is consumed before the next draw; `tick`, size sync and event handling can overwrite the shared message slot, and schema 4 means it is never repeated.
3. **25-06 MEDIUM:** `Kept` returns before the backup-temp sweep, so a kill after link leaves a permanent scanner blocker; and a temp-name collision escapes the migration temp namespace.
4. **25-01 MEDIUM:** post-commit read-back failure is reported as pre-commit "still schema 3, will retry"; `Schema3Source` does not enforce the lock precondition.

### Divergent Views
None (single reviewer).
