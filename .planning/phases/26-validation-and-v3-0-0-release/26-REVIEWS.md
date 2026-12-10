---
phase: 26
reviewers: [codex]
reviewed_at: 2026-12-07T22:32:20Z
plans_reviewed: [26-01-PLAN.md, 26-02-PLAN.md, 26-03-PLAN.md, 26-04-PLAN.md, 26-05-PLAN.md, 26-06-PLAN.md, 26-07-PLAN.md, 26-08-PLAN.md, 26-09-PLAN.md, 26-10-PLAN.md, 26-11-PLAN.md, 26-12-PLAN.md, 26-13-PLAN.md, 26-14-PLAN.md]
cycle: 3
models:
  codex: "gpt-6.2-sol (reasoning=high)"
model_sources:
  codex: "banner"
---

# Cross-AI Plan Review — Phase 26

<!-- gsd:plan-revision-conflicts:begin -->
## Plan-Revision Conflicts
<!-- gsd:plan-revision-conflicts:end -->

## Codex Review

## 26-01

**Summary.** The revised plan fixes the misleading migration notice at its source and keeps the TUI label long enough to be useful.

- **Strengths.** `classify` is the right seam. It separates a held or removed default that was demoted from a gather, apply, or record failure that leaves the repository unchanged. The proposed wording change does not need to change those transitions. `baude-core/src/migration.rs:322–376`
- **Prior MEDIUM — resolved.** The RED commit now migrates the caller in `ui.rs` while retaining the old label. The test can fail on the label instead of failing to compile. The separate wording concern from cycle 1 is also resolved at plan level: only the text the formatter supplies is constrained, and the plan tests a name and path containing parentheses. `26-01-PLAN.md:149–162,209–215`, `baude/src/ui.rs:2262–2269`
- **Concerns and suggestion.** No new blocking concern. Keep the explicit check that `checked_at_ms` advanced. Reading the seeded note alone does not exercise `publish_default`. `baude/src/app.rs:1642–1652,10490–10504`
- **Risk — LOW.** The behavioral change is confined to classification, wording, and cache lifetime.

## 26-02

**Summary.** The daemon wire change and PWA rendering are appropriately bounded. The plan now distinguishes automated evidence from a paired-phone observation.

- **Strengths.** The removed-default test matters because `Removed` has no reason in its default description. Keeping a note across an equal republish addresses the actual deletion point. Choosing a constant label preserves the existing escaping boundary for the reason. `baude-core/src/default_row.rs:1640–1645`, `bauded/src/manager.rs:5850–5857,6087–6105`, `bauded/web/removal-controller.js:608–614`
- **Prior MEDIUM — resolved by explicit deferral.** The paired-phone observation is no longer an unscheduled release gate. The documented first-run condition matches the in-memory note seeding. The MEDIUM test suggestion is also addressed: the test now requires `default_checked_at_for_test` to advance. `26-VALIDATION.md:116`, `26-02-PLAN.md:128–139`, `bauded/src/manager.rs:1625–1642,6001–6007,6052–6068`
- **LOW — scope wording.** Task 2’s done statement still reads like the paired phone was observed. Say that the renderer and cache contract were verified automatically and that installed-client activation remains deferred. `26-02-PLAN.md:191–210`, `bauded/web/sw.js:10–19`
- **Risk — LOW.** The wire and renderer have direct checks. Installed-phone behavior remains explicitly unverified.

## 26-03

**Summary.** The pinning walk and new migration controls are sound in design. The claim of complete coverage on both repository shapes depends on 26-14 and is not closed yet.

- **Strengths.** A fetched `trunk` alongside `origin/main` distinguishes the reachable-remote answer from the fallback. The walk uses production Enter and resets the tick throttle, and the refusal now checks persisted health and role. These resolve the earlier discriminator, shortcut, and disk-readback findings. `baude-core/src/git.rs:1686–1715,1771–1798`, `baude/src/app.rs:15676–15713,26912–26915,28604–28624`
- **Prior MEDIUM — migration control resolved.** Omitting the switch removes the live evidence for demotion. Leaving the first app’s schema 4 file untouched removes the migration and therefore the new backup. Those are independent controls, unlike skipping `drift_like_v2`. `26-03-PLAN.md:183–185`, `baude-core/src/testing.rs:598–603,625–651`, `baude-core/src/default_row.rs:676–698`
- **Prior MEDIUM — both-shape proof partially resolved.** This plan now limits its claim and delegates the missing cells. The matrix still inherits some tests without the evidence the criterion calls for. See 26-14. `26-03-PLAN.md:25–27`, `26-14-PLAN.md:67–76`, `baude/src/app.rs:15766–15786,16475–16495`
- **Suggestion.** Keep the walk and its controls. Make the matrix, rather than this plan’s broader task title, the source of truth for which routes have disk and Git evidence.
- **Risk — MEDIUM.** The new walk is useful, but the phase could still overclaim what the combined suite proves.

