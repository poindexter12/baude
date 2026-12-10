# Phase 25: v3 State Migration - Research

**Researched:** 2026-12-03
**Domain:** Rust state-file schema migration (serde JSON, atomic file replacement, crash safety) over the Phase 24 default-row rule
**Confidence:** HIGH on code facts, which come from files read this session. MEDIUM on the recommended API shape, which is a design recommendation.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Backup
- Before changing anything, write one copy of the schema 3 file as `<state file>.schema3.bak` beside it, for example `state-<ws>.json.schema3.bak` and `daemon-state-<ws>.json.schema3.bak`. Never overwrite an existing backup and never delete it. Downgrading to v2 means copying it back. — **Reversibility:** one-way — release notes and downgrade docs name the file, and users rely on it to go back to v2.

#### Schema bump
- Save at schema 4 even when some default rows cannot be moved. Those rows stay as they were with their reason shown, and the Phase 24 runtime rule keeps retrying them. Once saved, v2.8.1 refuses the file. — **Reversibility:** one-way — it decides when older binaries stop opening the user's state, and a schema 4 file cannot be read back as schema 3.

#### Announcement
- The TUI shows one status message after migration, naming how many default rows moved and the backup path, for example `moved 3 default rows to their default branch; backup at <path>`. The daemon logs one line with the same content. Rows that could not move show their reason on the row itself, as Phase 24 already does.

#### Decided autonomously
- [Where it runs] Q: 'Inside the file loader or after load?' → Selected: 'After load, where Git facts can be gathered, using the Phase 24 shared rule in baude-core (gather_default_facts and apply_default_facts) for every repository; the loader only reports that the file was schema 3' — internal call order, changeable before release.
- [Crash safety] Q: 'How is a crash part-way handled?' → Selected: 'Backup first, all transitions in memory on a clone, then one atomic save at schema 4; until that save lands the file is still schema 3, so the next launch reruns the migration from the start and the Phase 24 transitions are idempotent' — uses the existing atomic save; no new file format.
- [Shared code] Q: 'Where does the migration logic live?' → Selected: 'One function in baude-core used by both the TUI and the daemon, each migrating its own file on its own first load' — internal layout.
- [Resolution] Q: 'Network during migration?' → Selected: 'No network: the default is resolved offline from the recorded remote HEAD, as every Phase 24 transition does; an unresolvable repository is left with the public reason and the existing r refresh hint' — matches Phase 23 and 24 rules.
- [No creation] Q: 'Does migration create a default worktree when the main checkout is off default?' → Selected: 'No: Phase 24's decision holds, the default worktree is created only when the user opens it' — already decided in Phase 24.
- [Old binaries] Q: 'What makes v2.8.1 refuse?' → Selected: 'The existing UnsupportedVersion path in v2.8.1, which accepts only schema 1 to 3, names the file and version, and writes nothing; automated tests pin the schema 4 bump and the message shape, and Phase 26 runs the real v2.8.1 binary against migrated state' — test approach only.

### Claude's Discretion
None.

### Deferred Ideas (OUT OF SCOPE)
- Release notes naming the backup file, the downgrade steps and IN-03 (a remote TUI older than eda938d cannot remove a default row from a newer daemon): Phase 26.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| MIGR-01 | On first load under v3, every default row whose checkout is not on the default branch is transitioned per PIN-02 and PIN-03 without user action, and state is saved at a new schema version. | Loader signals schema 3 through a new `LoadOutcome` variant. One core function gathers facts and applies `apply_default_transition`, then `reverify_transitioned_rows` and `record_reverified_rows`, for every repository on a clone, before restore runs. One save at `SCHEMA_VERSION = 4`. See Patterns 1 to 3. |
| MIGR-02 | Migration is idempotent and crash-safe: a crash part-way through reloads and finishes with the same result, and the v2 state file is kept as a backup. | No-replace backup through a temp file and `hard_link`. Transitions stay in memory. The single `atomic_save_current` rename is the only commit point. Phase 24 already proves replay equality in `parity_transition_is_idempotent_and_interruption_safe`. See Pattern 2 and Pitfalls 1, 2, 5. |
| MIGR-03 | A default row that cannot be transitioned (default branch unresolvable, branch held elsewhere, repository missing) is left as it is with the reason shown, and every other row still loads. | Isolation per repository: an apply refusal leaves state unchanged, as the code already guarantees. A gather error becomes a failure memo. A Held default still demotes the drifted row under the Phase 24 rule, so see Open Question 1. |
| MIGR-04 | An older baude binary refuses v3 state with a clear message rather than misreading it. | v2.8.1's and v2.9.0's loaders are byte-identical to HEAD's. `git diff --stat` of persist.rs and repository.rs shows no change. Both refuse any version other than 1, 2 or 3 with `UnsupportedVersion` before they write anything. Only the lock file is stamped. See the v2.8.1 section. |
</phase_requirements>

## Project Constraints (from CLAUDE.md)

- Run `scripts/gate.sh` before every push. Use `scripts/gate.sh --linux` for anything touching platform code (`cfg`, procfs, file timing). The backup write uses fsync, hard links and rename, so it counts as platform code and needs the Linux gate. [VERIFIED: baude/CLAUDE.md]
- Never judge a gate step by piping it to `tail` or `grep` and reading `$?`. Capture exit codes directly. [VERIFIED: baude/CLAUDE.md]
- The suite runs under cargo-nextest, CI pins `cargo-nextest-0.9.150`, and doctests run under `cargo test --doc`. [VERIFIED: baude/CLAUDE.md]
- Never nest parentheses in a commit body, squash message or PR title, because release-please silently skips the commit. The same rule applies to user-facing text that could reach a release note. Write `1 default row` and `3 default rows`, never `row(s)`. [VERIFIED: baude/CLAUDE.md; DefaultNotice::message doc at default_row.rs:385-388]
- `main` is protected, and every change lands by PR. Phases 24 and 25 ship together as v3.0.0. Do not merge to main under a feat or fix title before Phase 26. [VERIFIED: baude/CLAUDE.md, 24-CONTEXT.md Release]
- Fixtures must use the shapes real users produce, and tests assert on fixture output, never by grepping source. [VERIFIED: baude/CLAUDE.md]
- Estate rules: SSH-CA only, and the shared-secrets convention. Neither applies here, because this phase touches no SSH keys and no secrets. [VERIFIED: poindexter12/CLAUDE.md]
- Working style: state assumptions, push back on complexity, and stop when confused. Git: fetch, then branch from `origin/<default>`. The current branch `gsd/v3.0-pinned-default-rows` carries Phase 24. [VERIFIED: ~/.claude/CLAUDE.md; gitStatus]

## Summary

