---
phase: 26
reviewers: [codex]
reviewed_at: 2026-12-07T20:58:09Z
plans_reviewed: [26-01-PLAN.md, 26-02-PLAN.md, 26-03-PLAN.md, 26-04-PLAN.md, 26-05-PLAN.md, 26-06-PLAN.md, 26-07-PLAN.md, 26-08-PLAN.md, 26-09-PLAN.md, 26-10-PLAN.md, 26-11-PLAN.md, 26-12-PLAN.md]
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

**Summary**  
The plan fixes the misleading migration notice at the right layer. It can distinguish a demotion from an untouched repository without changing the migration’s Git or persistence behavior.

**Strengths**

- The core already knows whether a `PrimaryDefault` was demoted. Splitting the existing `Held` and `Removed` arm preserves the resolved row and reason. The TUI announcement and daemon log already consume the same report text. `baude-core/src/migration.rs:358`, `baude/src/app.rs:2118`, `bauded/src/manager.rs:1634`

**Concerns**

- **MEDIUM** — The proposed “no parentheses anywhere” invariant is not enforceable by the formatter as planned. The message includes a filesystem path and repository name verbatim. A legitimate path such as `repo (old)` violates it. The commit guard checks *nested* parentheses in authored text, a different condition. `baude-core/src/migration.rs:136`, `baude-core/src/migration.rs:266`, `scripts/check-commit-message.sh:40`
- **LOW** — “Left byte-equal” applies to the repository’s rows at the migration boundary. The containing file is rewritten at schema 4, and ordinary restore can subsequently update a missing row’s health. The existing daemon test explicitly distinguishes these stages. `baude-core/src/migration.rs:281`, `bauded/src/api.rs:10819`, `bauded/src/api.rs:10891`

**Suggestions**

- Preserve user paths and names. Apply the parentheses guard to curated release text, and test the runtime formatter’s fixed wording and public-error handling separately. Document what “left” means at the migration boundary.

**Risk assessment — LOW.** The classification change is narrow and well supported by the existing restore tests.

## 26-02

**Summary**  
The additive daemon field and constant PWA labels are a sound way to expose demotions. The plan proves rendering from a supplied payload more convincingly than it proves a phone user will receive that payload.

**Strengths**

- `/rows` reads the cached note without a Git call. The proposed constant label preserves the existing reason-escaping boundary, and the cache bump exercises the worker’s existing install and activation path. `bauded/src/manager.rs:6071`, `bauded/web/removal-controller.js:608`, `bauded/web/sw.js:10`

**Concerns**

- **MEDIUM** — A poll can republish the same held or removed result and clear the note before a phone opens. The daemon publishes even when durable state did not change, `publish_default` removes the note unconditionally, and cached results become due after 30 seconds. The first in-process `/rows` test and service-worker literal test do not establish the proposed phone observation. `bauded/src/manager.rs:5824`, `bauded/src/manager.rs:5851`, `bauded/src/manager.rs:6094`, `baude-core/src/default_row.rs:1095`, `bauded/src/web.rs:199`
- **LOW** — The wire test only exercises held demotion. `Removed` is materially different because the default view supplies no branch or reason, making the migration note the only explanation on that surface. `bauded/src/api.rs:10858`, `bauded/src/manager.rs:1124`

**Suggestions**

- Specify the intended note lifetime. If it should survive an unchanged recheck, test that followed by a real recovery. If it is deliberately transient, stage the phone check on a fresh scratch migration. Add a removed-demotion `/rows` case.

**Risk assessment — MEDIUM.** The wire change is small, but the user-visible result depends on timing the proposed tests do not cover.

## 26-03

**Summary**  
The clone and init fixtures strengthen the TUI coverage. Two proposed oracles need correction before the walks can count as end-to-end evidence.

**Strengths**

- `admission_repo` uses the pushed-repository helper, and the clone builder creates a distinct topology. Saved-state reads plus worktree and ref snapshots are stronger than inspecting app memory alone. `baude/src/app.rs:11513`, `baude/src/app.rs:11580`, `baude/src/app.rs:16398`, `baude-core/src/testing.rs:575`

