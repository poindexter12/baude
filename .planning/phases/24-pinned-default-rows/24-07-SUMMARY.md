---
phase: 24-pinned-default-rows
plan: "07"
subsystem: PWA default row
status: complete
tags: [pwa, javascript, node-test, sse, escaping, serde, tdd]

requires:
  - phase: 24-pinned-default-rows
    provides: "24-01 describe_default and the shared render rule; 24-05 the TUI pending-row wording and labels; 24-06 RepositoryRowView.default and the default_row_moved SSE event"
provides:
  - "roleLabel maps primary_default to default; describedLabel makes repository.default the only default label authority"
  - "rowHtml(..., options, defaultDetail) and plainLine(removal, row, defaultDetail): the named row's tag branch, plain-line branch and reason line come from the description"
  - "defaultLine(removal, repository): the display-only pending default line"
  - "onDefaultRowMoved and the default_row_moved listener in subscribe(), reloading through refetchRows"
  - "remote_rows_parse_the_default_object: the TUI remote client tolerates the additive field in every state"
affects: [24-08]

plan_head_before: 1f631a3a48024c3061092c43675daf4137cca2fc
plan_head_after: 8d71b121c1d5a3096a8e6e88981907fa99a3a0f4
actuals:
  tokens: 7655
  tasks: 2
  commits: 4

tech-stack:
  added: []
  patterns:
    - "The served description is the only source of the default label; roles are a fallback only when no description is served"
    - "The named default row shows the description's branch and reason, never its own saved branch; a live card keeps the session's branch and the tag beside it carries the default branch"
    - "An SSE-triggered reload goes through refetchRows, never loadRows, so an in-flight request is not reused"

key-files:
  created: []
  modified:
    - bauded/web/removal-controller.js
    - bauded/web/tests/removal-controller.test.js
    - bauded/web/style.css
    - baude/src/remote.rs

key-decisions:
  - "The pending line is a rowwrap with class pendingdefault and no button of any kind; its role span comes first, then the branch, then not created or the reason, mirroring the TUI's default, branch, status order"
  - "A default row with a reason wraps its body and the reason in a rowmain column, so the reason sits under a live card or a plain line without nesting inside the card button"
  - "The named row's branch beside its tag is a separate rolebranch span, so exactly one role span reads default on the page"
  - "A checkout_key that is neither null nor a safe integer draws neither a pending line nor a default label, rather than guessing"

requirements-completed: []
# The PWA half of PIN-05, the PWA view of PIN-04 and the PIN-03 toast land
# here; 24-08 runs the gates, so the requirements stay Pending, as in 24-01
# to 24-06.
requirements-advanced: [PIN-03, PIN-04, PIN-05]

coverage:
  - id: D1
    description: "The PWA labels the described checkout default with the description's branch and reason; one default label per page"
    requirement: PIN-05
    verification:
      - kind: unit
        ref: "bash scripts/check-web-suites.sh"
        status: pass
  - id: D2
    description: "not_created, held and unresolved defaults naming no checkout render an escaped display-only pending line; removed and null render none"
    requirement: PIN-04
    verification:
      - kind: unit
        ref: "bash scripts/check-web-suites.sh"
        status: pass
  - id: D3
    description: "default_row_moved shows the daemon's message as a toast and reloads GET /rows with a fresh request"
    requirement: PIN-03
    verification:
      - kind: unit
        ref: "bash scripts/check-web-suites.sh"
        status: pass
  - id: D4
    description: "The TUI remote client parses GET /rows with default in all five states and null"
    requirement: PIN-05
    verification:
      - kind: unit
        ref: "cargo nextest run -p baude -E 'test(remote_rows_parse_the_default_object)'"
        status: pass

duration: 10min
completed: 2026-12-03
---

# Phase 24 Plan 07: The Default Row in the PWA Summary

**The PWA now names the default row from the daemon's `default` object, the same `describe_default` value the TUI renders. The checkout it names reads `default` with the description's branch and reason, a default that names no checkout gets an escaped display-only `default · ⎇ main · not created` line, and a `default_row_moved` frame becomes a toast with the shared wording followed by a fresh `GET /rows`.**

## Performance

- **Duration:** about 10 min
- **Started:** 2026-12-03T09:12:16Z
- **Completed:** 2026-12-03T09:21:50Z
- **Tasks:** 2
- **Files modified:** 4

## Accomplishments

- `roleLabel` no longer folds primary_default into `main`. With no `default` object it maps primary_default to `default`.
- `renderRowsList` treats `repository.default`, when it is a record, as the only source of the `default` label:
  - the checkout whose key equals `default.checkout_key` reads `default`, whatever its role;
  - any other primary_default reads `main` at the repository's path and `worktree` elsewhere.
