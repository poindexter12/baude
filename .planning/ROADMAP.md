# Roadmap: baude

## Milestones

- ✅ **v0.7 Session Visibility** — Phases 1-4 (shipped 2026-07-02) ([archive](milestones/v0.7-ROADMAP.md))
- ✅ **v2.0 Local TUI Dogfood Release** — Phases 5-7 (shipped 2026-09-03) ([archive](milestones/v2.0-ROADMAP.md))
- ✅ **v2.2 Reliability and Terminal Usability** — Phases 8-12 (shipped 2026-09-19 as v2.2.0) ([archive](milestones/v2.2-ROADMAP.md))
- ✅ **v2.3 Launch Defaults and Startup Speed** — Phases 13-17 (shipped 2026-09-22 as v2.3.0) ([archive](milestones/v2.3-ROADMAP.md))
- ✅ **v2.8 Project Removal** — Phases 18-22.1 (shipped 2026-11-15 as v2.8.0, cleanup as v2.8.1 on 2026-11-16) ([archive](milestones/v2.8-ROADMAP.md))
- 🚧 **v3.0 Default Branch Fidelity** — Phases 23-26 (in progress, started 2026-11-29)

v2.1.0 through v2.1.5 were release-please point releases between v2.0 and v2.2 and do not add roadmap phases. The same holds after v2.3: v2.3.1 through v2.7.3 shipped from the backlog and from sidequest tickets rather than from GSD phases, so no roadmap phase covers them.

**Current milestone:** v3.0 Default Branch Fidelity — Phases 23-26. Requirements in `.planning/REQUIREMENTS.md`.

## Phases

<details>
<summary>✅ v0.7 Session Visibility (Phases 1-4) — SHIPPED 2026-07-02</summary>

- [x] Phase 1: Session Metadata (see milestones/v0.7-ROADMAP.md)
- [x] Phase 2: Working/Waiting Signal
- [x] Phase 3: Session Actions
- [x] Phase 4: Remote Permission Approval

</details>

<details>
<summary>✅ v2.0 Local TUI Dogfood Release (Phases 5-7) — SHIPPED 2026-09-03</summary>

- [x] Phase 5: Durable Repository Admission (3/3 plans) — completed 2026-08-30
- [x] Phase 6: Shared Lifecycle Core Refactor (7/7 plans) — completed 2026-09-02
- [x] Phase 7: Local TUI Dogfood Release (6/6 plans) — completed 2026-09-03

Published as the `v2.0.0-beta` prerelease bootstrap and handed to
release-please at `v2.0.0-beta.1`. Full phase detail:
[milestones/v2.0-ROADMAP.md](milestones/v2.0-ROADMAP.md).

</details>

<details>
<summary>✅ v2.2 Reliability and Terminal Usability (Phases 8-12) — SHIPPED 2026-09-19</summary>

- [x] Phase 8: Test Isolation and Fixture Ownership (8/8 plans) — completed 2026-09-16
- [x] Phase 9: Hook Seeding Safety (4/4 plans) — completed 2026-09-15
- [x] Phase 10: Clickable Terminal Links (4/4 plans) — completed 2026-09-16
- [x] Phase 11: Negotiated Multiline Input (4/4 plans) — completed 2026-09-16
- [x] Phase 12: Validation and v2.2.0 Release (5/5 plans) — completed 2026-09-19 (closed by override; see MILESTONES.md Known Gaps)

</details>

<details>
<summary>✅ v2.3 Launch Defaults and Startup Speed (Phases 13-17) — SHIPPED 2026-09-22</summary>

- [x] Phase 13: Workspace Derivation and New-Session/Open Defaults (3/3 plans) — completed 2026-09-20
- [x] Phase 14: Managed Worktree Identity (3/3 plans) — completed 2026-09-21
- [x] Phase 15: Startup and Idle Performance (4/4 plans) — completed 2026-09-22
- [x] Phase 16: Pane Focus UX (1/1 plans) — completed 2026-09-22
- [x] Phase 17: Validation and v2.3.0 Release (1/1 plans) — completed 2026-09-22