## 26-04

**Summary.** The daemon test now separates migration, first API response, and later polling. That makes it possible to identify which stage produced the result.

- **Strengths.** The test-only report is captured before recovery and reopen. Reading it first, then `/rows`, then the saved role and branch avoids crediting migration with a repair made by a later poll. That also resolves the earlier attribution and missing persistence assertions. `bauded/src/manager.rs:1625–1642,1678–1707`, `bauded/src/api.rs:10513–10529,11531–11546`
- **Prior MEDIUM — resolved.** The current-schema control now omits the entire v2 rewrite, so the migration arm cannot record a report. The separate schema 3/no-switch control exercises `Unchanged` instead of `Moved`. `26-04-PLAN.md:104–110`, `bauded/src/manager.rs:1597–1642`, `baude-core/src/migration.rs:358–376`
- **LOW — tighten the Git assertions at P2c.** In addition to counting the new worktree, assert its exact registered path and branch and that no ref moved. The production creation path can create a tracking branch when a local one is absent, but this fixture already has `main`. `26-04-PLAN.md:138–143`, `baude-core/src/git.rs:3025–3058`
- **Risk — LOW.** The remaining gap is test precision around an intentional Git write, not migration attribution.

## 26-05

**Summary.** The revised upgrade text handles the common online fallback correctly, and the release-text guard is rightly treated as a format check rather than the final rendering oracle.

- **Strengths.** Checking the generated notes separately is stronger than trying to duplicate the whole parser. The proposed `release-tree` fixture also matches the seven-file shape of the actual `e02ba91..7dcdac3` release-metadata diff. `26-05-PLAN.md:173–181,212–215`, `.github/workflows/release-please.yml:31–36,42–66`, `release-please-config.json:10–28`
- **Prior MEDIUM — substantially resolved, with a wording edge left.** The revision restores the silent-remote fallback and the warning when an unfetched answer can keep a verified HEAD. But “only when nothing is recorded” still overstates it. A dangling or otherwise non-verified recorded value is not a verified HEAD. A remembered dangling HEAD can also block the name fallback. Say “when there is no verified recorded HEAD” and describe the normal fallback with “when no remote has usable evidence and no invalid recorded HEAD blocks it.” `26-05-PLAN.md:134,171,177`, `baude-core/src/git.rs:1404–1441,1650–1669,1771–1798`
- **MEDIUM — the release-tree checker should compare tree-entry types and modes.** As specified, `diff --name-only` plus `git show` content checks can accept an allowed path whose executable bit also changed. Compare raw tree entries, require the same ordinary-file mode, and add a mode-only mutation to the self-test. `26-05-PLAN.md:215`, `.github/workflows/release-please.yml:56–65`
- **Risk — MEDIUM.** The checks are useful, but the prose and the tree proof should match their stated guarantees.

## 26-06

**Summary.** The refusal drill has strong independent evidence. The downgrade drill now tests for a runtime, but the launcher can still quit before the runtime marker is written.

- **Strengths.** The daemon’s pre-POST save refusal, separate admission `503`, process liveness, and unchanged bytes prove different things. The neutral-directory and empty-config controls also prevent launch admission from masquerading as restored state. `v2.8.1:bauded/src/manager.rs:1219–1229,2265`, `v2.9.0:baude/src/app.rs:1778–1782,1784–1815`, `26-06-PLAN.md:126,158–164`
- **Prior MEDIUM — first-frame race partially resolved.** `backup at` is a valid completion marker for the v3 TUI because the notice queues after restore. On the old TUI, the clone row can draw while Phase B is still releasing children. A clone-name wait is a row-readiness check, not a runtime-readiness check. `26-06-PLAN.md:120–124,158`, `baude/src/app.rs:5941–5957`, `v2.9.0:baude/src/main.rs:815–845`
- **Prior MEDIUM — runtime proof resolved as an assertion, still exposed to that race.** P4 and D7 now fail without the real marker. Make the positive runs wait for a marker written by the current TUI invocation **before** sending quit. Give each invocation its own marker file, or consume only new records and retain child identity instead of later signaling historical bare PIDs. `26-06-PLAN.md:123,158–164`, `baude-core/src/session.rs:885–910`
- **Risk — MEDIUM.** As planned, the drill should not falsely certify a missing runtime, but it can fail intermittently on a working one.

