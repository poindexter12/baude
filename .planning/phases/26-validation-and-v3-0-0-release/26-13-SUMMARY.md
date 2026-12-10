---
phase: 26-validation-and-v3-0-0-release
plan: "13"
subsystem: release-validation-history-scrub
status: complete
tags: [REL-03, history-rewrite, filter-branch, leak-check, private-tokens]
requires:
  - plan 26-07's private audit-baseline.json, from which the token inventory was frozen
  - plans 26-03 to 26-07 and 26-14, whose commits sit in the scrubbed range
provides:
  - scripts/history-leak.py with freeze, check, redact-worktree and blob-map modes
  - scripts/scrub-history.sh, a guarded filter-branch scrub with a backup ref and five invariants
  - scripts/rehearse-history-scrub.sh, with synthetic, paths, refusals, frozen and real-history sections
  - the frozen inventory tokens-frozen.json in the private directory, sha prefix a3b158948992
  - the rewritten branch, the backup ref refs/backup/26-pre-scrub-20261208T174623Z, and 26-HISTORY-REWRITE.md
affects:
  - plan 26-08, which runs history-leak.py check with the frozen inventory and refs/26-published on every candidate, and puts the backup ref and the map in front of the owner at the go checkpoint
  - plan 26-12, which lists the backup ref for the owner
  - every planning file that cites a commit id from f6fc74b onward; 26-HISTORY-REWRITE.md maps them
tech-stack:
  added: []
  patterns:
    - scan by tree entry, NUL-delimited, per new commit, plus each new blob's bytes once through one cat-file --batch
    - hits by candidate id, field, kind, 12-char oid and a p:sha256 path id; paths only in a 0600 private file
    - the token inventory is frozen once, and every later run reads only the frozen file
    - an index-filter that swaps only mapped blob ids, with the tip redacted first so the tip tree stays byte-identical
key-files:
  created:
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/history-leak.py
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/scrub-history.sh
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/rehearse-history-scrub.sh
    - .planning/phases/26-validation-and-v3-0-0-release/26-HISTORY-REWRITE.md
  modified:
    - .planning/phases/26-validation-and-v3-0-0-release/26-RESEARCH.md
    - .planning/phases/25-v3-state-migration/25-UAT.md
decisions:
  - The scrub base is origin/main f64393f, because no 26-09 SUMMARY exists, so no pushed_sha has been recorded, and the branch is based on current origin/main
  - freeze reads the baseline's actual field names, repository_name and path, as aliases for the plan's repository and checkout_path, and labels tokens with the plan's field names
  - A blob hit prints - in the path-id column and records every path that reaches the blob in the private file, because one blob can sit under many names
  - Six tokens are already public on origin/main and are dropped by the plan's base rule; they are reported to the owner by id and field
metrics:
  duration: 20min
  completed: 2026-12-08
actuals:
  tokens: 13500
  tasks: 3
  commits: 4
plan_head_before: 5899466522024542d98aca92d11185902671fd74
plan_head_after: c8b5e292616f15283437764ece6b80cbfbba871c
---

# Phase 26 Plan 13: Scan and scrub every unpublished commit for private audit names Summary

The leak check now reads every commit, every NUL-delimited tree entry and every blob that a push of the branch would add over origin/main, the remote-tracking refs and the 143 published PR heads. It reports hits by opaque id only. The tip was redacted mechanically. Then `git filter-branch` rewrote the 217 unpublished commits behind `refs/backup/26-pre-scrub-20261208T174623Z`. All five invariants held, and the history check over the whole range passes against the frozen inventory `a3b158948992`.

## Commits

The ids changed when the scrub rewrote this plan's own first three commits. Both ids are shown.

| New | Pre-scrub | Task | Change |
|---|---|---|---|
| `e1de2d7` | `5232865` | 1 | `history-leak.py`, `scrub-history.sh` and the rehearsal's `synthetic` and `paths` sections |
| `364835a` | `d446e7d` | 2 | the tip redaction of `26-RESEARCH.md` and `25-UAT.md`. After the scrub this commit is empty, as designed, because each ancestor blob was redacted the same way |
| `e1ad878` | `449696c` | 2 | the rehearsal's `refusals`, `frozen` and `real-history` sections and the output scan for frozen tokens |
| `c8b5e29` | n/a | 3 | `26-HISTORY-REWRITE.md` |