- That named row gets the description as `defaultDetail`:
  - its tag is the `default` span followed by a `rolebranch` span with the description's branch;
  - its plain line takes `⎇` from the description and shows none when that is null;
  - its reason renders as a `reason` line under the body.

  A live card is left as app.js renders it, with the session's own branch.
- `defaultLine` is drawn first in the repository block only when `checkout_key` is null and the state is not_created, held or unresolved. It shows `default`, the branch, then `not created` or the reason, and has no button. Every daemon string goes through `removal.escapeHtml`.
- `onDefaultRowMoved` parses the frame in a try. Only a record with a non-empty `message` calls `deps.notify(message)` and `refetchRows()`. `subscribe()` registers it behind the same `events === source` guard as rows_removed.
- `remote_rows_parse_the_default_object` takes state names from core's `DefaultState` serde form. It inserts each of the five states and null into the pinned body with its other unknown key removed, and asserts the parse equals the body without `default`.
- style.css gains `rolebranch`, `rowmain`, `reason` and `pendingdefault` rules.

## Task Commits

1. **Task 1, tracer: the described checkout reads `default` with the description's branch and reason**
   - RED `51c8550` test(24-07): add failing PWA tests that label the described default checkout default with the description's branch and reason
   - GREEN `3b2102b` feat(24-07): label the checkout the default object names default in the PWA with the description's branch and reason
2. **Task 2: pending default lines, escaping, default_row_moved, remote parse guard**
   - RED `c16b793` test(24-07): add failing PWA pending default line, escaping and default_row_moved tests and a remote rows parse guard
   - GREEN `8d71b12` feat(24-07): draw the pending default line in the PWA and turn default_row_moved into a toast that reloads the rows

## TDD Gate Compliance

- **Task 1 RED:** `node --test --test-reporter=tap bauded/web/tests/removal-controller.test.js`, exit 1, 52 tests, 6 failed. Classifier `RED_EVIDENCE_OK`, target `default_row_checkout_is_labelled_default`.
  - **Semantic assessment:** the target failed on its first assertion because row 5 rendered `<span class="role">main</span>`, which is the planned cause: roleLabel folded primary_default into main and renderRowsList ignored `repository.default`.
  - The updated pin in `rows_list_offers_remove_on_all_four_kinds` failed for the same reason.
  - The unresolved one-label test found zero default labels. The live-card and held tests found no default tag. The unresolved retained-row test found no reason.
  - `default_row_main_checkout_off_default_is_labelled_main` passed as a guard.
  - There were no load or fixture faults.
- **Tracer feedback gate:** auto mode is on. After GREEN the Task 1 verify `bash scripts/check-web-suites.sh` was re-run: exit 0, `check-web-suites: passed`, 83 tests. Then Task 2 started.
- **Task 2 RED:** same command, exit 1, 63 tests, 7 failed. Classifier `RED_EVIDENCE_OK`, target `default_row_not_created_renders_a_pending_line`.
  - **Semantic assessment:** the target failed in `pendingLine` with "expected one pending default line", because no `defaultLine` existed. The held, unresolved and unresolved-beside-primary_default pending tests and the escaping test failed for the same reason.
  - The moved-frame test failed on "one default_row_moved listener". The in-flight test failed because no notice arrived.
  - The retained held, the unresolved-with-a-checkout, the removed and the null tests passed as guards over Task 1 code.
- **`remote_rows_parse_the_default_object`** passed at RED, as the plan predicted, because serde ignores unknown fields. It is a guard, proven by the mutation below.
- Evidence records are under `.gsd/tdd-evidence/24-07/`, which is git-ignored, so this section is the durable record.

### Guard mutations, each applied alone and reverted

The file was compared byte for byte after each revert.

| Mutation | Test that failed | Result |
|---|---|---|
| The named row's tag branch taken from `checkout.branch` (the plan's GUARD MUTATION) | default_row_held_retained_row_shows_the_resolved_branch_and_reason, default_row_live_card_default_tag_carries_the_description_branch, default_row_unresolved_retained_row_shows_its_reason_and_no_saved_branch | 3 failed, exit 1 |
| `#[serde(deny_unknown_fields)]` on RemoteRepositoryRow | remote_rows_parse_the_default_object: "unknown field `default`" | 1 failed, exit 100 |
| `loadRows` instead of `refetchRows` in onDefaultRowMoved | default_row_moved_while_a_rows_request_is_in_flight_fetches_again | 1 failed, exit 1 |
| Pending line drawn whatever `checkout_key` is | the held retained one-label test, the held retained-row test, the unresolved-with-a-checkout test, the unresolved retained one-label test | 4 failed, exit 1 |
| Pending reason not escaped | default_row_held_renders_its_reason, default_row_strings_are_escaped | 2 failed, exit 1 |
| No `events === source` guard on the default_row_moved listener | default_row_moved_frame_notifies_and_reloads | 1 failed, exit 1 |

