---
phase: 24-pinned-default-rows
plan: "08"
subsystem: README and phase gates
status: complete
tags: [docs, readme, pwa, service-worker, gate, linux-gate]

requires:
  - phase: 24-pinned-default-rows
    provides: "24-01 to 24-03 the shared default-row rule, the HEAD-independent remote order and the detached main; 24-04 and 24-05 the TUI transition, pending row, enter to create and D refusal; 24-06 the daemon pass, GET /rows default and default_row_moved; 24-07 the PWA labels, pending line and toast"
provides:
  - "README ### Default row: the user-facing rule for the pinned default row"
  - "README corrections: remote order, detached main, offline and online behavior, daemon admission, removal and recovery, endpoint table, the default object and the default_row_moved event, PWA tags"
  - "PWA shell cache baude-v9"
  - "Both phase gates green on the final tree, and the cross-surface default-row run"
affects: [25, 26]

plan_head_before: 60b40e3b445d50566d0f5bb3dbb99277855b5315
plan_head_after: 33ad700c0833199a806f18c2e5fa694e51b387ed
actuals:
  tokens: 5450
  tasks: 2
  commits: 2

tech-stack:
  added: []
  patterns:
    - "README states behavior, never phase numbers, and quotes the code's own strings: DefaultNotice::message, HeldReason, the pending row text and the D refusal"

key-files:
  created: []
  modified:
    - README.md
    - bauded/web/sw.js
    - bauded/src/web.rs

key-decisions:
  - "Bump the PWA shell cache to baude-v9 with the phase: 24-07 changed removal-controller.js and style.css, and every earlier shell change bumped the name; the service worker test pins the new name"
  - "Mark PIN-01 to PIN-05 complete now that both gates are green; the live three-surface check stays a recorded human check for /gsd-verify-work"

