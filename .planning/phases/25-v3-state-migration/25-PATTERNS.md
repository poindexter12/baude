# Phase 25: v3 State Migration - Pattern Map

**Mapped:** 2026-12-03
**Files analyzed:** 8
**Analogs found:** 8 / 8

## File Classification

| New/Modified File | Role | Data Flow | Closest Analog | Match Quality |
|-------------------|------|-----------|----------------|---------------|
| `baude-core/src/persist.rs` (SCHEMA_VERSION=4, `LoadOutcome::NeedsDefaultMigration`, `write_schema3_backup`, legacy arms save at 3, `load_named_at` accepts 3 and 4) | storage | file-I/O | itself: `atomic_save_current` (625-707), v1/v2 dispatch (388-421) | exact |
| `baude-core/src/migration.rs` (NEW: `migrate_default_rows`, `MigrationReport`, `MigrationError`, `MigrationStop`) | core service | transform + batch | `baude-core/src/removal.rs::persist_stage` (1271-1290) for save closure; `baude/src/app.rs::commit_default_transition` (10326+) for per-repo snapshot/restore | role-match |
| `baude-core/src/lib.rs` | config | — | existing `pub mod` list (lines 8-29) | exact |
| `baude-core/src/worktree_scan.rs` (`ConfigEntry::Backup`, schema 3 readable) | utility | file-I/O | itself: `classify_config_entry` (505-538) | exact |
| `baude-core/src/testing.rs` (`v2_drifted_state` helper) | test support | file-I/O | `default_row_clone` / `default_row_pushed` (527-555) | exact |
| `baude/src/app.rs::restore` | caller (TUI) | request-response | itself 1990-2035 (`LoadOutcome` match + `persistence_blocked`) | exact |
| `bauded/src/manager.rs::restore/restore_at/restore_loaded` | caller (daemon) | request-response | itself 1494-1545 | exact |
| `bauded/src/api.rs` test match (~10672) | test | — | existing `LoadOutcome` match there | exact |

## Pattern Assignments

### `baude-core/src/persist.rs` (storage, file-I/O)

**Version dispatch to extend** (lines 388-421). The legacy arm saves through `save_current_at(root, &primary_file, &migrated)` with `StateFile::new`, which will stamp 4 after the bump. Change to an explicit `StateFile { schema_version: 3, state }` and fall into the version-3 path:
```rust
if version == 1 || version == 2 {
    let migrated = if version == 1 { ...SchemaV1StateFile...migrate() } else { ...SchemaV2StateFile...migrate() }
        .map_err(|cause| LoadError::InvalidState { path: source_path.clone(), cause })?;
    save_current_at(root, &primary_file, &migrated).map_err(|error| {
        LoadError::Persist { path: primary_path, cause: error.to_string() }
    })?;
    return Ok(LoadOutcome::Legacy(migrated));
}
if version != u64::from(SCHEMA_VERSION) {
    return Err(LoadError::UnsupportedVersion { path: source_path, version });
}
```
New arm: `version == 3` validates like `Current` then returns `NeedsDefaultMigration(Schema3Source { file, bytes, source_path, primary_file })`; `version == 4` returns `Current`. Same edit at the unversioned legacy arm (444-458) and the non-locking `load_named_at` (1186-1187: accept 3 and 4).

**`load_current_at` match must gain the new variant** (343-349):
```rust
match load_named_at(root, file)? {
    LoadOutcome::Current(state) => Ok(state),
    LoadOutcome::Missing => anyhow::bail!(...),
    LoadOutcome::Legacy(_) => unreachable!("named current loader never migrates legacy state"),
}
```
No wildcard arm (repo convention).

**Backup writer: copy temp/fsync conventions from `atomic_save_current`** (625-695):
```rust
let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
root.join(format!(".{file}.tmp-{}-{sequence}", std::process::id()))
...
match OpenOptions::new().write(true).create_new(true).open(&candidate) {
    Ok(output) => break (candidate, output),
    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
    Err(error) => return Err(SaveError::not_committed(error)),
}
...
file.write_all(&bytes)?; file.flush()?; file.sync_all()?;
std::fs::rename(&temporary, &destination)?;   // backup: std::fs::hard_link instead
#[cfg(unix)]
{ std::fs::File::open(parent)?.sync_all()?; }
```
Backup temp name: `.{name}.schema3.bak.tmp-{pid}-{seq}`; publish with `hard_link`, treat `AlreadyExists` as "kept", always remove temp. Failure-injection style: mirror `AtomicFailure` (`if failure == Some(AtomicFailure::Write) { anyhow::bail!("injected write failure"); }`).

