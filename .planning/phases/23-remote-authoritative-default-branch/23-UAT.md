---
status: testing
phase: 23-remote-authoritative-default-branch
source: [23-VERIFICATION.md]
started: 2026-12-01T00:10:34Z
updated: 2026-12-01T00:10:34Z
---

## Current Test

number: 1
name: In a real terminal, press n on a repository not yet in baude whose origin is an SSH remote behind the 1Password agent, and ignore the approval dialog.
expected: |
  A resolving… line appears, j and k keep moving the selection, and after about 8 s the repository resolves through origin/main with no prompt drawn over the TUI. Quitting with q while another such add is pending exits within about a second.
awaiting: user response

## Tests

### 1. In a real terminal, press n on a repository not yet in baude whose origin is an SSH remote behind the 1Password agent, and ignore the approval dialog.
expected: A resolving… line appears, j and k keep moving the selection, and after about 8 s the repository resolves through origin/main with no prompt drawn over the TUI. Quitting with q while another such add is pending exits within about a second.
result: [pending]

### 2. In a real terminal, select a repository row whose recorded origin/HEAD is stale, for example nexia-fulfillment, and press r.
expected: The row shows resolving…, the TUI keeps responding, then the message reports the correction, or names git fetch origin when the new branch is not fetched; no prompt is drawn over the TUI and the existing default row does not move.
result: [pending]

## Summary

total: 2
passed: 0
issues: 0
pending: 2
skipped: 0
blocked: 0

## Gaps