`plan_head_before` is `5899466`, the rewritten id of the ledger's recorded `05f5bfb`. `git rev-list --count 5899466..HEAD` is 4.

## Task 1: the synthetic cases, rehearsal exit 0

`bash scripts/rehearse-history-scrub.sh` exited 0 at `5232865`, captured unpiped, with `rehearsal: PASS`.

**synthetic.** The case is one commit adding the token and a later commit removing it.

- The tip-only grep finds nothing: `$ tip-only git grep finds nothing -> exit 1`.
- `check` finds the ancestor blob: `FAIL leak synthetic.json:1 repository blob c08f896a8851 -`, followed by `history-leak: FAIL commits=2 blobs=1 paths=5 tokens=2 frozen=3b30c8e65a70 hits=1`.
- The scrub:
  ```
  backup: refs/backup/26-pre-scrub-20261208T173510Z
  PASS tip-tree-unchanged
  PASS count-unchanged
  PASS metadata-unchanged
  PASS only-mapped-blobs
  PASS history-check
  rewritten: 2 of 2
  scrub: PASS backup=refs/backup/26-pre-scrub-20261208T173510Z
  ```
- `check` then passed, and the tip tree was unchanged.
- `git grep -q -F` at the backup ref's second commit exited 0, so the backup still holds the token.
- `refs/original` is empty and the backup ref is kept.

**paths.** The `check` exit was 1, and these are the expected lines:

```
FAIL leak paths.json:1 repository path 8f683d253264 p:050e29520cff   name in a path
FAIL leak paths.json:2 repository path 9a0ddaa5ece0 p:66977bceb378   new path to a blob the base holds
FAIL leak paths.json:3 repository path 23de50eea581 p:c9a2e3d3ed85   second name of one new blob
```

Later commits whose trees still carry the first two names add three more path lines. No `blob` hit appeared for the clean bytes. The paths are only in the 0600 private record. The output scan found 0 lines with `zz-rehearsal-secret`.

Acceptance greps: `ls-tree` 4, `-z` 3, `def freeze` 1, `refs/backup/26-pre-scrub-` 2, `original-not-empty` 2, `filter-branch -f` 0, `filter-repo` 0.

## Task 2: refusals, the real inventory, the tip and the real-history clone

**Refusals.** In each case the scrub exited 1 with exactly the named line and wrote no backup. `for-each-ref`, HEAD and the status were byte-identical before and after.

| Case | Line |
|---|---|
| untracked file | `REFUSE dirty` |
| detached HEAD | `REFUSE not-a-branch` |
| branch also checked out in a forced second worktree, an extra case | `REFUSE checked-out-elsewhere` |
| unrelated base, an extra case | `REFUSE base-not-ancestor` |
| leaking commit under `refs/remotes/origin/feature` | `REFUSE published` |
| leaking commit only under `refs/26-published/pull/7` | `REFUSE published` |
| leaking blob under `refs/26-published/pull/8` through another commit | `REFUSE published-blob` |
| merge in the range | `REFUSE merge` |
| unrelated `refs/original/refs/heads/keep` | `REFUSE original-not-empty`; the ref is still present and unchanged |
| empty namespace, no `--rehearsal` | `REFUSE no-published-evidence` |
| token in a commit message | `blob-map` printed `FAIL commit-message ba834ab73c6d` |
| token in a tree path | `blob-map` printed `FAIL path c0a882e63904 p:86bf8d0c4777` |
| **frozen**: `freeze` against an edited baseline | `FAIL frozen-differs`, file unchanged under `cmp`, and `check` still printed `frozen: 3b30c8e65a70`; `check` without `--tokens` printed `FAIL tokens-required` and exited 2 |

**The real inventory.**

- `freeze` printed `dropped: short=0 self=0 protected=1` and `freeze: PASS tokens=33 sha=a3b158948992`. The file is mode 600.
- No baseline row's main worktree resolves to this repository.
- After `git fetch origin` and the PR-head fetch, `refs/26-published` held 143 refs.