Phase 24 already transitions drifted default rows at runtime, but only lazily. In the TUI, `restore()` runs the transition for repositories with an *active* row during Phase A (`transition_default_for_reopen`). Every other repository waits for `check_default_rows`, which handles **one repository per `META_POLL_MS` (1000 ms)** after the first frame and after restore. In the daemon, `poll_default_rows` runs on its own thread after `restore()`, and reopen during `restore_loaded` transitions active rows through `transition_default_locked`. Each of these saves on its own. So once `SCHEMA_VERSION` becomes 4, without a migration step **the first unrelated save would stamp schema 4 before all rows moved, with no backup and no announcement**. That breaks the crash-safety decision ("until that save lands the file is still schema 3"). The migration adds five things: an explicit trigger from the loader, a backup, an all-repositories pass before restore, one commit point at schema 4, and the announcement. [VERIFIED: baude/src/app.rs:10516-10570, 10457-10490, 2131-2195; bauded/src/manager.rs:692-790, 1494-1563, 5759-5820; baude/src/main.rs:811-830]

The persisted shape has not changed since v2.8.1. `git diff --stat v2.8.1 HEAD -- baude-core/src/persist.rs baude-core/src/repository.rs` and the same diff against v2.9.0 are both empty. Phase 24 deliberately persisted nothing new. Schema 4 is therefore a **marker**, not a new layout: a schema 3 file deserializes into the current `StateFile`, and the current serializer at `schema_version: 3` writes byte-for-byte what v2.8.x and v2.9.0 wrote. That makes realistic schema 3 fixtures cheap. The drift itself has to be reproduced with v2.9.0's `reobserve_branch` rule, because Phase 24 removed `BranchBinding::Follows`, so current code can no longer produce a drifted row on its own. [VERIFIED: git diff run this session; `git show v2.9.0:baude-core/src/lifecycle.rs` lines 501-534]

Four places need care beyond the obvious ones:
1. The leak scanner classifies `state-<ws>.json.schema3.bak` as `Ambiguous`, which makes every scan's inventory incomplete for good.
2. The scanner's `load_named_at` rejects any version other than `SCHEMA_VERSION`, so it would mark not-yet-migrated schema 3 files of other workspaces unreadable.
3. The v1, v2 and unversioned legacy paths save inside the loader through `StateFile::new`, which would stamp 4 and skip the default-row migration.
4. In the TUI, any later `set_message` during restore overwrites the announcement.

**Primary recommendation:** Add `LoadOutcome::NeedsDefaultMigration`, carrying the parsed state, the exact source bytes and the source path. Add one baude-core function, `migrate_default_rows`, that writes the no-replace backup first, then gathers and applies the Phase 24 rule per repository on a clone with per-repository isolation, then commits through a caller-supplied save closure at schema 4 (the `removal::persist_stage` precedent). Call it in TUI `restore()` and daemon `restore()`/`restore_at()` immediately after load, before teardown and activation recovery, Phase A and reopen. Teach the scanner about the backup and about schema 3.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Detect a schema 3 file and keep its exact bytes | Storage (`baude-core::persist`) | — | The loader already dispatches on version and holds the lock. It must stay Git-free (CONTEXT [Where it runs]). |
| Backup write, no replace, atomic | Storage (`baude-core::persist`) | — | Lives beside `atomic_save_current`, shares its fsync and temp conventions, and runs under the same workspace lock. |
| Default-row transitions for every repository | Core logic (`baude-core::default_row` or a new `migration` module) | — | PIN-05: one rule for both binaries. Reuses `gather_default_facts`, `apply_default_transition`, `reverify_transitioned_rows`, `record_reverified_rows`. |
| Single commit at schema 4 | Core ordering, binary-owned save | TUI `save_durable_status`, daemon `save_checked` | Each binary's save path already carries test failure injection and `persistence_blocked`. |
| Cache seeding and announcement | TUI `App`, daemon `Manager` | — | Presentation belongs to the binaries. The core returns counts, paths and per-repository rows. |
| Refusal by old binaries | Released v2.8.1 and v2.9.0 binaries | — | Nothing to build. Only pin the bump and the message shape. |
| Scanner tolerance of the backup and of schema 3 | Core (`baude-core::worktree_scan`) | — | Otherwise `--scan-worktrees` reports an incomplete inventory forever. |

## Standard Stack

No new dependencies. Everything uses crates already in the workspace and `std`.

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `std::fs` (`hard_link`, `rename`, `File::sync_all`, `OpenOptions::create_new`) | rustc 1.100.1 | No-replace atomic backup publish plus directory fsync | `hard_link` "will return an error … The 'link' path already exists", so publication refuses to replace an existing backup in one call. [CITED: doc.rust-lang.org/std/fs/fn.hard_link.html] |
| `serde_json` (already used) | workspace pin | Parse the schema 3 bytes and write schema 4 | Same serializer as v2.8.x, so the bytes are identical. [VERIFIED: persist.rs:640] |
| `baude_core::default_row` (in repo) | Phase 24 | The transition rule | Locked by CONTEXT. [VERIFIED: default_row.rs] |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| temp file then `hard_link` to `.schema3.bak` | `OpenOptions::create_new` straight on `.schema3.bak` | **Reject.** A crash mid-write leaves a truncated backup, and the "never overwrite" rule then keeps it forever. |
| temp file then `hard_link` | an `exists()` check, then `rename`, under the workspace lock | Also correct, because only the lock holder writes that workspace's backup. `hard_link` is preferred because the refusal is in the syscall. |
| a new `LoadOutcome` variant | `Current(StateFile)` with `schema_version == 3` checked by callers | **Reject.** A forgotten check silently skips migration and the next save stamps 4. A new variant makes every `match` fail to compile until it is handled, the repo's "no wildcard arm" ethos from Phase 08-04. |

**Installation:** none.

## Package Legitimacy Audit

This phase installs no external packages. No Cargo.toml, Cargo.lock or package.json change is expected.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| (none) | — | — | — | — | — | — |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Key Code Facts (verbatim, read this session)

