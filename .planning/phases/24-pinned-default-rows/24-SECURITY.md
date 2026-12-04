---
phase: "24"
slug: "pinned-default-rows"
status: verified
# threats_open = count of OPEN threats at or above workflow.security_block_on severity (the blocking gate)
threats_open: 0
asvs_level: 1
created: "2026-12-03"
---

# Phase 24 — Security

> Per-phase security contract: threat register, accepted risks, and audit trail.

---

## Trust Boundaries

| Boundary | Description |
|----------|-------------|
| Git inventory to baude state | Paths and branch names come from `git worktree list --porcelain` through discover_repository and become durable rows |
| Git inventory to role assignment | A worktree's reported branch decides whether a row is demoted, which changes what D does to it |
| Shared Git inventory across workspaces | Every workspace that added the repository sees the same inventory, including other workspaces' managed worktrees |
| Suppression store | An advisory per-workspace file; corrupt reads as empty |
| Durable lifecycle versus live runtime | A protection written beside a runtime record makes every later save fail |
| Filesystem metadata | The fingerprint trusts stat results of files under the Git common dir |
| User key press to Git write | Enter on a pending row is the only gesture that creates a worktree |
| baude to Git topology | `git worktree add` is the only Git write in the phase, made from an explicit user open |
| Two processes, one repository | The TUI and the daemon, or two TUIs, may create the same default worktree at once |
| Git working state to TUI state | A `git switch` changes what the TUI records and what D would delete |
| UI thread to Git processes | Fact gathering runs Git on the UI thread |
| Projection to removal | What a row is labelled decides what D offers to delete |
| Manager lock to Git processes | Git work in the poll pass must not hold the lock every request needs |
| Daemon HTTP and SSE to PWA and remote clients | Default descriptions and notices leave the machine to a paired phone |
| Daemon JSON to the PWA DOM | Branch names and reasons come from Git and the daemon and are inserted into HTML |
| SSE frame to toast | Event data is parsed client side |
| Documentation to user action | README tells the user what D deletes and what baude never touches |

---

## Threat Register

