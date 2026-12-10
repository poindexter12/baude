---
phase: "25"
slug: "v3-state-migration"
status: verified
# threats_open = count of OPEN threats at or above workflow.security_block_on severity (the blocking gate)
threats_open: 0
asvs_level: 1
created: "2026-12-07"
---

# Phase 25 — Security

> Per-phase security contract: threat register, accepted risks, and audit trail.

---

## Trust Boundaries

| Boundary | Description |
|----------|-------------|
| State file bytes to the loader | A schema 3 file is user-editable JSON from an older release; it crosses into typed state |
| Locked loader to unlocked readers | The scanner reads the same files without the workspace lock |
| Config directory to the backup writer | Anything may already sit at `<state file>.schema3.bak`, or appear there mid-write, including a symlink; the filesystem may lack hard links |
| Config directory listing to the scanner | Any file may sit beside the state files, including look-alike names and symlinks |
| Core migration to a binary's save path | A binary's ordinary save may defer, rebuild or merge the payload |
| Git inventory to migrated roles | Worktree paths and branches from Git decide demotions, which change what D deletes |
| Shared Git inventory across workspaces | Another workspace's managed worktree may hold the default branch |
| Process lifetime to the state file | baude can be killed at any instruction; only what reached disk survives |
| Crash residue to the leak scanner | A file a crash leaves can make the scanner incomplete, or hide state from it |
| One workspace to two processes | Two baude processes of one workspace race for one file |
| TUI and daemon to the shared config directory | The TUI and the daemon keep separate files in one directory |
| Migration report to the TUI and daemon caches | The cache decides what the sidebar, D and GET /rows show |
| Migration reasons to the user | Reasons reach a status line, the info modal, a log and a paired phone |
| GET /rows to the PWA | The migration note's reason is rendered as HTML on a phone |
| Migrated file to older binaries | v2.8.1 to v2.9.0 read the same directory after a downgrade attempt |
| Scanner verdict to prune | A Removable verdict lets prune delete a worktree folder |
| Phase 25 to Phase 26, branch to main | A premature merge would ship schema 4 without Phase 26's checks and release notes |

---

## Threat Register

Register IDs repeat across plans: T-25-SC in all 7, T-25-46 and T-25-55 in 3, T-25-54 in 2. 67 register rows, 56 unique IDs.

| Threat ID | Category | Component | Severity | Disposition | Status |
|-----------|----------|-----------|----------|-------------|--------|
| T-25-01 | Tampering | write_schema3_backup on a pre-planted path | high | mitigate | closed |
| T-25-02 | Tampering | torn backup kept forever | high | mitigate | closed |
| T-25-03 | Tampering | save stamps schema 4 before migration | high | mitigate | closed |
| T-25-04 | Tampering | older binary misreads migrated state | high | mitigate | closed |
| T-25-05 | Tampering | migration moves a branch or HEAD, or creates a worktree | high | mitigate | closed |
| T-25-06 | Input validation | malformed schema 3 JSON | medium | mitigate | closed |
| T-25-07 | Information Disclosure | backup contents and mode | low | accept | closed |
| T-25-08 | Denial of Service | stale backup or migration temps | medium | mitigate | closed |
| T-25-09 | Information Disclosure | message and left clauses | high | mitigate | closed |
| T-25-10 | Spoofing | facts from a main folder that is now another repository | high | mitigate | closed |
| T-25-11 | Elevation of Privilege | protection lifted without evidence | high | mitigate | closed |
| T-25-12 | Tampering | user-owned worktree made removable | high | mitigate | closed |
| T-25-13 | Tampering | row deleted or half-changed | medium | mitigate | closed |
| T-25-14 | Repudiation | user cannot tell what migration did | medium | mitigate | closed |
| T-25-15 | Tampering | prune of a worktree only the backup names | high | mitigate | closed |
| T-25-16 | Denial of Service | backup makes the inventory incomplete for good | medium | mitigate | closed |
| T-25-17 | Tampering | look-alike file or symlink hides state | medium | mitigate | closed |
| T-25-18 | Tampering | scan writes in the config directory | medium | mitigate | closed |
| T-25-19 | Tampering | TUI save stamps schema 4 before migration | high | mitigate | closed |
| T-25-20 | Spoofing | cache or left reasons for an unwritten migration | high | mitigate | closed |
| T-25-21 | Tampering | TUI touches the daemon's file | medium | mitigate | closed |
| T-25-22 | Repudiation | migration message never drawn | medium | mitigate | closed |
| T-25-23 | Tampering | D deletes a user's folder after migration | high | mitigate | closed |
| T-25-24 | Tampering | daemon save stamps schema 4 before migration | high | mitigate | closed |
| T-25-25 | Spoofing | GET /rows serves an unwritten migration | high | mitigate | closed |
| T-25-26 | Information Disclosure | Git stderr in the log, /rows or the note | high | mitigate | closed |
| T-25-27 | Tampering | daemon touches the TUI's file | medium | mitigate | closed |
| T-25-28 | Denial of Service | Git under the manager lock | low | accept | closed |
| T-25-29 | Tampering | crash leaves a half-migrated file | high | mitigate | closed |
| T-25-30 | Tampering | duplicate rows or worktrees after a rerun | high | mitigate | closed |
| T-25-31 | Tampering | rerun overwrites the first backup | high | mitigate | closed |
| T-25-32 | Tampering | two processes migrate one file | medium | mitigate | closed |
| T-25-33 | Denial of Service | killed child leaves fixture files | low | mitigate | closed |
| T-25-34 | Tampering | premature release of the schema change | medium | mitigate | closed |
| T-25-35 | Repudiation | gate judged through a pipe, or unknown Linux environment | medium | mitigate | closed |
| T-25-36 | Tampering | entry created between inspection and publish | high | mitigate | closed |
| T-25-37 | Tampering | save writes a different payload, or defers and reports success | high | mitigate | closed |
| T-25-38 | Tampering | schema 3 bytes v2.8.1 cannot load | high | mitigate | closed |
| T-25-39 | Tampering | dangling backup symlink read as absent | high | mitigate | closed |
| T-25-40 | Repudiation | left reason hidden by the one-row status bar | medium | mitigate | closed |
| T-25-41 | Tampering | active checkout with a missing folder dropped or rewritten | high | mitigate | closed |
| T-25-42 | Denial of Service | orphaned migration temp blocks prune | medium | mitigate | closed |
| T-25-43 | Tampering | power loss between rename and directory sync | medium | accept | closed |
| T-25-44 | Repudiation | released-binary check lost between phases | medium | mitigate | closed |
| T-25-45 | Elevation of Privilege | migration started from an unlocked read | high | mitigate | closed |
| T-25-46 | Repudiation | read-back failure reported as schema 3 | medium | mitigate | closed |
| T-25-47 | Denial of Service | retry temp escapes the migration namespace | medium | mitigate | closed |
| T-25-48 | Tampering | listed backup vanishes before it is read | medium | mitigate | closed |
| T-25-49 | Repudiation | restore error hidden or erased | medium | mitigate | closed |
| T-25-50 | Repudiation | phone-only user cannot see the reason | medium | mitigate | closed |
| T-25-51 | Denial of Service | kill mid backup write or after a collision | high | mitigate | closed |
| T-25-52 | Repudiation | evidence that proves nothing | medium | mitigate | closed |
| T-25-53 | Tampering | script injection through the reason | medium | mitigate | closed |
| T-25-54 | Denial of Service | migration leftover outlives the schema 4 write | medium | mitigate | closed |
| T-25-55 | Repudiation | hint names a primary file that does not exist | medium | mitigate | closed |
| T-25-SC | Tampering | npm, pip or cargo installs | low | accept | closed |