## Verification

- `bash scripts/check-web-suites.sh`: exit 0, `check-web-suites: passed`, 94 tests, 94 passed. The baseline was 77 at plan start, and the 17 new `default_row_` tests make 94. The TAP output names every test the acceptance criteria list.
- `cargo nextest run -p baude -E 'test(remote_rows_parse_the_default_object)'`: exit 0, 1 test.
- `cargo nextest run -p baude --no-fail-fast`: exit 0, 464 passed. The baseline was 463, and the one new test makes 464.
- `cargo fmt --check`: exit 0. `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. Every exit was captured unpiped.
- `scripts/gate.sh` and `--linux` were not run, per the orchestrator. 24-08 runs both.
- Acceptance greps:

  | Pattern | File | Count | Required |
  |---|---|---|---|
  | `default_row_` | removal-controller.test.js | 26 | at least 6 |
  | `default_row_moved` | removal-controller.js | 3 | at least 1 |
  | `not created` | removal-controller.js | 1 | at least 1 |
  | `fn remote_rows_parse_the_default_object` | remote.rs | 1 | at least 1 |

- The primary_default fold into `main` is gone. The updated pin in `rows_list_offers_remove_on_all_four_kinds` and `default_row_checkout_is_labelled_default` prove it, not a source grep.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Two Task 1 retained-row tests matched a class name as a branch**
- **Found during:** Task 1 GREEN
- **Issue:** the RED tests asserted `!row.includes("main")`, and the new `rowmain` wrapper class contains `main`. The RED run was unaffected, since both tests failed first on their planned assertions.
- **Fix:** a `textOf` helper strips markup, and the assertion became `!/\bmain\b/.test(textOf(row))`. That checks what the row shows. The `⎇ main` assertion is unchanged.
- **Commit:** 3b2102b

**2. [Rule 1 - Bug] The moved-frame test read an unregistered listener as a TypeError**
- **Found during:** Task 2 RED
- **Issue:** `source.listeners.default_row_moved.length` threw before any assertion ran.
- **Fix:** `(source.listeners.default_row_moved || []).length`, so RED failed on the named assertion. The RED was recorded after the fix.
- **Commit:** c16b793

**3. [Rule 1 - Bug] The first remote.rs mutation run failed on the fixture's other unknown key**
- **Found during:** Task 2 RED
- **Issue:** with `deny_unknown_fields`, the test failed in `rows_fixture()` on `not_yet_invented`, which proves nothing about `default`.
- **Fix:** the test removes `not_yet_invented` from its own copy of the body and no longer calls `rows_fixture()`. The mutation now fails on "unknown field `default`".
- **Commit:** c16b793

**4. [Rule 2 - Missing critical] style.css rules for the new markup**
- **Found during:** Task 1 and Task 2 GREEN
- **Issue:** style.css is not in the plan's file list. Without its rules, the reason line would sit as a squeezed column beside the card inside the flex row, and the pending line's tag would carry the row tag's padding.
- **Fix:** `rolebranch`, `rowmain`, `rowmain > .row`, `reason` and `pendingdefault` rules.
- **Commits:** 3b2102b, 8d71b12

## Handed to 24-08

- `bauded/web/sw.js` stays at `CACHE = "baude-v8"`. The shell is fetched network-first, so the new controller loads online without a bump. The project has bumped the version when shell files changed, though, and 24-08 should decide whether to bump it with the phase.
- No browser rendering check was run. The node suites assert the markup, but the new rules in style.css have not been seen on a phone. That belongs to the end-of-phase human verification.

## Threat Flags

None. The surface is the one in the plan's threat model: daemon strings into the DOM, with every one escaped (T-24-26), and an SSE frame into a toast that uses textContent (T-24-27). No new endpoint, auth path or file access was added.

## Self-Check: PASSED

- FOUND: bauded/web/removal-controller.js, bauded/web/tests/removal-controller.test.js, bauded/web/style.css, baude/src/remote.rs
- FOUND: 51c8550, 3b2102b, c16b793, 8d71b12, each an ancestor of HEAD