| Fact | Source | Verbatim |
|------|--------|----------|
| Current schema | `[VERIFIED: baude-core/src/persist.rs:17]` | `pub const SCHEMA_VERSION: u32 = 3;` |
| `StateFile::new` stamps the constant | `[VERIFIED: persist.rs:320-326]` | `schema_version: SCHEMA_VERSION,` |
| Legacy versions migrate and save inside the loader | `[VERIFIED: persist.rs:388, 408]` | `if version == 1 \|\| version == 2 {` … `save_current_at(root, &primary_file, &migrated)` |
| Refusal of other versions, before any state write | `[VERIFIED: persist.rs:416-420]` | `if version != u64::from(SCHEMA_VERSION) { return Err(LoadError::UnsupportedVersion { path: source_path, version, });` |
| Refusal message | `[VERIFIED: persist.rs:215-220]` | `"unsupported state schema version {version} in {}"` |
| Lock taken first, and it writes the pid into the lock file | `[VERIFIED: persist.rs:360, 486-492, 617-620]` | `hold_state_lock(&primary_path)` … `format!(".{name}.lock")` … `writeln!(lock, "{}", std::process::id())` |
| Save temp name | `[VERIFIED: persist.rs:651]` | `root.join(format!(".{file}.tmp-{}-{sequence}", std::process::id()))` |
| Save validates, renames, then fsyncs the dir | `[VERIFIED: persist.rs:636-639, 681-695]` | `.validate_for_save()` … `std::fs::rename(&temporary, &destination)?; replacement_committed = true;` |
| Non-locking loader used by the scanner and `load_current_at` | `[VERIFIED: persist.rs:1186-1187]` | `if version != u64::from(SCHEMA_VERSION) { return Err(LoadError::UnsupportedVersion { path, version });` |
| File names | `[VERIFIED: baude-core/src/workspace.rs:87-95]` | `format!("{base}-{}.json", self.name)`; legacy `format!("{base}.json")`, only for the default workspace |
| TUI base / daemon base | `[VERIFIED: baude/src/app.rs:1996; bauded/src/manager.rs:46]` | `"state"`; `const STATE_BASE: &str = "daemon-state";` |
| `validate_for_save` equals the checks run at load | `[VERIFIED: repository.rs:678-681]` | `self.validate()?; self.validate_lifecycle_views()` |
| Scanner bases and classification | `[VERIFIED: worktree_scan.rs:330, 512-538]` | `const STATE_BASES: [&str; 2] = ["daemon-state", "state"];` … `.and_then(\|rest\| rest.strip_suffix(".json"))` … `_ => ConfigEntry::Ambiguous,` |
| TUI tick check cadence | `[VERIFIED: baude/src/app.rs:44]` | `const META_POLL_MS: u64 = 1000;` |
| Recheck window | `[VERIFIED: default_row.rs:1095]` | `pub const DEFAULT_RECHECK_MS: u64 = 30_000;` |
| v2.x drift rule, which Phase 24 removed | `[VERIFIED: git show v2.9.0:baude-core/src/lifecycle.rs:506-510, 529-534]` | `CheckoutRole::Main \| CheckoutRole::PrimaryDefault => BranchBinding::Follows,` and `checkout.session.branch = observed.as_deref().map(\|full\| full.strip_prefix("refs/heads/").unwrap_or(full).to_owned()); checkout.observed_branch = observed;` |
| Save-closure precedent | `[VERIFIED: baude-core/src/removal.rs:1271-1281]` | `save: impl FnOnce(&crate::persist::StateFile) -> Result<(), crate::persist::SaveError>,` |
| Released tags | `[VERIFIED: git tag]` | `v2.8.1` (0c64963, 2026-11-16) … `v2.9.0` (b0d65d9, 2026-12-02); persist.rs and repository.rs are unchanged from both to HEAD |

## What Phase 24 Already Does at Startup (and What Migration Adds)

| Surface | Phase 24 behavior on a drifted schema 3 file | Gap the migration closes |
|---------|------------------------------------------------|---------------------------|
| TUI, active rows | `restore()` → `ensure_primary` → reopen → `transition_default_for_reopen`, staged into Phase A's single deferred write. [VERIFIED: app.rs:2047-2051, 10457-10490] | The Phase A write would stamp schema 4 once `SCHEMA_VERSION=4`, with no backup and only part of the work done. |
| TUI, inactive repositories | `check_default_rows`: only after the first frame, not while restoring or deferring, at most once per `META_POLL_MS`, **one repository per check**, each saving on its own. [VERIFIED: app.rs:10516-10570] | Takes N seconds or more for N repositories. Each save stamps 4 before the rest moved. |
| Daemon | `restore()`: load → `restore_loaded` → reopen of each active checkout (`transition_default_locked`, which saves) → `self.save()`. Then main.rs starts `default_row_poll_loop`, which passes over every repository. [VERIFIED: manager.rs:1494-1563, 4709-4745; bauded/src/main.rs:277-305] | Same: `self.save()` at the end of restore stamps 4 even if no transition ran. |
| Notices | `DefaultNotice` fires only when a baude-made row's recorded branch differs from Git's. v2.x already followed, so a migrated drifted row produces **no** notice. [VERIFIED: default_row.rs:725-739] | The announcement is the only signal. Ignore any notices a migration produces, for example from a switch made while v2 was not running. |

**Conclusion:** the migration must run **after load and before anything that can save**. In the TUI that means before `deferring_saves = true` and before `reconcile_teardown_recoveries`. In the daemon it means before `reconcile_teardown_recoveries` inside `restore_loaded` (or in `restore` and `restore_at` before calling it). The daemon's `restore()` runs single-threaded in `main` before the `Arc<Mutex<_>>`, the poll threads and the listener exist, so it has no concurrency to worry about. [VERIFIED: bauded/src/main.rs:276-305] The TUI's `restore()` runs after the first frame, on the UI thread, before Phase B. [VERIFIED: baude/src/main.rs:811-830]

## Released v2.8.1 / v2.9.0 Behavior Against Schema 4 (MIGR-04)

- **Loader:** identical to HEAD's (empty diff). A schema 4 file is not 1 or 2 and not `SCHEMA_VERSION` (3), so it returns `UnsupportedVersion { path, version: 4 }` before reading anything further and **writes nothing to the state file**. [VERIFIED: persist.rs:388-421; git diff]
- **One write does happen:** `hold_state_lock` runs first and creates or truncates `.state-<ws>.json.lock`, then writes its pid into it. That is the lock file, not the state file, so it meets "leaves the file unchanged". [VERIFIED: persist.rs:598-620]
- **v2.8.1 TUI:** sets `persistence_blocked`, then shows `persistence is blocked: unsupported state schema version 4 in <path>; repair or move the named state file, then restart` and returns from `restore()`. It **keeps running**, with no restored sessions and every save refused (`save_durable_status` returns early on `persistence_blocked`). It does not exit. [VERIFIED: git show v2.8.1:baude/src/app.rs:1585-1600, 2085-2092]
- **v2.8.1 daemon:** `eprintln!("daemon persistence blocked: {error}; repair or move the named state file, then restart")`, restores 0 sessions, and `save_checked` refuses because persistence is blocked. It keeps serving. [VERIFIED: manager.rs:1527-1541 matches v2.8.1; git show v2.8.1:bauded/src/manager.rs:1217-1232]
- **Wording gap (Phase 26 docs):** "repair or move the named state file" is the wrong advice for a downgrade, where the right move is to copy back `.schema3.bak`. v2.8.1 cannot change, so the release notes must say this. [ASSUMED interpretation of user intent]
- **Criterion wording:** "stops with a message" holds in the sense that loading and persistence stop. The process itself does not exit. Phase 26 verifies this on the real binary. v2.9.0 is the newest release and behaves identically. [VERIFIED: git tag, diff]
- **Scanner of an old binary:** `load_named_at` reports schema 4 files as `StateUnreadable`, so inventory is incomplete and nothing is pruned. That fails closed. [VERIFIED: worktree_scan.rs:445-457]