**Concerns**

- **HIGH** — The new clone `ls-remote` test expects `main`, which the online name fallback can also choose and record as `origin/HEAD`. Both the Git and disk assertions can pass with the remote query broken. The existing init R1 test has the same indistinguishable result. `baude-core/src/git.rs:1438`, `baude-core/src/git.rs:1697`, `baude-core/src/git.rs:1725`, `baude/src/app.rs:15020`
- **MEDIUM** — The walk calls `open_default_for_test`, which directly invokes core and saves, bypassing the production Enter path’s guards and reservation. Also, bare consecutive `tick()` calls may not run the default check. The existing deterministic `tick_now` helper resets its one-second throttle. `baude/src/app.rs:16207`, `baude/src/app.rs:10242`, `baude/src/app.rs:10849`, `baude/src/app.rs:26912`
- **MEDIUM** — The existing refusal test reads the repository identity from disk, but checks unavailable health and the absence of a default child only in memory. That leaves a gap in the claimed disk proof for R5. `baude/src/app.rs:15689`, `baude/src/app.rs:15707`

**Suggestions**

- Make the reachable remote advertise a fetched, non-fallback branch while `origin/main` remains present. Drive production Enter and use `tick_now` for each transition. Assert the unavailable parent and no default child directly in the saved file. Prefer a behavior-changing control over mutating expected literals.

**Risk assessment — HIGH for criterion 1 as written.** A regression that disables remote resolution could still receive a green result.

## 26-04

**Summary**  
The daemon walk uses the real route and poll seams. The restore case should distinguish what migration wrote from what subsequent reconciliation repaired.

**Strengths**

- The admission helper sends real `POST /sessions` requests through the router, the poll helper invokes the production poll, and `saved_checkout` reloads the daemon’s persisted file. `bauded/src/api.rs:2675`, `bauded/src/api.rs:11454`, `bauded/src/api.rs:11532`

**Concerns**

- **MEDIUM** — The clone tracer being copied polls before reading `/rows`. Porting that sequence can hide a failure to seed the first response, even though restore explicitly promises the first response is correct without a poll. The daemon then performs recovery, reopen, and a final save, so the final disk state alone also cannot attribute the transition to migration. `bauded/src/api.rs:10513`, `bauded/src/manager.rs:1585`, `bauded/src/manager.rs:1685`, `bauded/src/manager.rs:1580`
- **MEDIUM** — Task 1’s daemon assertions name only the saved `Main` role. They do not explicitly compare its persisted branch or the before/after Git snapshots, despite the plan claiming both. The existing reader returns the full row, including `observed_branch`. `26-04-PLAN.md:93`, `bauded/src/api.rs:11532`, `baude-core/src/repository.rs:348`

**Suggestions**

- Assert the recorded migration-boundary state, then read the first `/rows` before any poll. Compare the saved branch and pre/post Git snapshots explicitly. Keep the poll as a separate idempotence check. `bauded/src/manager.rs:1637`

**Risk assessment — MEDIUM.** The harness is solid, but later recovery can mask precisely the restore defect the test should catch.

## 26-05

**Summary**  
The upgrade section and single curated release message are useful. The copy needs to distinguish online resolution from first-load migration, and the checker should not claim more than it validates.

**Strengths**

- The README fills a real gap and can link to existing explanations rather than duplicate them. The backup advice matches the code’s naming rule and preservation of the first valid backup. `README.md:25`, `README.md:407`, `baude-core/src/persist.rs:252`, `baude-core/src/persist.rs:1456`

**Concerns**