## 26-07

**Summary.** Reusing production for the expected transition is the right direction. Running full production startup against live checkouts is not a read-only implementation of that idea.

- **Strengths.** Filename plus checkout key matches the two production stores and is stable across reordering. Explicit dispositions, the exact launch list, and byte-equal backup checks materially improve the audit. `26-07-PLAN.md:138–142`, `baude-core/src/workspace.rs:85–94`, `baude-core/src/migration.rs:232–242,281–286`
- **Prior HIGH — Python model replaced, but the requested read-only oracle is not resolved.** Production now makes the decision, which removes the duplicated holder and resolution rules. The full launch adds effects outside the migration boundary and the capture does not prove containment. **Prior HIGH — ancestor disclosure:** routed to 26-13, where the known blob is in scope but the general scan still has holes. `26-07-PLAN.md:140,283–287`, `baude-core/src/migration.rs:322–346`, `baude/src/app.rs:2174–2237`
- **Prior MEDIUM — resolved.** Scratch calls now use `--rehearsal`, and the stale/unlaunched negative cases alter bytes rather than timestamps. **New MEDIUM — the unlaunched case still needs a correctly scoped fixture.** Its `before.json` must be generated with only the TUI file in `launch:`. Reusing the two-launch record makes `covered` fail first, and `after` has no `--dispositions` or `--expect-audit` parameters to redefine it. `26-07-PLAN.md:113–116,137,142–143,171`
- **HIGH — durable rows alone are not the production verdict.** An audited row can stay on the same recorded branch because that branch is now the resolved default, or it can stay primary because a holder is retained but unusable. Conversely, `NotCreated`, `Held`, and `Removed` can all leave no persisted primary. Export the production default state, resolved branch, and public reason where the migration decides them. Test a same-branch usable checkout and a retained unusable holder. Match disk rows separately. `26-07-PLAN.md:27,140–142`, `baude-core/src/default_row.rs:558–586,632–663,1604–1645`
- **Risk — HIGH.** Do not run either live preview until its execution boundary and verdict are corrected.

## 26-08

**Summary.** The gate and pair provenance requirements are substantially better. The re-entry procedure needs to distinguish a product change from a change to the evidence that certified it.

- **Strengths.** Bracketing each gate with clean-tree and SHA checks is appropriate because Linux mounts the checkout writable and some gate Cargo calls are not locked. Fresh pairs plus `PAIR_FROM` close the prior MEDIUM about a new build sitting beside an old migrated pair. The prior MEDIUM history-gate suggestion is implemented as an explicit evidence row, subject to 26-13’s scanner fixes. `scripts/gate.sh:68–76,110–117,189–201`, `26-08-PLAN.md:104–106,153–156`, `26-06-PLAN.md:124–126`
- **Prior HIGH — resolved for the omitted production files, only partially for evidence reuse.** The inverted allowlist catches changes to lifecycle, launch, UI, and other compiled code by default. But `.planning/` contains the checker and preview whose verdict is being carried. An older PASS need not satisfy a corrected checker, even if the binaries are behaviorally unchanged. `26-08-PLAN.md:103–108`, `26-07-PLAN.md:140–142`, `baude-core/src/migration.rs:322–346`
- **MEDIUM — candidate refresh is underspecified on retry.** Step 1 writes the scratch SHA, while a fix or scrub restarts at step 2. Task 2 reads the scratch file again. Refresh it explicitly whenever HEAD changes, before rerunning candidate evidence. Bind carried live evidence to the checker revision and rejudge preserved evidence when that checker changes. `26-08-PLAN.md:104–108,145–159`
- **Risk — MEDIUM.** First-pass gating is strong. Re-entry can otherwise carry a stale verdict or check against a stale SHA.

## 26-09

