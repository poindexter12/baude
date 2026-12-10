---
phase: 26-validation-and-v3-0-0-release
plan: "05"
subsystem: release-docs
status: complete
tags: [readme, release-please, release-notes, breaking-change, REL-03]
requires:
  - plan 26-01, the IN-01 notice wording and the demoted and left reason texts
provides:
  - README `## Upgrading to 3.0` section and the corrected line 25
  - 26-SQUASH-MESSAGE.txt, the curated squash title and body
  - 26-PR-BODY.md, the PR description whose override block holds the squash text verbatim
  - scripts/check-release-text.py with the guard, notes, merged, release-tree and same-body modes and one self-test
affects:
  - plan 26-06, which runs the README's copy-back downgrade step against v2.9.0
  - plans 26-08, 26-09, 26-11 and 26-12, which run check-release-text.py before the push, the PR and both merges
tech-stack:
  added: []
  patterns:
    - a format guard that mirrors release-please v17.6.0 preprocessCommitMessage, splitMessages and postProcessCommits and claims no parser equivalence
    - generated release notes compared section to section, not grepped
    - release metadata judged on raw tree entries, status M with mode 100644 on both sides only
key-files:
  created:
    - .planning/phases/26-validation-and-v3-0-0-release/26-SQUASH-MESSAGE.txt
    - .planning/phases/26-validation-and-v3-0-0-release/26-PR-BODY.md
    - .planning/phases/26-validation-and-v3-0-0-release/scripts/check-release-text.py
  modified:
    - README.md
decisions:
  - The squash footer puts `<remote>/main`, `<remote>/master` and the keys n, c and r in backticks as well as the two commands, because GitHub markdown drops an unquoted `<remote>` as an HTML tag in the published notes
  - README says a recorded HEAD whose target is missing is refused when no remote decides, matching git.rs, which remembers a dangling HEAD and refuses only after every remote was considered
  - The guard also requires the breaking footer to be the last text of the feat! part, so a blank line inside the footer is refused as a footer fault and not only through a missing fragment
  - Each guard self-test mutation of the squash text is copied into the override too, and every self-test case asserts the failure prefix it expects, so a refusal proves the rule under test
metrics:
  duration: 10min
  started: 2026-12-08T15:35:26Z
  completed: 2026-12-08T15:45:30Z
  tasks: 3
  files: 4
actuals:
  tokens: 14500
  tasks: 3
  commits: 3
plan_head_before: eb66bf130df12ede690eb777b44afa1808100ffc
plan_head_after: 7c74df1f31d09a86d93874d777a0b27be6d2649c
requirements-completed: [REL-03]
coverage:
  - deliverable: README Upgrading to 3.0 section, line 25 and the two corrected resolution passages
    human_judgment: false
    verification:
      - kind: command
        ref: "Task 1 automated verify, awk over the section plus 14 grep -qF fragments"
        status: pass
      - kind: command
        ref: "Task 1 acceptance greps: heading before Usage, schema-v3 state 0, when nothing is recorded 0, invalid recorded HEAD 2, schema3.bak 4, older than 3.0 1, delete.*lock 0"
        status: pass
  - deliverable: Curated squash message and PR body with the override block
    human_judgment: false
    verification:
      - kind: command
        ref: "python3 -I scripts/check-release-text.py 26-SQUASH-MESSAGE.txt 26-PR-BODY.md"
        status: pass
      - kind: command
        ref: "scripts/check-commit-message.sh on both files and the title through -"
        status: pass
  - deliverable: check-release-text.py notes, merged, release-tree and same-body modes
    human_judgment: false
    verification:
      - kind: command
        ref: "python3 -I scripts/check-release-text.py --self-test 26-SQUASH-MESSAGE.txt 26-PR-BODY.md"
        status: pass
      - kind: command
        ref: "python3 -I scripts/check-release-text.py release-tree --repo . e02ba91 7dcdac3 --version 2.9.0"
        status: pass
  - deliverable: The README reads correctly to a user about to upgrade
    human_judgment: true
    rationale: "The greps prove the facts are present; whether the section reads clearly is the owner's call at the plan 26-08 checkpoint"
