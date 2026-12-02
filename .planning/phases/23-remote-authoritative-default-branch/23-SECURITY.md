---
phase: "23"
slug: "remote-authoritative-default-branch"
status: verified
# threats_open = count of OPEN threats at or above workflow.security_block_on severity (the blocking gate)
threats_open: 0
asvs_level: 1
created: "2026-12-01"
---

# Phase 23 — Security

> Per-phase security contract: threat register, accepted risks, and audit trail.

---

## Trust Boundaries

| Boundary | Description | Data Crossing |
|----------|-------------|---------------|
| remote server -> baude-core | the symref target in `git ls-remote --symref` output is chosen by whoever controls the remote | branch name |
| baude-core -> user's repository | baude writes `refs/remotes/<remote>/HEAD`; the offline fallback writes nothing | git metadata |
| process environment -> git child | inherited GIT_DIR, GIT_COMMON_DIR or GIT_ALLOW_PROTOCOL could retarget git or reach a transport | environment |
| baude process -> git and ssh children | children would inherit the terminal and prompt hooks unless baude changes them | terminal, credentials |
| git descendants -> baude pipes | a descendant can hold a pipe open after git exits | process lifetime |
| ssh client -> user's SSH agent | the agent may raise a GUI approval no client switch suppresses | user attention |
| worker thread -> UI thread | proposals cross an mpsc channel and are revalidated on the next tick | proposals |
| in-memory App state -> durable state file | anything in repository_state is saved, including on quit | state |
| HTTP client -> bauded | any client on the bound interface can call the refresh endpoint; no auth layer | repository key |
| bauded -> remote server | the endpoint causes an outbound git connection | network contact |
| documentation -> user expectations | README says when baude contacts remotes and what it writes | claims |

---

## Threat Register