**Summary.** The gated object is now the input to publication. The write journal still cannot recover from one of the most important interrupted updates.

- **Strengths.** An explicit expected tip or empty lease limits the ref update to the chosen branch. Extracting the body, squash text, and checker from `gated_sha` closes the prior HIGH about jointly edited local files controlling a new PR. `26-09-PLAN.md:97–110,173–177`
- **Prior MEDIUM — partially resolved.** The first push and lost PR-creation receipt have recovery paths, and the open-PR query is repeated for push/create. But `push-unconfirmed` is defined only when there is **no** `pushed_sha`. A successful re-gated push whose receipt is lost leaves the old `pushed_sha` and the new remote tip, which matches no safe resume state. Process a pending intent first, even when an older receipt exists, and record the PR edit intent too. Reconcile the exact target SHA, expected old tip, and exact body before retrying. `26-09-PLAN.md:99–105,174–177`
- **MEDIUM — exact-body verification is incomplete.** `git diff "$GATED" HEAD` compares commits, not working-tree copies. The format checker verifies the override and markers, not equality of the full PR body. Byte-compare the gated body with the outgoing, fetched, and resumed body, allowing only stated newline normalization. Use the same comparison at 26-11 handoff. Also make 26-09’s precondition accept the two re-entry replies 26-08 already authorizes. `26-09-PLAN.md:90–110,176–177`, `26-05-PLAN.md:175–181`, `26-08-PLAN.md:188–191`
- **Risk — MEDIUM.** The lease guards against clobbering another tip, but the plan can dead-end after its own successful write.

## 26-10

**Summary.** The owner’s checkpoint now covers both stores and validates the backup directory before archiving. The early preview must be made safe before the owner or agent runs it.

- **Prior HIGH — audit coverage resolved at the runbook level.** The owner dispositions every candidate and confirms the original eight or holds. The launch list uses exact filenames, including daemon files, rather than treating a workspace as one store. This is owner confirmation of a reconstructed historical set, not independent proof of the original audit. `26-10-PLAN.md:110–112,143–149`, `baude-core/src/workspace.rs:85–94`
- **Prior HIGH — destination ordering resolved for the reviewed case.** The destination check now precedes `tar`, and archive verification follows. **MEDIUM follow-up:** it checks the directory but opens a timestamp-derived filename later. Create the archive exclusively in the validated directory without following an existing symlink at the final name, and keep the member-byte checks. `26-10-PLAN.md:147–148`, `26-07-PLAN.md:200–202`
- **Prior HIGH — production oracle only partially resolved.** The agent’s early run occurs before the owner quits processes or applies preflight. The owner’s actual run also inherits environment inputs that the preview strips, including backend and permission mode. A scratch bind does not redirect all daemon hook traffic. Apply the isolation boundary in `preview` itself, and bind both runs to the same effective inputs that affect the migration verdict. `26-10-PLAN.md:111–112,144–149`, `baude-core/src/workspace.rs:220–226`, `baude-core/src/permission.rs:128–129`, `bauded/src/manager.rs:1322–1329`
- **Risk — HIGH.** Two full previews can cause changes before the config tarball exists. The owner should not equate `preview: PASS` with “nothing happened outside the copy.”

## 26-11

**Summary.** The revised handoff implements the coordinated-window option from cycle 2. It is safer than the original handoff, but the base is still checked client-side.

