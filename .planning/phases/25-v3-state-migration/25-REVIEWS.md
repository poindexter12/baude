---
phase: 25
reviewers: [codex]
reviewed_at: 2026-12-04T21:48:05Z
cycle: 3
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

**Summary.** The revised plan closes the torn-backup path. It publishes a synced temp without replacing an existing backup, commits the staged state in core, and distinguishes an unconfirmed write from a failed write.

**Prior findings**

- **HIGH — Torn backup on the no-hard-link fallback. RESOLVED.** The fallback now publishes the already-synced temp with an exclusive rename. If neither publication method is available, it refuses before creating the final backup name. This also resolves the partially adopted cycle 1 safe-refusal recommendation. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:340` and `:345`
- **MEDIUM — Post-replacement read-back failure mislabeled. RESOLVED.** The existing writer marks replacement committed immediately after rename, before directory sync. The revised plan returns `Unconfirmed` for a subsequent read error or mismatch and tests that the next load sees schema 4. `baude-core/src/persist.rs:681`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:249` and `:394`
- **MEDIUM — Unlocked or publicly constructed migration source. RESOLVED.** Only the strict loader constructs `Schema3Source` after locking the primary path. The non-locking reader returns `NamedLoad`, which cannot be passed to migration. `baude-core/src/persist.rs:358` and `:1155`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:232` and `:237`
- **MEDIUM — Kept backup bypasses temp cleanup. RESOLVED.** The sweep precedes backup inspection. The stop-after-link test now checks both orphan removal and directory sync on the `Kept` path. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:325` and `:345`
- **MEDIUM — Retry escapes the migration temp namespace. RESOLVED.** The infix applies to every generated candidate, including iterations after `AlreadyExists`. The existing writer consumes `first_temp` only once, which is why changing just the first candidate would not work. `baude-core/src/persist.rs:647` and `:659`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:241` and `:392`
- **LOW — A stale directory could satisfy the Linux override proof. RESOLVED.** The command checks that a run-specific directory is absent before invocation and requires its `debug` directory afterward. The override goes into the shared Docker launcher that currently sets a fixed target directory. `scripts/gate.sh:62` and `:79`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:405` and `:416`

**New concerns**

