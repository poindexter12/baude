# Phase 23: Remote-Authoritative Default Branch - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-11-30
**Phase:** 23-remote-authoritative-default-branch
**Areas discussed:** When baude contacts the remote, SSH remotes and agent prompts, Remote names a branch not fetched locally

---

## When baude contacts the remote

| Option | Description | Selected |
|--------|-------------|----------|
| On add, plus a refresh key | Only on add or an explicit row refresh; startup stays offline; stale HEAD persists until refresh | ✓ |
| Background on startup | Once per launch per remote in the background; self-healing; network and agent prompts every launch | |
| Whenever the project opens | On add and every re-admission; current without a key; can stall opens up to the bound | |

**User's choice:** On add, plus a refresh key

---

## SSH remotes and agent prompts

| Option | Description | Selected |
|--------|-------------|----------|
| Allow it | May show the 1Password approval; unapproved within the bound falls back to main/master | ✓ |
| Only for https and local | Never contact SSH remotes; no popups; DEFR-02/05 rarely apply | |
| Ask once, remember | One possible popup per repo, then never again unless refreshed | |

**User's choice:** Allow it

---

## Remote names a branch not fetched locally

| Option | Description | Selected |
|--------|-------------|----------|
| Refuse with a fetch hint | Fail with 'run git fetch <remote>'; no guess | ✓ |
| Fall back to main/master | Never blocks; may pick the wrong branch | |
| Fetch just that branch | Bounded fetch of one ref; narrows the never-fetch rule | |

**User's choice:** Refuse with a fetch hint

---

## Decided autonomously

[auto] [Remote query] — Q: "Which remote is asked?" → Selected: "main branch upstream remote, then origin" (reversible technical — decided autonomously: unchanged existing logic)
[auto] [Remote query] — Q: "How is the time bound enforced?" → Selected: "std-only spawn, try_wait poll, kill after about 8 s, GIT_TERMINAL_PROMPT=0, stdin null" (reversible technical — decided autonomously: one helper and a constant)
[auto] [Remote query] — Q: "What happens to an answer?" → Selected: "record via symbolic-ref after commit verification" (reversible technical — decided autonomously: reuses record_remote_head)
[auto] [Fallback] — Q: "Is a main or master fallback recorded?" → Selected: "yes, per DEFR-03" (reversible technical — decided autonomously: refresh repairs it)
[auto] [Stale HEAD] — Q: "Remote unreachable while checking a recorded HEAD?" → Selected: "keep recorded HEAD" (reversible technical — decided autonomously: read-only branch)
[auto] [Tests] — Q: "Fixture shape" → Selected: "pushed-shape fixtures resolve via real ls-remote against the local bare origin" (reversible technical — decided autonomously: tests only)

## Claude's Discretion

- Refusal message wording, within the hints the requirements name.

## Deferred Ideas

None.