- **Strengths.** The dialog route is gone, the server checks the feature head, and the post-merge tree and parent checks prove what landed. Reading the squash text and checker from the gated object closes provenance for the squash payload. `26-11-PLAN.md:94–99,147–149`, `.github/workflows/release-please.yml:12–14`
- **Prior HIGH — mitigated, not eliminated.** The one command closes the gap between handoff and the owner starting the command. It cannot close the gap between `ls-remote` and GitHub performing the squash. The plan acknowledges that residual race. If the requirement is to **prevent** any merge onto a moved base, require server-side up-to-date protection without bypass. Otherwise explicitly freeze all writers for the window and retain the post-merge hold. [GitHub CLI merge options](https://cli.github.com/manual/gh_pr_merge), [GitHub protected branch checks](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches#require-status-checks-before-merging)
- **Prior MEDIUM — resolved.** A mismatch now holds the release unless the owner explicitly accepts the deviation, and 26-12 checks the recorded decision. For the routed 26-09 HIGH, the gated squash payload is pinned, but the fetched feature PR body still receives only override validation. Apply the full-body comparison suggested in 26-09. `26-11-PLAN.md:96,149–152`, `26-12-PLAN.md:90`
- **Risk — MEDIUM.** The agreed procedure is workable with a genuine quiet window. The post-merge check cannot undo an unexpected write to `main`.

## 26-12

**Summary.** The revised plan tests release contents, not just identity. It needs a deliberate stop path when `main` advances after the feature squash.

- **Strengths.** The notes comparison, final-head four-target readiness check, and exact five-asset check preserve the earlier fixes. The release workflow really does build the four archives and generate the checksum manifest from them. `26-12-PLAN.md:97–102,152–155`, `.github/workflows/ci.yml:312–362`, `.github/workflows/release.yml:86–139`
- **Prior HIGH — resolved at the plan level for product content, subject to checker hardening in 26-05.** The release head is compared against the verified feature squash, and the tagged merge is then tied to that approved head by both parents and tree. **Prior MEDIUM — resolved.** The manifest must contain an entry for each of the four distinct archives before `shasum` runs. The squash-message mismatch hold is also a real precondition now. `26-12-PLAN.md:90,101–102,152–154`
- **MEDIUM — regeneration does not recover a moved base.** Task 2 says to retry on a regenerated release PR, but Task 1 still requires `main == merge_commit`. Once `main` advances, that predicate remains false. Make it an explicit hold requiring a newly approved base and evidence, or reserve the merge window through publication. Recheck the release head after collecting all pre-handoff evidence and use the gated checker again for post-publication notes. `26-12-PLAN.md:97–103,131–135,155`, `.github/workflows/release-please.yml:12–14,42–66`
- **Risk — MEDIUM.** The checks should stop an unrelated tree, but normal branch movement can strand the release without a route forward.

## 26-13

**Summary.** The ancestor-blob scrub is the right fix for the known disclosure. The plan’s assertion that it scans every path and excludes all published history is stronger than its commands support.

- **Strengths.** The known table is in `baa10ce`, an ancestor of `6a61276`. A clean tip cannot clear that finding. Scanning new blob contents, rehearsing that exact case, and preserving a backup ref and tip-tree invariant address the failure reported in cycle 2. `26-REVIEWS.md:143–150`, `26-13-PLAN.md:125–130,186–190`
- **Prior HIGH — addressed for the known text blob, not fully resolved as a publication guard.** `rev-list --objects` can print only one name for a reused object, and can omit a blob already reachable from the base even when a new path points to it. Printing the offending path can itself disclose the token. Enumerate tree entries with NUL-delimited paths, report path hits using an opaque identifier, and preserve the frozen token inventory separately from later candidate reruns. [Git object-name semantics](https://git-scm.com/docs/git-rev-list#Documentation/git-rev-list.txt---object-names)
- **HIGH — protect the recovery refs and reconcile re-entry before rewriting.** `filter-branch -f` followed by deleting **all** `refs/original/` can destroy unrelated recovery refs. Also, `pushed_sha` need not remain an ancestor after 26-08 rebases, and `--remotes` only sees local remote-tracking refs, not every published PR head. For the initial scrub, require a clean original-ref namespace or isolate the rewrite and retain the backup. On re-entry, preserve known published heads as exclusion evidence and stop for an explicit range decision when the pushed head is no longer an ancestor. `26-13-PLAN.md:129,186–190`, `26-08-PLAN.md:104–105`
- **Risk — HIGH.** Require the corrected scan before the first public push. The known ancestor leak is concrete, even though no scrub was executed in this review.

## 26-14

**Summary.** The matrix makes the coverage claim reviewable. Test-name existence does not yet prove each cell has the promised fixture and evidence.

- **Strengths.** Splitting the unfetched case into refused and kept matches distinct production arms. Including held, removed, detached, and reuse closes real gaps in the earlier walk. `26-14-PLAN.md:101–102,125–129,156–161`, `baude-core/src/git.rs:1771–1798`, `baude-core/src/default_row.rs:577–663`
- **Prior MEDIUM — partially resolved.** The missing routes now have named tests, but inherited clone R7 neither pushes the feature branch nor reads the saved file. Clone R8b checks the warning and recorded HEAD, not the saved row. The init R2 test switches back to `main` before admission, so `trunk` can be `NotCreated` and there is no persisted primary row on `trunk` to assert. `baude/src/app.rs:15000–15013,15766–15786,16475–16495`, `26-14-PLAN.md:127`
- **MEDIUM — validate evidence per cell rather than counting names.** Extend the inherited tests with disk assertions. For init R2, put the checkout on `trunk` for a positive persisted-primary assertion, or explicitly prove `NotCreated` with no primary on disk. Have the check validate all expected route rows and both cells, then run the exact test set named in the matrix. `26-14-PLAN.md:101,166–168`, `baude-core/src/default_row.rs:633–663`
- **Risk — MEDIUM.** The matrix will be valuable once its cells demonstrate the same standard of evidence.

## Preview side effects

**Verdict — HIGH. Do not run the early or authoritative live preview as written.** `XDG_CONFIG_HOME` redirects baude’s config and state writes. It does not make a repository, managed worktree, login shell, process table, or live daemon private. The checked-in source establishes reachable write paths, not that any particular one has already run on the owner’s machine.

| Severity | Effect and source trace | Would the planned capture detect it? |
|---|---|---|
| **HIGH** | **Checkout and standalone-folder files.** TUI restore reopens active sessions and admits its launch directory. Daemon restore reopens active or launching checkouts and restores standalones. Both call `prepare_cwd` before executing the command. Claude creates `.claude` and rewrites `settings.local.json` even when the merged bytes would be identical. The hook uses the current binary’s path, so a preview can replace an installed hook with one pointing at the preview build. In prompt mode the same path also seeds `.mcp.json`. The specified preview strips `BAUDE_PERMISSION_MODE`, so that direct MCP write is not expected in this preview, but it can occur in the real run. `baude/src/app.rs:2174–2237,4319–4341`, `bauded/src/manager.rs:1678–1707,3958–3969`, `baude-core/src/hook.rs:358–388`, `baude-core/src/backend/claude.rs:96–105,144–159` | **No.** This is worktree inventory porcelain, not status. It misses tracked file edits, untracked and ignored files, and existing-file rewrites with unchanged bytes. Restored sessions can also be in repositories with no audit ID. |
| **HIGH** | **Real child commands and login shells.** `BAUDE_CLAUDE_CMD=true` replaces only the Claude command. The production PTY still runs an interactive login shell, falling back to `/bin/zsh` when `SHELL` is unset. A restored `shell_open` starts a separate shell with no command override. OpenCode has its own environment override and otherwise uses the copied config or its default executable. A login profile, OpenCode, or a configured launcher can write into HOME, XDG data, checkouts, temp files, or Git and can make network calls. `baude-core/src/pty.rs:166–182,327–347`, `baude-core/src/backend/mod.rs:150–164`, `baude/src/app.rs:4373–4386`, `bauded/src/manager.rs:4007–4037` | **Mostly no.** Even within audited repos it would see only lasting changes to the selected Git fields. Profile writes, logs, caches, indexes, and unmanaged paths are outside the comparison. |
| **HIGH** | **Live process recovery and daemon contact.** Both restores run teardown recovery, which can signal a still-matching saved process group with TERM and then KILL. A private config lock does not protect that group. Separately, the TUI reads copied daemon URLs and auto-daemon settings. Launch admission can send a create request to a real daemon even if the preview later times out. A preview daemon binds a scratch port, but its Claude event URL is hard-coded to `127.0.0.1:8642` if a hook actually runs. `baude/src/app.rs:1413–1421,2180–2188,7538–7545`, `baude/src/main.rs:28–77`, `bauded/src/manager.rs:1322–1329,1679–1683`, `baude-core/src/lifecycle.rs:1050–1094`, `baude-core/src/session.rs:885–910` | **No reliable signal.** Killing a process or writing through a different daemon can leave the audited Git inventory unchanged. Timeouts do not roll those effects back. |
| **LOW on the traced local path.** | **Git and managed-worktree commands.** The migration writes its state backup and replacement, gathers Git facts offline, and records rows. Normal TUI launch admission is offline, may sweep existing rows and lift suppression, and reopens an existing checkout without creating one. Daemon reopen reconciles an existing checkout. Activation recovery is observational. The ordinary TUI and daemon rechecks gather and commit state, not Git. I found no direct startup route here to `git fetch`, `remote set-head`, branch creation, worktree add/remove, or `git worktree prune`. The explicit online path can record a remote HEAD through `update-ref` or `symbolic-ref`. Explicit activation/open can allocate managed directories and markers, add a worktree or tracking branch, and compensate with removal. The removal helper targets one worktree, not repository-wide prune. `baude-core/src/migration.rs:232–286,322–346`, `baude/src/app.rs:3171–3185,3238–3247,3380–3413,10841–10882`, `bauded/src/manager.rs:692–737,4870–4918`, `baude-core/src/lifecycle.rs:1737–1803,2248–2255`, `baude-core/src/git.rs:2699–2773,3016–3058,5387–5402` | **Partial.** A persistent registration change, branch move, or recorded remote HEAD change in an audited repository should be visible. Detached HEAD OIDs are in worktree porcelain, but the separate `symbolic-ref -q HEAD` probe cannot identify a detached commit. Remote names are not URLs or refspecs. The capture misses `branch.*.merge`, other config, tags and stash, reflogs, objects and `FETCH_HEAD`, index bytes, transient locks, and managed-root directories or markers without a registration change. `GIT_OPTIONAL_LOCKS=0` suppresses optional writes such as a status index refresh, not required locks or requested writes. [Git optional locks](https://git-scm.com/docs/git#Documentation/git.txt-codeGITOPTIONALLOCKScode) |
| **LOW for direct config writes, MEDIUM for ancillary effects and readiness.** | **Config, logs, polling, and listener.** Both acquire and stamp a lock and can record the folder/workspace binding under the private config root. TUI may flush breadcrumbs or change suppression there. The daemon creates a private VAPID key if missing, loads no existing subscribers from the proposed copy, and opens a TCP listener. I found no normal startup file logger, PID file, or Unix socket under `XDG_DATA_HOME`. The PID stamp is in the config lock. Claude hook/status artifacts under `/tmp` are separate entry points, not automatic migration writes, but a real child or login profile can invoke them. TUI can also start `ccusage` or post desktop notifications. The daemon migration log precedes recovery, runtime reopen, final startup save, listener bind, and graceful signal setup. It is not a safe signal to send SIGINT or a boundary equivalent to the TUI’s notice. `baude-core/src/launch.rs:104–115`, `baude-core/src/persist.rs:795–834,1795–1800`, `baude/src/app.rs:3153–3167,6300–6309`, `baude/src/usage.rs:89–115,158–169`, `baude-core/src/hook.rs:288–298,433–447`, `bauded/src/push.rs:50–76,187–213`, `bauded/src/manager.rs:1551–1562,1625–1707`, `bauded/src/main.rs:275–343` | **No.** The intended private writes are acceptable in a fresh private directory. Git capture does not observe processes, sockets, temporary artifacts, notifications, or completion of the startup save. |

**Recommended isolation.** Add a production **migration-only entry point** that loads the copied state and suppression data and invokes the existing migration and default-facts code, then emits structured outcomes and exits. Keep the real checkout paths, Git binary, workspace, and **read-side** managed scope. Exit before launch admission, teardown recovery, PTY creation, hook seeds, daemon attachment, push setup, and pollers. Use a fresh private output directory and enforce read-only access to the live paths where possible. This preserves the evidence that decides another-workspace, suppressed, locked, prunable, and missing-holder cases. Merely changing `XDG_DATA_HOME` moves the root used by `ManagedScope::foreign_workspace` and can change a `Held` into an adoptable checkout. A plain clone likewise loses the original common-directory identity and linked-worktree inventory. `baude-core/src/git.rs:3757–3763,3858–3891`, `baude-core/src/default_row.rs:268–283,558–663`

Compare like with like. Capture the real launch’s migration result **at the same boundary**, then separately verify backup bytes, persisted rows, and the reason the owner sees after normal restore. If full startup parity is a requirement, use a disposable same-path filesystem snapshot or copy-on-write environment with private process and network boundaries. Verify that it preserves the Git common directories, sibling worktrees, effective Git configuration, and holder facts. A private HOME is useful for child isolation, but it is not a substitute for those facts. Snapshot-and-restore of just two checkout files is too narrow as the default and can overwrite concurrent user edits.

Expand the rehearsal beyond a healthy clone. Include tracked and ignored seed files, a saved shell pane, a non-audited restored checkout, copied daemon settings, and a foreign managed holder. Assert that the preview cannot write outside scratch or contact a live daemon, then verify the production verdict still matches the controlled live launch. Treat the Git comparison as an independent invariant, not a prevention mechanism. Ordinary seeding on the **owner-authorized real launch** can be documented as expected runtime behavior. It is not harmless or necessary in an unapproved preview, and the config tarball cannot restore checkout files or terminated processes.

The review was read-only at `6a61276`. I did not run a build, either binary, or any plan script against live state.

---

## Consensus Summary

Cycle 3, the final cycle, single reviewer: Codex, source-grounded with `file:line` citations against the repo at `6a61276`, the v2.8.1 and v2.9.0 tags and the release workflows. All 14 plan ids were covered, plus the requested `## Preview side effects` section. With one reviewer the consensus gate does not apply, so every HIGH counts as raised. The orchestrator independently confirmed the central preview finding against source: `baude/src/app.rs:4340` and `bauded/src/manager.rs:3969` call `prepare_cwd` on every spawn, including restore, and `baude-core/src/hook.rs:368-388` and `baude-core/src/backend/claude.rs:144-160` rewrite `.claude/settings.local.json`, and in prompt mode `.mcp.json`, with the `current_exe()` path, so a preview run against the live checkouts would point their hooks at the preview build.

Cycle 2 to cycle 3: the reviewer judged resolved the 26-01, 26-02, 26-04 and 26-06 runtime-assertion MEDIUMs, the 26-03 migration control, the 26-07 scratch-isolation and byte-change MEDIUMs, the 26-08 omitted production files HIGH, the 26-09 gated-object provenance HIGH, the 26-10 audit-coverage and destination-ordering HIGHs, the 26-11 squash-text provenance and mismatch-hold items, and the 26-12 release-content HIGH. The 26-11 merge race is mitigated by the coordinated window, with a residual client-side race the plan acknowledges.

### Agreed Strengths
- Production now decides the live-migration outcome instead of a Python model, ids are `<state file>:<checkout key>`, dispositions must cover every candidate, and the launch list names exact files including daemon stores.
- The test-side revisions land: non-fallback `trunk`, production Enter, migration-boundary attribution before `/rows`, independent schema controls, and a route-by-shape matrix that makes the coverage claim reviewable.
- Release-path provenance is pinned to the gated object for the body, squash text and checker, with post-merge tree and parent checks and exact asset checks.

### Agreed Concerns
Highest priority, all from the single review:
1. **The 26-07 `preview` is not read-only and must be isolated (26-07, 26-10, Preview side effects).** Full TUI and daemon startup against the live checkouts reseeds `.claude/settings.local.json` with the preview binary's path, starts real login shells and restored shell panes, runs teardown recovery that can TERM and KILL a still-matching live process group, and can reach a live daemon through copied config. The Git capture detects none of these. The reviewer recommends a production migration-only entry point that loads the copied state, runs the existing migration and default-facts code against the real checkouts, Git and read-side managed scope, emits structured outcomes and exits before admission, recovery, PTY creation, hook seeds, daemon contact and pollers. A private `XDG_DATA_HOME` or plain clones are not acceptable substitutes because they change the managed-scope and holder facts that decide the verdict. Seeding during the owner's authorized real launch is expected runtime behavior and can be documented.
2. **Persisted rows are not the production verdict (26-07).** Same-branch rows and missing primaries are ambiguous across `NotCreated`, `Held`, `Removed`, a resolved default equal to the recorded branch, and a retained unusable holder; the verdict should come from the migration's own default state, resolved branch and reason.
3. **Preview inputs differ from the owner's real run (26-10).** The early preview runs before the owner quits processes or applies preflight and strips environment inputs such as backend and permission mode that the real run inherits.
4. **History scrub guard gaps and recovery-ref safety (26-13).** The object scan can miss reused or base-reachable blobs and can print the secret path; `filter-branch -f` plus deleting all `refs/original/` can destroy unrelated recovery refs, and re-entry does not handle a pushed head that is no longer an ancestor.
5. **Re-entry and resume state (26-08, 26-09, 26-12):** carried evidence is not bound to the checker revision, the scratch SHA is not refreshed on retry, a lost receipt on a re-gated push dead-ends, the PR body is not byte-compared, and a moved `main` after the feature squash has no route forward.

### Divergent Views
None, single reviewer.
