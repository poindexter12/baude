---
status: complete
phase: 25-v3-state-migration
source: [25-VERIFICATION.md]
started: 2026-12-06T23:46:00Z
updated: 2026-12-07T18:39:40Z
---

## Current Test

[testing complete]

## Tests

### 1. Live 3.0 daemon against a copied real schema 3 daemon-state-claude.json
expected: One `state migration:` stderr line, GET /rows answers, file becomes schema 4, backup byte-equal, no temp left.
result: pass
evidence: Release bauded at 276bb2d, scratch XDG_CONFIG_HOME, BAUDE_WORKSPACE=claude, session command replaced by `true` so no real session launched. Logged `state migration: state upgraded to schema 4; no default rows moved; backup at …/daemon-state-claude.json.schema3.bak`. GET /rows 200, clean SIGINT exit 0. check.sh: schema_version 4, backup byte-equal to the pre-run copy, no `.tmp-` entry.

### 2. Live 3.0 TUI against a copied real schema 3 state-poindexter12.json
expected: Drifted defaults are transitioned per the Phase 24 rule, every other row is unchanged, no worktree is created, file becomes schema 4, backup byte-equal, no temp left.
result: pass
evidence: Release baude at 276bb2d in a pty, scratch XDG_CONFIG_HOME, BAUDE_WORKSPACE=poindexter12, session command `true`. 129 checkouts before and after; primary_default 14 to 11, main 1 to 4. Demoted to Main following their checkout: loadout on fix/sidequest-symlinked-board-binding, jacaranda-apps detached, maxwells-wallet on [private state-poindexter12.json:130 live_head]. Their defaults are not created, so no worktree was made in a real repository. All 114 managed_branch rows unchanged. check.sh: schema_version 4, backup byte-equal, no `.tmp-` entry. The pty capture did not record the drawn frame, so the notice text and the `i` modal were not observed live; they are covered by the rendered-frame tests named in 25-VERIFICATION.md.

### 3. Owner live check and approval
expected: Owner approves the checkpoint.
result: pass
evidence: Owner typed "approved" on 2026-12-07.

### 4. Held-default deviation from SC3, D-HELD
expected: Owner accepts or reopens.
result: pass
evidence: Accepted as an override in 25-VERIFICATION.md, per the recommendation in the checkpoint. IN-01 wording for held and removed rows moves to Phase 26.

### 5. Review-fix design choices: WR-04 clearing rule, CR-01 guard placement
expected: Owner accepts or opens a follow-up.
result: pass
evidence: Both accepted per the checkpoint recommendation. The core-writer backstop for unmigrated paths, review IN-06, is logged as a follow-up.

## Summary

total: 5
passed: 5
issues: 0
pending: 0
skipped: 0
blocked: 0

## Gaps

Deferred to Phase 26: PWA on a phone with cache baude-v12, the downgrade to v2.9.0 from the backup, and the released v2.8.1 and v2.9.0 refusal runs, criterion 5.