- **MEDIUM** — “The default branch comes from the remote, then `origin/main`, then `origin/master`” omits verified recorded HEAD, non-`origin` authority, and the distinction between online and offline resolution. It also implies all failures get `set-head`, whereas a remote-named but unfetched default has a separate fetch path. `README.md:409`, `README.md:436`, `baude-core/src/git.rs:1522`, `baude-core/src/git.rs:1771`
- **MEDIUM** — The local checker’s line-based marker and regex checks are not equivalent to release-please parsing. Upstream preprocessing splits on marker substrings, and its splitter also recognizes nested-commit blocks. The repo runs action `@v5`, so a comparison with library `main` alone is not version-matched proof. `26-05-PLAN.md:160`, `.github/workflows/release-please.yml:31`. [Upstream parser](https://github.com/googleapis/release-please/blob/main/src/commit.ts#L405-L482), [Action v5 dependencies](https://github.com/googleapis/release-please-action/blob/v5/package.json#L29-L32)

**Suggestions**

- Use the repository’s online/offline vocabulary in both drafts. Treat the local checker as a format guard, reject extra marker occurrences, and validate the actual generated notes before merge.

**Risk assessment — MEDIUM.** The docs can mislead users about offline upgrades, and the checker can approve text the publisher interprets differently.

## 26-06

**Summary**  
The refusal drill tracks the two historical versions accurately. The downgrade drill, however, can pass without demonstrating that either program restored the intended saved session.

**Strengths**

- The two TUI admission strings are grounded in different code paths. The daemon’s startup save and the POST admission guard are also separate, so capturing both proves more than unchanged bytes. `v2.8.1:baude/src/app.rs:6607`, `v2.9.0:baude/src/app.rs:7050`, `v2.8.1:bauded/src/manager.rs:1014`, `v2.8.1:bauded/src/manager.rs:1223`, `v2.8.1:bauded/src/manager.rs:2263`

**Concerns**

- **HIGH** — Downgrade D2 accepts a row named `clone` while launching from that same clone, so startup admission can recreate the evidence. D4 accepts HTTP 200 even for an empty session list. D6 also accepts a newly written schema 3 file. Together those checks do not prove either copied backup restored the saved session. `26-06-PLAN.md:145`, `v2.9.0:baude/src/app.rs:1722`, `v2.9.0:bauded/src/api.rs:533`, `v2.9.0:bauded/src/manager.rs:1351`
- **MEDIUM** — The literal TUI first frame is drawn before restore. A fixed delay is not a reliable boundary for assertions about restored or refused state, especially across the two tags and slower hosts. `26-06-PLAN.md:108`, `v2.8.1:baude/src/main.rs:809`

**Suggestions**

- Restore a uniquely identifiable saved row that the launch path cannot recreate. Require the expected daemon session in the JSON response, and assert the specific drifted `primary_default` row in both source files before migration. Drive the PTY by observed frames with deadlines. Key cached artifacts by source commit since the candidate and old release both report `2.9.0`. `baude/Cargo.toml:4`, `bauded/Cargo.toml:4`

**Risk assessment — HIGH for the downgrade evidence.** The actual refusal checks are much better specified than the positive restore control.

## 26-07

**Summary**  
A rehearsed, read-only checker is appropriate for live migration. Its current oracle can both certify the wrong result and reject a legitimate one.

**Strengths**

- Comparing backup bytes and checking both migration temp namespaces targets real persistence boundaries. The core writes the backup before staging the new state, and the atomic writer has distinct migration temp names. `baude-core/src/migration.rs:232`, `baude-core/src/persist.rs:950`, `baude-core/src/persist.rs:1444`

**Concerns**

- **HIGH** — `after` can accept a generic non-primary role and no replacement primary without proving that the app shows why. Conversely, it can reject a legitimate unresolved row that stays `PrimaryDefault` on its old branch, because that is exactly what the production planner preserves. The proposed checker also records the live HEAD in `before` without explicitly requiring equality in `after`. `26-07-PLAN.md:113`, `26-07-PLAN.md:114`, `baude-core/src/default_row.rs:499`, `.planning/ROADMAP.md:221`
- **HIGH** — The Python rule only checks `origin`. Production selects configured and upstream remotes and verifies the refs before accepting them. This can give the checker a different expected default from migration itself. `26-07-PLAN.md:111`, `baude-core/src/default_row.rs:268`, `baude-core/src/git.rs:1404`, `baude-core/src/git.rs:1522`
- **MEDIUM** — The rehearsal expects one drifted row while scanning both state stores that the pair builder intends to drift. It also lacks negative cases for an omitted workspace and a tarball member that differs from the `before` hash. Separately, committing the full baseline exports local checkout paths and branch names with the gated commit. `26-06-PLAN.md:113`, `26-07-PLAN.md:112`, `26-07-PLAN.md:141`, `26-08-PLAN.md:51`

**Suggestions**

- Use production offline resolution as the oracle, or explicitly limit and verify each audited repo’s remote shape. Check the confirmed set by state filename and checkout key. Require the expected role, observed branch, captured UI reason where needed, live HEAD equality, and matching pre-run hash. Keep raw baseline data local and commit redacted evidence.

**Risk assessment — HIGH.** This script is the primary judge of the owner’s one-way migration, and its negative tests miss the central false-pass cases.

## 26-08

**Summary**  
The plan correctly ties both gates and the owner’s go to a SHA. It should also tie the tested working tree and the earlier migration evidence to that SHA.

**Strengths**

- The sequential, unpiped checks match the real gate’s failure semantics. The Linux retry matches the documented option for the bind-mount race. `scripts/gate.sh:17`, `scripts/gate.sh:29`, `scripts/gate.sh:94`

**Concerns**

- **MEDIUM** — One clean-tree check at entry plus repeated `HEAD` reads does not prove both gates tested the committed tree. The Linux gate mounts the checkout writable, and local Cargo invocations do not all use `--locked`. A dirty change between runs would not alter `HEAD`. `26-08-PLAN.md:80`, `26-08-PLAN.md:125`, `scripts/gate.sh:68`, `scripts/gate.sh:111`
- **MEDIUM** — After a rebase or gate-driven fix, the plan reruns gates but does not invalidate the C5 drill or checker rehearsal when their inputs change. The gate runs Rust and web suites, not those phase scripts. `26-08-PLAN.md:92`, `scripts/gate.sh:109`, `scripts/gate.sh:198`

**Suggestions**

- Check clean status and the exact SHA before and after both gates, or gate an isolated checkout of the candidate. Rerun affected drills after changes to migration, persistence, CLI startup, or the checker. Record which evidence belongs to the final candidate.

**Risk assessment — MEDIUM.** The gate sequence is sound, but the record can overstate what was tested on the final tree.

## 26-09

**Summary**  
Pushing the exact gated SHA with a lease pinned to the old branch tip is the right first-push mechanism. The plan is incomplete for a retry and for the owner’s alternate-branch choice.

**Strengths**

- The explicit lease protects against replacing a branch that changed since review, while the object-ID refspec prevents pushing later planning commits. The locally recorded remote-tracking ref matches the plan’s expected old tip. `26-09-PLAN.md:103`, `26-09-PLAN.md:153`. [Git push lease semantics](https://git-scm.com/docs/git-push#Documentation/git-push.txt---force-with-leaseltrefnamegtltexpectgt)

**Concerns**

- **HIGH** — After a CI failure, 26-10 routes back through gating, but this preflight still requires the old `88aace5…` tip and no open PR. Both are false after a successful first push. A push that succeeds followed by a failed `gh pr create` similarly leaves no documented resume path. `26-09-PLAN.md:94`, `26-09-PLAN.md:100`, `26-09-PLAN.md:153`, `26-10-PLAN.md:97`
- **MEDIUM** — The checks run against the old branch *before* the owner chooses a target. They are not repeated after the checkpoint and do not prove the alternate branch is absent. The lease on the feature ref also does not enforce main’s freshness. `26-09-PLAN.md:88`, `26-09-PLAN.md:119`, `26-09-PLAN.md:153`

**Suggestions**

- Recheck the chosen branch, live base, and open PR immediately before acting. For a new name, require an absent remote ref. Define separate resume paths for “pushed, no PR” and “existing PR needs a newly gated head.” Reuse that PR and pin any replacement to its last recorded head.

**Risk assessment — HIGH.** The planned recovery path can dead-end after the first routine CI failure.

## 26-10

**Summary**  
Keeping the owner in control of the live launch is appropriate. The runbook needs fail-closed preflight and an exact list of which state files it intends to migrate.

**Strengths**

- The owner-only launch follows the actual migration boundary. The TUI migrates within restore, and the daemon has its own independently persisted file. Keeping the tarball private matters because the daemon stores a VAPID private key alongside the state. `baude/src/app.rs:2085`, `bauded/src/manager.rs:1551`, `bauded/src/push.rs:23`, `bauded/src/push.rs:38`

**Concerns**

- **HIGH** — The owner launches only the TUI, while the checker also demands schema 4 for a same-workspace daemon file if it appears in the tarball. A workspace name is not a state-file identity. The reply’s free-form list also does not prove every required audited row was covered. `26-10-PLAN.md:133`, `26-10-PLAN.md:140`, `26-07-PLAN.md:114`, `README.md:983`
- **HIGH** — Effective launch and backup safety are checked too late. The runbook checks only `BAUDE_DAEMON_URL`, while the binary also honors workspace/global daemon URLs, auto-daemon config and env, and `XDG_CONFIG_HOME`. The tarball command can continue after `tar` fails. Task 3 then instructs the reviewer to say backups are intact even when backup verification is the failure. `26-10-PLAN.md:130`, `26-10-PLAN.md:151`, `26-10-PLAN.md:153`, `baude/src/main.rs:28`, `baude-core/src/persist.rs:1796`
- **MEDIUM** — Comparing two commits does not inspect uncommitted build inputs. A binary hash identifies the result, but does not prove it was built from `gated_sha`. `26-10-PLAN.md:98`, `baude/Cargo.toml:4`

**Suggestions**

- Build from an isolated checkout of `gated_sha`. Before launching, verify the effective local mode and state root, quiesce writers, and require successful archive creation plus equality with the pre-run capture. Pass the exact confirmed state filenames to the checker. On failure, report which recovery copies were verified and which were not.

**Risk assessment — HIGH.** This is the only plan that migrates the owner’s real state. The preconditions need to be proven before the write.

## 26-11

**Summary**  
The human-only squash and fetched override check are sensible. The approved head and curated squash text need stronger enforcement at and after the merge.

**Strengths**

- Rechecking the override from GitHub covers a real gap. CI checks the PR title and commit range, not the text the owner enters in the squash dialog. The workflow starts on the resulting push to `main`. `.github/workflows/ci.yml:81`, `.github/workflows/release-please.yml:12`

**Concerns**

- **HIGH** — The suggested owner command can merge a different PR head from the one checked before the human handoff. `MERGEABLE` is not a pin to the reviewed SHA, and this plan does not recheck whether main moved during the live run. `26-11-PLAN.md:84`, `26-11-PLAN.md:87`, `26-08-PLAN.md:19`. [GitHub CLI merge flags](https://cli.github.com/manual/gh_pr_merge)
- **MEDIUM** — Task 3 accepts a different squash body if the override produces the desired notes. That can satisfy release-note generation, but not the locked decision that the squash commit itself carries the curated footer. The local commit guard only detects nested parentheses. `26-11-PLAN.md:131`, `26-CONTEXT.md:17`, `scripts/check-commit-message.sh:40`

**Suggestions**

- Give the owner the CLI command with `--match-head-commit <gated_sha>`, and recheck the base before handoff. Compare the actual squash body to the curated text, allowing the agreed title suffix. Record a mismatch as a deviation even if the override rescues the notes.

**Risk assessment — HIGH.** The irreversible merge can otherwise land a head that was neither locally gated nor used for the live migration.

## 26-12

**Summary**  
The manual-major checks follow the workflow’s policy. The current premerge test can still allow missing release content or a broken release build through the final checkpoint.

**Strengths**

- Checking the major/manual labels and `autoMergeRequest` is well grounded. The major lane attempts to disable auto-merge, and the separate soak workflow selects minor releases only. The asset workflow really does start from `release: published`. `.github/workflows/release-please.yml:92`, `.github/workflows/release-please.yml:107`, `.github/workflows/release-automerge.yml:39`, `.github/workflows/release.yml:9`

**Concerns**

- **HIGH** — The notes test greps the PR body for a handful of tokens anywhere. It can pass with the default-row breaking change missing, or when the generated `CHANGELOG.md` differs from the PR body. Post-publication it checks only for `BREAKING`. The changelog is the configured release source, so these checks do not prove the published notes satisfy criterion 3. `26-12-PLAN.md:96`, `26-12-PLAN.md:132`, `release-please-config.json:5`, `.planning/ROADMAP.md:222`
- **HIGH** — The plan waits only for required checks before the irreversible merge. CI has a separate four-target `artifact-readiness` matrix for release inputs, including version checks for both binaries. Required checks can turn green before it finishes. Afterwards, “at least one asset” is weaker than the workflow’s four archives plus `SHA256SUMS.txt`. `.github/workflows/ci.yml:314`, `.github/workflows/ci.yml:329`, `.github/workflows/ci.yml:352`, `.github/workflows/release.yml:89`, `.github/workflows/release.yml:130`

**Suggestions**

- Before handoff, compare the actual `3.0.0` changelog section and PR notes to the three approved breaking changes and the restore fix. Require all artifact-readiness jobs on the inspected release PR head, and pin the owner’s merge to that head. Afterward, verify the exact archive set and checksum manifest against the published tag. `26-12-PLAN.md:88`, `.github/workflows/release.yml:110`

**Risk assessment — HIGH.** The best evidence that this is a complete, installable release is currently skipped before publication or checked too loosely afterward.

---

**Overall verdict — revise before execution.** All 12 plans were reviewed against the repository, historical tag source, and relevant release tooling. The sequence is worth keeping. The priority is to make the release evidence discriminate: prove remote lookup separately from fallback, prove downgrade restores saved rows, make the live check fail closed, and carry the reviewed SHA through both human merges. This was a read-only review. I did not run the gates, touch live state, or change GitHub.

---

## Consensus Summary

Single reviewer this cycle (Codex, source-grounded with `file:line` citations against the repo, the v2.8.1 and v2.9.0 tags, and the release workflows). With one reviewer there is no cross-reviewer corroboration; every HIGH below counts as raised.

### Agreed Strengths
- The phase sequence is sound and worth keeping: IN-01 fixed at its core source, real route and poll seams in the daemon walk, refusal drills grounded in the actual v2.8.1 and v2.9.0 code paths, a lease-pinned push of the exact gated SHA, and manual-major checks tied to the real release-please workflow.

### Agreed Concerns
Highest-priority items from the single review, which the planner should treat as blocking:
1. **Evidence that cannot discriminate (26-03, 26-06, 26-07, 26-12):** the clone ls-remote test expects `main`, which the name fallback also yields; the downgrade drill can pass without a restored saved row; the live checker can both certify a wrong result and reject a legitimate unresolved row, and models only `origin`; the release-notes check greps tokens rather than comparing the 3.0.0 changelog to the three breaking changes.
2. **Live migration preconditions checked too late (26-10):** effective daemon mode, config root and archive success are not proven before the one-way write, and the checker's state-file set is keyed by workspace name rather than file identity.
3. **Reviewed SHA not carried through the human merges (26-11, 26-12):** no `--match-head-commit` pin, no base recheck, and artifact-readiness jobs plus the full asset set are not required before or after the irreversible merge.
4. **Recovery dead end (26-09):** after a first CI failure, preflight still requires the old branch tip and no open PR.

### Divergent Views
None, single reviewer.