## Architecture Patterns

### System Architecture Diagram

```
 process start (TUI after first frame | daemon before threads)
        │
        ▼
 persist::load_for_workspace_strict_at ── hold_state_lock(.<file>.lock)
        │ read bytes, dispatch on schema_version
        ├── missing ───────────────────────────────► Missing (unchanged)
        ├── 1 / 2 / unversioned ─► migrate in memory, save at schema 3 ─┐
        ├── 3 ─────────────────────────────────────────────────────────┴► NeedsDefaultMigration{state, bytes, source_path}
        ├── 4 ─────────────────────────────────────► Current (no migration, no write)
        └── other ─────────────────────────────────► UnsupportedVersion (no write)
                                                              │
                     NeedsDefaultMigration                    ▼
        ┌─────────────────────────────────────────────────────────────┐
        │ baude-core migrate_default_rows(root, source, save)         │
        │ 1. backup: write temp → fsync → hard_link → <src>.schema3.bak│
        │    (AlreadyExists ⇒ keep existing) → rm temp → fsync dir    │
        │    failure ⇒ abort, nothing changed                         │
        │ 2. clone state; for each repository with a PrimaryDefault:  │
        │      fp = head_fingerprint(common)                          │
        │      gather_default_facts(main, common)  ── Git reads only  │
        │        └─ Err ⇒ record skip{reason}, state untouched        │
        │      per-repo snapshot; apply_default_transition            │
        │      reverify_transitioned_rows; record_reverified_rows     │
        │        └─ Err ⇒ restore snapshot, record skip{reason}       │
        │      record (repo, fp, DefaultRow, moved?)                  │
        │ 3. save(StateFile{schema 4, next}) — the ONE commit point   │
        │      before-replacement Err ⇒ return Err (file still 3)     │
        │      after-replacement Err ⇒ Ok + degraded flag             │
        └─────────────────────────────────────────────────────────────┘
                     │ Ok(report)                       │ Err
                     ▼                                  ▼
   install state; seed default_rows cache       persistence_blocked + message
   (fingerprint taken BEFORE gather);           naming file and cause, the
   announcement: TUI message / daemon log       LoadError::Persist precedent
                     │
                     ▼
   existing restore: recoveries → Phase A (TUI) / reopen (daemon) → save → polls
   (reopen sees a fresh cache entry ⇒ no second gather)
```

### Recommended Structure
```
baude-core/src/
├── persist.rs        # SCHEMA_VERSION=4; LoadOutcome::NeedsDefaultMigration;
│                     # write_schema3_backup(); legacy saves at schema 3;
│                     # load_named_at accepts 3 and 4
├── migration.rs      # NEW (or a section of default_row.rs): migrate_default_rows,
│                     # MigrationReport, MigrationError, test-support crash points
├── worktree_scan.rs  # classify `<state file>.schema3.bak` and read it as a reference source
└── lib.rs            # pub mod migration
baude/src/app.rs      # restore(): migrate right after load; seed cache; announce last
bauded/src/manager.rs # restore()/restore_at(): migrate right after load; seed cache; log line
```

### Pattern 1: The loader reports schema 3 and does nothing else
**What:** Add `LoadOutcome::NeedsDefaultMigration(Schema3Source)`, where `Schema3Source { file: StateFile, bytes: Vec<u8>, source_path: PathBuf, primary_file: String }`. The version-3 arm validates exactly as `Current` does today (`validate()`, `validate_lifecycle_views()`), then returns this variant. Version 4 returns `Current`.
**Why:** CONTEXT locks "the loader only reports that the file was schema 3". Carrying the bytes means the backup is the exact file that was parsed, with no re-read and no time-of-check gap. The lock is already held.
**Every match site that must handle it** [VERIFIED by grep this session]: `baude/src/app.rs:2010-2012`, `bauded/src/manager.rs:1531-1533`, `baude-core/src/worktree_scan.rs:446-448` (treat it as a reference source), `baude-core/src/persist.rs:343-349` (`load_current_at`), test `bauded/src/api.rs:10672-10675`.

### Pattern 2: No-replace atomic backup
```rust
// Sketch. Mirrors atomic_save_current's temp/fsync conventions (persist.rs:625-707).
// Names are recommendations, not existing API.
pub fn write_schema3_backup(source_path: &Path, bytes: &[u8]) -> Result<BackupOutcome, BackupError> {
    let name = source_path.file_name()...;                  // e.g. state-claude.json
    let backup = source_path.with_file_name(format!("{name}.schema3.bak"));
    if backup.exists() { return Ok(BackupOutcome::Kept(backup)); }   // fast path, never overwrite
    let temp = source_path.with_file_name(format!(".{name}.schema3.bak.tmp-{pid}-{seq}"));
    let mut f = OpenOptions::new().write(true).create_new(true).open(&temp)?;
    f.write_all(bytes)?; f.sync_all()?; drop(f);
    let linked = std::fs::hard_link(&temp, &backup);        // refuses an existing link path
    let _ = std::fs::remove_file(&temp);
    match linked {
        Ok(()) => { #[cfg(unix)] File::open(parent)?.sync_all()?; Ok(BackupOutcome::Written(backup)) }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(BackupOutcome::Kept(backup)),
        Err(e) => Err(e.into()),
    }
}
```
**Sources:** `[CITED: doc.rust-lang.org/std/fs/fn.hard_link.html]` for the error on an existing link. The temp-name style follows `[VERIFIED: persist.rs:651]`.
**Behavior:** `hard_link` never follows or writes through a pre-existing `.bak`, even when that path is a symlink, because it fails with `AlreadyExists`.

### Pattern 3: One core function, binary-owned save closure
```rust
// Recommended signature. The save-closure precedent is removal.rs:1276.
pub fn migrate_default_rows(
    source: &Schema3Source,
    save: impl FnOnce(&StateFile) -> Result<(), SaveError>,
) -> Result<MigrationReport, MigrationError>;

pub struct MigrationReport {
    pub state: RepositoryState,          // what was saved at schema 4
    pub backup: PathBuf,
    pub backup_written: bool,            // false = an earlier run's backup was kept
    pub moved: usize,                    // see "Counting" below
    pub repositories: Vec<MigratedRepository>, // (key, fingerprint, Result<DefaultRow, String>)
    pub degraded: Option<SaveError>,     // save failed after replacement
}
```
- Steps run in order inside the function: backup, then per-repository transitions on a clone, then `save(&StateFile { schema_version: SCHEMA_VERSION, state })`. The core enforces the order and each binary keeps its own save path. The TUI uses `save_durable_status`, the daemon `save_checked`, and both already support `AtomicFailure` injection in tests.
- **Per-repository isolation** follows the TUI's `commit_default_transition` [VERIFIED: app.rs:10326-10420]. Snapshot the clone, then apply. If `record_reverified_rows` fails, restore the snapshot. `apply_default_transition` itself leaves state "byte-for-byte unchanged" on refusal. [VERIFIED: default_row.rs:807-811]
- **Which repositories:** every repository that has a `PrimaryDefault` row. One with no default row has nothing to migrate, and gathering costs Git spawns on the UI thread. [ASSUMED scope choice; the alternative is all repositories, which also seeds the cache for every one]
- **Counting `moved`:** a repository counts when its transition changed a row `from: CheckoutRole::PrimaryDefault` and the resulting `DefaultRow` is `Checkout` or `NotCreated`, that is, the default row now sits on the default branch. Held, Unresolved and gather errors do not count. [ASSUMED definition; needs confirmation, Open Question 1]
- **Fingerprint:** take `head_fingerprint(common_dir)` **before** gathering, as Phase 24 does everywhere, so a switch during migration is still noticed. [VERIFIED: app.rs:10435-10440; manager.rs:690-700]
- **No reservations needed inside the core.** It works on a value, not on `App` or `Manager`, and nothing else runs at that point. Callers may hold `repository_reservations` if they want parity with the Phase 24 commit contract.