**Tests to update:** `schema_v2_migrates_strictly_to_v3` (1982; asserts `LoadOutcome::Legacy` and `schema_version == 3`), the v1 test asserting `SCHEMA_VERSION == 3` (~1947), extend `atomic_load_errors_are_not_first_run` (1645). Test setup pattern:
```rust
let root = isolated_root("schema-v2-to-v3");
let workspace = test_workspace("claude");
let file = workspace.state_file("state");
std::fs::write(root.join(&file), serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();
let outcome = load_for_workspace_strict_at(&root, "state", &workspace, |_| panic!(...)).unwrap();
```
Assert raw on-disk `serde_json::Value["schema_version"]` (Pitfall 8).

---

### `baude-core/src/migration.rs` (NEW, core transform)

**Save-closure analog:** `baude-core/src/removal.rs` 1271-1290:
```rust
fn persist_stage(
    state: &mut RepositoryState,
    candidate: RepositoryState,
    ...
    save: impl FnOnce(&crate::persist::StateFile) -> Result<(), crate::persist::SaveError>,
) -> Result<(PersistenceOutcome, Vec<RowKey>), RemovalError> {
    let file = crate::persist::StateFile {
        schema_version: crate::persist::SCHEMA_VERSION,
        state: candidate,
    };
    let persistence = match save(&file) {
        Ok(()) => PersistenceOutcome::Saved,
        Err(error) if error.replacement_committed() => PersistenceOutcome::SavedDegraded {
            detail: error.to_string(),
        },
        Err(error) => return Err(RemovalError::Persist { error }),
    };
    *state = file.state;
```
Copy exactly: before-replacement error -> `Err`, `replacement_committed()` -> `Ok` with `degraded`.

**Per-repository isolation analog:** `baude/src/app.rs::commit_default_transition` (10326-10345): snapshot `baseline`, apply, on error restore `self.repository_state = baseline` and record refusal. In the core, do this on a cloned `RepositoryState`.

**Phase 24 rule calls** (`baude-core/src/default_row.rs`):
- `head_fingerprint(common_dir: &Path) -> HeadFingerprint` (1129) — call BEFORE gather.
- `gather_default_facts(main_worktree: &Path, common_dir: &Path) -> Result<DefaultFacts, GatherDefaultError>` (268)
- `apply_default_transition(state: &mut RepositoryState, repository: RepositoryKey, facts: &DefaultFacts) -> Result<DefaultOutcome, DefaultTransitionError>` (834) — leaves state unchanged on refusal.
- `reverify_transitioned_rows(state: &RepositoryState, repository, outcome) -> Vec<(CheckoutKey, Result<(), ReconciliationUnavailable>)>` (967)
- `record_reverified_rows(state: &mut RepositoryState, results) -> Result<usize, DefaultTransitionError>` (1017)

**Crash/idempotence test analog:** `default_row.rs::parity_transition_is_idempotent_and_interruption_safe` (3764).

Announcement wording follows `DefaultNotice::message` pluralization (default_row.rs ~385): `1 default row` / `3 default rows`, never `row(s)`, no parentheses.

---

### `baude-core/src/lib.rs` (config)
Add `pub mod migration;` in alphabetical order between `pub mod meta;` (line 18) and `pub mod permission;` (19).

---

### `baude-core/src/worktree_scan.rs` (utility, file-I/O)

**Analog:** `classify_config_entry` (505-538):
```rust
let hidden = name.starts_with('.');
if hidden && name.ends_with(".lock") { return ConfigEntry::Irrelevant; }
let stem = name.strip_prefix('.').unwrap_or(name);
let Some(base) = STATE_BASES.iter().find(|base| stem.starts_with(**base)) else {
    return ConfigEntry::Irrelevant;
};
if hidden { return ConfigEntry::Ambiguous; }
let rest = &stem[base.len()..];
if rest == ".json" { return ConfigEntry::State { workspace: crate::workspace::DEFAULT.to_string() }; }
match rest.strip_prefix('-').and_then(|rest| rest.strip_suffix(".json")) {
    Some(segment) if valid_workspace_segment(segment) => ConfigEntry::State { workspace: segment.to_string() },
    _ => ConfigEntry::Ambiguous,
}
```
Strip `.schema3.bak` first and recurse to produce `ConfigEntry::Backup { workspace, file }`; hidden `.…schema3.bak.tmp-*` stays `Ambiguous` via the existing `hidden` branch. Reference collection site: the `LoadOutcome` match at ~446-448 must handle `NeedsDefaultMigration` as a reference source.