Evidence for each closure, by file and line and by test name, is in the gsd-security-auditor verdict of 2026-12-07 at f7a57a6. The audited tests passed 128 of 128 under cargo nextest, and the PWA test for the reason line passed 1 of 1, both with exit codes captured directly.

### Register drift

- **T-25-05.** Plan 25-01's whole-file grep gate now counts 1 match, because a test fixture inside `#[cfg(test)] mod tests` in migration.rs calls `open_default_worktree`. The non-test region has 0 matches and the tracer's porcelain and refs checks hold. Scope the gate to the non-test region if it is ever run again.
- **T-25-03, T-25-19.** At plan time `D` could write schema 4 past the persistence block. Review fix CR-01 (75d5afb) guards both removal entry points, and WR-02 (d2f7ff6) refuses every save until restore has loaded state.
- **T-25-46, T-25-49.** WR-01 (e0f9afd) routes the degraded-migration text through `note_restore_error`.
- **T-25-38.** WR-03 (06ae079) adds the realistic `schema3-golden-v2.9.0.json` and its test.
- WR-04 (dcf04f8) and IN-09 (276bb2d) moved no register evidence.

---

## Accepted Risks Log

| Risk ID | Threat Ref | Rationale | Accepted By | Date |
|---------|------------|-----------|-------------|------|
| AR-01 | T-25-07 | The backup holds the same data as the state file beside it, opened with the same default mode as the save's temp; the hard link shares the temp's inode. | plan 25-01, verified by gsd-security-auditor | 2026-12-07 |
| AR-02 | T-25-28 | Migration runs in `restore`, before the daemon's shared manager, poll threads and listener exist, so Git under the lock blocks no request. | plan 25-05, verified by gsd-security-auditor | 2026-12-07 |
| AR-03 | T-25-43 | Power loss between rename and directory sync is not testable in-process. The temp is synced before the rename and the directory after; the after-rename kill test proves the process-crash half. | plan 25-06, verified by gsd-security-auditor | 2026-12-07 |
| AR-04 | T-25-SC | The phase installs no package; no Cargo.toml, Cargo.lock or package manifest changed. `libc` was already a dependency. | all plans, verified by gsd-security-auditor | 2026-12-07 |

*Accepted risks do not resurface in future audit runs.*

Known gaps outside every declared mitigation, non-blocking, owner-accepted at UAT and listed in deferred-items.md:
- **IN-01, T-25-14.** Held and removed repositories are announced as "left as it was" though their row was demoted. Assigned to Phase 26.
- **IN-06, T-25-19 and T-25-24.** No core check refuses a schema 4 write over an unmigrated path; protection is hand-placed guards in the TUI and the daemon. Not reachable today.
- **IN-07, T-25-49.** One `restore_error` slot, so a later Phase A error replaces an earlier one, the degraded text included.
- **IN-08, T-25-38.** Several persisted variants appear in neither golden.

---

## Security Audit Trail

| Audit Date | Threats Total | Closed | Open | Run By |
|------------|---------------|--------|------|--------|
| 2026-12-07 | 56 | 56 | 0 | gsd-security-auditor at f7a57a6 |

---

## Sign-Off

- [x] All threats have a disposition (mitigate / accept / transfer)
- [x] Accepted risks documented in Accepted Risks Log
- [x] `threats_open: 0` confirmed
- [x] `status: verified` set in frontmatter

**Approval:** verified 2026-12-07