### Pattern 4: Caller integration
- **TUI `restore()`** (app.rs:1990): after `loaded` and before `self.deferring_saves = true`, handle `NeedsDefaultMigration`:
  - Set `self.repository_state = source.file.state.clone()`.
  - Call `migrate_default_rows(&source, |file| { self.repository_state = file.state.clone(); self.save_durable_status() })`, or install `report.state` first and save. Either way, a save failure before replacement must leave memory equal to the loaded schema 3 state and set `persistence_blocked` with a reason naming the state file. That is the same treatment `LoadError::Persist` gets today for a failed legacy migration save. [VERIFIED: app.rs:2013-2031; persist.rs:408-413]
  - On success, seed `self.default_rows` with `DefaultCacheEntry { fingerprint, row: Some(row), checked_at_ms: now }`. For a gather error, seed a failure memo (`row: None`) as `refuse_default` does. Keep the announcement in a field and `set_message` it **at the end of `finish_restore_phase_a`'s success path**, so recovery and launch-admission messages cannot overwrite it. [VERIFIED: set_message replaces, app.rs:5720-5723]
- **Daemon** (`restore` at manager.rs:1494, `restore_at` at 1508): migrate before `restore_loaded`'s recoveries. On success, seed `default_rows`, then `eprintln!` one line and push the same line to `default_row_log_for_test` under `cfg(test)`. That sink is the existing test capture. [VERIFIED: manager.rs:991, 5533-5541] A save failure before replacement sets `persistence_blocked` and `persistence_error`, as a load error does. [VERIFIED: manager.rs:1531-1541]
- **Announcement text:** `moved {n} default row{s} to their default branch; backup at {path}`, with no parentheses. When `n == 0`, see Open Question 3.

### Anti-Patterns to Avoid
- **Migrating inside the loader:** it needs Git, and CONTEXT forbids it. The loader must also stay usable by the read-only scanner.
- **Letting any save run before the migration save:** this includes Phase A, a daemon reopen and the daemon's end-of-restore `self.save()`. Each one stamps schema 4 through `StateFile::new`.
- **Calling `open_default_worktree` or `ensure_default_worktree` from migration:** CONTEXT [No creation], and it is the only way duplicate worktrees could appear.
- **Publishing `DefaultNotice` messages or SSE `default_row_moved` from migration:** the single announcement replaces them.
- **`create_new` straight onto `.schema3.bak`:** see Alternatives. A torn backup would then be preserved forever.
- **Testing drift with a row whose `observed_branch` still says `main` while Git is on `feature`:** that is the shape Phase 24's tests use, an unobserved switch. The v2.x shape is a `PrimaryDefault` row whose `observed_branch` already **followed** to the feature branch. Fixtures must use the second.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Deciding the default row | A migration-specific "is it drifted" check | `apply_default_transition` over `gather_default_facts` | PIN-05 parity. Holder rules, suppression, locked or prunable holders and identity checks are already handled and tested. |
| Lifting stale protections on demoted rows | Writing lifecycles directly | `reverify_transitioned_rows` + `record_reverified_rows` | Lifts need verified reconcile evidence (T-24-35). |
| Atomic state write | A new writer | `atomic_save_current` via the binaries' save paths | Validation, fsync, rename, dir fsync and `replacement_committed` semantics already exist. |
| Workspace single-writer guarantee | A migration lock | The existing `hold_state_lock`, held since load | The backup and the save both happen under it. |
| Default-branch resolution | Any fetch or `ls-remote` | Offline `resolve_default_branch` inside `gather_default_facts` | CONTEXT [Resolution]: no network. |

## Runtime State Inventory

| Category | Items Found | Action Required |
|----------|-------------|------------------|
| Stored data | `~/.config/baude/` (or `$XDG_CONFIG_HOME/baude`): `state-<ws>.json` (TUI) and `daemon-state-<ws>.json` (daemon) per workspace, for example `claude` and `opencode`. Legacy `state.json` and `daemon-state.json`, read only when the suffixed file is missing, and Phase 08-07 found both in the owner's real directory. Orphaned `.state-*.json.tmp-*` files. [VERIFIED: workspace.rs:87-95; persist.rs:874-880; STATE.md Phase 08-07] | **Data migration**, which is this phase: each file migrates on its owning binary's first v3 load and gets `<file>.schema3.bak`. Workspaces never opened under v3 stay at schema 3 until opened, so the scanner must accept 3. The suppression store, breadcrumbs and folder-workspace stores have their own schema 1 and do not change. |
| Live service config | A running v2.x `bauded` keeps its `daemon-state` lock. A v3 `bauded` refuses to start while it runs (`StartError::LockHeld`). A v3 TUI with `auto_daemon` reuses whatever daemon answers on the port, so a v2 daemon's file migrates only when that daemon restarts under v3. [VERIFIED: bauded/src/main.rs:255-270; baude/src/main.rs:28-70] | None in code. Phase 26 release notes: restart bauded after upgrading. |
| OS-registered state | No launchd plist or systemd unit in the repo. The daemon is spawned detached by the TUI or started by hand. [VERIFIED: grep of README, docs, scripts and crates for launchd, LaunchAgents and systemd found nothing] | None. |
| Secrets/env vars | None reference the schema. `XDG_CONFIG_HOME` decides the directory. | None. |
| Build artifacts | Installed v2.8.x and v2.9.0 binaries, for example through mise. Crate versions read `2.9.0`, and release-please bumps them. [VERIFIED: */Cargo.toml] | None in this phase. Phase 26 handles the release. |

## Common Pitfalls