- **MEDIUM — The manual backup instruction can name a file that does not exist.** A valid schema 3 `state.json` can be loaded when `state-claude.json` is absent. The plan correctly keeps those paths separate, but `NoAtomicPublish` tells the user to copy the primary destination, which has not been created. The same case makes the unconditional “state file is still at schema 3” wording ambiguous. `baude-core/src/persist.rs:358` and `:364`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:233`, `:244` and `:339`

**Suggestion.** Build the copy instruction from `source_path()` and keep the backup name derived from `state_path()`. Test the unsupported-publication case with only an unsuffixed schema 3 file present. Also address the post-commit collision cleanup described in 25-06.

**Risk assessment — MEDIUM.** The main commit path is sound in design. The remaining gaps affect recovery instructions and cleanup, not atomic publication.

## 25-02

**Summary.** The protected-row fixture now makes rollback observable after a real staged change. The golden still uses an independent v2.8.1 baseline.

**Prior findings**

- **LOW — Record refusal only exercised empty evidence. RESOLVED.** The seam runs after reverify, and the test requires at least one result before checking rollback. This reaches the intended migration boundary because reverify filters for liftable protection and the real record function returns immediately on empty input. The refusal itself remains injected, as intended. `baude-core/src/default_row.rs:993` and `:1017`, `.planning/phases/25-v3-state-migration/25-02-PLAN.md:192` and `:212`
- **LOW — Keep the allocation exhaustion fixture at `u64::MAX - 1`. RESOLVED.** The fixture still goes through the ordinary loader. Validation accepts the counter, but allocation refuses the increment to `u64::MAX`. `baude-core/src/repository.rs:820`, `:937` and `:1767`, `.planning/phases/25-v3-state-migration/25-02-PLAN.md:189`

**New concerns.** None found.

**Suggestion.** Keep the nonempty-evidence assertion and the later repository’s actual protection lift. They prove different things about rollback and continued processing.

**Risk assessment — LOW.** The tests now distinguish a refused apply, which has nothing to undo, from a refusal after a staged demotion.

## 25-03

**Summary.** The scanner preserves the distinction between a never-present backup and an observed backup it could not read. That matters because an incomplete inventory withholds prune clearance.

**Prior findings**

- **MEDIUM — A listed backup that vanishes is treated as absent. RESOLVED.** The plan retains exact listed names and maps `Ok(None)` for a listed name to `StateUnreadable`. The hook removes the backup between listing and reading, and prune re-runs the same inventory before acting. `baude-core/src/worktree_scan.rs:371`, `:475` and `:1457`, `.planning/phases/25-v3-state-migration/25-03-PLAN.md:114` and `:155`
- **LOW — The backup-only fixture could pass via worktree-directory discovery. RESOLVED.** The new `codex` fixture has neither another state file nor a workspace directory. Only the backup listing can add it to the union. `baude-core/src/worktree_scan.rs:364` and `:406`, `.planning/phases/25-v3-state-migration/25-03-PLAN.md:154`

**New concerns.** None found.

**Suggestion.** Keep the workspace-discovery test separate from the backup-reference test. Use the scanner fixture’s existing, empty worktrees base so the test reaches inventory collection rather than the no-base early return. `baude-core/src/worktree_scan.rs:921` and `:1923`

**Risk assessment — LOW.** Uncertain reads still fail closed, and the scanner remains read-only.

## 25-04

**Summary.** The dedicated notice queue fixes the original announcement loss. The revised plan still needs a more precise frame test and a clear rule for which restore errors enter that queue.

**Prior findings**

- **HIGH — The announcement can be overwritten before it reaches a frame. RESOLVED in the design**, including the partially resolved cycle 1 finding. `tick`, size sync, and event handling can still replace the ordinary message, but the renderer reads the notice first, and `step_with` acknowledges it only after a successful draw. `baude/src/main.rs:801`, `:810` and `:835`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:178`
- **MEDIUM — Later release progress replaces the error tracked by a flag. RESOLVED.** Phase A save errors and Phase B release errors are stored separately and queued before the announcement. The two-release test exercises the existing successful-release branch that writes progress over the ordinary message. `baude/src/app.rs:2153` and `:2300`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:177` and `:287`
- **LOW — The recovery-ordering mutation does not prove an early save. PARTIALLY RESOLVED.** The pending activation is a real save-capable fixture. But literally moving recovery above the migration arm leaves the loaded rows uninstalled, so recovery can return without finding anything. Running it with saves deferred can also avoid a disk write. `baude/src/app.rs:2010`, `:2036`, `:2553` and `:3359`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:270` and `:319`
- **MEDIUM — An unconfirmed write claims schema 3. RESOLVED.** The TUI now selects the restart hint through `still_schema3()` and tests the on-disk schema and the next launch. `.planning/phases/25-v3-state-migration/25-04-PLAN.md:281` and `:293`

**New concerns**

