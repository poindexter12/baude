# Phase 26: Validation and v3.0.0 Release - Pattern Map

**Mapped:** 2026-12-07
**Files analyzed:** 16
**Analogs found:** 16 / 16. Every file is an edit to tracked source or copies a scratch draft.

Locked by the orchestrator:
- IN-01 PWA parity uses Option B. `GET /rows` gets a `demoted` note state, the PWA label is a constant chosen by `state`, and `sw.js` moves to `baude-v13` with its pin test in `bauded/src/web.rs`.
- The notice head uses semicolons, for example `moved 1 default row; demoted 1; left 1 as it was`.
- The scripts for criteria 2 and 5 live in `.planning/phases/26-validation-and-v3-0-0-release/scripts/`.

## File Classification

| New/Modified File | Role | Data Flow | Closest Analog | Match Quality |
|---|---|---|---|---|
| `baude-core/src/migration.rs`: enum, `demoted()`, `message()`, `classify` | model + transform | transform | itself, the `Left` variant and `left()` at lines 54-91 | exact |
| `baude-core/src/migration.rs` tests: new removed-demoted and init-shape shapes, reworded assertions | test | batch, file I/O | `shape_default_held_by_another_workspace_is_demoted_and_left` at :1494 and `tracer_followed_main_checkout_moves_and_saves_at_schema_4` at :825 | exact |
| `baude/src/app.rs` `migration_left` field and `seed_migrated_defaults` | store | event-driven | itself at :1225-1229 and :10535-10556 | exact |
| `baude/src/ui.rs` `i` modal migration lines | component | request-response | itself at :2262-2270 | exact |
| `baude/src/app.rs` tests: init-shape P1-P3, R4 master add, disk read-back | test | file I/O | `online_add_falls_back_to_main_when_the_remote_is_unreachable` at :15647, `saved_state_at` at :16398, `default_row_tick_moves_the_default_when_the_main_checkout_switches` at :24314 | exact |
| `bauded/src/manager.rs` `seed_migrated_defaults`, `migration_note_view`, `MigrationNoteView` doc | service | request-response | itself at :6052-6081 and :1097-1121 | exact |
| `bauded/src/api.rs` tests: `migration_shapes_*` rewording, held note flip, one pushed-repo transition | test | request-response | `migration_shapes_left_repositories_are_named_and_the_healthy_one_works` at :10750-10920 | exact |
| `bauded/web/removal-controller.js` `migrationLine` | component | transform | itself at :608-614 | exact |
| `bauded/web/tests/removal-controller.test.js` demoted case | test | transform | `migration_left_repository_shows_its_reason_line` at :2147 | exact |
| `bauded/web/sw.js` cache name | config | n/a | itself, line 4 | exact |
| `bauded/src/web.rs` `service_worker_shell_matches_served_assets` pin | test | request-response | itself at :198-216 | exact |
| `README.md` Upgrading to 3.0 section, line 25 fix | docs | n/a | `## Default branch` at :358, `## Install` at :42 | role-match |
| `.planning/phases/26-.../scripts/drive_tui.py` | utility | streaming, pty | scratch `c5/scripts/drive_tui.py` | exact, copy |
| `.planning/phases/26-.../scripts/screen.py` | utility | transform | scratch `c5/scripts/screen.py` | exact, copy |
| `.planning/phases/26-.../scripts/check-live-migration.py` plus `26-AUDIT-BASELINE` | utility | file I/O, read-only | scratch `c5/scripts/audit_defaults.py` | role-match |
| PR body and squash message, no repo file | release text | n/a | RESEARCH Pattern 3 draft; `scripts/check-commit-message.sh` | exact |

Scratch drafts are at `/private/tmp/claude-503/-Users-joese-Code-github-com-poindexter12-baude/c627b286-f55c-47ca-9a70-76a8fb72a32f/scratchpad/c5/scripts/`. They are not tracked, so copy them into the phase `scripts/` dir and cite the copied paths from then on. No phase dir has a `scripts/` folder yet, so this is the first.

## Pattern Assignments

### `baude-core/src/migration.rs` (model + transform)

