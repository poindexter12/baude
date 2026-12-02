# Phase 24: Pinned Default Rows - Discussion Log

**Date:** 2026-12-02
**Mode:** autonomous smart discuss

## Default worktree creation

| Option | Trade-off | Chosen |
|--------|-----------|--------|
| Only when opened | Extra creation step the first time; main checkout can still switch back to the default branch | ✓ |
| Right away | Row always ready; main checkout cannot switch back to the default branch until the worktree is removed | |

## Notices

| Option | Trade-off | Chosen |
|--------|-----------|--------|
| Worktree switch only | Quieter; main-checkout switch visible in the sidebar anyway | ✓ |
| Every transition | Consistent, but noisy when agents switch branches often | |

## Decided autonomously

[auto] [Placement] — Q: "Where does the transition rule run?" → Selected: "baude-core reconciliation shared by the TUI and the daemon" (reversible technical — decided autonomously: internal placement)
[auto] [Detached] — Q: "Detached HEAD in the main checkout?" → Selected: "counts as off the default branch" (reversible technical — decided autonomously: one match arm)
[auto] [Detached] — Q: "Detached baude-made default worktree?" → Selected: "managed row marked detached, default re-established with notice" (reversible technical — decided autonomously: one match arm)
[auto] [Concurrency] — Q: "TUI and daemon both see a switch?" → Selected: "reuse rule adopts the existing worktree" (reversible technical — decided autonomously: follows from PIN-02)
[auto] [User worktree] — Q: "User's own reused worktree switched away?" → Selected: "ordinary unmanaged branch row, default re-established" (reversible technical — decided autonomously: role assignment only)
[auto] [Release] — Q: "Can Phase 24 ship alone?" → Selected: "no, ships with Phase 25 as v3.0.0" (reversible technical — decided autonomously: release process only)