| Threat ID | Category | Component | Severity | Disposition | Status |
|-----------|----------|-----------|----------|-------------|--------|
| T-24-01 | Tampering | adoption and promotion | high | mitigate | closed |
| T-24-02 | Elevation of Privilege | find_default_holder across workspaces | high | mitigate | closed |
| T-24-03 | Tampering | suppressed worktree re-adoption | medium | mitigate | closed |
| T-24-04 | Denial of Service | apply_default_transition | high | mitigate | closed |
| T-24-05 | Information Disclosure | Unresolved reason | medium | mitigate | closed |
| T-24-06 | Tampering | case E demotion | high | mitigate | closed |
| T-24-07 | Denial of Service | record_checkout_reconciliation | high | mitigate | closed |
| T-24-08 | Tampering | transition Git side effects | high | mitigate | closed |
| T-24-09 | Repudiation | PIN-03 notice | low | accept | closed |
| T-24-10 | Tampering | open_default_worktree | high | mitigate | closed |
| T-24-11 | Tampering | creation failure | high | mitigate | closed |
| T-24-12 | Information Disclosure | OpenDefaultError Display | medium | mitigate | closed |
| T-24-13 | Denial of Service | head_fingerprint | low | accept | closed |
| T-24-14 | Tampering | admission and launch | high | mitigate | closed |
| T-24-15 | Tampering | TUI transition vs removal and activation | high | mitigate | closed |
| T-24-16 | Denial of Service | check_default_rows on the UI thread | medium | mitigate | closed |
| T-24-17 | Information Disclosure | status line message | low | mitigate | closed |
| T-24-18 | Tampering | D and X on a pending row | high | mitigate | closed |
| T-24-19 | Tampering | Enter-to-create save failure | medium | mitigate | closed |
| T-24-20 | Spoofing | Main fallback on Enter | medium | mitigate | closed |
| T-24-21 | Information Disclosure | pending row reason | low | mitigate | closed |
| T-24-22 | Information Disclosure | /rows reason, event data | high | mitigate | closed |
| T-24-23 | Denial of Service | poll under the manager lock | high | mitigate | closed |
| T-24-24 | Tampering | poll racing a removal or activation | high | mitigate | closed, mechanism replaced by WR-03 |
| T-24-25 | Tampering | duplicate main role | medium | mitigate | closed |
| T-24-26 | Tampering | defaultLine XSS | high | mitigate | closed |
| T-24-27 | Tampering | default_row_moved handler | medium | mitigate | closed |
| T-24-28 | Denial of Service | remote TUI /rows parse | low | mitigate | closed |
| T-24-29 | Repudiation | README promises about D | medium | mitigate | closed |
| T-24-30 | Tampering | premature release | medium | mitigate | closed |
| T-24-31 | Elevation of Privilege | locked or prunable holder | high | mitigate | closed |
| T-24-32 | Spoofing | describe after remote default change | medium | mitigate | closed |
| T-24-33 | Elevation of Privilege | transition lifecycle writes | high | mitigate | closed |
| T-24-34 | Spoofing | notice emission and wording | low | mitigate | closed |
| T-24-35 | Elevation of Privilege | demotion of a protected row | high | mitigate | closed |
| T-24-36 | Spoofing | remote order | high | mitigate | closed |
| T-24-37 | Spoofing | cache after an unstatted change | medium | mitigate | closed |
| T-24-38 | Denial of Service | fairness and redraw | high | mitigate | closed |
| T-24-39 | Tampering | memory vs state file | high | mitigate | closed |
| T-24-40 | Tampering | Enter while persistence is unsafe | high | mitigate | closed |
| T-24-41 | Repudiation | POST /sessions response | medium | mitigate | closed |
| T-24-42 | Spoofing | PWA default label | high | mitigate | closed |
| T-24-43 | Spoofing | stale rows after a toast | low | mitigate | closed |
| T-24-44 | Repudiation | sign-off evidence | medium | mitigate | closed |
| T-24-45 | Spoofing | retained default description | high | mitigate | closed |
| T-24-46 | Tampering | promotion vs other client's removal | medium | mitigate | closed |
| T-24-47 | Spoofing | gather on another repository's main folder | high | mitigate | closed, same-path reclone residual |
| T-24-48 | Denial of Service | demoted row left protected | medium | mitigate | closed |
| T-24-49 | Spoofing | TUI and daemon diverging after refresh | high | mitigate | closed |
| T-24-50 | Tampering | open_default's own compensation failing | medium | mitigate | closed |
| T-24-51 | Tampering | cache ahead of state file, TUI | high | mitigate | closed |
| T-24-52 | Tampering | D after an unnoticed switch | high | mitigate | closed |
| T-24-53 | Tampering | failed save after adopt or re-role | high | mitigate | closed |
| T-24-54 | Spoofing | parent Enter on a retained Held or Unresolved | medium | mitigate | closed |
| T-24-55 | Spoofing | TUI retained-default branch | high | mitigate | closed |
| T-24-56 | Spoofing | poll facts from another repository | high | mitigate | closed |
| T-24-57 | Tampering | /rows after a rolled-back save | high | mitigate | closed |
| T-24-58 | Tampering | POST /removals after an unnoticed switch | high | mitigate | closed |
| T-24-59 | Spoofing | named row shows its saved branch | high | mitigate | closed |
| T-24-60 | Repudiation | README admission, removal and remote-order passages | medium | mitigate | closed |
| T-24-61 | Repudiation | negative notice checks | low | mitigate | closed |
| T-24-62 | Spoofing | linked holder trusted on inventory alone | high | mitigate | closed |
| T-24-63 | Tampering | suppressed retained default | medium | mitigate | closed |
| T-24-64 | Denial of Service | wave-3 gate | medium | mitigate | closed |
| T-24-65 | Tampering | restore publish or revert | high | mitigate | closed |
| T-24-66 | Tampering | TUI removal after a rolled-back transition | high | mitigate | closed |
| T-24-67 | Tampering | stale live branch saved | high | mitigate | closed |
| T-24-68 | Spoofing | parent Enter routed past the dispatch | medium | mitigate | closed |
| T-24-69 | Spoofing | demotion visible before its lift | high | mitigate | closed, mechanism updated by WR-03 |
| T-24-70 | Tampering | daemon removal after a rolled-back transition | high | mitigate | closed |
| T-24-71 | Spoofing | pending line beside a named checkout | medium | mitigate | closed |
| T-24-72 | Repudiation | README recovery after a deleted default | low | mitigate | closed |
| T-24-SC | Tampering | npm, pip or cargo installs | low | accept | closed |