---

### `baude-core/src/testing.rs` (test support)

**Analog** (527-555):
```rust
pub fn default_row_clone(root: &Path) -> DefaultRowRepo {
    let upstream = root.join("upstream");
    committed_repo(&upstream, &UPSTREAM_SPEC);
    let clone = root.join("clone");
    git_in(root, &["clone", "-q", upstream.to_str()..., clone.to_str()...]);
    default_row_repo(root, upstream, &clone)
}
```
New `v2_drifted_state` applies the v2.9.0 `reobserve_branch` rule (RESEARCH Code Examples) and writes `StateFile { schema_version: 3, .. }` via `serde_json::to_vec_pretty`. Use `git_in` for `git switch -q -c claude/deps-sweep-in-range`.

---

### `baude/src/app.rs::restore` (TUI caller)

**Analog:** itself 1990-2035. Insert handling between the match and `// Restore Phase A begins`:
```rust
self.repository_state = match loaded {
    Ok(LoadOutcome::Missing) => RepositoryState::default(),
    Ok(LoadOutcome::Legacy(state) | LoadOutcome::Current(state)) => state.state,
    Err(error) => {
        let reason = match &error { ... _ => format!("persistence is blocked: {error}; repair or move the named \
                     state file, then restart") };
        self.persistence_blocked = true;
        self.persistence_block_reason = Some(reason.clone());
        self.set_message(reason);
        return;
    }
};
```
Migration-save failure before replacement reuses this exact `persistence_blocked` + reason + `set_message` + `return` block. Save closure uses `save_durable_status`. Stash announcement and `set_message` it at the end of `finish_restore_phase_a` success path (set_message replaces, ~5720). Seed `self.default_rows` with `DefaultCacheEntry { fingerprint, row, checked_at_ms }` as `refuse_default` / commit path do.

---

### `bauded/src/manager.rs::restore/restore_at/restore_loaded` (daemon caller)

**Analog:** itself 1494-1545:
```rust
let loaded = persist::load_for_workspace(STATE_BASE, baude_core::workspace::active(), reconcile_legacy_session);
let restored = self.restore_loaded(loaded);
self.save();
...
fn restore_loaded(&mut self, loaded: ...) -> usize {
    self.repository_state = match loaded {
        Ok(LoadOutcome::Missing) => RepositoryState::default(),
        Ok(LoadOutcome::Legacy(state) | LoadOutcome::Current(state)) => state.state,
        Err(error) => {
            self.persistence_blocked = true;
            self.persistence_error = Some(error.to_string());
            eprintln!("daemon persistence blocked: {error}; repair or move the named state file, then restart");
            return 0;
        }
    };
    if let Err(error) = self.reconcile_teardown_recoveries() { ... }
```
Migrate inside `restore_loaded` before `reconcile_teardown_recoveries` (covers both `restore` and test `restore_at`). Save closure: `save_checked`. Log: one `eprintln!` plus push to `default_row_log_for_test` under `cfg(test)` (~991, 5533-5541), plus one line per repository left with its reason.

## Shared Patterns

### Exhaustive `LoadOutcome` matches
**Sites:** `baude/src/app.rs:2010-2012`, `bauded/src/manager.rs:1531-1533`, `baude-core/src/worktree_scan.rs:446-448`, `baude-core/src/persist.rs:343-349`, `bauded/src/api.rs:~10672`. No wildcard arms; the new variant must break compilation at each.

### Atomic write and failure injection
**Source:** `persist.rs::atomic_save_current` 625-707 (`AtomicFailure::{Write,Sync,Rename,DirectorySync}`, `SaveError::not_committed`, `replacement_committed`). Apply to the backup writer and crash-point tests.

### Persistence-blocked reporting
**Source:** TUI `app.rs` 2013-2031, daemon `manager.rs` 1534-1541. Apply to migration failures (backup failure or pre-replacement save failure).

### Public error text only
Use `GatherDefaultError` Display and public reason strings, never Git stderr (T-24-12/T-24-22). No nested parentheses in user-facing text.

## No Analog Found

None. `hard_link` no-replace publish is new to the codebase; follow RESEARCH Pattern 2 inside the `atomic_save_current` conventions.

## Metadata

**Analog search scope:** baude-core/src (persist, default_row, removal, worktree_scan, testing, lib), baude/src/app.rs, bauded/src/manager.rs
**Files scanned:** 8
**Pattern extraction date:** 2026-12-03