- **MEDIUM — Queueing can erase a restore error that never entered `restore_error`.** The plan copies Phase A write and Phase B release failures into that field, then clears the ordinary slot when queuing. Teardown, activation, standalone, and primary-reopen failures still write only to the ordinary slot. If one of those is the last message in a restore with no gated release, the next tick clears it before the first post-restore draw. `baude/src/app.rs:2037` and `:2047`, `baude/src/main.rs:801` and `:824`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:177` and `:179`
- **LOW — Resizing the test backend does not by itself exercise `sync_sizes` on the next step.** `step_with` reads the terminal’s cached viewport before drawing. The pinned Ratatui version updates that viewport during draw, after `sync_sizes` has already run. If the shell-hidden write instead occurs on the expiry step, it can overwrite the expected event message. `baude/src/main.rs:801`, `baude/src/app.rs:6083`, `Cargo.lock:1830`, `ratatui-core-0.1.2/src/terminal/buffers.rs:51`, `ratatui-core-0.1.2/src/terminal/render.rs:194`, `.planning/phases/25-v3-state-migration/25-04-PLAN.md:170`

**Suggestions.** Route restore errors through one helper while keeping progress separate. Synchronize the test viewport, assert the resize writer fired while the notice was visible, then inject the event message. For the ordering mutation, install the loaded schema 3 state and run recovery with deferral off before calling migration.

**Risk assessment — MEDIUM.** The original announcement race is fixed in design. The remaining issues affect error visibility and whether the tests actually exercise their intended paths.

## 25-05

**Summary.** The new `/rows` projection closes the phone-only visibility gap without turning the endpoint into a Git or persistence path. The gather guarantee now matches what the poll does.

**Prior findings**

- **MEDIUM — A gather failure has no reason on the daemon row. RESOLVED.** `describe_default` still yields no description for an empty cache row. The optional `migration` note provides the reason independently, and the PWA renders it under the repository heading. The plan tests an inactive checkout on the first response, plus removal of the note when a default is published. `baude-core/src/default_row.rs:1598`, `bauded/src/manager.rs:2558`, `bauded/web/removal-controller.js:643`, `.planning/phases/25-v3-state-migration/25-05-PLAN.md:216` and `:229`
- **LOW — Zero gathers was too broad. RESOLVED.** The plan limits the claim to fresh, unchanged entries, then switches branches and checks the `Gathering` hook again. The source enumerates all repositories and checks whether each is due before reaching that hook. `bauded/src/manager.rs:698`, `:722`, `:849` and `:5421`, `.planning/phases/25-v3-state-migration/25-05-PLAN.md:158`
- **MEDIUM — An unconfirmed write claims schema 3. RESOLVED.** The manager selects separate wording, blocks persistence, and tests a subsequent schema 4 load without another migration log. `.planning/phases/25-v3-state-migration/25-05-PLAN.md:280` and `:290`
- **LOW — The recovery-ordering mutation needs a real save. PARTIALLY RESOLVED.** The pending activation is real, but the fault is scheduled for the first save, not isolated to migration. Even if the mutant installs the loaded rows before running recovery, recovery’s `save_checked()` consumes the injected `Rename` failure. The later migration can then succeed, making the test fail without demonstrating the claimed early recovery write. `bauded/src/manager.rs:1531`, `:1602`, `:1722` and `:5305`, `.planning/phases/25-v3-state-migration/25-05-PLAN.md:270` and `:313`

**New concerns.** None beyond the incomplete ordering proof above.

**Suggestion.** Use a migration-only fault seam for this test and assert that the mutation writes schema 4 before backup publication. Keep the scheduled fault for the degraded-save boundary test.

**Risk assessment — MEDIUM.** The HTTP and PWA design is credible. The main gap is a test that can fail for the wrong reason.

## 25-06

**Summary.** The added process-kill tests cover torn backup temps and retry naming. They do not yet combine a collision with a crash after the schema 4 commit.

**Prior findings**

- **HIGH — Killing the backup fallback requires manual repair. RESOLVED.** The backup name is never opened for writing. The mid-temp kill checks that the final name is absent and relaunch publishes a complete backup without intervention. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:345`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:224`
- **MEDIUM — `Kept` leaves a backup orphan. RESOLVED.** The stop-after-link case reruns through `Kept` and requires the leftover temp to disappear. The sweep now precedes that return. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:345`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:160`
- **MEDIUM — A collision retries outside the migration namespace, and the test never forced it. RESOLVED.** The new child forces a collision, parks after syncing the retry temp, and checks that both entries use the migration namespace. The old retry loop explains why this test matters. `baude-core/src/persist.rs:647` and `:659`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:214` and `:227`
- **LOW — Keep process-crash proof distinct from power-loss durability. RESOLVED.** The plan explicitly limits SIGKILL evidence to process crashes and retains the existing temp-sync, rename, directory-sync ordering. `baude-core/src/persist.rs:676` and `:681`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:69` and `:282`

**New concerns**

- **MEDIUM — A collision entry can outlive a successful schema 4 commit.** Plan 25-01 explicitly expects the collision entry to survive a successful save and be removed by a second `save_migrated`. Normal startup will not call it again once the primary is schema 4. The revised kill matrix tests collision only before rename and after-rename only without a collision. If a collision entry survives the commit, the scanner can remain incomplete indefinitely. `baude-core/src/persist.rs:659` and `:681`, `baude-core/src/worktree_scan.rs:475` and `:518`, `.planning/phases/25-v3-state-migration/25-01-PLAN.md:234`, `:392` and `:399`, `.planning/phases/25-v3-state-migration/25-06-PLAN.md:212` and `:227`

**Suggestion.** Define locked cleanup for migration-owned residue even when the primary is already current. Add a collision-plus-after-rename kill case and require the next load to be `Current`, leave primary and backup bytes unchanged, and restore scanner completeness.

**Risk assessment — MEDIUM.** The state and backup bytes are protected in the planned crash cases, but the claim that relaunch clears every migration orphan does not hold yet.

## 25-07

**Summary.** The final-commit gate rule is explicit. The Phase 26 handoff now names real actions, but its shared refusal text and its description of the daemon save path do not match v2.8.1.

**Prior findings**

- **LOW — A stale override directory could pass the proof. RESOLVED.** The run-specific directory is checked absent before the command and present afterward. `.planning/phases/25-v3-state-migration/25-01-PLAN.md:416`, `scripts/gate.sh:62`
- **LOW — The old-binary handoff does not exercise a save. PARTIALLY RESOLVED.** The handoff now names `n` and `POST /sessions` and requires a writable copy and byte comparison. The TUI action can reach its save guard. The daemon action proves admission refusal, not a call through the save guard. `.planning/phases/25-v3-state-migration/25-07-PLAN.md:91`, `v2.8.1:baude/src/app.rs:875`, `v2.8.1:bauded/src/manager.rs:2257`
- **LOW — A Linux fix must rerun the focused suite as well as both gates. RESOLVED.** The task explicitly reruns all three and requires evidence from the same final commit. `.planning/phases/25-v3-state-migration/25-07-PLAN.md:129` and `:138`

**New concerns**

- **MEDIUM — The handoff requires a shared refusal literal that the tagged TUI does not emit on this path.** The TUI stores the unsupported-schema reason, and its save guard returns that stored reason. The proposed literal is used only when no reason was stored. The tagged daemon does reach its actual save guard during `restore()` and logs the refusal as `save state: …`. Its later `POST /sessions` is rejected earlier by the admission guard and returns HTTP 503. `v2.8.1:baude/src/app.rs:1599`, `:2085` and `:6607`, `v2.8.1:bauded/src/manager.rs:1014`, `:1217` and `:2263`, `v2.8.1:bauded/src/api.rs:131`, `.planning/phases/25-v3-state-migration/25-07-PLAN.md:91` and `:109`

**Suggestion.** Specify separate observations for each binary. Run the TUI locally and capture the `n` admission failure containing its retained schema error. For the daemon, capture the startup `save state:` refusal and use the POST as a separate admission check. Set `BAUDE_WORKSPACE` to match the copied filename and compare bytes after both checks.

**Risk assessment — MEDIUM.** Gate ownership is clear, but the handoff as written can reject correct released-binary behavior or mistake an admission guard for the save guard.

## Overall assessment

**Revise the remaining contracts before execution.** Both cycle 2 blockers are resolved in design. The most important remaining fix is the schema 4 relaunch after a temp collision, where the file can be correct but the scanner stays blocked. The other changes are narrower: make the legacy backup hint actionable, make the restore tests hit the intended writers, and give Phase 26 binary-specific acceptance checks.

Reviewed all seven plans at `a33c292` against repository source and the local `v2.8.1` tag. This was a read-only review. No implementation tests, gates, or released-binary smoke tests were run.

---

## Consensus Summary

Cycle 3 of 3 (final). Single reviewer (Codex), so there is no cross-reviewer consensus. The review is source-grounded with `file:line` citations against `a33c292` and the local `v2.8.1` tag. The orchestrator spot-checked the one cross-plan MEDIUM: `25-01-PLAN.md:392` does expect the collision entry to survive a successful `save_migrated` and be removed only by a second call, which a schema 4 relaunch never makes. Verdict: **no HIGH remains; narrow MEDIUM and LOW revisions are left before execution**.

### Prior finding status (cycles 1 and 2)
Cycle 1 findings were all resolved in cycle 2 except the 25-04 announcement HIGH, which cycle 2 marked partially resolved. Cycle 2 findings at `a33c292`:

- 25-01 HIGH torn backup from the `create_new` fallback: **resolved** (exclusive rename via `renamex_np`/`renameat2`, else refuse before the name exists). Also closes the cycle 1 deferred safe-refusal item.
- 25-01 MEDIUM post-commit read-back failure labelled as schema 3: **resolved** (`Unconfirmed`, `still_schema3()`).
- 25-01 MEDIUM `Schema3Source` does not enforce the lock: **resolved** (only the locked loader constructs it; scanner gets `NamedLoad`).
- 25-02 LOW record-stage refusal test hit empty evidence: **resolved**.
- 25-03 MEDIUM vanished listed backup treated as absent: **resolved**.
- 25-03 LOW backup-only fixture discoverable through worktree dirs: **resolved**.
- 25-04 HIGH announcement consumed before drawn (cycle 1 HIGH, partially resolved in cycle 2): **resolved** in design (own notice slot, TTL from first drawn frame).
- 25-04 MEDIUM error flag tracks history: **resolved** (`restore_error` field).
- 25-04 LOW deferral mutation tests nothing: **partially resolved** (real recovery fixture, but the mutation as written may not save).
- 25-05 MEDIUM gather failure has no daemon row reason: **resolved** (`/rows` migration note, PWA render).
- 25-05 LOW zero-gathers scope: **resolved**.
- 25-06 MEDIUM `Kept` bypasses temp sweep: **resolved**.
- 25-06 MEDIUM temp-name collision escapes migration namespace: **resolved** for the namespace; a new related gap is listed below.
- 25-07 LOW stale override directory: **resolved**.
- 25-07 LOW old-binary handoff does not exercise a save: **partially resolved**, folded into the new 25-07 MEDIUM below.

### New findings this cycle
- **25-06 MEDIUM:** a migration-namespace collision entry can outlive a successful schema 4 commit; startup never calls `save_migrated` again, so the scanner can stay incomplete indefinitely. No collision-plus-after-rename kill case.
- **25-01 MEDIUM:** `NoAtomicPublish` tells the user to copy the primary state path, which does not exist yet when the schema 3 source was the unsuffixed `state.json`; "still at schema 3" wording is ambiguous in the same case.
- **25-04 MEDIUM:** teardown, activation, standalone and primary-reopen restore errors never enter `restore_error`, so queuing the notice and clearing the ordinary slot can erase them before the first post-restore draw.
- **25-04 LOW:** resizing the `TestBackend` does not make the next step's `sync_sizes` fire; the competing-writer frame test may not exercise that writer.
- **25-05 LOW:** the recovery-ordering mutation uses the first-save fault, so recovery's own save consumes it and the test can fail for the wrong reason.
- **25-07 MEDIUM:** the Phase 26 handoff demands a shared refusal literal that v2.8.1 TUI does not emit on this path, and the daemon `POST /sessions` check hits the admission guard, not the save guard.

### Agreed Strengths
- (single reviewer) Backup name only ever appears whole; publication is no-replace on every path.
- (single reviewer) Dedicated status-notice slot with drawn-frame TTL fixes the announcement race.
- (single reviewer) Scanner keeps listed-but-unreadable backups fail-closed; `/rows` projection gives phone-only users the left reason.

### Agreed Concerns
Single reviewer; highest priority is the 25-06 collision residue after commit, then the 25-01 copy instruction, the 25-04 restore-error routing and the 25-07 handoff observations.

### Divergent Views
None (single reviewer).