| Threat ID | Category | Component | Severity | Disposition | Mitigation | Status |
|-----------|----------|-----------|----------|-------------|------------|--------|
| T-23-01 | Tampering | parse_symref_head / online arm | high | mitigate | git.rs parse_symref_head, valid_remote_branch, verify_commit | closed |
| T-23-02 | Spoofing | online arm remote list | high | mitigate | git.rs configured_remote gates the query | closed |
| T-23-03 | Elevation of Privilege | query_remote_head argument vector | medium | mitigate | git.rs argument vector, --end-of-options | closed |
| T-23-04 | Tampering | record_remote_head | medium | mitigate | git.rs record_remote_head, only via apply_default_branch_proposal | closed |
| T-23-05 | Denial of Service | query_remote_head wait | high | mitigate | git.rs one deadline, group SIGKILL before reap | closed |
| T-23-06 | Spoofing | prompts on /dev/tty over the TUI | high | mitigate | git.rs setsid, prompt-free env, null stdin; PTY test | closed |
| T-23-07 | Information Disclosure | credential helper GUI or OAuth popup during background work | medium | mitigate | credential.interactive=false, GCM_INTERACTIVE=never | closed |
| T-23-08 | Denial of Service | baude quits while a query runs | low | mitigate | app.rs kill_all cancels resolutions; QueryWorker Drop | closed |
| T-23-09 | Denial of Service | TUI event loop during add | high | mitigate | app.rs worker thread, try_recv on tick | closed |
| T-23-10 | Tampering | concurrent admission of a pending repository | medium | mitigate | app.rs second add refused, still asking | closed |
| T-23-11 | Denial of Service | manager lock during refresh | high | mitigate | api.rs lock released before spawn_blocking | closed |
| T-23-12 | Spoofing | unauthenticated trigger of outbound network | low | accept | accepted, AR-01 | closed |
| T-23-13 | Information Disclosure | DefaultBranch::summary | medium | mitigate | git.rs silence_phrase never formats detail | closed |
| T-23-14 | Tampering | name fallback under Contact::Offline | medium | mitigate | git.rs offline resolution has no write target | closed |
| T-23-15 | Tampering | name fallback with a dangling or malformed recorded HEAD | medium | mitigate | git.rs dangling and malformed HEAD fail closed | closed |
| T-23-16 | Spoofing | default choice from checkout state | high | mitigate | adopt_tracked_remote_head removed | closed |
| T-23-17 | Denial of Service | orphaned ssh or a descendant holding a pipe | medium | mitigate | git.rs group kill on every exit and Drop | closed |
| T-23-18 | Denial of Service | 1Password approval dialog left on screen after the kill | low | accept | accepted, AR-02 | closed |
| T-23-19 | Denial of Service | network contact at startup | medium | mitigate | app.rs only new repositories go online | closed |
| T-23-20 | Information Disclosure | 409, 404, 503 and 200 bodies | medium | mitigate | api.rs fixed bodies; public_message drops stderr | closed |
| T-23-21 | Tampering | path from request | low | mitigate | api.rs Path<u64>, path from daemon state | closed |
| T-23-22 | Tampering | refresh while persistence is blocked or dirty | medium | mitigate | app.rs persistence rechecked at completion | closed |
| T-23-23 | Denial of Service | repeated r presses | low | mitigate | app.rs one pending refresh per repository | closed |
| T-23-24 | Tampering | refresh moving the user's default row | medium | mitigate | app.rs refresh only rechecks the primary | closed |
| T-23-25 | Tampering | git_probe and the HEAD write | high | mitigate | git.rs scoped_git strips GIT_DIR overrides | closed |
| T-23-26 | Tampering | self-targeting symref | high | mitigate | git.rs rejects HEAD and symbolic targets | closed |
| T-23-27 | Tampering | proposal applied after metadata changed | high | mitigate | git.rs apply rechecks identity, HEAD, targets; symref-update with old value | closed |
| T-23-28 | Spoofing | two remotes that disagree | medium | mitigate | git.rs first deciding remote ends the loop | closed |
| T-23-29 | Elevation of Privilege | SIGKILL to a recycled process group id | high | mitigate | git.rs waitid WNOWAIT, signal then reap | closed |
| T-23-30 | Denial of Service | detached reader threads and unbounded buffers | medium | mitigate | git.rs no reader threads, bounded buffers | closed |
| T-23-31 | Tampering | late completion writing git metadata or rows | high | mitigate | app.rs identity check before apply | closed |
| T-23-32 | Tampering | half-admission persisted on quit | high | mitigate | app.rs pending add not persisted; refuse_add rollback | closed |
| T-23-33 | Denial of Service | folder scoping hiding the resolving line or the repair target | low | mitigate | ui.rs pending adds rendered outside scoping | closed |
| T-23-34 | Tampering | refresh committing after removal, path replacement or a concurrent refresh | high | mitigate | manager.rs reservation and identity recheck | closed |
| T-23-35 | Denial of Service | unbounded blocking work from repeated requests | medium | mitigate | manager.rs cap of 4, 503 | closed |
| T-23-36 | Repudiation | refresh reporting a missing or protected checkout as healthy | high | mitigate | app.rs health only from reconcile_primary | closed |
| T-23-37 | Tampering | refresh lifting a removal suppression | medium | mitigate | app.rs refresh never lifts suppression | closed |
| T-23-38 | Tampering | completion after the repository was removed or memory and disk diverging on a failed save | medium | mitigate | app.rs ownership and identity checks; rollback on failed save | closed |
| T-23-39 | Repudiation | undocumented network contact or git writes | low | mitigate | README Default branch section | closed |
| T-23-40 | Spoofing | same-path repository replacement | high | mitigate | git.rs identity is common dir plus device and inode | closed |
| T-23-41 | Tampering | recording a remote default whose tracking ref is not a commit | medium | mitigate | git.rs non-commit tracking ref keeps or refuses | closed |
| T-23-42 | Repudiation | activation refusal promising a repair that does not work | low | mitigate | git.rs activation hint names git branch --track | closed |
| T-23-43 | Denial of Service | deadline or cancel starved by a continuously readable pipe; a late exit accepted | high | mitigate | git.rs one chunk per read; cancel and deadline before exit | closed |
| T-23-44 | Information Disclosure | lazy promisor fetch from a local lookup, outside any deadline and on an offline route | medium | mitigate | git.rs local_git for lookups | closed |
| T-23-45 | Tampering | a cancelled or stale add clearing a removal decision | medium | mitigate | app.rs suppression lifted only after validated completion | closed |
| T-23-46 | Tampering | completion writing Git metadata after persistence became unsafe | medium | mitigate | app.rs persistence checked at dispatch and apply | closed |
| T-23-47 | Denial of Service | refused requests still submitting blocking work | medium | mitigate | api.rs slot taken before spawn_blocking | closed |
| T-23-48 | Repudiation | a removed repository reported as a resolution conflict | low | mitigate | api.rs removed repository answers 404 | closed |
| T-23-49 | Repudiation | repair reported as done while the derived row was never saved | high | mitigate | app.rs SaveOnly path under one reservation | closed |
| T-23-50 | Repudiation | README promising more than the code does (offline writes, daemon first adds, silence handling, activation repair, TUI-only behavior claimed for the HTTP endpoint) | low | mitigate | README scoped to code behaviour | closed |
| T-23-51 | Tampering | a direct refs/remotes/<r>/HEAD swapped for a symref at the same commit and overwritten | high | mitigate | git.rs refuse_direct_head before any write | closed |
| T-23-52 | Tampering | decision and baseline read separately, or a downstream alias moved | medium | mitigate | git.rs relied_target rechecked | closed |
| T-23-53 | Repudiation | activation hint wrong for an unreadable local default branch or an unmapped tracking ref | low | mitigate | git.rs hint names git branch -f --track | closed |
| T-23-54 | Tampering | name fallback writing over a direct refs/remotes/<r>/HEAD | high | mitigate | git.rs refuse_direct_head before fallback | closed |
| T-23-55 | Information Disclosure | a protocol.<name>.allow rule or an inherited GIT_ALLOW_PROTOCOL re-enabling transport for local commands | high | mitigate | git.rs empty GIT_ALLOW_PROTOCOL for local git | closed |
| T-23-56 | Tampering | a late add completion moving selection and pane focus, so the user's keystrokes land in another session | medium | mitigate | app.rs selection and focus restored | closed |
| T-23-57 | Elevation of Privilege | a save-only row saved Active: Enter refuses to open it and a restart launches an agent session the user never started | high | mitigate | app.rs save-only row saved Inactive | closed |
| T-23-58 | Tampering | a failed save-only rollback leaving a managed worktree registered, which a retry saves as unmanaged | medium | mitigate | app.rs compensation before rollback | closed |
| T-23-SC | Tampering | npm/pip/cargo installs | high | accept | accepted, AR-03 | closed |