**The first real check, before the redaction.** It exited 1 with 33 FAIL lines:

- every line is a `blob` hit, with no `path` and no `commit-message` hit
- the hits name 3 distinct blobs: `0dd267d7284d`, `2cb584e2e219` and `d2c2929a7791`
- they cover 8 ids: `state-ado.json:1`, `state-iarx-com.json:72`, `:79`, `:81`, `state-marketplaces.json:2`, `:3`, `:67` and `state-poindexter12.json:130`
- `dropped-at-base: 6`
- summary line: `history-leak: FAIL commits=215 blobs=492 paths=137059 tokens=27 frozen=a3b158948992 hits=33`

**Redaction.** `redact-worktree` printed `REDACTED p:45f8f1ebecf3 1` for `25-UAT.md` and `REDACTED p:9e4eb4788ccb 16` for `26-RESEARCH.md`. `26-RESEARCH.md` now has 8 lines holding `[private `. `26-CONTEXT.md` held no token and is unchanged.

**The check after the redaction commit.** It still exited 1, with the same 33 `blob` lines on the same 3 blobs. Compared with `git ls-tree -r HEAD`, 0 of those oids are in the tip tree, so every remaining hit was ancestor-only.

**real-history.** The final rehearsal exited 0, captured unpiped, with `rehearsal: PASS`.

- A `--no-local` clone of the branch was made inside `<private>/scrub-rehearsal/clone`, with origin/main and `refs/26-published/pull/1` pinned to `f64393f`.
- `check` before: exit 1, 33 hits.
- `blob-map: PASS blobs=3`.
- The scrub ran without `--rehearsal`. It printed all five `PASS` lines, `rewritten: 56 of 216` and `scrub: PASS`.
- `check` after: `history-leak: PASS commits=216 blobs=492 paths=137753 tokens=27 frozen=a3b158948992`.
- `refs/original` was empty and the tip tree unchanged.
- The section took 148 s, and the clone was removed afterwards.
- The output scan found 0 lines with a planted token and 0 lines with any frozen token.

Acceptance greps: `REFUSE published` 2, `refs/original/refs/heads/keep` 2, `scrub-rehearsal/clone` 1, `[private ` in `26-RESEARCH.md` 8.

## Task 3: the scrub of this branch

- **Base.** No `26-09-SUMMARY.md` exists, so no `pushed_sha` has been recorded. origin/main `f64393f` is an ancestor of HEAD, so the base is `git rev-parse origin/main`. No owner range decision was needed.
- **First run, before rewriting.** `git rev-list --count origin/main..HEAD` gave 217. The same count with `--not --remotes --glob='refs/26-published/*'` also gave 217, so nothing in the range was published. The range has 0 merges, and `refs/original` and `refs/backup` were empty.
- **Blob map.** `blob-map: PASS blobs=3 frozen=a3b158948992`, written to the private `scrub/blob-map-20261208T174554Z.tsv`, mode 600.
- **The scrub.** Exit 0 in 77 s:

```
backup: refs/backup/26-pre-scrub-20261208T174623Z
PASS tip-tree-unchanged
PASS count-unchanged
PASS metadata-unchanged
PASS only-mapped-blobs
  history-leak: PASS commits=217 blobs=493 paths=138447 tokens=27 frozen=a3b158948992
PASS history-check
rewritten: 57 of 217
scrub: PASS backup=refs/backup/26-pre-scrub-20261208T174623Z
```

- **Counts.** 217 commits scanned, 57 rewritten from `f6fc74b` onward, and 160 unchanged. The backup ref sits at the old tip `449696c`. `refs/original` is empty. The private rewrite map is `scrub/rewrite-map-20261208T174623Z.tsv`, mode 600.
- **History check 1, after the scrub.** `history-leak: PASS commits=217 blobs=493 paths=138447 tokens=27 frozen=a3b158948992`.
- **History check 2, after `c8b5e29`.** This is verify 1: the PR-head fetch, then `check`. Exit 0, `history-leak: PASS commits=218 blobs=494 paths=139142 tokens=27 frozen=a3b158948992`.
- **Verify 2.** Printed `scrub-landed`.
- `26-HISTORY-REWRITE.md` has 57 rows and cites the backup ref twice.