**The enum to extend** (lines 54-73):
```rust
pub enum RepositoryMigration {
    Moved(DefaultRow),
    Unchanged(DefaultRow),
    /// The repository was left as it was.
    Left { row: Option<DefaultRow>, reason: String },
}
impl RepositoryMigration {
    pub fn row(&self) -> Option<&DefaultRow> {
        match self {
            Self::Moved(row) | Self::Unchanged(row) => Some(row),
            Self::Left { row, .. } => row.as_ref(),
        }
    }
}
```
Add `Demoted { row: DefaultRow, reason: String }`. `row()` returns `Some(row)` for it.

**Count accessor to copy for `demoted()`** (lines 85-91):
```rust
pub fn left(&self) -> usize {
    self.repositories.iter()
        .filter(|repository| matches!(repository.outcome, RepositoryMigration::Left { .. }))
        .count()
}
```

**`message()` today** (lines 117-144). It builds `head` with a `match (moved, left)`, then `"{head}; backup at {}"`, then one `; left {name}: {reason}` clause per `Left` in report order. Replace the head with semicolon-joined parts and leave out any part whose count is zero:
- moved only: `moved {n} default row{s} to their default branch`, unchanged so the moved-only tests stay green;
- otherwise `moved {n} default row{s}`, then `demoted {d}`, then `left {k} as it was|as they were`;
- nothing moved: `state upgraded to schema 4; no default rows moved`, then `; demoted {d}` and `; left {k} ...`;
- after the backup, one clause per repository: `; demoted {name}: {reason}` or `; left {name}: {reason}`, in a single loop so report order holds.

Update the doc comment at :93-116 as well. Keep its no-parentheses and public-Display-only rules.

**`classify`** (lines 358-379). Change only the held and removed arm:
```rust
DefaultRow::Held { .. } | DefaultRow::Removed if demoted => RepositoryMigration::Left {
    reason: left_reason(&row),
    row: Some(row),
},
```
This becomes `RepositoryMigration::Demoted { reason: left_reason(&row), row }`. `Unresolved` stays `Left`. `left_reason` at :384-396 is reused unchanged. The doc above `classify` lists the buckets, so update it too.

**Test pattern for the new shapes**, from `shape_default_held_by_another_workspace_is_demoted_and_left` (:1494-1556):
```rust
let f = Fixture::new("migration-shape-f");
let repo = testing::default_row_clone(&f.subdir("repo"));
let mut state = RepositoryState::default();
let (repository, key) = admit(&mut state, &repo);
testing::git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
testing::drift_like_v2(&mut state);
let porcelain = testing::worktree_porcelain(&repo.clone);
let heads = testing::branch_heads(&repo.clone);
let migrated = migrate_v2(&f, "config", &state);
// match outcome_of(&migrated.report, repository) ...
```
- This test's match at :1520 changes from `Left { row, .. } => row.as_ref()` to `Demoted { row, .. } => Some(row)`. Its message assertions at :1533-1545 change to `"; demoted clone: ..."` and to `starts_with("state upgraded to schema 4; no default rows moved; demoted 1")`.
- New `shape_removed_default_that_followed_is_demoted`: the same skeleton. Get to `DefaultRow::Removed` the same way `default_row.rs` `holder_removed_primary_with_nothing_on_default_is_removed` (:2878) does.
- New init shape: use `testing::default_row_pushed` (testing.rs:547) in place of `default_row_clone`, and switch the way the tracer does at :829-833. Assert on the file as the tracer does at :840-870: `write_schema3_state`, `load_for_workspace_strict_at` -> `NeedsDefaultMigration`, `migrate_default_rows`, `raw_schema_version(&path) == 4`, backup bytes `== original` through `persist::backup_path_for`, and unchanged porcelain and heads.

Other wording tests to update: :1158-1166 stays `left`, because it is a missing folder; also :1479-1481, :1697, :1765-1771 and :1909-1940. Write the expected strings first.

---

### `baude/src/app.rs` store plus `baude/src/ui.rs` modal

**The field** (app.rs:1225-1229) is `migration_left: HashMap<RepositoryKey, String>`. Change the value to `(kind, String)` with a small enum or `&'static str` label. Rename the field only if the planner wants to, and keep it cleared by the next published default.

**The seeder** (app.rs:10535-10556):
```rust
if let baude_core::migration::RepositoryMigration::Left { reason, .. } = &migrated.outcome {
    self.migration_left.insert(migrated.repository, reason.clone());
}
```
Match `Left` and `Demoted` both, and store the kind. `migration_left_reason` becomes, or gains, an accessor that returns the kind.