*Status: open · closed · open — below high threshold (non-blocking)*
*Severity: critical > high > medium > low — only open threats at or above workflow.security_block_on count toward threats_open*
*Disposition: mitigate (implementation required) · accept (documented risk) · transfer (third-party)*

Evidence with file and line citations, audited at `b0d65d9`, is in the auditor's report summarized in the audit trail below. Code locations: `baude-core/src/git.rs`, `baude/src/app.rs`, `baude/src/ui.rs`, `bauded/src/api.rs`, `bauded/src/manager.rs`, `README.md`.

---

## Accepted Risks Log

| Risk ID | Threat Ref | Rationale | Accepted By | Date |
|---------|------------|-----------|-------------|------|
| AR-01 | T-23-12 | The daemon's model is bind the VPN interface with no auth layer, as the README states. The request carries only a numeric key, the path comes from daemon state, and the query is bounded, non-interactive and capped at four concurrent refreshes. | plan 23-05, verified by gsd-security-auditor | 2026-12-01 |
| AR-02 | T-23-18 | A 1Password approval dialog can stay on screen after the 8 s bound kills the query. No ssh client switch suppresses it; the README documents it. | plan 23-03, verified by gsd-security-auditor | 2026-12-01 |
| AR-03 | T-23-SC | The phase adds no dependencies: the squash e02ba91 changes no Cargo.toml or Cargo.lock. | plan, verified by gsd-security-auditor | 2026-12-01 |

*Accepted risks do not resurface in future audit runs.*

Known gaps outside every declared mitigation, recorded unfixed in 23-REVIEW.md: IN-01 a query outlives SIGHUP or SIGTERM of the TUI; IN-04 a daemon refresh cannot be cancelled at shutdown; IN-05 `ensure_default_worktree` and `remove_added_worktree` call unscoped git; IN-06 a worktree left behind when `ensure_default_worktree` fails its own checks after creating it.

---

## Security Audit Trail

| Audit Date | Threats Total | Closed | Open | Run By |
|------------|---------------|--------|------|--------|
| 2026-12-01 | 59 | 59 | 0 | gsd-security-auditor at b0d65d9 |

---

## Sign-Off

- [x] All threats have a disposition (mitigate / accept / transfer)
- [x] Accepted risks documented in Accepted Risks Log
- [x] `threats_open: 0` confirmed
- [x] `status: verified` set in frontmatter

**Approval:** verified 2026-12-01