### Pitfall 1: Some save stamps schema 4 before the migration ran
**What goes wrong:** with `SCHEMA_VERSION = 4`, Phase A's write, the daemon's `self.save()` after restore, or any tick save writes `schema_version: 4` while drifted rows remain. The next launch sees schema 4 and never migrates, the backup is missing and the announcement is lost.
**How to avoid:** migrate immediately after load, before the first code that can save. If the migration save fails before replacement, block persistence for the session. The file stays at schema 3 with its backup, and the next launch retries.
**Warning signs:** a test where restore with a drifted schema 3 file and an injected migration-save failure still leaves a schema 4 file on disk.

### Pitfall 2: v1, v2 and unversioned legacy files skip the default-row migration
**What goes wrong:** `persist.rs:388-414` and `444-458` save migrated legacy state through `StateFile::new`, which writes `SCHEMA_VERSION`, so 4 after the bump. No default-row migration and no backup follow.
**How to avoid:** have the legacy arms save at an explicit schema 3 (`StateFile { schema_version: 3, state }`), then return `NeedsDefaultMigration` with the bytes just written, so one path handles every pre-v3 file. Update `lifecycle_schema_v1_migrates_protected_states_to_v3` and `schema_v2_migrates_strictly_to_v3`. They assert `SCHEMA_VERSION == 3` (persist.rs:1947) and `migrated.schema_version == 3` (persist.rs:2000). [VERIFIED]

### Pitfall 3: The backup breaks the leak scanner for good
**What goes wrong:** `classify_config_entry("state-claude.json.schema3.bak")` strips the base and `-`, then `strip_suffix(".json")` fails on `claude.json.schema3.bak`, which gives `ConfigEntry::Ambiguous`. That makes the inventory `complete: false`, and an incomplete inventory clears nothing, permanently, because the backup is never deleted. [VERIFIED: worktree_scan.rs:512-538, 461-466]
**How to avoid:** add a classification such as `ConfigEntry::Backup { workspace, file }` for exactly `<derived state file>.schema3.bak`. Read it with `load_named_at` and collect its references. Worktrees the backup names then count as referenced (`Live`), which is conservative: a downgrade restores those rows, so the scanner must not prune their directories. Keep the hidden `.…schema3.bak.tmp-*` orphan of a crashed backup as `Ambiguous`, like `.state-*.json.tmp-*`.
**Also:** widen `load_named_at` to accept versions 3 and 4 (same shape), so a workspace not yet migrated does not become `StateUnreadable`.

### Pitfall 4: The announcement is overwritten
**What goes wrong:** `set_message` replaces the single message [VERIFIED: app.rs:5720-5723]. Restore later sets "teardown recovery", "restore primary", folder-context notes and launch-admission messages.
**How to avoid:** stash the announcement and set it after Phase A's publish. Write a test that asserts `last_message` after `restore()` equals the announcement in the clean case.

### Pitfall 5: A torn or stale backup
**What goes wrong:** (a) writing straight to the final name, then crashing, leaves a truncated `.bak` that "never overwrite" then preserves. (b) User runs v3, downgrades with `cp state.json.schema3.bak state.json` (the `.bak` stays), uses v2 for a week, then upgrades: the existing `.bak` is kept and the week's v2 state is not backed up.
**How to avoid:** (a) temp, fsync, `hard_link`. (b) This is a decision for the user, Open Question 2.

### Pitfall 6: Held does not mean "stays as it was" under the Phase 24 rule
**What goes wrong:** for `DefaultHolder::Held(OtherWorkspace)`, `plan_default_transition` sets `retained: None`, so a drifted `PrimaryDefault` row **is demoted**, to Main at the main path or ManagedBranch at a linked path, and the default line shows the held reason. Only Unresolved, a gather error and a validation refusal leave the row untouched. [VERIFIED: default_row.rs:631-632, 676-719]
**How to avoid:** follow the Phase 24 rule, which CONTEXT locks with "transitions each one by the Phase 24 rules". Do not count Held toward `moved`, and assert the held reason in the description. Confirm the reading through Open Question 1.

### Pitfall 7: Gather errors show no reason on any row
**What goes wrong:** `describe_default(.., None)` returns `None`, so no default line is drawn. Phase 24 surfaces a gather error, for example a missing repository folder, only as one status message or log line, memoized per fingerprint. [VERIFIED: default_row.rs:1598; app.rs refuse_default; manager.rs:5507-5541] With several failing repositories the TUI shows only the last message, and the announcement must come after them.
**How to avoid:** keep Phase 24's memo and log. Then either append the not-moved count to the announcement or accept "reason via log and message". Open Question 4.

### Pitfall 8: Tests that silently read schema 3 as current
**What goes wrong:** once `load_named_at` accepts 3, `load_current_at` returns `Current` for an unmigrated file, so a test can pass without migration having happened.
**How to avoid:** migration tests assert the raw `schema_version` field on disk, for example `serde_json::Value["schema_version"] == 4`, and assert that the backup bytes equal the original bytes.

### Pitfall 9: Startup cost on the UI thread
**What goes wrong:** one gather per repository (discovery, offline resolve, and possibly a holder reconcile) runs synchronously before restore. The owner's state has dozens of repositories, 58 recorded remote HEADs in the audit.
**How to avoid:** this is a one-time cost, so accept it. Add a startup timing stage (`state_migration`) so it shows in `BAUDE_TIMING` output. Do not parallelize unless measurement says so. [ASSUMED: about 20-60 ms per repository, not measured]

## Code Examples

### Realistic schema 3 fixture (the v2.x drift shape)
```rust
// 1. Real clone (testing::default_row_clone) or the TUI relaunch_fixture / daemon fixture.
// 2. Let the current code admit it (PrimaryDefault at the clone, on main), then kill the app.
// 3. `git switch -q -c claude/deps-sweep-in-range` in the clone (the 2026-11-29 audit shape),
//    or open the default worktree, then switch IT to gsd/v2.3-milestone-close.
// 4. Rewrite the saved file into what v2.x's Follows binding wrote:
fn followed_by_v2(row: &mut SavedCheckout, git_reported: Option<String>) {
    // verbatim rule of v2.9.0 lifecycle.rs:529-534 (reobserve_branch)
    row.session.branch = git_reported
        .as_deref()
        .map(|full| full.strip_prefix("refs/heads/").unwrap_or(full).to_owned());
    row.observed_branch = git_reported;
}
// 5. Write StateFile { schema_version: 3, state } with serde_json::to_vec_pretty.
//    persist.rs and repository.rs are unchanged since v2.8.1, so these are the bytes v2.8.x wrote.
```
Cover the following cases. Each must use a real clone, real `git switch`, and the real worktree add path, `ensure_default_worktree` through `open_default_worktree`:
- **(a)** A main checkout `PrimaryDefault` that followed to a feature branch. Expect: Main on the feature branch, default `NotCreated{main}`, no worktree created.
- **(b)** A baude-made (`managed_by_baude: true`) linked `PrimaryDefault` that followed while the main checkout is on main. Expect: the linked row becomes ManagedBranch with `managed_by_baude` kept, and the main row becomes PrimaryDefault on main.
- **(c)** The same with the main checkout also off default. Expect: `NotCreated`.
- **(d)** A user-owned linked default that followed. Expect: ManagedBranch with `managed_by_baude: false`.
- **(e)** Unresolvable: a `git init` repository with an added remote and no remote HEAD or name fallback. Expect: the row is untouched and the reason is the public message.
- **(f)** Held by another workspace's managed worktree. Expect: demoted, Held reason.
- **(g)** Main folder moved away. Expect: gather error, row untouched.
- **(h)** A drifted row stored as `Protected(IdentityChanged)`, the pre-SQ-5 shape. Expect: the lift is verified.
- **(i)** A healthy repository beside a failing one. Expect: the healthy one migrates.