**The modal** (ui.rs:2262-2270):
```rust
if let Some(reason) = app.migration_left_reason(repository.key) {
    lines.push(row("migration", "left as it was".to_string()));
    for (index, text) in wrap_text(reason, 56, 6).into_iter().enumerate() {
        lines.push(row(if index == 0 { "why" } else { "" }, text));
    }
}
```
The label is chosen by kind: `"demoted"` or `"left as it was"`.

**Tests to reword:**
- app.rs:25082-25130 expects `" moved 1 default row, left 2 as they were; backup at "`, which becomes `moved 1 default row; demoted 1; left 1 as it was` with the `; demoted held:` clause.
- :25214-25217 `info_rows(&held, "migration") == vec!["left as it was"]` becomes `vec!["demoted"]`.

**E2E gap tests**, after `online_add_falls_back_to_main_when_the_remote_is_unreachable` (:15647-15674):
```rust
let fixture = admission_repo("online-unreachable");
let repo = fixture.path().to_path_buf();
make_origin_unreachable(&fixture, &repo);
let (mut app, _state_root) = online_add_app(&fixture);
app.open_repo_session_via(repo.clone(), LocalAdmissionRoute::Open);
drain_default_resolutions(&mut app);
let primary = primary_default_branch(&app);
kill_all_and_reap(&mut app);
assert_eq!(recorded_origin_head(&repo).as_deref(), Some("refs/remotes/origin/main"));
```
- For disk read-back, keep `state_root` in place of `_state_root` and assert on `saved_state_at(&state_root)` (:16398), which calls `persist::load_current_at`.
- For R4 master, build the repo with `CommittedRepo { branch: Some("master"), .. }`, then expect `refs/remotes/origin/master` and a saved default on `refs/heads/master`.
- Pinning P1-P3 on the init shape: copy `default_row_tick_moves_the_default_when_the_main_checkout_switches` (:24314) and the clone tests, swapping `admission_repo_cloned` for `admission_repo` (:11513).

---

### `bauded/src/manager.rs` (service, request-response)

**The seeder** (:6052-6068) today records only `Left { row: None, reason }`. Also insert `Demoted { reason, .. }` with its kind. The map value becomes `(&'static str, String)`, or a kind enum.

**The note view** (:6072-6080):
```rust
self.migration_left.get(&repository).map(|reason| MigrationNoteView {
    state: "left",
    reason: reason.clone(),
})
```
`state` becomes `"left"` or `"demoted"`, taken from the stored kind.

**Docs to update:**
- The field doc at :995-1002, which says held repositories are not recorded. Under Option B a demoted one is.
- The `migration` field doc at :1100-1104.
- `MigrationNoteView`, whose `state` says "always `left`", at :1107-1117.

`migration_log_line` at :914-916 already uses `report.message()`, so it does not change.

**`bauded/src/api.rs` tests:**
- Reword the strings at :10900-10912, the same as in the TUI.
- At :10866, `held_entry.get("migration").is_none()` flips. Assert `state == "demoted"` and the reason.
- Add one default-row transition on a `pushed_repo` repo. `pushed_repo` is already used at :10261. Copy `default_row_rows_follow_a_main_checkout_switch` (:11463).

---

### `bauded/web/removal-controller.js` plus its test

**Analog** (:608-614):
```js
function migrationLine(removal, repository) {
  const note = repository.migration;
  if (!isRecord(note) || !nonEmptyString(note.reason)) return "";
  const esc = removal.escapeHtml;
  return `<div class="rowwrap pendingdefault migrationleft"><div class="rowline">`
    + `<div class="line1"><span class="role">migration</span>left as it was</div>`
    + `<div class="line2">${esc(note.reason)}</div></div></div>`;
}
```
Pick the label with `note.state === "demoted" ? "demoted" : "left as it was"`. Both labels are constants. Never interpolate `note.state` into the HTML; that is the V5 rule in RESEARCH. Keep the class `migrationleft` so no CSS changes. Update the comment above, which says "only such a repository".

**Test:** copy `migration_left_repository_shows_its_reason_line` (removal-controller.test.js:2147-2185) into a demoted case with `migration: { state: "demoted", reason }`, and assert `'<span class="role">migration</span>demoted'` and the reason. Also add one test with a hostile `state` value that must render a constant label. Run it with `bash scripts/check-web-suites.sh`.

### `bauded/web/sw.js` plus `bauded/src/web.rs` pin