Published as `v2.3.0` via release-please (PR #91). Records closed out
2026-10-13 as `override_closeout` — every phase had passed verification in
September but read `stale` by then, main having advanced through v2.6.0.
Full phase detail: [milestones/v2.3-ROADMAP.md](milestones/v2.3-ROADMAP.md).
Known gaps: see MILESTONES.md.

</details>

<details>
<summary>✅ v2.8 Project Removal (Phases 18-22.1) — SHIPPED 2026-11-15</summary>

- [x] Phase 18: Shared Kill-Then-Remove Lifecycle (8/8 plans) — completed 2026-11-03
- [x] Phase 19: Re-admission Suppression (7/7 plans) — completed 2026-11-14
- [x] Phase 20: TUI Remove Action (4/4 plans) — completed 2026-11-14
- [x] Phase 21: Daemon and PWA Parity (11/11 plans) — completed 2026-11-13
- [x] Phase 22: Validation and v2.8.0 Release (8/8 plans) — completed 2026-11-16
- [x] Phase 22.1: v2.8 Cleanup (11/11 plans, INSERTED) — completed 2026-11-16

Published as `v2.8.0` via release-please (PR #130) and the 22.1 cleanup as
`v2.8.1` (PR #132). Closed 2026-11-16 as `override_closeout`: phases 18 to 21
read `stale` only because 22.1 edited files their reports cover; 22 and 22.1
were re-verified against the final tree. Full phase detail:
[milestones/v2.8-ROADMAP.md](milestones/v2.8-ROADMAP.md). Known gaps: see
MILESTONES.md.

</details>

### 🚧 v3.0 Default Branch Fidelity (Phases 23-26) — IN PROGRESS

**Goal:** A repository's default row always sits on the remote's default branch (main in nearly every repo), and existing state is moved there automatically on first load. Breaking change, released as v3.0.0 and merged by hand.

**Naming:** "v3" in the requirements means baude 3.0. The state file baude 3.0 writes is schema 4; today's state is schema 3 (`SCHEMA_VERSION` in `baude-core/src/persist.rs`).

- [x] **Phase 23: Remote-Authoritative Default Branch** - The default branch comes from the remote's own HEAD, then `<remote>/main` or `<remote>/master`, never from the branch a checkout happens to be on (completed 2026-12-01)
- [x] **Phase 24: Pinned Default Rows** - A `git switch` no longer drags the default row off the default branch, and TUI, daemon and PWA agree on it (completed 2026-12-03)
- [x] **Phase 25: v3 State Migration** - Drifted default rows in existing state move to the default branch on first load, crash-safe and with a v2 backup (completed 2026-12-07)
- [ ] **Phase 26: Validation and v3.0.0 Release** - Proven on realistic fixtures and on live state, documented as breaking, shipped as v3.0.0

### Phase 23: Remote-Authoritative Default Branch

**Goal**: baude takes a repository's default branch from its remote, in a fixed order, refuses when none resolves, and never adopts the branch a checkout or worktree is on. Remotes are consulted one at a time, the main branch's upstream remote before `origin`, and the first remote with evidence decides: when the repository is added or refreshed, that remote's own answer (`git ls-remote --symref <remote> HEAD`), else its recorded, commit-verified `refs/remotes/<remote>/HEAD`; offline, the recorded HEAD alone. Only when no remote has such evidence does baude fall back to `<remote>/main`, then `<remote>/master`, remote by remote. (Order ratified 2026-11-30 in plan 23-01 against DEFR-01 and DEFR-03.)

**Depends on**: Nothing (first phase of this milestone)

**Requirements**: DEFR-01, DEFR-02, DEFR-03, DEFR-04, DEFR-05

**Success Criteria** (what must be TRUE):

  1. Adding a repository whose recorded `refs/remotes/<remote>/HEAD` points at a real commit puts its default row on that branch, whatever branch the main checkout or any worktree is on at the time, unless the remote itself names a different default (criterion 5)
  2. Adding a repository with no recorded remote HEAD asks the remote with `git ls-remote --symref <remote> HEAD`, never shows a credential or host-key prompt, gives up within a fixed time bound, and on a verified answer leaves `refs/remotes/<remote>/HEAD` recorded in the repository
  3. When the remote cannot be reached in time, a verified recorded remote HEAD is kept and never replaced by a name guess; when none is recorded, the default branch is `<remote>/main`, else `<remote>/master`, remote by remote, and that choice is recorded; when neither exists on any remote, adding the repository is refused with a message naming `git remote set-head <remote> -a`
  4. A repository with no remote HEAD whose main checkout tracks a feature branch is never given that feature branch as its default (the #73 adoption rule is gone)
  5. A recorded remote HEAD that disagrees with the remote's own default (the nexia-fulfillment `Fulfillment-17.18-Release` versus `Fulfillment-17.20-Release` case) is rewritten to the remote's answer when the repository is added or refreshed

**Plans:** 7/7 plans complete

Plans:
**Wave 1**
- [x] 23-01-PLAN.md — baude-core asks the remote: read-only proposal, apply guarded by repository identity and the immediate ref state with an expected-old-value write, scoped git builder, exact tracking refs, ratified precedence contract

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 23-02-PLAN.md — baude-core name fallback to main then master, set-head refusal, #73 adoption removed, precedence table test on independent fixtures, accurate activation repair hint

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 23-03-PLAN.md — bounded non-interactive query: setsid, waitid before reap, one bounded read per pipe per iteration, cancel and deadline before exit, no lazy fetch in local lookups, ssh double, Linux gate

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 23-04-PLAN.md — TUI add proposes in the background, applies on the UI thread after identity and persistence checks; nothing durable, suppression included, until done; quit cancels
- [x] 23-05-PLAN.md — daemon POST /repositories/{key}/refresh-default: outside the lock, commit under reservation, safe error bodies

**Wave 5** *(blocked on Wave 4 completion)*
- [x] 23-06-PLAN.md — TUI r on a repository row refreshes the default with guarded completion, checkout-derived health and a save-only repair under one reservation

**Wave 6** *(blocked on Wave 5 completion)*
- [x] 23-07-PLAN.md — hints, help and README Default branch section; full and Linux gates

### Phase 24: Pinned Default Rows

**Goal**: A repository's default row stays on the default branch through any `git switch` in any checkout or worktree, without baude ever moving the user's branches, and the TUI, the daemon and the PWA show the same default row because the rule lives in shared `baude-core` lifecycle code.

**Depends on**: Phase 23

**Requirements**: PIN-01, PIN-02, PIN-03, PIN-04, PIN-05

**Success Criteria** (what must be TRUE):

  1. While the user's main checkout is on the default branch, it is the repository's default row and baude creates no extra worktree
  2. After the user runs `git switch feature` in the main checkout, that row stays, with any running session, as the main-checkout row on `feature`, and the default row appears on the default branch in an existing worktree for it if one exists, or in a new baude-managed worktree otherwise
  3. After `git switch other` inside a baude-made default worktree, that row becomes an ordinary managed branch row on `other` that `D` can remove, a default row is re-established on the default branch by the same rules, and a visible notice says what happened
  4. No transition switches, resets or deletes anything in any checkout or worktree; when the default branch is checked out where baude cannot use it (for example another workspace's managed worktree, per #149), the default row shows that reason instead of a guessed branch
  5. For every repository and after each of the switches above, the TUI sidebar, the daemon `GET /rows` response and the PWA name the same default row on the same branch

**Plans:** 8/8 plans complete
**UI hint**: yes

Plans:
**Wave 1**
- [x] 24-01-PLAN.md — baude-core default_row: one shared rule and clone-validated apply; main-checkout switches, reuse, adoption, held, suppressed, removed, unresolved and missing defaults; describe_default and TUI/daemon parity

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 24-02-PLAN.md — baude-made default worktree switched away becomes a removable managed row with a notice; no-Git-mutation invariant; BranchBinding::Transitions and the inverted follow tests

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 24-03-PLAN.md — detached main checkout resolves from origin; stat-only HEAD fingerprint proven on both Git versions; open_default_worktree creates only on open and adopts on a race

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 24-04-PLAN.md — TUI runs the transition on tick, admission, reopen, refresh and restore; no eager creation; PIN-03 notice and D removal
- [x] 24-06-PLAN.md — daemon poll pass with Git outside the lock, transition at reopen and admission, GET /rows `default` object, default_row_moved event

**Wave 5** *(blocked on Wave 4 completion)*
- [x] 24-05-PLAN.md — TUI not-created default row, Enter creates it, held and unresolved reasons, D refused, no Main fallback, variant round-trip invariant
- [x] 24-07-PLAN.md — PWA labels and pending lines from the `default` object, escaped reasons, default_row_moved toast, remote client parse test

**Wave 6** *(blocked on Wave 5 completion)*
- [x] 24-08-PLAN.md — README Default row section and stale sentences fixed; cross-surface run; scripts/gate.sh and scripts/gate.sh --linux

### Phase 25: v3 State Migration

**Goal**: The first load under baude 3.0 moves every drifted default row in existing TUI and daemon state onto the default branch without user action, survives a crash part-way, keeps the v2 file as a backup, and leaves older binaries refusing the new state rather than misreading it.

**Depends on**: Phase 24

**Requirements**: MIGR-01, MIGR-02, MIGR-03, MIGR-04

**Success Criteria** (what must be TRUE):

  1. Loading a schema 3 state file, TUI `state-<ws>.json` or daemon `daemon-state-<ws>.json`, that holds default rows on feature branches transitions each one by the Phase 24 rules with no user action and saves the file at schema 4
  2. A copy of the original schema 3 file is kept beside the migrated one, and killing baude at any point during migration then relaunching ends in the same state as an uninterrupted run, with no duplicate rows or worktrees
  3. A default row that cannot be transitioned (default branch unresolvable, branch held elsewhere, repository folder missing) stays as it was with the reason shown, and every other row loads and works
  4. Starting the released v2.8.1 binary against migrated state stops with a message naming the state file and its schema version, and leaves the file unchanged

**Plans:** 7/7 plans complete

Plans:
**Wave 1**
- [x] 25-01-PLAN.md — tracer: the loader reports schema 3 through a source only the locked loader builds, one baude-core function secures a usable backup, applies the Phase 24 rule and writes the staged file once at schema 4 itself, wired at the TUI and daemon load; usable-backup rule, backup published only whole by hard link or exclusive rename else refused, migration temp namespace on every attempt, unconfirmed read-back, newer-version refusal, GATE_LINUX_TARGET_DIR

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 25-02-PLAN.md — per-repository outcomes over every audit shape, held and unresolved counted as left, record-stage rollback, the one four-form message, the schema 3 golden produced at v2.8.1
- [x] 25-03-PLAN.md — leak scanner reads the `.schema3.bak` backup by the writer's usable-backup rule as a reference source, and unmigrated schema 3 files; unusable backups, look-alikes and crash temps stay uncertain

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 25-04-PLAN.md — TUI: seeded defaults with no tick, one message in its own status-notice slot held from its first drawn frame and queued behind restore errors kept apart from progress, left reasons in the info modal, failure blocks with the right hint ahead of every recovery, no second migration
- [x] 25-05-PLAN.md — daemon: GET /rows right on the first request with no repeat gather for unchanged seeded repositories, a migration note on every repository left with no default row drawn by the PWA, one log line naming left repositories, degraded write checked at the migration boundary, failure blocks with the right hint
- [x] 25-06-PLAN.md — crash safety: every stop point, an adoption replay, and a real SIGKILL before the write, inside the atomic writer, mid backup temp write and after a temp-name collision relaunch to the uninterrupted result with no manual step; every orphan is cleared; the first backup survives a downgrade and re-upgrade

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 25-07-PLAN.md — the released v2.8.1 run handed to Phase 26 as a success criterion; workspace run of every migration and default-row test; scripts/gate.sh and scripts/gate.sh --linux on one final commit

### Phase 26: Validation and v3.0.0 Release

**Goal**: Default-branch fidelity is proven end to end on realistic fixtures and on the owner's live state, documented as a breaking change, and shipped as v3.0.0 through release-please with the major merged by hand.

**Depends on**: Phase 25

**Requirements**: REL-03

**Success Criteria** (what must be TRUE):

  1. End-to-end tests on cloned repositories and on `git init` repositories with an added remote cover each resolution step, every pinning transition and a schema 3 migration, asserting on what the fixture's Git metadata and state files show
  2. On the owner's machine, the first launch of the 3.0 build migrates live state: each default row the 2026-11-29 audit found on a feature branch now sits on its default branch or shows why it cannot, and the v2 backup is present
  3. README and the v3.0.0 release notes state the three breaking changes: the state schema (older binaries refuse it, and where the v2 backup is kept), default-row behavior, and default-branch resolution with the `git remote set-head` hint
  4. `scripts/gate.sh` and `scripts/gate.sh --linux` pass on the final commit, release-please proposes 3.0.0, and the owner merges that release PR by hand
  5. Released v2.8.1's TUI and its daemon each refuse a state file Phase 25 migrated, checked separately against writable copies: a scratch XDG_CONFIG_HOME whose baude/ holds copies of a migrated state-<ws>.json and daemon-state-<ws>.json, with BAUDE_WORKSPACE=<ws> so each binary derives exactly the copied filename. The TUI, run locally with BAUDE_DAEMON_URL and BAUDE_AUTO_DAEMON unset and no config file so it attaches to no daemon, shows persistence is blocked: unsupported state schema version 4 in <path> and restores no session; then n with a scratch Git repository path is refused with a message starting repository admission failed: that contains that retained schema error, and that refusal is captured. The daemon prints daemon persistence blocked: unsupported state schema version 4 in <path>, restores 0 sessions, and its startup save is refused with save state: persistence is blocked after a state load failure, which is captured as the save-guard proof; separately, as an admission check that never reaches the save guard, POST /sessions for a scratch Git repository returns HTTP 503 with daemon persistence is blocked after a state load failure. After both checks each copy's bytes equal its bytes before them. Each process keeps running, which is what Phase 25 criterion 4 means by stops; the captured refusals are the evidence, never an unchanged file alone

**Plans:** 14 plans

Plans:
**Wave 1**
- [ ] 26-01-PLAN.md — IN-01 at its source: a Demoted outcome, the semicolon notice with demoted and left counts and clauses, names and paths verbatim, carried by the TUI notice, the daemon log line and the TUI i modal, which keeps the label until the default changes

**Wave 2** *(blocked on Wave 1 completion)*
- [ ] 26-02-PLAN.md — IN-01 on the wire and the phone: a demoted GET /rows note for held and removed defaults that survives an unchanged poll, a constant PWA label chosen by state, shell cache baude-v13
- [ ] 26-03-PLAN.md — criterion 1 in the TUI: the pinning walk on a clone and a git init repository through tick_now and the production Enter, the remote's answer told apart from the fallback, a schema 3 migration with real controls and default reuse on the init shape
- [ ] 26-05-PLAN.md — criterion 3: README Upgrading to 3.0 in README's own online and offline terms with the verified and invalid recorded HEAD cases, the checked squash message and PR body, and the notes, merged, raw-entry release-tree and same-body checks

**Wave 3** *(blocked on Wave 2 completion)*
- [ ] 26-04-PLAN.md — criterion 1 in the core and the daemon on the git init shape: schema 3 migration attributed at the migration boundary with current-schema and no-switch controls, and every pinning transition through GET /rows
- [ ] 26-06-PLAN.md — criterion 5: released v2.8.1 and v2.9.0 refuse a file the migration wrote, pairs bound to their sources and waited on their own frames and per-invocation runtime markers, and the README downgrade restoring v2.9.0's saved session on both surfaces
- [ ] 26-14-PLAN.md — criterion 1 completed: a route-by-shape matrix naming a TUI test with its disk and Git evidence for every resolution step, pinning transition and the migration on both shapes, validated per cell and run as the exact set, with the eleven missing cells added and the inherited cells' saved-file assertions

**Wave 4** *(blocked on Wave 3 completion)*
- [ ] 26-07-PLAN.md — criterion 2 prepared, no preview: the read-only live check judging the owner's own launch from its default descriptions and saved rows, stable ids, eight explicit dispositions, preflight, the exclusive archive, the daemon capture, and a rejudge snapshot, rehearsed on scratch pairs

**Wave 5** *(blocked on Wave 4 completion)*
- [ ] 26-13-PLAN.md — no private audit name in anything the push carries: a frozen token inventory, a history scan of every new commit's NUL-delimited tree entries and new blobs over every published head with hits by opaque id, the tip redacted, and the unpublished history scrubbed with git filter-branch behind a backup ref without touching other recovery refs

**Wave 6** *(blocked on Wave 5 completion)*
- [ ] 26-08-PLAN.md — criterion 4 gates: current with main, every message, the release text and the history check guarded, the drills rerun on fresh pairs, the candidate recorded last, scripts/gate.sh and scripts/gate.sh --linux between clean-tree checks on one recorded commit, a changed live checker rejudging the kept evidence, then the owner's go

**Wave 7** *(blocked on Wave 6 completion)*
- [ ] 26-09-PLAN.md — re-entrant push: pending write intents reconciled first, read-only readiness from the named resume state, the gated release text byte for byte, the owner's choice on replacing merged PR #153's head, the force-with-lease push and the one v3.0 PR

**Wave 8** *(blocked on Wave 7 completion)*
- [ ] 26-10-PLAN.md — criterion 2 on live state: green CI, an isolated build, no preview, the owner's dispositions, preflight, the exclusive archive in a checked destination, before capture, every listed file launched once with its notice, i modal rows and daemon capture recorded, the read-only after check

**Wave 9** *(blocked on Wave 8 completion)*
- [ ] 26-11-PLAN.md — the owner squash-merges inside a writer freeze with one command that checks main and pins the gated head; the PR body is byte-compared; the merged tree and message are proven; release-please proposes 3.0.0

**Wave 10** *(blocked on Wave 9 completion)*
- [ ] 26-12-PLAN.md — the 3.0.0 release PR is proven metadata-only with the approved notes and four builds, a moved main held for the owner's approval, the owner merges it with a guarded pinned command, and the tag tree, Release, notes and four checksummed archives are confirmed

## Progress

**Execution Order:** 23 → 24 → 25 → 26

| Phase | Milestone | Plans Complete | Status | Completed |
|-------|-----------|----------------|--------|-----------|
| 23. Remote-Authoritative Default Branch | v3.0 | 7/7 | Complete    | 2026-12-01 |
| 24. Pinned Default Rows | v3.0 | 8/8 | Complete    | 2026-12-03 |
| 25. v3 State Migration | v3.0 | 7/7 | Complete    | 2026-12-07 |
| 26. Validation and v3.0.0 Release | v3.0 | 0/14 | Planned | - |

## Backlog

See `.planning/BACKLOG.md`:

- **BL-01** — sidebar "idle"/status accuracy (addressed by v0.7 Phase 2; confirm in UAT)
- **BL-02** — model / permission-mode / planning-mode not shown for every session (Phase 1 follow-up)
- **BL-03** — wire GSD phase/state into the sidebar (new feature idea)
- **BL-12** to **BL-15** — v2.8 follow-ups: production job-control leak, remote TUI 503 handling and load-sensitive tests, missing-checkout reopen message, Linux gate bind-mount race

---
*Last updated: 2026-11-30 after v3.0 roadmap creation.*