*Severity: critical > high > medium > low — only open threats at or above workflow.security_block_on count toward threats_open*
*Disposition: mitigate (implementation required) · accept (documented risk) · transfer (third-party)*

Evidence with file and line citations, audited at `1be1c6c`, is in the auditor's report summarized in the audit trail below. The auditor ran every cited test at that commit: 95 Rust tests and 98 PWA tests passed, plus the 2 admission, launch and repair no-worktree tests. Code locations: `baude-core/src/{default_row.rs,git.rs,lifecycle.rs,removal.rs,suppression.rs}`, `baude/src/{app.rs,hierarchy.rs,ui.rs,remote.rs}`, `bauded/src/{manager.rs,api.rs}`, `bauded/web/{removal-controller.js,removal.js,app.js}`, `README.md`.

### Register drift

- **T-24-24.** The plan held the repository reservation from gather through apply, tested by `default_row_paused_poll_blocks_a_removal_until_apply`. Review fix WR-03 (501c2e9) replaced that design and removed the test, because the reservation made user requests fail as busy. The poll now reads the reservation generation under the manager lock, gathers with no lock and no reservation, and commits only through `reserve_unchanged_since`. Facts that a user action overtook are discarded. The threat, facts predating a committed removal, stays closed. Tests: `default_row_poll_skips_a_busy_repository`, `default_row_paused_poll_lets_a_removal_through_and_discards_its_facts`, `default_row_paused_poll_lets_a_new_session_in`, `reserve_unchanged_since_refuses_a_reservation_granted_in_between`.
- **T-24-69.** "Verify unlocked under the reservation" is now "verify unlocked with no reservation, generation-checked at commit", for the same reason.

---

## Accepted Risks Log

| Risk ID | Threat Ref | Rationale | Accepted By | Date |
|---------|------------|-----------|-------------|------|
| AR-01 | T-24-09 | The PIN-03 notice is presentation only. The durable record is the row's role and branch in the state file; `DefaultNotice` is never persisted. | plan 24-02, verified by gsd-security-auditor | 2026-12-03 |
| AR-02 | T-24-13 | `head_fingerprint` only stats files, bounded by the worktree and remote count. An unreadable directory reads as empty, which at worst delays detection to the next explicit reconcile or the 30 s `DEFAULT_RECHECK_MS` recheck. | plan 24-03, verified by gsd-security-auditor | 2026-12-03 |
| AR-03 | T-24-SC | The phase installs no package; no Cargo.toml, Cargo.lock or package manifest changed across the phase-24 commits. | all plans, verified by gsd-security-auditor | 2026-12-03 |
| AR-04 | T-24-47 residual | A new clone at the same path has the same common-directory path, which baude's saved identity cannot tell apart, the identity the rest of baude also uses. | plan 24-01, verified by gsd-security-auditor | 2026-12-03 |

*Accepted risks do not resurface in future audit runs.*

Known gaps outside every declared mitigation, non-blocking:
- **IN-04.** The reservation generation rule is race-free only because every daemon grant and the poll's reads happen under the manager lock. True today, not documented in the core API.
- **IN-02.** If restore's write fails after the file was replaced, memory reverts while the file keeps the staged change. The next save and tick correct it.
- **T-24-23.** `transition_default_locked` runs Git under the manager lock for admission, reopen and removal, a documented exception; the poll never does.
- **T-24-12.** `Ensure`'s Git stderr can reach the TUI status line, as before this phase. It cannot reach /rows.
- **IN-03.** A remote TUI older than eda938d cannot remove a default row from a newer daemon. For the Phase 26 release notes.
- Phase 23's deferred gaps remain: no SIGHUP or SIGTERM handling for the query, no daemon refresh cancellation, unscoped git in `ensure_default_worktree` and `remove_added_worktree`.

---

## Security Audit Trail

| Audit Date | Threats Total | Closed | Open | Run By |
|------------|---------------|--------|------|--------|
| 2026-12-03 | 73 | 73 | 0 | gsd-security-auditor at 1be1c6c |

---

## Sign-Off

- [x] All threats have a disposition (mitigate / accept / transfer)
- [x] Accepted risks documented in Accepted Risks Log
- [x] `threats_open: 0` confirmed
- [x] `status: verified` set in frontmatter

**Approval:** verified 2026-12-03