---

# Phase 26 Plan 05: Upgrading to 3.0 README section and the checked v3.0.0 release text Summary

README now has an `## Upgrading to 3.0` section before `## Usage`. It covers the three breaking changes in the README's own online and offline terms, the IN-01 migration notice, the `.schema3.bak` backup, what 2.x prints, and the copy-back downgrade. The release text that release-please will publish is written once, in `26-SQUASH-MESSAGE.txt` and in the override block of `26-PR-BODY.md`. `check-release-text.py` checks that text against a mirror of release-please v17.6.0. The same script also compares the generated 3.0.0 notes, main's squash message and two PR bodies, and proves that a release head adds only release metadata.

## What changed

- **README.md**
  - New `## Upgrading to 3.0` section, placed after `## Install` and its contributor subsection. It covers:
    - the three breaking changes, linked to `#default-row`, `#where-the-answer-comes-from`, `#online-asking-the-remote` and `#offline-local-evidence-only`;
    - the cases when baude asks the remote, and the rules that hold online and offline;
    - `### What the first launch does`, with the example notice `moved 1 default row; demoted 1; left 1 as it was; backup at …`;
    - `### The schema 3 backup`;
    - `### Older binaries refuse schema 4`;
    - `### Downgrading to 2.x`, as numbered steps;
    - `### Remote TUI and daemon versions`.
  - Line 25 now reads `the state file retains standalone sessions across restarts`.
  - Two existing sentences contradicted the new section and were corrected, per review cycle 3:
    - `### Where the answer comes from`, the fallback paragraph: it now says the names are tried only when there is no invalid recorded HEAD. A missing target stops the search with a message to refresh the remote metadata, and a target outside `refs/remotes/<remote>/` is refused.
    - `### Online: asking the remote`, the unfetched bullet: it now says `when there is no verified recorded HEAD` and that a verified recorded HEAD is kept.
  - No other contradicting sentence was found. I searched for schema, follows, current branch, detached, `origin/HEAD` and set-head. The detached-main paragraph already matches the section.
- **26-SQUASH-MESSAGE.txt** has five parts, in order:
  - the locked title;
  - the summary paragraph;
  - one single-line `BREAKING CHANGE:` paragraph, carrying all 13 required fragments;
  - `A remote TUI older than 3.0 cannot remove a default row from a 3.0 daemon.`, at the end of that same footer paragraph;
  - a separate `fix: a restore no longer stalls when one session's release fails`.
- **26-PR-BODY.md** has these sections:
  - Summary.
  - Breaking changes, linked to `README.md#upgrading-to-30`.
  - Also fixed, naming dbc3c99 and the remote TUI limit.
  - Evidence, naming the 26-03, 26-04, 26-06 and 26-08 SUMMARY files.
  - Merging, with the labels release:major and release:manual.
  - The two override marker lines around the squash text, verbatim. The override and nested-commit marker words appear nowhere else in the body, and the body has no `@`.
- **scripts/check-release-text.py**, standard library only, run with `python3 -I`:
  - **Default mode**, `release text ok`. It mirrors `preprocessCommitMessage`, `splitMessages` and `postProcessCommits` from release-please v17.6.0 `src/commit.ts`, which I read at the v17.6.0 tag for this plan.
    - It counts the markers as substrings.
    - It refuses `BREAKING-CHANGE:` and the nested-commit markers.
    - It requires a single-paragraph footer that is the last text of the `feat!:` part.
    - It requires exactly two split parts, `feat!:` and `fix:`, and an override equal to the squash text.
  - **`notes`**, `release notes ok`. It requires every source's 3.0.0 section to be identical, with the three headings in order and one bullet each. After trailing link groups are removed and whitespace is collapsed, each bullet must equal the curated text. On failure it prints a short unified diff.
  - **`merged`**, `merged message ok`. The message must equal the curated text, with ` (#<n>)` on the title. On failure it prints the first differing line number and both lines.
  - **`release-tree`**, `release tree ok`:
    - Ancestry is checked with `merge-base --is-ancestor`.
    - Entries come from `diff-tree -r -z --raw --no-renames`. Only status `M` with mode `100644` on both sides passes, otherwise `FAIL entry <path> <old> <new> <status>`.
    - The allowed path set is enforced, and the manifest and the four Cargo.toml files are required.
    - Cargo.toml is compared line by line, Cargo.lock by `[[package]]` blocks, and the manifest as parsed JSON.
    - CHANGELOG.md must equal the old file plus one contiguous added block that starts `## [<version>](` directly above the previous top section.
  - **`same-body`**, `body same`. It normalizes CRLF to LF and drops trailing newlines at the end only. Otherwise it prints `body differs at line <n>` and never the line.