- sw.js:4 `const CACHE = "baude-v12";` becomes `"baude-v13"`.
- web.rs:211-219: `worker.contains("\"baude-v12\"")` becomes `v13`, and the negative assertion `!worker.contains("baude-v10")` becomes `baude-v12`. Update the comment about why the cache moved.
- Filter: `cargo nextest run -p bauded -E 'test(service_worker_shell_matches_served_assets)'`.

---

### `README.md` (docs)

- Line 25: "Canonical paths deduplicate aliases, and schema-v3 state retains standalone sessions across restarts." Make it "the state file" or "schema 4 state".
- Section headings are `## ` at :42 Install, :68 Usage, :358 Default branch. Put `## Upgrading to 3.0` between Install and Usage, and link to `#default-row` and `#where-the-answer-comes-from`. The `git remote set-head <remote> -a` wording is already at :428; reuse it as written.
- Content follows RESEARCH Pattern 6, items 1-6. The example notice uses the new IN-01 semicolon wording. Keep parentheses out of anything that could reach release notes.

---

### `.planning/phases/26-.../scripts/` (utilities)

- **`drive_tui.py`, `screen.py`:** copy the scratch files as they are. The header convention to keep is the docstring with usage `python3 -I <script> ...` and the statement that the caller builds the env. Add expected strings per tag in a sibling README or a VALIDATION section. v2.9.0's `n` step expects `State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.`
- **`check-live-migration.py`:** grow it from `audit_defaults.py`, keeping these read-only patterns:
```python
def git_read(repo, *args):
    env = {"PATH": "/usr/bin:/bin", "GIT_OPTIONAL_LOCKS": "0", "GIT_TERMINAL_PROMPT": "0",
           "HOME": os.environ.get("HOME", "/")}
    out = subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, env=env, timeout=10)
    return out.stdout.strip() if out.returncode == 0 else None
```
  `path_of()` decodes byte-array paths. The default comes from `symbolic-ref refs/remotes/origin/HEAD`, then `origin/main`, then `origin/master`. Add `before` and `after` modes. `before` records sha256 of every state file, worktree porcelain and `for-each-ref refs/heads`. `after` checks `schema_version == 4`, that `.schema3.bak` equals the pre-run sha, that no `.schema4.tmp-*` or `.schema3.bak.tmp-*` files remain, the PASS rule (a) or (b) per audited key, and that Git is unchanged. Never print env or `config.json`.
- The daemon drill is the bash block in RESEARCH Code Examples "Daemon check". It runs under `env -i` on a non-default `--bind` port, never 8642 or 8643.

### Release text

- The squash and override draft is verbatim in RESEARCH Pattern 3. Check it with `scripts/check-commit-message.sh <file>` and check the title through `-`.
- The `BREAKING CHANGE:` footer is a single paragraph, and the trailing `fix:` piece comes after a blank line.
- The commit for this file is `docs(26): pattern map`.

## Shared Patterns

### No parentheses in user-facing migration text
**Source:** migration.rs:111-116 doc. **Apply to:** `message()`, `left_reason`, README example notice, PR body. Nested parentheses make release-please skip the commit.

### One text source
**Source:** `MigrationReport::message()`. **Apply to:** TUI status, daemon log through `migration_log_line`, and tests. Only the per-repository label, `demoted` or `left as it was`, is drawn separately: by the TUI modal, the `/rows` `state` and the PWA constant.

### Fixture realism and assertions
**Source:** `baude_core::testing` (`default_row_clone` :527, `default_row_pushed` :547, `worktree_porcelain` :577, `branch_heads` :583, `followed_by_v2` :598, `write_schema3_state` :650, `raw_schema_version` :666). **Apply to:** all new tests. Assert on Git metadata and on the state file on disk, never by grepping source. Capture porcelain and heads before the run and assert they are equal after.

### Gate discipline
`scripts/gate.sh` then `scripts/gate.sh --linux` on the final commit. Capture exit codes directly and never pipe them. If the Linux gate hits E0463, retry with `GATE_LINUX_TARGET_DIR=/tmp/linux-gate-target`.

## No Analog Found

None. The criterion 2 check script has only a partial analog, the scratch audit script; its before and after hashing logic is new.

## Metadata

**Analog search scope:** baude-core/src, baude/src, bauded/src, bauded/web, README.md, the scratch c5/scripts and the 25 phase dir.
**Files scanned:** 14
**Pattern extraction date:** 2026-12-07
