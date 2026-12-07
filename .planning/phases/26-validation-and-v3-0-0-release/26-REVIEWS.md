---
phase: 26
reviewers: [codex]
reviewed_at: 2026-12-07T21:44:22Z
plans_reviewed: [26-01-PLAN.md, 26-02-PLAN.md, 26-03-PLAN.md, 26-04-PLAN.md, 26-05-PLAN.md, 26-06-PLAN.md, 26-07-PLAN.md, 26-08-PLAN.md, 26-09-PLAN.md, 26-10-PLAN.md, 26-11-PLAN.md, 26-12-PLAN.md]
cycle: 2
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

**Summary.** The ledger resolves the wording and migration-boundary findings. The note-lifetime fix also targets the right code, but the prescribed RED step will not compile as written.

**Strengths**

- `classify` currently groups held and removed demotions under `Left`, while gather, apply and record failures leave or restore the original state. Splitting those outcomes fixes the notice without changing migration behavior. The verbatim-name test also addresses the old comment’s contradiction with how the message formats names and paths. `baude-core/src/migration.rs:328–375`, `baude-core/src/migration.rs:109–140`

**Concerns**

- **MEDIUM — Task 2 renames the accessor before migrating all callers.** The RED step replaces `migration_left_reason` in `app.rs`, but `ui.rs` still calls it until GREEN. That produces a compile failure instead of the promised failing modal assertion. `.planning/phases/26-validation-and-v3-0-0-release/26-01-PLAN.md:211–223`, `baude/src/ui.rs:2266–2269`

**Suggestions**

- Update the modal caller during RED while retaining its hard-coded label. Then make GREEN read `kind.label()`. In the lifetime test, keep the new-check timestamp assertion so the test proves a republish actually happened. `baude/src/app.rs:1642–1652`, `baude/src/app.rs:10490–10504`

**Risk assessment — LOW.** The defect is in the test sequence. The proposed production change is narrow and tests the relevant boundary.

## 26-02

**Summary.** The removed-default wire case resolves the cycle-1 coverage gap. Comparing the previous and next rows fixes the unchanged-poll problem in process, but it does not prove the installed-phone observation promised by the plan.

**Strengths**

- `commit_default_facts` can republish without a durable change, and `publish_default` currently deletes the note unconditionally. Comparing rows is the right fix. A separate removed case matters because the `Removed` default description carries no reason of its own. `bauded/src/manager.rs:5850–5857`, `bauded/src/manager.rs:6088–6105`, `baude-core/src/default_row.rs:1640–1645`

**Concerns**

- **MEDIUM — The phone UAT has no scheduled execution point.** The note is in memory and seeded when migration writes, so it is not guaranteed to survive a daemon restart. The cache bump replaces cached assets when the worker activates, but the node and Rust tests do not prove that an installed phone has loaded the new shell. The live run explicitly uses a local TUI with no daemon. `bauded/src/manager.rs:1625–1642`, `bauded/src/manager.rs:6052–6068`, `bauded/web/sw.js:10–19`, `.planning/phases/26-validation-and-v3-0-0-release/26-VALIDATION.md:107`

**Suggestions**

- Explicitly defer the phone observation or schedule it against a scratch daemon. In the unchanged-poll test, assert that `default_checked_at_for_test` advanced, so merely rereading the seeded note cannot pass. `bauded/src/manager.rs:692–705`, `bauded/src/manager.rs:6001–6007`

**Risk assessment — MEDIUM.** The API and renderer changes are well bounded. The unproven claim is installed-client behavior.

## 26-03

**Summary.** The non-fallback `trunk` fixture, production Enter route and disk assertions materially improve the tests. The ledger resolves those findings, but the migration control does not prove what it claims and the coverage statement is broader than the matrix.

**Strengths**