## Tasks and commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 952442a | docs(26-05): add the upgrading to 3.0 section |
| 2 | cdb1481 | docs(26-05): add the checked v3.0.0 release text |
| 3 | 7c74df1 | test(26-05): check generated release notes, the merged message, the release tree and the body |

Each commit message passed `scripts/check-commit-message.sh` before the commit.

## Verification results

Every exit code below was captured directly, without piping. Logs are in `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/`.

| Check | Exit | Output |
|-------|------|--------|
| Task 1 automated verify, `TMPDIR` set to the scratchpad | 0 | `upgrade-section-ok` |
| Tracer gate re-run of the Task 1 verify, auto mode | 0 | `upgrade-section-ok` |
| `check-release-text.py 26-SQUASH-MESSAGE.txt 26-PR-BODY.md` | 0 | `release text ok` |
| `check-commit-message.sh` on the squash file, the PR body and the title through `-` | 0 | `release-text-parens-ok` |
| `check-release-text.py --self-test …`, final | 0 | `self-test ok` |
| `check-release-text.py release-tree --repo . e02ba91 7dcdac3 --version 2.9.0` | 0 | `release tree ok` |

**Acceptance greps:**

| Grep | Result | Expected |
|------|--------|----------|
| `^## Upgrading to 3.0$` | 1, at line 68, before `## Usage` at 172 | at least 1, before Usage |
| `schema-v3 state` | 0 | 0 |
| `when nothing is recorded` | 0 | 0 |
| `invalid recorded HEAD` | 2 | at least 2 |
| `schema3.bak` | 4 | at least 2 |
| `older than 3.0` | 1 | at least 1 |
| `delete.*lock`, case-insensitive, inside the section | 0 | no line advising deletion |
| `^BREAKING CHANGE: ` in the squash file | 1 | 1 |
| `git fetch <remote>` in the squash file | 1 | at least 1 |
| `BEGIN_COMMIT_OVERRIDE` substrings in the PR body | 1 | 1 |
| `release-please v17.6.0` in the script | 2 | at least 1 |
| `def notes` / `def merged` / `def release_tree` / `def same_body` | 2 / 2 / 2 / 2 | at least 1 each |
| `### ⚠ BREAKING CHANGES` / `diff-tree` / `chmod=+x` | 3 / 3 / 3 | at least 1 each |
| `git diff --name-only 8f0ffb1 -- CHANGELOG.md` | empty | empty |

The only line in the section about lock files is `lock files are never deleted; see`. It does not match `delete.*lock`, because `lock` comes before `deleted`.

**Self-test mutation groups.** Each case was refused with the failure prefix it expects. The originals and the allowed variants passed.

- **Guard:**
  - a blank line inside the breaking paragraph;
  - a `- extra` line directly after the footer;
  - the `fix:` piece removed;
  - a `docs(26): x` paragraph appended;
  - a hyphenated breaking line in the squash text;
  - an override that differs by one word;
  - a missing end marker;
  - a second begin marker in the prose;
  - a nested-commit line in the body.
- **notes**, with the synthesized CHANGELOG, release PR body and Release body passing together:
  - the breaking bullet missing;
  - the breaking bullet cut after its first sentence;
  - an extra `### Documentation` subsection;
  - a second Features bullet;
  - one source differing by one word;
  - a source with no 3.0.0 section.
- **merged**, with the curated text plus ` (#999)` passing, also with CRLF and trailing blank lines:
  - a body of GitHub's default commit-subject bullets;
  - a title without the PR suffix.
