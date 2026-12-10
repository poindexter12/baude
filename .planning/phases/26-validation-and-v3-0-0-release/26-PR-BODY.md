## Summary

This PR ships phases 24, 25 and 26 together as baude 3.0.0. A repository's default row is pinned to its default branch through any git switch, baude takes the default branch from the remote instead of from whatever branch a checkout is on, and the first 3.0 launch migrates each workspace's state file to schema 4 once, keeping the schema 3 original as a backup.

## Breaking changes

All three are described for users in the README section [Upgrading to 3.0](README.md#upgrading-to-30).

- **State schema 4.** Each workspace's state file is migrated once and the original is kept beside it as `<state file>.schema3.bak`; baude 2.x refuses a schema 4 file, and downgrading means quitting baude and copying the backup over the state file.
- **Default rows pinned to the default branch.** When a checkout switches away, its row stays as an ordinary row and the default row moves to a worktree on the default branch, which baude creates only when you open it.
- **Default-branch resolution.** The remote's answer decides when baude asks it, otherwise local evidence decides, and a repository with no evidence is refused with a message naming `git remote set-head <remote> -a`.

## Also fixed

- A restore no longer stalls when one session's release fails, fixed in commit dbc3c99.
- A remote TUI older than 3.0 cannot remove a default row from a 3.0 daemon, so upgrade both.

## Evidence

The validation evidence is in these files under `.planning/phases/26-validation-and-v3-0-0-release/`:

- `26-03-SUMMARY.md`: end-to-end default-branch fidelity in the TUI on a real clone and a git init repository.
- `26-04-SUMMARY.md`: the same proof in the core and the daemon, the schema 3 migration included.
- `26-06-SUMMARY.md`: released v2.8.1 and v2.9.0 refusing schema 4, and the README downgrade steps run against v2.9.0.
- `26-08-SUMMARY.md`: both gates on the final commit.

## Merging

The owner squash-merges this PR with the title `feat!: pin default rows to the default branch and migrate state to schema 4` and the curated text below as the commit body. release-please then opens the 3.0.0 release PR, labelled release:major and release:manual, which the owner merges by hand.

BEGIN_COMMIT_OVERRIDE
feat!: pin default rows to the default branch and migrate state to schema 4

A repository's default row now stays on its default branch through any git switch, and baude takes the default branch from the remote instead of from whatever branch a checkout is on. The first 3.0 launch migrates each workspace's state file once.

BREAKING CHANGE: state files move to schema 4. On first load each workspace's file is migrated once and the schema 3 original is kept beside it as `<state file>.schema3.bak`; baude 2.x refuses a schema 4 file with "unsupported state schema version 4", so to downgrade, quit baude and copy the backup over the state file. Default rows are pinned to the default branch: when a checkout switches away, its row stays where it is as an ordinary row and the default row moves to a worktree on the default branch, which baude creates only when you open it. The default branch comes from the remote: when baude asks it, on adding a repository with `n` or `c`, on `r`, or through the daemon's refresh, its answer decides; a remote that does not answer leaves a verified recorded HEAD in place, else `<remote>/main`, then `<remote>/master`; a remote default this repository has not fetched keeps a verified recorded HEAD with a warning naming `git fetch <remote>`, and is refused with that hint when there is no verified recorded HEAD. Otherwise, including the first 3.0 launch, baude uses local evidence only: the recorded remote HEAD, then `<remote>/main`, then `<remote>/master`, the names tried only when no remote has usable evidence and no invalid recorded HEAD blocks them. A repository with none of these is refused with a message naming `git remote set-head <remote> -a`. A remote TUI older than 3.0 cannot remove a default row from a 3.0 daemon.

fix: a restore no longer stalls when one session's release fails
END_COMMIT_OVERRIDE