- A fetched `trunk` with `origin/main` still present distinguishes the remote answer from the name fallback. `enter_on_default_slot` presses the real key path, and `tick_now` resets the throttle the existing walk works around. `baude-core/src/git.rs:1686–1689`, `baude-core/src/git.rs:1771–1777`, `baude/src/app.rs:26912–26915`, `baude/src/app.rs:28604–28624`
- The refusal disposition now checks persisted health and the absence of a persisted primary, closing a real gap in a test that already established the unavailable-repository contract. `baude/src/app.rs:15676–15713`, `.planning/phases/26-validation-and-v3-0-0-release/26-03-PLAN.md:150`

**Concerns**

- **MEDIUM — Skipping `drift_like_v2` is not a reliable negative control.** That helper changes recorded observations, not the row’s role or the file’s schema. The still-present Git switch gives migration live evidence to demote the row, and `write_schema3_state` still gives it a file to back up. The proposed control can pass both assertions it is supposed to break. `baude-core/src/testing.rs:598–603`, `baude-core/src/testing.rs:625–651`, `baude-core/src/default_row.rs:676–698`
- **MEDIUM — The plan does not prove every transition on both shapes.** The shared walk covers the switch and creation sequence, but reuse is an init-only addition and held, removed and detached coverage is still largely inherited. The same distinction applies to resolution routes tested on only one shape. `.planning/ROADMAP.md:220`, `.planning/phases/26-validation-and-v3-0-0-release/26-03-PLAN.md:110–118`, `baude/src/app.rs:26646`, `baude/src/app.rs:26843`

**Suggestions**

- Use a real no-switch control for the demotion assertion and a current-schema input for the no-migration control. List each criterion-1 route and its actual fixture coverage. Add missing cases or narrow the claim to aggregate coverage if that is the intended reading. `baude-core/src/testing.rs:625–651`, `.planning/ROADMAP.md:220`

**Risk assessment — MEDIUM.** The highest-value new tests are sound in design, but their control and coverage claims need correction before they count as release evidence.

## 26-04

**Summary.** The revised daemon tracer resolves both original findings. Its boundary assertion proves who did the work, and the first response, persisted row and Git snapshots prove what callers and disk actually see.

**Strengths**

- `last_migration_for_test()` captures the report before recovery and reopen. Reading it and then `/rows` before polling closes the attribution hole in the clone tracer, which currently polls first. Reading `saved_checkout` independently also verifies the persisted branch. `bauded/src/manager.rs:1625–1642`, `bauded/src/manager.rs:1678–1695`, `bauded/src/api.rs:10513–10529`, `bauded/src/api.rs:11531–11546`

**Concerns**

- **MEDIUM — The daemon control still writes schema 3.** The existing tracer explicitly calls `write_schema3_state` after `drift_like_v2`. Omitting only the latter does not make `last_migration_for_test()` empty. `bauded/src/api.rs:10503–10515`, `.planning/phases/26-validation-and-v3-0-0-release/26-04-PLAN.md:114`

**Suggestions**

- Leave the original current-schema file untouched for the no-migration control. Separately, use a schema 3 file with no Git switch to prove the report distinguishes `Unchanged` from `Moved`. `baude-core/src/migration.rs:358–376`, `bauded/src/api.rs:10503–10515`

**Risk assessment — LOW.** The main test design is sound. The defective negative control is straightforward to fix.

## 26-05

**Summary.** The marker-handling disposition is credible, and comparing generated notes to the approved text is a substantial improvement. The documentation disposition is only partial because the proposed wording still contradicts the resolver in common failure cases.

**Strengths**