- **same-body**, with CRLF and two extra trailing newlines passing:
  - one changed word;
  - a trailing space on one line;
  - one line removed.
- **release-tree**, with the correct release commit passing:
  - a head that does not descend from the merge;
  - a `src/lib.rs` change;
  - the `serde` version changed in Cargo.lock;
  - a non-version line changed in a crate manifest;
  - a line removed from the 2.9.0 section;
  - an extra file, refused as `entry NOTES.md 000000 100644 A`;
  - versions bumped to 3.0.1 under `--version 3.0.0`;
  - the release commit with `chmod=+x` on Cargo.toml, refused as `entry Cargo.toml 100644 100755 M`;
  - a mode-only change;
  - the release commit with CHANGELOG.md replaced by a symlink holding the same text, refused as `entry CHANGELOG.md 100644 120000 T`.

**Extra checks on the CLI, beyond the plan:**

- `release-tree` on the 2.9.0 pair with `--version 3.0.0` exited 1, naming the manifest, the CHANGELOG and the lock versions.
- With base b40752f it exited 1, because the required paths did not change.
- `notes` against today's CHANGELOG.md exited 1 with `has no 3.0.0 section`.
- `merged` without the suffix exited 1 at line 1.
- A non-numeric PR number exited 2.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Correctness] Backticks around `<remote>/main`, `<remote>/master` and the keys in the footer**
- **Found during:** Task 2.
- **Issue:** the plan's footer quotes only the two commands in backticks. An unquoted `<remote>` in the CHANGELOG and the GitHub Release is read as an HTML tag and dropped when rendered, so the public notes would read `/main`.
- **Fix:** `<remote>/main`, `<remote>/master`, `n`, `c` and `r` are in backticks too. The wording is unchanged and all 13 fragments are present. The `notes` mode compares the text as written.
- **Files modified:** `26-SQUASH-MESSAGE.txt`, `26-PR-BODY.md`.
- **Commit:** cdb1481.

**2. [Rule 2 - Correctness] The guard requires the footer to be the last text of the `feat!:` part**
- **Found during:** Task 2.
- **Issue:** the footer is one line. A blank line inserted inside it leaves a first half whose rebuilt note equals that line. The planned checks would then refuse the mutation only by chance, through a missing fragment.
- **Fix:** an added check refuses any text after the footer inside the `feat!:` part, so the mutation is refused as a footer fault. The self-test asserts each refusal's prefix.
- **Commit:** cdb1481.

**3. Verify command scratch location.** The Task 1 verify writes to `${TMPDIR:-/tmp}`. I ran it with `TMPDIR` set to the session scratchpad. The command is otherwise unchanged.

**Total deviations:** 2 auto-fixed, both Rule 2, plus 1 note on where the verify ran. **Impact:** the published notes render `<remote>` correctly, and the guard's footer rule is stricter than planned. Nothing else changed in scope.

### Notes

- README line 24, `(see [Removing projects](#removing-projects))`, has nested parentheses and was there before this plan. README text never reaches a commit or a release note, and the new section passes `check-commit-message.sh` on its own, so the line was left alone.
- The PR body's Evidence bullets name SUMMARY files that plans 26-04, 26-06 and 26-08 have not written yet. Each bullet describes what its plan's objective proves.

## Known Stubs

None.

## Threat Flags

None.

- The script only reads the files it is named and runs read-only `git -C DIR` commands against the repository it is given.
- Its self-test writes only a scratch repository under `$TMPDIR`, with global and system Git config disabled, and removes it afterwards.
- It prints no environment value.

## Self-Check: PASSED

- README.md, 26-SQUASH-MESSAGE.txt, 26-PR-BODY.md and scripts/check-release-text.py exist.
- Commits 952442a, cdb1481 and 7c74df1 are ancestors of HEAD.
- `git rev-list --count eb66bf1..HEAD` was 3 before the SUMMARY commit.
- CHANGELOG.md, STATE.md and ROADMAP.md were not modified.

Ready for the next plan in Phase 26.