requirements-completed: [PIN-01, PIN-02, PIN-03, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "README describes the pinned default row and no longer contains the sentences Phase 24 made false"
    requirement: PIN-01
    verification:
      - kind: grep
        ref: "the twelve acceptance greps of Task 1"
        status: pass
  - id: D2
    description: "Each surface against the shared rule, plus the two one-topology comparisons"
    requirement: PIN-05
    verification:
      - kind: integration
        ref: "cargo nextest run --workspace -E 'test(parity_) | test(default_row) | test(pending_default) | test(demote_) | test(invariant_) | test(open_default_) | test(ensure_default_compensates) | test(fingerprint_) | test(detached_main) | test(remote_authority_) | test(reverify_)'"
        status: pass
  - id: D3
    description: "Both phase gates on the final tree"
    requirement: PIN-05
    verification:
      - kind: gate
        ref: "scripts/gate.sh"
        status: pass
      - kind: gate
        ref: "scripts/gate.sh --linux"
        status: pass
  - id: D4
    description: "Live comparison of the TUI, the daemon and the PWA on one clone, and separate TUI and phone notice checks"
    requirement: PIN-05
    verification:
      - kind: human
        ref: "Human check, below"
        status: pending

duration: 16min
completed: 2026-12-03
---

# Phase 24 Plan 08: README and Phase Gates Summary

**The README now explains the pinned default row: the main checkout stays the main row after a switch, the default moves to a worktree on the default branch or shows `not created · enter to create` until `enter`, a switched baude-made default worktree becomes an ordinary removable worktree with one notice, and a held default says why. Every sentence Phase 24 made false is gone, the PWA shell cache is bumped to `baude-v9`, and `scripts/gate.sh` and `scripts/gate.sh --linux` both pass on the final tree with 1473 tests each.**

## Performance

- **Duration:** about 16 min
- **Started:** 2026-12-03T09:23:00Z
- **Completed:** 2026-12-03T09:39:00Z
- **Tasks:** 2
- **Files modified:** 3

## Accomplishments

- New `### Default row` subsection, the first under `## Default branch`. It covers:
  - the main checkout as the default while it is on the default branch;
  - the move after a switch or detach, to an existing worktree or a `not created` row that only `enter` creates;
  - the demoted baude-made worktree that `D` removes while keeping its branch, quoting `DefaultNotice::message`;
  - the silence for a main-checkout switch and a remote default change, and that each process notifies only for its own worktrees;
  - locked or missing worktrees never used, the no-switch, no-reset, no-fetch, no-delete promise, held reasons and `i`, and the `D` refusal on a not-created row;
  - the TUI, `GET /rows` and the PWA showing the same default, and the phone unable to create one.
- `### Where the answer comes from` describes the anchor remote, the default local branch's upstream asked first, and that no checkout's HEAD decides.
- The detached-main refusal is replaced: a detached main resolves by the same order and counts as off the default branch. The unborn-branch refusal stays.
- Offline, Online and the TUI add paragraph: opening, adding and the refused-add repair save rows and never create the default worktree; a refresh that changes the default moves the default row.
- Daemon admission, in both the Offline section and the bauded section, resolves offline and follows the Default row rules. The bauded section now documents the `default` object with its five states and fields, the poll, and the `default_row_moved` event with its fields. `GET /rows` stays authoritative, and the `refresh-default` row says so.
- Worktrees removal: the default worktree is made by `enter` on a not-created row, and a switched one is still deleted by `D` with its branch kept.
- After removing the default checkout: a sibling open opens that worktree's row and creates nothing. The two recovery routes are listed with their prerequisites, and a sibling or main-checkout open lifts nothing.
- PWA: checkouts are tagged `default`, `main` or `worktree` from the `default` object. Pending lines have no remove control, and `default_row_moved` shows as a toast.
- Keys table: `enter` also creates a not-created default.

## Task Commits

1. **Task 1, tracer: README describes the pinned default row**: `b1cf0e3` docs(24-08): describe the pinned default row and drop the README text phase 24 made false
   - Tracer feedback gate, auto mode: `grep -c "^### Default row" README.md` re-run after the commit printed 1, then Task 2 started.
2. **Task 2: cross-surface run and both gates**: no code commit, because neither gate failed. The cache bump below landed before the gates, so they cover it.
   - `33ad700` fix(24-08): bump the PWA shell cache to baude-v9 so installed pages drop the shell cached before the default row labels

## Verification

Every exit was captured unpiped into a scratch log.

- **Task 1 acceptance greps:** `^### Default row` 1. `not created` 8. `default_row_moved` 3. Each of these is 0:
  - `refused in this version: check out a local branch`
  - `A refresh does not move an existing default row`
  - `opening a repository can create the default worktree`
  - `creates the default checkout and saves its rows as before`
  - ``The page tags a default checkout `main` ``
  - `session and creates no new default checkout`
  - `does not resolve or`
  - `baude creates a worktree of the default`
  - `the main branch's upstream remote`

  No phase number, release note or breaking-change note was written. The detached sentence names no single remote.
- **Default-row run:** the plan's `cargo nextest run --workspace -E '...'` exited 0 with 129 tests run and 129 passed. By crate: baude-core 56, baude 48, bauded 25, so each crate contributed.
  - `baude app::tests::pending_default_matches_the_daemon_shaped_description` passed, comparing the TUI's description to a daemon-shaped one on one topology.
  - `bauded api::tests::default_row_api::default_row_rows_match_the_tui_shaped_description_after_each_switch` passed, comparing the daemon's GET /rows `default` to a TUI-shaped one on one topology.
- **`scripts/gate.sh`:** exit 0, last line `gate: all steps passed`, nextest `1473 tests run: 1473 passed, 1 skipped`. The skip is the pre-existing `#[ignore]` test in baude/src/ui.rs from plan 08-03. Web suites passed, and fmt, clippy and the commit-message range check over `origin/main..HEAD` passed.
- **`scripts/gate.sh --linux`:** exit 0 on the first verbatim run, last line `gate: all steps passed`, `1473 tests run: 1473 passed, 1 skipped`. There was no E0463, so the BL-15 fallback was not needed. The verbatim run is the Linux proof.
- `cargo nextest run -p bauded -E 'test(service_worker_shell_matches_served_assets)'`: exit 0 after the cache bump.

### What the automated run proves, and what it does not

The run tests each surface against the one core rule, plus one-topology comparisons in both directions: the TUI against a daemon-shaped description, and the daemon against a TUI-shaped description. baude and bauded are separate binary crates with no library target, so no single test drives the TUI App and the daemon Manager together. **The live comparison of the TUI, the daemon and the PWA on one clone is the human check below and has not been run.**

## Human Check (pending, for /gsd-verify-work)

Run this in a real terminal and on a paired phone, on one clone admitted to both clients. The TUI and the daemon keep separate state files, so each adopts a worktree the other created as not baude-made.

1. Open the clone, which is on main, in the TUI, and start a plain session on it from the phone through POST /sessions. Expect one `default` row in the TUI, the clone labelled `default` on the phone, and no worktree created.
2. In a shell, run `git switch -c scratch` in the clone. Within about a second, with no key pressed, the TUI row reads `main · scratch` with its session still running, and a `default · main · not created · enter to create` row appears. After its next poll the phone shows the same default line. Record that state, branch and path match on both.
3. TUI notice:
   - Press enter on the TUI's not-created row; a worktree is created and opened.
   - `git switch main` in the clone is refused by Git because the worktree holds main. This is expected.
   - Wait at least one daemon poll, about a second, then fetch GET /rows. Record that the repository's `default` has state `checkout` and names that worktree's path.
   - In that worktree, run `git switch -c other`. The TUI message says the default worktree is now on other, is an ordinary worktree you can remove with D, and says where the default row is now.
   - Wait one daemon poll plus the phone's three-second refresh, then fetch GET /rows again. Record that the checkout at that path is `managed_branch` with `managed_by_baude` false on `other`, and that `default` moved on.
   - Record that the phone showed no toast. This is expected, because the daemon adopted that worktree as not baude-made.
4. In the TUI, `D` on that worktree lists its folder under `paths deleted`. Confirm, then check that branch `other` still exists.
5. Phone toast:
   - From the phone, start a session with `worktree: main` through POST /sessions. This creates a daemon-made default worktree.
   - Before switching it, record that the TUI shows that worktree as its `default` row.
   - In it, run `git switch -c other2`. The phone shows the toast with the same wording shape.
   - Record that the TUI shows no message. This is expected.
6. Remove or switch away whatever holds main, then run `git switch main` in the clone. The clone becomes the default row again on both surfaces, and the not-created lines are gone.

The new PWA rules in style.css and the `baude-v9` cache bump have also not been seen on a phone. Step 1 covers both: the phone should load the new shell.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing critical functionality] PWA shell cache bump**
- **Found during:** Task 2, the 24-07 handoff
- **Issue:** 24-07 changed `removal-controller.js` and `style.css` and left `CACHE = "baude-v8"`, handing the decision to 24-08. Every earlier shell change bumped the name, the v7 to v8 removal-script change included, so an installed page that falls back to the cache offline could serve the shell from before the default labels.
- **Fix:** `CACHE = "baude-v9"`. `service_worker_shell_matches_served_assets` now pins `baude-v9` and refuses `baude-v8`.
- **Files modified:** bauded/web/sw.js, bauded/src/web.rs, which are outside the plan's `files_modified`.
- **Commit:** 33ad700

**2. [Rule 2 - Missing critical functionality] README Keys table and refresh wording beyond the listed steps**
- **Found during:** Task 1
- **Issue:** the Keys table's `enter` row did not mention creating a not-created default. The refresh bullet would otherwise have implied a refresh always ends at `not created`.
- **Fix:** the `enter` row now says it creates a not-created default. The refresh bullet names the held case and quotes the TUI's `the default row follows <branch> from <remote>` suffix.
- **Commit:** b1cf0e3

## Known Stubs

None.

## Threat Flags

None. T-24-29: the Default row subsection and the removal section say that `D` on a demoted baude worktree deletes its folder and keeps its branch, and human check step 4 confirms it. T-24-30: no release note, merge or PR. T-24-44: the SUMMARY claims only what the automated run proves.

## Next Phase Readiness

Phase 24 is complete pending the human check above. It ships only together with Phase 25 as v3.0.0, and the branch stays `gsd/v3.0-pinned-default-rows`.

## Self-Check: PASSED

- FOUND: README.md, bauded/web/sw.js, bauded/src/web.rs, and this SUMMARY
- FOUND: b1cf0e3 and 33ad700, both ancestors of HEAD. `git rev-list --count 60b40e3..HEAD` is 2.