Nothing was pushed. No `refs/backup/`, `refs/original/` or `refs/26-published/` ref was pushed or deleted, apart from the scrub's own guarded `refs/original/refs/heads/<branch>` deletions in the clone and here.

## For the owner: six private values are already public on origin/main

The base rule drops a token that the base already publishes, because nothing local can unpublish it. Six were dropped, named here by id and field only:

| Id | Field | Where on origin/main |
|---|---|---|
| `state-ado.json:1` | repository | 10 planning files, including `.planning/REQUIREMENTS.md` and `.planning/ROADMAP.md` |
| `state-ado.json:1` | checkout_path, a full absolute path | `baude-core/src/meta.rs` |
| `state-iarx-com.json:1` | repository | `.planning/BACKLOG.md`, `.planning/REQUIREMENTS.md` |
| `state-iarx-com.json:1` | recorded_branch | `.planning/REQUIREMENTS.md` |
| `state-poindexter12.json:130` | repository | `.planning/REQUIREMENTS.md` |
| `state-poindexter12.json:130` | recorded_branch | `.planning/REQUIREMENTS.md` |

These values pre-date this plan and this branch, so they are out of this plan's scope. They also explain why research rows 8 and `9?` still show their repository and branch columns. Whether to clean them up going forward is the owner's call. It is not a blocker for the push, because the push adds no new copy.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Baseline field names**
- **Issue:** 26-07's `audit-baseline.json` stores `repository_name` and `path`, while the plan's interface names `repository` and `checkout_path`.
- **Fix:** `freeze` accepts either name and labels tokens with the plan's field names.
- **Commit:** `e1de2d7`

**2. [Rule 3 - Blocking] `redact-worktree` needs a clean tree while the rehearsal edit was in progress**
- **Fix:** the uncommitted rehearsal file was copied to the scratchpad and that one file was restored with `git checkout --`. The redaction commit was made, then the copy was put back. `git stash` was not used.

**3. [Rule 1 - Bug] The real-history blob map was written outside the private directory its section exported**
- **Issue:** the first full run refused with `FAIL out-outside-private` and `REFUSE bad-map`, with 10 REHEARSAL FAIL lines.
- **Fix:** the map now goes in the section's `BAUDE_LIVE_PRIVATE`. The rerun passed.
- **Commit:** `e1ad878`

**4. [Rule 2 - Correctness] Additions to the guards**
- Two refusal cases the plan's list omits are rehearsed: `checked-out-elsewhere` and `base-not-ancestor`.
- A `bad-map` refusal catches a malformed map line or a value that is not a stored blob.
- The guarded `refs/original` deletion runs only when filter-branch wrote the ref, because an all-unchanged rewrite writes none.
- `filter-branch -d` places its temporary directory outside the worktree.
- The rehearsal output scan also checks every frozen real token, count only.

**5. Output shape**
- A `blob` hit prints `-` in its last column. Every path that reaches the blob is in the private record.
- `check` and `blob-map` print `frozen: <sha12>` and `dropped-at-base: <n>` first.
- `rewritten: <n> of <m>` is printed before `scrub: PASS`.

## Known Stubs

None.

## Threat Flags

None. The scripts add no endpoint. Their writes match T-26-36, T-26-51, T-26-52, T-26-54 and T-26-63. Writes go to the private directory at mode 0600 and 0700, to the tracked files that the redaction changed, and to the branch and backup refs.

## Self-Check: PASSED

- FOUND: scripts/history-leak.py, scripts/scrub-history.sh, scripts/rehearse-history-scrub.sh, 26-HISTORY-REWRITE.md
- FOUND commits `e1de2d7`, `364835a`, `e1ad878` and `c8b5e29` on HEAD
- FOUND `refs/backup/26-pre-scrub-20261208T174623Z` at `449696c`, with `refs/original` empty and a clean tree
- A count-only scan of the frozen tokens over this summary and over `26-HISTORY-REWRITE.md` found none