Add one golden test, written **before** the bump commit: a fixed `StateFile` serialized at schema 3 and compared with a committed JSON file that has no machine paths. That pins that the struct shape is still v2-compatible after the phase.

### Crash-point emulation
```rust
// test-support only: stop migrate_default_rows after a named step, then rerun on the same root.
#[cfg(any(test, feature = "test-support"))]
pub enum MigrationStop { AfterBackupTemp, AfterBackupLink, AfterTransitions }
// Save-side crash points reuse persist::AtomicFailure::{Write, Sync, Rename} (before replacement)
// and AtomicFailure::DirectorySync (after replacement).
// For every stop: rerun ⇒ the final file bytes equal those of an uninterrupted run, the backup equals
// the original bytes, worktree_porcelain() and branch_heads() are unchanged, checkout count is equal.
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| `BranchBinding::Follows` for Main and PrimaryDefault: a `git switch` drags the default row along | `BranchBinding::Transitions` plus the shared default-row rule | Phase 24 (unreleased, on `gsd/v3.0-pinned-default-rows`) | Saved v2 rows are in a shape v3 never writes, so the migration exists to fix them. |
| Legacy migrations save inside the loader at `SCHEMA_VERSION` | Same, but at an explicit 3, followed by the post-load default-row migration | This phase | One path for every pre-v3 file. |

**Deprecated/outdated:** the `assert_eq!(SCHEMA_VERSION, 3)` test assertion (persist.rs:1947) has to change.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | `moved` counts repositories whose PrimaryDefault was demoted and whose resulting default is Checkout or NotCreated, excluding Held, Unresolved and gather errors | Pattern 3 | The announcement number differs from what the user expects. Cheap to change. |
| A2 | Only repositories with a PrimaryDefault row are gathered | Pattern 3 | Repositories without one get no cache seeding until a tick. No correctness impact. |
| A3 | On a migration-save failure before replacement, persistence is blocked for the session, as with `LoadError::Persist` | Pattern 4 | Alternative: run unmigrated at schema 3 with a pending flag, which needs save paths to stamp 3. More complex. |
| A4 | Legacy v1, v2 and unversioned files save at schema 3, then flow into the migration with a backup of that schema 3 file | Pitfall 2 | If instead the original v1 or v2 bytes should be backed up, the name `.schema3.bak` misleads. These files are rare in practice. |
| A5 | The scanner treats the backup as a reference source, so worktrees it names are never pruned | Pitfall 3 | Treating it as Irrelevant would let prune delete worktrees a downgrade needs. |
| A6 | About 20-60 ms of Git per repository during migration | Pitfall 9 | A slow first v3 launch, once. |
| A7 | The v2.8.1 advice "repair or move the named state file" is wrong for a downgrade, and Phase 26 docs should correct it | v2.8.1 section | Documentation only. |

## Open Questions (RESOLVED)

RESOLVED: all four are settled in 25-CONTEXT.md under Research follow-ups.

1. **Held versus "stays as it was" (MIGR-03).**
   - What we know: under the Phase 24 rule a drifted default row whose default branch is held elsewhere is demoted. The checkout row, its session and its branch are kept. Only its role changes, and the default line shows the held reason.
   - What's unclear: whether MIGR-03's "stays as it was" means the checkout row is not deleted, which holds, or that its role is not touched, which would contradict the locked "by the Phase 24 rules".
   - Recommendation: follow Phase 24. The default row is not on the default branch, so its reason shows. Do not count it as moved. Confirm with the user at plan check.
2. **An existing, different backup (re-upgrade after a downgrade).**
   - What we know: the locked rule says never overwrite and never delete.
   - What's unclear: whether a newer schema 3 file should get a second backup, for example `<file>.schema3.<unix-ms>.bak`, which the scanner would also have to classify.
   - Recommendation: keep the existing backup, and when its bytes differ from the current schema 3 bytes, mention that in the announcement or log. Ask before adding a second name.
3. **Announcement when 0 rows moved.**
   - Recommendation: still announce, because the backup path matters for downgrade. For example: `upgraded state for baude 3; no default rows needed moving; backup at <path>`. Needs a wording confirmation.
4. **Where gather-error reasons are shown.**
   - Recommendation: keep Phase 24's per-repository memo, message and log, and append ", {k} left as they were" to the announcement when k > 0 so the TUI user is not left with a silent miss. Confirm, because this extends the locked announcement text.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust toolchain | build, tests | ✓ | rustc and cargo 1.100.1 | — |
| cargo-nextest | gate | ✓ | 0.9.152 locally; CI pins 0.9.150 | `mise use -g github:nextest-rs/nextest@cargo-nextest-0.9.150` to match CI |
| git | real-clone fixtures | ✓ | 2.54.0 (the Linux gate image ships an older Git) | — |
| Docker | `scripts/gate.sh --linux` | ✓ | 29.10.1 | — |
| v2.8.1 / v2.9.0 binaries | MIGR-04 live check | not needed here | — | Phase 26 runs them. This phase pins the loader shape in tests. |

No missing dependencies block execution.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `#[test]` under cargo-nextest 0.9.150 (CI pin), doctests under `cargo test --doc`, node:test for the PWA (unaffected) |
| Config file | `scripts/gate.sh`, `.github/workflows/ci.yml` |
| Quick run command | `cargo nextest run -p baude-core -E 'test(migration) \| test(persist::) \| test(worktree_scan::)'` |
| Full suite command | `scripts/gate.sh`, plus `scripts/gate.sh --linux` because the backup code is filesystem and platform code |