- The guard is now presented as a format guard, with generated notes checked separately. The workflow invokes action `@v5`, whose inspected lockfile resolves release-please to `17.6.0`. `.github/workflows/release-please.yml:31–36`. [Action lockfile](https://github.com/googleapis/release-please-action/blob/v5/package-lock.json#L5129-L5136)

**Concerns**

- **MEDIUM — The upgrade text drops the online fallback and overstates the unfetched refusal.** README and the curated footer say the remote decides when asked and an unfetched remote default is refused. The actual rule keeps a verified recorded HEAD when the remote is silent or its newly advertised default has not been fetched. Only the latter case without a verified recorded HEAD refuses. `README.md:463–480`, `README.md:499–502`, `baude-core/src/git.rs:1771–1798`, `.planning/phases/26-validation-and-v3-0-0-release/26-05-PLAN.md:171`
- **LOW — The upgrade section promises modal/PWA parity for all `Left` outcomes.** Plan 26-02 deliberately excludes unresolved outcomes from the wire note, since those already have `default.reason`. A removed default, conversely, has no reason on the default line itself. `.planning/phases/26-validation-and-v3-0-0-release/26-02-PLAN.md:112–118`, `baude-core/src/default_row.rs:1629–1645`

**Suggestions**

- Use the existing README online cases as the source of truth for the new section and footer. Distinguish a verified HEAD kept with a warning from a refused add, and describe where the PWA shows each reason without promising identical lines. `README.md:470–480`, `README.md:496–507`, `bauded/web/removal-controller.js:603–614`

**Risk assessment — MEDIUM.** The notes checker can faithfully approve documentation that misstates user-visible behavior. Correct the source text before approving it.

## 26-06

**Summary.** The real tag-written inputs, neutral launch directory and controls close the original self-admission loophole. Frame-driven refusal evidence is stronger, but two setup paths still wait for the wrong signal, and the TUI downgrade check proves a durable row rather than a restored session.

**Strengths**

- The daemon’s startup save-guard evidence is distinct from its admission refusal in both tags. Keeping both observations and the byte comparison avoids treating an unchanged file as evidence of refusal. `v2.8.1:bauded/src/manager.rs:1219–1229`, `v2.8.1:bauded/src/manager.rs:2265`, `v2.9.0:bauded/src/manager.rs:1338–1348`, `v2.9.0:bauded/src/manager.rs:2443`

**Concerns**

- **MEDIUM — Pair generation still has a first-frame race.** `pair-v2` and `pair-v3` invoke `quit` without prescribing an expected frame. Its default is any nonblank bottom line, while both old tags draw before restore and current baude queues the migration notice only after restore finishes. The driver can stop recording before the evidence it later requires appears. `.planning/phases/26-validation-and-v3-0-0-release/26-06-PLAN.md:117–122`, `v2.9.0:baude/src/main.rs:815–836`, `baude/src/app.rs:5941–5958`
- **MEDIUM — A restored row is not a restored TUI runtime.** The matching name and checkout key prove the backup loaded. The old TUI separately selects active checkouts and attempts to reopen them, so the row can render even if reopening fails. The daemon’s stronger session-count check has no TUI equivalent. `v2.9.0:baude/src/app.rs:1767–1782`, `baude/src/ui.rs:753`, `baude/src/ui.rs:869–870`

**Suggestions**

- Wait for a mode-specific frame before quitting, including the migration notice in `pair-v3`. If the claim is session restoration on both surfaces, give the saved TUI checkout a deterministic runtime signal and require it in the original-byte and downgrade runs. Otherwise call the TUI proof durable-row restoration. `baude/src/app.rs:5941–5958`, `v2.9.0:baude/src/app.rs:1778–1782`

**Risk assessment — MEDIUM.** Criterion 5’s refusal checks are strong. The setup and downgrade tests still need sharper boundaries.

## 26-07

**Summary.** The ledger improves filename coverage, reason checks and backup comparison. It does not close the high-severity model finding. The checker can predict the wrong outcome on ordinary Git layouts, and its privacy scan does not cover what a push publishes.

**Strengths**

- Treating `Left` as a successful outcome when no transition is possible is consistent with production. Requiring both role/branch evidence and the owner’s observed reason is stronger than accepting generic demotion. `baude-core/src/default_row.rs:499–511`, `baude-core/src/migration.rs:328–344`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:167–175`

**Concerns**

- **HIGH — The Python prediction diverges from production even for single-`origin` repos.** An unrecorded but usable holder is adopted, not held. A recorded holder can still be suppressed, locked, prunable or fail verification. Production also checks attached main HEAD before looking up remote evidence and can leave a repository unchanged when discovery fails. The plan’s row-membership heuristic and two positive rehearsals do not cover those cases. `baude-core/src/git.rs:1378–1394`, `baude-core/src/git.rs:2938–2961`, `baude-core/src/default_row.rs:558–622`, `baude-core/src/migration.rs:328–344`
- **HIGH — Tip redaction leaves private data in pushable history.** The research table is already present in commit `baa10ce`, an ancestor of the reviewed tip. The proposed `git grep` over the candidate tree can pass after a later redaction commit, while the branch push still publishes the ancestor containing the table. `.planning/phases/26-validation-and-v3-0-0-release/26-RESEARCH.md`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:134–137`
- **MEDIUM — Two rehearsal instructions contradict the checker.** `baseline` rejects a private directory under a temporary root, but the rehearsal puts it under the scratch C5 root without a baseline rehearsal flag. Also, an ordinary `touch` does not change file bytes and cannot trip a SHA-256 equality check. `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:130`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:169–175`

**Suggestions**

- Prefer a read-only preview backed by the production transition, paired with independent post-run Git and disk assertions. If keeping the Python model, mark ambiguous holder, discovery and suppression cases unmodeled and rehearse them before the live run. `baude-core/src/default_row.rs:495–622`, `baude-core/src/migration.rs:322–346`
- Sanitize the history intended for publication before gating, then scan every newly reachable commit as well as the final tree. Give scratch `baseline` an explicit rehearsal mode and change bytes in the unlaunched-file negative case. `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:134–137`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:169–175`

**Risk assessment — HIGH.** This plan authorizes proceeding with the only live migration run and guards a public push. Both jobs still have material gaps.

## 26-08

**Summary.** The revised plan fixes the original one-time clean-tree check and schedules fresh drills. Its re-entry logic can still transfer live evidence to a candidate that has changed how restore works.

**Strengths**

- Bracketing both gates with clean-tree and commit checks is useful because Linux mounts the checkout writable and the gate’s Cargo commands do not all use `--locked`. Recording evidence by candidate is also a sound handoff to the push plan. `scripts/gate.sh:68–76`, `scripts/gate.sh:110–117`, `scripts/gate.sh:189–201`

**Concerns**

- **HIGH — The live-evidence carry list omits production inputs.** A change to `lifecycle.rs` can alter the reconciliation recorded during migration or the recovery applied afterward without triggering the proposed diff. `launch.rs` and `ui.rs` also affect which state is opened and whether the owner sees the required reason. An empty allowlist diff does not establish equivalent behavior. `.planning/phases/26-validation-and-v3-0-0-release/26-08-PLAN.md:75`, `baude-core/src/migration.rs:341–345`, `baude-core/src/lifecycle.rs:613`, `baude-core/src/launch.rs:89–113`, `baude/src/ui.rs:2244–2269`
- **MEDIUM — A candidate build ID does not identify the migrated pair.** Plan 26-08 records `head/BUILT_FROM`, but plan 26-06 describes pair reuse without a concrete pair provenance record. A new binary can exist beside an older schema 4 output. `.planning/phases/26-validation-and-v3-0-0-release/26-08-PLAN.md:104`, `.planning/phases/26-validation-and-v3-0-0-release/26-06-PLAN.md:120–124`

**Suggestions**

- Carry live evidence automatically only for positively identified non-behavioral changes. For re-gating, create fresh pairs or bind each pair to both source commits and its pre-/post-migration hashes. Include the history scan in the gated evidence. `.planning/phases/26-validation-and-v3-0-0-release/26-08-PLAN.md:102–106`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:134–137`

**Risk assessment — MEDIUM.** First-pass gating is solid. The residual risk is evidence reuse after a rebase or fix.

## 26-09

**Summary.** The named states resolve the normal resume cases from cycle 1, and the lease is safer than a tracking-ref assumption. The plan is still not re-entrant after a successful GitHub write whose receipt did not reach the summary.

**Strengths**

- Pushing the gated object ID with an explicit expected remote tip, or an empty lease for a new branch, bounds the ref update. Recording the push before attempting PR creation handles a clean failure between the two operations. `.planning/phases/26-validation-and-v3-0-0-release/26-09-PLAN.md:165–169`

**Concerns**

- **MEDIUM — Missing receipts turn a successful write into a dead end.** A push accepted before `pushed_sha` is written is no longer `first`. A created PR whose number was not recorded is neither `pushed-no-pr` nor `pr-open`. Both are states this plan can leave behind. The post-checkpoint steps also do not explicitly rerun the open-PR query for every target before the relevant write. `.planning/phases/26-validation-and-v3-0-0-release/26-09-PLAN.md:95–100`, `.planning/phases/26-validation-and-v3-0-0-release/26-09-PLAN.md:165–169`
- **HIGH — The PR text is not pinned to the approved candidate.** The diff exempts `.planning/`, and `gh pr create` reads the working-tree body under that directory. Editing the local squash text and override together can pass the format guard while publishing different text from what the owner approved. `.planning/phases/26-validation-and-v3-0-0-release/26-09-PLAN.md:105–106`, `.planning/phases/26-validation-and-v3-0-0-release/26-09-PLAN.md:168`, `.planning/phases/26-validation-and-v3-0-0-release/26-05-PLAN.md:173`

**Suggestions**

- Record the authorized target and expected SHA before writing, then reconcile interrupted states from an exact remote-ref and PR match. Read the approved squash and PR body from the gated Git object, and do the same in later verification. `.planning/phases/26-validation-and-v3-0-0-release/26-09-PLAN.md:95–100`, `.planning/phases/26-validation-and-v3-0-0-release/26-09-PLAN.md:165–169`

**Risk assessment — MEDIUM.** The lease limits damage to the branch. Recovery and release-text provenance are the remaining weaknesses.

## 26-10

**Summary.** The isolated build and expanded environment preflight address the original artifact and launch-mode findings. Exact filenames improve verification, but they do not prove all eight required rows were tested, and the runbook validates the backup destination too late.

**Strengths**

- `git archive <gated_sha>` excludes uncommitted source, and the preflight checks real daemon-selection inputs. The workspace-specific filenames match production’s separate TUI and daemon stores. `baude/src/main.rs:28–43`, `baude-core/src/workspace.rs:85–94`, `.planning/phases/26-validation-and-v3-0-0-release/26-10-PLAN.md:100`

**Concerns**

- **HIGH — An incomplete audit can pass.** `before` keeps only supplied IDs and `after` checks only those rows. No step requires reconciliation against the eight original identities. Re-running `baseline` can also reassign sequential IDs as rows enter or leave its sorted output. If a confirmed identity belongs to a daemon store, the TUI-only procedure has no execution route for it. `.planning/ROADMAP.md:221`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:133`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:167–168`, `.planning/phases/26-validation-and-v3-0-0-release/26-10-PLAN.md:129–135`, `baude-core/src/workspace.rs:85–88`
- **HIGH — The runbook writes the sensitive archive before validating its destination.** `tar` writes in step 5 and `before` resolves and checks location in step 6. A synced destination or symlink to one can receive the archive before the checker rejects it. The chained command correctly handles `tar` failure, but does not close this gap. `.planning/phases/26-validation-and-v3-0-0-release/26-10-PLAN.md:130–134`, `.planning/phases/26-validation-and-v3-0-0-release/26-10-PLAN.md:181–183`

**Suggestions**

- Freeze private audit identities by filename and checkout key, and require an explicit disposition for each of the eight before the first launch. Validate the resolved archive destination before writing any archive bytes, then verify the completed archive and member hashes before launching. `.planning/ROADMAP.md:221`, `.planning/phases/26-validation-and-v3-0-0-release/26-07-PLAN.md:167–168`

**Risk assessment — HIGH.** The current checkpoint can approve a partial audit and can create a sensitive backup at a location it later rejects.

## 26-11

**Summary.** The cycle-1 head-pinning fix works for the prescribed CLI command, and the new comparisons can detect a wrong merge. Two release gates are still framed as after-the-fact detection where the plan claims prevention.

**Strengths**

- The explicit squash message and post-merge head, parent and tree checks are good evidence. They matter because the release workflow begins on a push to `main`, before a later inspection can change what landed. `.planning/phases/26-validation-and-v3-0-0-release/26-11-PLAN.md:101–105`, `.planning/phases/26-validation-and-v3-0-0-release/26-11-PLAN.md:141–144`, `.github/workflows/release-please.yml:12–14`

**Concerns**

- **HIGH — The command pins the head only, and the dialog fallback pins neither.** `main` can advance while the owner is at the checkpoint. With loose protection, the same feature head can merge onto a different base, and Task 3 will discover it only after the push to main. Task 2 also explicitly permits the unpinned dialog, contradicting the plan’s own verification claim. `.planning/phases/26-validation-and-v3-0-0-release/26-11-PLAN.md:101–105`, `.planning/phases/26-validation-and-v3-0-0-release/26-11-PLAN.md:122`, `.planning/phases/26-validation-and-v3-0-0-release/26-11-PLAN.md:142`. [GitHub CLI merge semantics](https://cli.github.com/manual/gh_pr_merge), [Strict versus loose branch protection](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches#require-status-checks-before-merging)
- **MEDIUM — A message comparison failure is detected but does not block the next owner merge.** Reporting it as a deviation resolves silent acceptance, not the locked requirement for the curated squash footer. Plan 26-12 requires the tree match and release PR number, not `merged message ok` or an explicit owner decision on the deviation. `.planning/phases/26-validation-and-v3-0-0-release/26-11-PLAN.md:143–146`, `.planning/phases/26-validation-and-v3-0-0-release/26-12-PLAN.md:88–91`

**Suggestions**

- Remove the dialog fallback. Verify strict up-to-date protection without bypass for the owner, or coordinate a merge window and recheck the base in the owner’s command immediately before merging. Make a squash-message mismatch an explicit hold before the release-PR merge. `.planning/phases/26-validation-and-v3-0-0-release/26-11-PLAN.md:120–124`, `.github/workflows/release-please.yml:12–14`

**Risk assessment — HIGH.** The checks identify the wrong tree or message, but currently can do so only after an irreversible main update.

## 26-12

**Summary.** Both cycle-1 findings are substantially addressed. The generated notes are checked against the curated text, and the plan requires four successful builds and five named assets. The remaining holes concern the final release tree and whether every archive was actually checked.

**Strengths**

- The plan verifies the generated text before and after publication and distinguishes the four-target matrix from the earlier required checks. This matches the repository’s CI and publication flows. `.github/workflows/ci.yml:312–362`, `.github/workflows/release.yml:86–117`, `release-please-config.json:5–9`

**Concerns**

- **HIGH — Nothing proves the published source tree is the gated product plus release metadata.** A release PR can have the expected version, notes, final commit headline and successful builds while also carrying unrelated code. The workflow’s finalize step only edits lock/config metadata, but the plan never checks the full PR diff or the tagged tree against that intended scope. The tag-to-merge-commit check proves identity, not content. `.github/workflows/release-please.yml:42–66`, `release-please-config.json:10–28`, `.planning/phases/26-validation-and-v3-0-0-release/26-12-PLAN.md:98–103`, `.planning/phases/26-validation-and-v3-0-0-release/26-12-PLAN.md:147–150`
- **MEDIUM — Five assets plus a successful checksum command does not prove four archives were verified.** `shasum -c` checks the entries present in the manifest. A manifest with one correct entry can pass while three archives go unchecked. The producer writes an entry per tarball, but the verifier does not enforce that contract. `.github/workflows/release.yml:130–139`, `.planning/phases/26-validation-and-v3-0-0-release/26-12-PLAN.md:161`

**Suggestions**

- Before handoff, diff the release head against the feature squash and require metadata-only changes, including the root version-stamped `Cargo.toml` and expected lockfile changes. Recheck the tagged tree after merge. Require exactly one valid checksum entry for each of the four expected archive names before verifying bytes. `Cargo.toml:15`, `.github/workflows/release-please.yml:55–65`, `.github/workflows/release.yml:130–139`

**Risk assessment — HIGH.** This is the last checkpoint before publication. The reviewed and published trees, and all four asset checksums, need direct proof.

## Overall recommendation

**Revise before executing the release path.** The cycle-2 plans improved the migration wording, remote-versus-fallback proof, daemon boundary assertions and release-note comparison. The blockers are narrower now. Sanitize the **history** before any public push, require evidence for all **eight audited identities** before the live run, and make both merge handoffs prove the **approved text and tree**. Fix the fixture controls and checksum coverage alongside those changes.

I reviewed the local source, tag source, workflow files and plan ledgers at `3c48bc7`. I did not run the gates or drills, access the owner’s live state, or change local or remote state.

---

## Consensus Summary

Cycle 2, single reviewer (Codex, source-grounded with `file:line` citations against the repo at `3c48bc7`, the v2.8.1 and v2.9.0 tags, and the release workflows). All 12 plan ids were covered. With one reviewer there is no cross-reviewer corroboration, so every HIGH below counts as raised. The one existence-class HIGH (research audit table in commit `baa10ce`) was confirmed locally: `baa10ce docs(26): research` is an unpushed ancestor of the branch tip, so a tip-only redaction would still publish it on push.

Cycle 1 to cycle 2: cycle 1 raised 10 HIGHs. The reviewer judged the 26-03 fallback-indistinguishable test, the 26-06 downgrade evidence, the 26-09 first-CI-failure dead end and both 26-12 HIGHs as resolved or substantially addressed, and both 26-04 MEDIUMs as resolved. Remaining and new HIGHs are 8.

### Agreed Strengths
- The revisions landed the core cycle 1 fixes: a non-fallback `trunk` remote that tells the remote answer from the name fallback, production Enter plus `tick_now`, migration-boundary attribution before the first `/rows`, frame-driven refusal evidence from tag-built binaries, clean-tree bracketing of both gates, named resume states with an explicit lease, an isolated `git archive` build, a head-pinned merge command, and generated-notes comparison with four-build and five-asset checks.

### Agreed Concerns
Highest priority, all from the single review:
1. **Public history leak (26-07, 26-08):** the private audit table is already in commit `baa10ce`; a tree-only scan passes after a redaction commit while the push still publishes the ancestor.
2. **Live-check oracle and audit completeness (26-07, 26-10):** the Python prediction diverges from production for ordinary single-`origin` layouts, and nothing forces all eight audited identities to be dispositioned before the first launch.
3. **Archive written before its destination is validated (26-10).**
4. **Evidence and text provenance across re-entry (26-08, 26-09):** the live-evidence carry list omits behavioral inputs like `lifecycle.rs`, `launch.rs` and `ui.rs`, and the PR body is read from the working tree rather than the gated object.
5. **Irreversible merges still detect rather than prevent (26-11, 26-12):** head-only pin with an unpinned dialog fallback and no base recheck; no proof the release PR and tag tree are the gated product plus release metadata only.

### Divergent Views
None, single reviewer.