### Phase Requirements → Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| MIGR-01 | Schema 3 load returns `NeedsDefaultMigration`. Schema 4 returns `Current` and nothing is written | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::schema_v3)'` | ❌ Wave 0 |
| MIGR-01 | Core migration over fixtures (a) to (d) moves each drifted row by the Phase 24 rule, saves `schema_version: 4`, and leaves Git porcelain and refs unchanged with no worktree created | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::)'` | ❌ Wave 0 |
| MIGR-01 | TUI `restore()` on a v2-shaped `state-<ws>.json` migrates before Phase A, seeds the default, shows the one message, and reopens the active demoted row as Main on its feature branch | integration (App) | `cargo nextest run -p baude -E 'test(migration_)'` | ❌ Wave 0 |
| MIGR-01 | Daemon `restore_at` on a v2-shaped `daemon-state-<ws>.json` migrates, `GET /rows` `default` is right on the first request, one log line | integration (Manager and HTTP) | `cargo nextest run -p bauded -E 'test(migration_)'` | ❌ Wave 0 |
| MIGR-02 | Backup bytes equal the original. An existing backup is never overwritten. The backup temp is cleaned up | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::backup_)'` | ❌ Wave 0 |
| MIGR-02 | Every crash point (`MigrationStop::*`, `AtomicFailure::{Write,Sync,Rename,DirectorySync}`), then rerun, gives a final file byte-equal to the uninterrupted run, no duplicate rows, worktree count unchanged | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::crash_)'` | ❌ Wave 0 |
| MIGR-02 | Second launch after success makes no write, no backup write and no message | integration | same filter | ❌ Wave 0 |
| MIGR-02 | Legacy v1 and v2 files flow into the migration (schema 3 save, then backup, then 4) | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::schema_v)'` | ✅ update existing |
| MIGR-03 | Unresolved, held, missing-folder and healthy repositories together: unresolved and missing rows stay byte-equal, the held default carries its reason, the healthy one moves, the file is saved at 4 | integration, real clone | `cargo nextest run -p baude-core -E 'test(migration::tests::isolat)'` | ❌ Wave 0 |
| MIGR-03 | A migration-save failure before replacement leaves the file at schema 3 and the backup present, blocks persistence with a message naming the file, and the next run migrates | integration (App, Manager) | `cargo nextest run -p baude -E 'test(migration_save_fails)'` | ❌ Wave 0 |
| MIGR-04 | A file of schema N>3 under a loader whose supported version is 3 gives `UnsupportedVersion` whose Display names the path and the version, with file bytes unchanged and no temp or backup created. Exercise it through the existing dispatch with version 99 and pin the migrated file's raw `schema_version == 4` | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::atomic_load_errors_are_not_first_run) \| test(migration::tests::saved_at_schema_4)'` | ✅ extend |
| Scanner | `<file>.schema3.bak` is a reference source, not Ambiguous. A schema 3 file of an unopened workspace is readable. The inventory stays complete | unit | `cargo nextest run -p baude-core -E 'test(worktree_scan::)'` | ❌ Wave 0 |
| Shape pin | A fixed state at schema 3 serializes to the committed golden JSON | unit | `cargo nextest run -p baude-core -E 'test(persist::tests::schema3_golden)'` | ❌ Wave 0, written before the bump |

### Sampling Rate
- **Per task commit:** the quick-run filter for the touched crate.
- **Per wave merge:** `scripts/gate.sh`.
- **Phase gate:** `scripts/gate.sh` and `scripts/gate.sh --linux` both green before `/gsd-verify-work`. Exit codes are captured unpiped.

### Wave 0 Gaps
- [ ] `baude-core/src/testing.rs`: a `v2_drifted_state(...)` helper that applies the v2.9.0 `reobserve_branch` rule and writes schema 3 bytes, plus a "held by another workspace" helper reusing `idempotence_scenario`'s `held-other` shape.
- [ ] `baude-core/tests` or an in-module golden JSON for the schema 3 shape pin. Commit it before `SCHEMA_VERSION` changes.
- [ ] A test-support `MigrationStop` hook in the new migration module.
- [ ] Optional realism: one child-process SIGKILL test between backup and save, following the repo's "real-Git dogfood runs in an exact child test process" precedent.

## Security Domain

### Applicable ASVS Categories (Level 1)

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | no | Files sit in the user's own config directory |
| V5 Input Validation | yes | The schema 3 file goes through the existing strict serde parse (`deny_unknown_fields`), `validate()` and `validate_lifecycle_views()` before migration |
| V6 Cryptography | no | — |
| V8 Data Protection | yes, low | The backup holds the same data as the state file (paths, session names, resume ids). Create it with the same default mode as the state file's temp. No new exposure. |
| V12 Files and Resources | yes | Fixed backup name. `hard_link` never writes through an existing path or symlink. Temp created with `create_new`. |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A pre-planted `.schema3.bak` symlink redirects the backup write | Tampering | `hard_link` fails with `AlreadyExists` and the code keeps the existing path. Nothing is written through it. |
| A torn backup after a crash is kept forever | Tampering / DoS of downgrade | temp, then `sync_all`, then `hard_link`, then dir fsync |
| The migration moves a branch or HEAD | Tampering | Reuse Phase 24's rule. Its `invariant_no_transition_moves_any_branch_or_head` covers this. Migration tests assert porcelain and `for-each-ref` equality. |
| Facts from a main folder that now belongs to another repository | Spoofing | `gather_default_facts` `IdentityChanged` refusal (T-24-47) |
| The scanner prunes a worktree that only the backup still names | Tampering | Classify the backup as a reference source (Pitfall 3) |
| Git stderr leaking into the announcement or log | Information disclosure | Use the public messages and `GatherDefaultError` Display only (T-24-12 and T-24-22 conventions) |
| An old binary misreads new state | Tampering | Schema 4. v2.8.1 and v2.9.0 refuse it before writing |

## Sources

### Primary (HIGH confidence)
- `baude-core/src/persist.rs` (loader, lock, atomic save, legacy migrations), `default_row.rs` (rule, apply, reverify, describe), `repository.rs:678-681`, `worktree_scan.rs:330-538`, `workspace.rs:87-95`, `removal.rs:1271-1281`. All read this session.
- `baude/src/app.rs` (restore, Phase A, default-row tick, apply and publish), `baude/src/main.rs:28-70, 600-830`, `bauded/src/manager.rs` (restore, save, poll, transition_default_locked, commit), `bauded/src/main.rs:60-76, 255-320`. All read this session.
- `git show v2.8.1:` and `v2.9.0:` of persist.rs, lifecycle.rs, app.rs and manager.rs, plus empty `git diff --stat` of persist.rs and repository.rs from both tags to HEAD.
- `.planning/phases/24-pinned-default-rows/24-CONTEXT.md`, `24-VERIFICATION.md`, `24-SECURITY.md`; `REQUIREMENTS.md`, `ROADMAP.md`, `STATE.md`, `25-CONTEXT.md`.

### Secondary (MEDIUM confidence)
- doc.rust-lang.org/std/fs/fn.hard_link.html (std 1.100.1): error when the link path exists, and the platform notes.

### Tertiary (LOW confidence)
- None.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH. No new dependencies, and std behavior is cited.
- Architecture: HIGH for ordering and gaps, which come from code read this session. MEDIUM for the exact API names, which are recommendations.
- Pitfalls: HIGH. Each is traced to a specific line read this session.

**Research date:** 2026-12-03
**Valid until:** 2027-01-02, or until Phase 24 code on this branch changes
