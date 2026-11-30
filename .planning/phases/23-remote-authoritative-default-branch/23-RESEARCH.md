# Phase 23: Remote-Authoritative Default Branch - Research

**Researched:** 2026-11-30
**Domain:** Git remote HEAD resolution, bounded non-interactive child processes (Rust std + libc, Unix), TUI/daemon action plumbing
**Confidence:** HIGH (git behavior probed locally on git 2.54.0 and in the Linux gate image on git 2.39.5; code read this session)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### When baude contacts the remote
- baude asks the remote only when a repository is added, and when the user explicitly refreshes that repository's row. Startup and ordinary re-admission (opening a row, launching inside the folder) never contact the remote, so the first frame stays offline. DEFR-05 "refreshed" means this explicit refresh.
- The refresh is user-facing and the owner wants minimal key bindings (no new prefix keys): prefer folding it into an existing row action or a single plain key in control mode, and name the binding in the plan for review.

#### SSH remotes and agent prompts
- Allow it: asking an SSH remote may show the 1Password SSH agent approval dialog, which BatchMode and GIT_TERMINAL_PROMPT=0 cannot suppress. If the user does not approve within the time limit, resolution falls back to `<remote>/main` then `<remote>/master` as for an unreachable remote. baude never prompts on the terminal itself.

#### Remote names a branch not fetched locally
- Refuse with a fetch hint: when the remote's HEAD names a branch with no local `refs/remotes/<remote>/<branch>`, adding the repository fails with a message naming `git fetch <remote>`. baude does not guess and does not fetch. This keeps the v2.0 rule that opening never fetches.

#### Decided autonomously
- [Remote query] Q: "Which remote is asked?" → Selected: "Keep today's order: the main branch's upstream remote, then origin" — unchanged existing logic in one function
- [Remote query] Q: "How is the time bound enforced?" → Selected: "Standard library only: spawn git ls-remote, poll try_wait, kill after a fixed bound of about 8 seconds, with GIT_TERMINAL_PROMPT=0 and stdin null; no new dependency" — one private helper and a constant
- [Remote query] Q: "What happens to an answer?" → Selected: "Record it as refs/remotes/<remote>/HEAD with git symbolic-ref only after the target commit verifies, reusing record_remote_head" — reuses the existing write path
- [Fallback] Q: "Is a main or master fallback recorded?" → Selected: "Yes, per DEFR-03; a later explicit refresh corrects it" — same write path, refresh repairs it
- [Stale HEAD] Q: "Remote unreachable while checking a recorded HEAD?" → Selected: "Keep the recorded HEAD and never downgrade it to a guess" — read-only branch of the logic
- [Tests] Q: "Fixture shape" → Selected: "Pushed-shape fixtures (git init plus push -u to a local bare origin.git, no origin/HEAD) resolve through real ls-remote against the bare repo, no mock; the #73 adoption tests are removed or rewritten to assert non-adoption" — tests only

### Claude's Discretion
- Exact wording of the refusal messages, provided they name `git remote set-head <remote> -a` (none resolves) and `git fetch <remote>` (unfetched remote default).

### Deferred Ideas (OUT OF SCOPE)
None — discussion stayed within phase scope. (Phase boundary from CONTEXT: default-row pinning is Phase 24, state migration is Phase 25.)
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| DEFR-01 | A recorded, commit-verified `refs/remotes/<remote>/HEAD` is used as the default branch. | Existing loop in `resolve_default_branch` (git.rs:1021-1072) already does this; keep it as step 1 of both the offline and the online resolver. See "Pattern 1". |
| DEFR-02 | When `refs/remotes/<remote>/HEAD` is missing, baude asks the remote with a bounded, non-interactive `git ls-remote --symref <remote> HEAD` and records a verified answer. | Output format probed (Q1), bounded spawn design verified with setsid + killpg (Q2), parser rules (exact `HEAD` field), verify-then-`record_remote_head`. See "Pattern 2", "Pattern 3". |
| DEFR-03 | When the remote cannot be reached in time, use `<remote>/main`, then `<remote>/master`, if present, and record it. | `RemoteAnswer::{Unreachable, TimedOut, NoSymref}` all route to the name fallback; deterministic test doubles in Q4. |
| DEFR-04 | Otherwise refuse with a message naming `git remote set-head <remote> -a`; never take a checkout's branch; remove #73. | Delete `adopt_tracked_remote_head`, `tracked_upstream`, `TrackedUpstream`, `AmbiguousTrackedDefault`; rewrite `NoCandidate` text. Full impact list in Q5. |
| DEFR-05 | A recorded HEAD that no longer matches the remote's default is corrected on add or refresh. | Online resolver asks the remote even when a HEAD is recorded; answer overrides after verification; unreachable keeps the recorded HEAD. Refresh binding: `r` on a repository parent row (Q-refresh). Daemon: new endpoint run outside the manager lock. |
</phase_requirements>

## Project Constraints (from CLAUDE.md)

- Run `scripts/gate.sh` before every push; it is the `check` job of `ci.yml`. **This phase touches platform process code (`pre_exec`/`setsid`, `killpg`), so `scripts/gate.sh --linux` is mandatory** ("use it for anything touching platform code (`cfg`, procfs, file timing)"). [VERIFIED: /Users/joese/Code/github.com/poindexter12/baude/CLAUDE.md]
- Never judge a gate step by piping to `tail`/`grep` and reading `$?`.
- Test suite runs under cargo-nextest (CI pins 0.9.150; local is 0.9.152), four at a time; doctests via `cargo test --doc`.
- release-please owns versions. Never nest parentheses in a commit body, squash message or PR title. `main` is protected; every change lands by PR.
- **Fixture realism:** build fixtures in the shapes real users produce (cloned vs. `git init` repos, command doubles that accept every appended argument) and assert on fixture output, never by grepping source.
- Estate CLAUDE.md (SSH CA only) does not apply to this repo's code; nothing here provisions keys.
- Global: git stays on SSH; never suggest HTTPS auth. Zsh/heredoc and `sed \b` notes are shell hygiene for executors.

## Summary

The work is concentrated in `baude-core/src/git.rs`. Today `resolve_default_branch` (git.rs:941-1081) reads a recorded `refs/remotes/<remote>/HEAD` for the main branch's upstream remote and then `origin`, and when none is recorded it falls into `adopt_tracked_remote_head` (git.rs:1097-1144), the #73 rule that adopts whatever branch the main worktree, or failing that a lone linked worktree, tracks. That rule must go. It is replaced by two steps that never look at what a checkout is on: ask the remote (`git ls-remote --symref <remote> HEAD`, bounded), then try the names `<remote>/main` and `<remote>/master`.

There are three callers. Only one is an "add": `App::admit_repository` (app.rs:2568) is reached from `n`, clone completion and launch-directory admission. `reconcile_legacy_session` (app.rs:170) and branch activation (git.rs:1868, used by the TUI `w` and the daemon's `POST /sessions` with `worktree`) must stay offline. The daemon never resolves a default at plain admission (`admitted_checkout_role` never assigns `PrimaryDefault`, manager.rs:2584-2599), so daemon parity means a new refresh endpoint, not a change to admission. The recommended API shape keeps `resolve_default_branch(snapshot)` as the offline resolver: recorded HEAD, then main, then master, with no write, so the activation and legacy callers and most existing tests are unchanged. A new `ask_remote_default_branch(snapshot)` holds the online order: recorded HEAD, then the remote, then main, then master, with recording. It is called on add (a repository new to state, reached by `n` or clone completion) and on refresh.

Bounded execution needs no new dependency. Spawn `git -C <main> -c credential.interactive=false ls-remote --symref --end-of-options <remote> HEAD` with stdin null, env `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS=` (empty), `SSH_ASKPASS_REQUIRE=never` and `GCM_INTERACTIVE=never`, in a new session through `pre_exec(libc::setsid)`. Poll `try_wait` and on expiry `libc::kill(-pid, SIGKILL)` the whole group. Killing only the `git` pid orphans the ssh child (verified below). `libc` is already a baude-core dependency, and this exact `pre_exec`+`setsid` idiom already exists in the test code at meta.rs:2126 and meta.rs:2260.

**Primary recommendation:** Split the resolver into an offline `resolve_default_branch` (1→3→4, read-only) and an online `ask_remote_default_branch` (1→2→3→4 with remote-overrides-recorded and recording), backed by one private `query_remote_head(repo, remote, deadline)` that uses setsid + killpg. Bind refresh to `r` on a repository parent row. Add the daemon endpoint `POST /repositories/{key}/refresh-default`, which runs the query in `spawn_blocking` without holding the manager lock.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Default-branch resolution order (recorded → remote → main → master) | baude-core `git.rs` | — | One function both clients share; CONTEXT "unchanged existing logic in one function" |
| Bounded non-interactive remote query | baude-core `git.rs` (private helper) | — | Pure git child process; no UI deps allowed in baude-core |
| Recording `refs/remotes/<r>/HEAD` | baude-core `git.rs::record_remote_head` | — | Existing write path, reused per CONTEXT |
| Deciding add vs re-admission (online vs offline) | baude TUI `App::admit_repository` / `open_repo_session_via` | — | Only the TUI knows the route (`LocalAdmissionRoute`) and whether the repository is new to state |
| Refresh action (key → action → message) | baude TUI `sidebar_action` / `handle_sidebar_key` | baude `ui.rs` help + README | Row-action keymap lives here |
| Refresh parity endpoint | bauded `api.rs` + `manager.rs` | baude `remote.rs` client (optional) | Daemon state + HTTP; must not hold the manager lock across up to 8 s of network |
| Persisting repository health after refresh | baude TUI `save_durable` / bauded `save_checked` | — | Existing persistence seams |

## Standard Stack

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| Rust std `std::process::Command` + `std::os::unix::process::CommandExt::pre_exec` | toolchain 1.100.1 locally | Spawn, poll `try_wait`, reap | Locked decision: std only [VERIFIED: rustc --version] |
| `libc` | `0.2` (already in baude-core/Cargo.toml line 22) | `setsid()` in `pre_exec`, `kill(-pgid, SIGKILL)` | Already used for `signal_process_group` (session.rs:846-858) [VERIFIED: baude-core/Cargo.toml] |
| git CLI | ≥2.39 (Linux gate image 2.39.5; macOS 2.54.0) | `ls-remote --symref`, `symbolic-ref`, `rev-parse --verify`, `remote get-url`, `check-ref-format` | Every git call is already a child `Command` |

### Supporting
None. No new crate.

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Parsing `ls-remote --symref` ourselves | `git remote set-head <r> -a` | Rejected. It does the same network query but reports outcomes only as human stderr text and exit codes (exit 1 `error: Not a valid ref: refs/remotes/origin/release-1` for unfetched; exit 128 for unreachable), so baude cannot type the errors. It writes the ref itself, so baude's verify-then-record contract (CONTEXT) is bypassed. Without a HEAD symref (older servers) it falls back to guessing by matching object ids [ASSUMED], which DEFR-04 forbids. It would still need the same bounded wrapper. |
| `pre_exec(setsid)` | `CommandExt::process_group(0)` (safe, stable since 1.64) | A process group alone still shares the controlling terminal. A background-group ssh can open `/dev/tty`, write its prompt over the TUI, and be stopped by SIGTTIN on read. `setsid` drops the controlling tty, so ssh cannot prompt at all. Use setsid. |
| Overriding `GIT_SSH_COMMAND` with `-o BatchMode=yes` | — | Rejected. It overrides the user's `core.sshCommand` and ssh config, which can be load-bearing (1Password, `-i`, ProxyJump). setsid + `SSH_ASKPASS_REQUIRE=never` gives the same "no prompt" outcome without touching their ssh. |
| A new crate (`wait-timeout`, `nix`, `tokio::process`) | — | Locked out by CONTEXT ("no new dependency"). |

**Installation:** none.

## Package Legitimacy Audit

No external packages are installed by this phase. `libc 0.2` is an existing dependency (baude-core/Cargo.toml:22).

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| (none new) | — | — | — | — | — | — |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Q1: `git ls-remote --symref <remote> HEAD` output format

Probed this session on git 2.54.0 (macOS) and git 2.39.5 (`rust:1-bookworm`, the `--linux` gate image). [VERIFIED: local probes]

| Remote state | stdout | exit |
|---|---|---|
| Normal bare repo, HEAD → main | `ref: refs/heads/main\tHEAD\n<oid>\tHEAD\n` | 0 |
| Branch with slash | `ref: refs/heads/team/default\tHEAD` + oid line | 0 |
| Empty bare repo (unborn HEAD) | *(nothing)* | 0 |
| Non-empty bare repo, HEAD → nonexistent branch | *(nothing)* | 0 |
| Detached bare HEAD | `<oid>\tHEAD` only, **no `ref:` line** | 0 |
| Non-bare remote that itself has `refs/remotes/origin/HEAD` | `ref: refs/heads/feat\tHEAD`, oid, **`ref: refs/remotes/origin/main\trefs/remotes/origin/HEAD`**, oid | 0 |
| Same, `-c protocol.version=0` | the remote-tracking `ref:` line is absent; the HEAD `ref:` line is present | 0 |
| Path that does not exist | stderr `fatal: '<url>' does not appear to be a git repository` … | 128 |
| Name that is **not a configured remote** | git treats it as a path relative to cwd | 128, or **0 with a foreign repo's answer if `./<name>` is a repo** (see Pitfall 3) |
| `--exit-code` on an empty remote | nothing | 2 |
| With `--end-of-options` before `<remote>` | identical output | 0 (2.39.5 and 2.54.0) |

Docs: "`--symref` … show the underlying ref pointed by it when showing a symbolic ref" and patterns match "the 'tail' of a ref … from a slash separator (so `bar` matches `refs/heads/bar`…)". That is why the `HEAD` pattern also returns `refs/remotes/origin/HEAD` from a non-bare remote. [CITED: https://git-scm.com/docs/git-ls-remote] The `ref: <target>\t<name>` line layout is not documented on that page; it is verified by probe only.

Older servers that do not advertise the `symref` capability print no `ref:` line at all. They then look like "detached remote HEAD" and fall into the "no answer" outcome. [ASSUMED for servers older than git 1.8.4.3; current GitHub, GitLab and Azure DevOps advertise it]

**Parsing rules (robust):**
1. Require exit 0, else `Unreachable { detail: stderr }`.
2. stdout must be UTF-8. Iterate `lines()`. For each line, `strip_prefix("ref: ")` then `split_once('\t')` gives `(target, name)`. **Accept only `name == "HEAD"`**, and ignore every other `ref:` line.
3. Exactly one accepted line. Zero means `NoSymref`. More than one distinct target means `NoSymref` (treat as no answer, do not pick).
4. `target` must start with `refs/heads/`, and the remainder `branch` must be non-empty and contain no control characters. Then validate the would-be local name `refs/remotes/<remote>/<branch>` with `git check-ref-format`, or an equivalent probe, before using it. The value comes from the network.
5. Tabs cannot appear in ref names, so `split_once('\t')` is unambiguous.

## Q2: Bounded execution with std only

### Existing helpers
- No production bounded-`Command` helper exists. `try_wait` polling exists in pty.rs:649 and pty.rs:853 for PTY children, and deadline loops appear in session.rs and removal.rs tests. [VERIFIED: grep]
- `signal_process_group` (session.rs:846-858) wraps `libc::kill(-identity.process_group, signal)` for recorded runtimes. It is private and identity-checked, so write a small dedicated helper in git.rs rather than reusing it.
- The `pre_exec(|| { if libc::setsid() == -1 { return Err(std::io::Error::last_os_error()); } Ok(()) })` idiom with the comment "setsid is async-signal-safe" is at meta.rs:2124-2131 and meta.rs:2257-2264 (tests). Copy the shape. [VERIFIED: baude-core/src/meta.rs via sed this session]

### Verified behavior (probe, this session)
- An ssh double run through `core.sshCommand`, with `git ls-remote` under `setsid`: `git` is the session and group leader (`PID == PGID`, e.g. `32237 32237`), and the ssh child is in the same group (`32242 32237 sleep 30`). `kill -KILL -- -<pgid>` killed both: "ssh double gone". [VERIFIED: local probe]
- Killing **only** the git pid left the ssh child orphaned: `34705 1 sleep 30` (PPID 1). So `Child::kill()` alone is wrong. [VERIFIED: local probe]
- git's OpenSSH-variant probe: with a custom `core.sshCommand` whose basename is not `ssh`, git first runs `<cmd> -G -o SendEnv=GIT_PROTOCOL <host>` and then `<cmd> -o SendEnv=GIT_PROTOCOL <host> git-upload-pack '<path>'`. A double must answer `-G` (exit 0), or every query hangs at the probe. [VERIFIED: local probe, args captured]

### Environment and why each item is there

| Setting | Effect | Source |
|---|---|---|
| `stdin(Stdio::null())` | No input source | locked decision |
| `env("GIT_TERMINAL_PROMPT", "0")` | git's own username/password prompt dies with "terminal prompts disabled" | [CITED: git prompt.c `git_prompt`, fetched from raw.githubusercontent.com/git/git/master/prompt.c] |
| `env("GIT_ASKPASS", "")` | `git_prompt` reads `GIT_ASKPASS` first and uses it only if non-empty. Set-but-empty therefore **skips** both `core.askPass` and `SSH_ASKPASS` for git's prompts | [CITED: prompt.c: `askpass = getenv("GIT_ASKPASS"); if (!askpass) askpass = …askpass_program; if (!askpass) askpass = getenv("SSH_ASKPASS"); if (askpass && *askpass) r = do_askpass(askpass, prompt);`] |
| `env("SSH_ASKPASS_REQUIRE", "never")` | "If this variable is set to 'never' then ssh will never attempt to use one" (an askpass program) | [CITED: ssh(1), OpenSSH_10.5p1 local man page] |
| `pre_exec(setsid)` | No controlling terminal, so ssh cannot read a passphrase or host-key answer from `/dev/tty` and cannot write prompts over the TUI. ssh(1): "If ssh does not have a terminal associated with it but DISPLAY and SSH_ASKPASS are set, it will execute the program specified by SSH_ASKPASS". With `…REQUIRE=never` it does not, so it fails. Also makes `pgid == child pid` for the group kill | [CITED: ssh(1) local man] |
| `-c credential.interactive=false` | "To avoid the possibility of user interactivity from Git, set credential.interactive=false. Some credential helpers respect this option as well." Added in git 2.47 [CITED: secondary sources]; git 2.39 ignores the unknown key | [VERIFIED: `man git-config` on git 2.54.0] |
| `env("GCM_INTERACTIVE", "never")` | Git Credential Manager's own switch, which stops a browser/GUI OAuth flow from opening | [CITED: github.com/git-ecosystem/git-credential-manager docs/faq.md, docs/configuration.md] |

**What still cannot be suppressed:** the 1Password SSH agent approval dialog. The agent is a separate process. ssh blocks on the agent socket's sign request, and no client-side option affects the agent's UI. The bound (≈8 s) is the only control. After the kill, the dialog may stay on screen until dismissed or the agent times out. That is harmless and matches the CONTEXT decision. [ASSUMED: 1Password agent internals; behavior consistent with CONTEXT's own statement]

Do **not** set `GIT_SSH_COMMAND`/`core.sshCommand` and do **not** clear credential helpers. Private HTTPS repositories still need the non-interactive keychain helper to answer.

### Reading output without hanging
- Pipe stdout and stderr, and drain each on its own `std::thread`, sending the bytes over an `mpsc` channel. Do not `read_to_end` on the polling thread: a full pipe would block the child and turn every query into a timeout.
- After the child exits or is killed and reaped, collect stdout with `recv_timeout(remaining)`. Collect stderr the same way, but **give up on stderr text if it does not close in time**. Any lingering descendant that inherited fd 2 keeps the stderr pipe open. The case to expect is an ssh `ControlMaster`/`ControlPersist` master that daemonized out of the process group. [ASSUMED: ControlPersist fd inheritance; cheap to defend against]
- Always `wait()` after `kill` to reap the git leader (BL-10 in this repo was a zombie-reap bug; see session.rs:1453-1461).

### One deadline per resolve, not per remote
The resolver may consult two remotes (upstream remote, then `origin`). Use a single `Instant` deadline (`now + REMOTE_QUERY_BOUND`) passed into each query, so the worst case stays ≈8 s, not 16 s.

## Q3: `git remote set-head <remote> -a` vs parsing ourselves

The docs confirm it queries the remote: "With `-a` or `--auto`, the remote is queried to determine its HEAD, then the symbolic-ref `refs/remotes/<name>/HEAD` is set to the same branch… This will only work if `refs/remotes/origin/next` already exists; if not it must be fetched first." [CITED: https://git-scm.com/docs/git-remote]

Probes (git 2.54.0) [VERIFIED: local]:
- Success prints `'origin/HEAD' is now created and points to 'main'` (exit 0).
- Remote HEAD names an unfetched branch: `error: Not a valid ref: refs/remotes/origin/release-1`, exit 1, existing HEAD left unchanged.
- Unreachable: exit 128 with the same `fatal:` text as ls-remote.
- By contrast, `git symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/nothere` **succeeds** (exit 0) and leaves a dangling symref, and `rev-parse --verify` then reports `warning: ignoring dangling symref` with exit 1. That is why verify-before-write in `record_remote_head` callers is mandatory.

**Decision support:** keep ls-remote parsing + `verify_commit` + `record_remote_head` (CONTEXT-locked). `set-head -a` would only be useful as the **user-facing hint** in the `NoCandidate` message, which DEFR-04 requires verbatim.

## Q4: Deterministic test strategy, no network

All of these were exercised this session.

| Path | Fixture | Speed / determinism |
|---|---|---|
| Remote answers (DEFR-02) | `testing::pushed_repo` (bare `origin.git` made with `init --bare -b <branch>`, `push -u`) → `ls-remote` over the local path | Real git, ~tens of ms; `HEAD` → the init branch [VERIFIED: testing.rs:614-625] |
| Remote answers a different branch (DEFR-05) | Same, then `git -C origin.git symbolic-ref HEAD refs/heads/release` after pushing `release`; `git fetch origin` in the repo for the "fetched" variant, skip it for the "unfetched → `git fetch origin` hint" variant | Real git |
| Unreachable (DEFR-03) | Remote URL pointing at a nonexistent path. **`GitFixture::remote_tracking` already does this**: its URL `self.root.join(format!("{remote}-remote.git"))` is never created (git.rs:3891-3892) | Immediate exit 128 |
| No HEAD symref (reachable, no answer) | Bare repo with a detached HEAD (`update-ref --no-deref HEAD <oid>`), or an empty bare repo | Exit 0, no `ref:` line |
| Timeout (DEFR-02 bound, DEFR-03 fallback) | **ssh command double** in repo config: `git config core.sshCommand <root>/ssh-double` with remote URL `ssh://example.invalid/team/repo.git`. The double accepts every appended argument, answers `-G` with exit 0, writes `$$` to a pid file, then `exec sleep 30`. This models an unapproved 1Password sign: ssh connected, waiting forever | Bound injected (e.g. 300 ms) through a test-visible parameter; production constant 8 s |
| Group kill | Same double; after the call returns, poll until the recorded pid is gone **or a zombie** (`ps -o stat=` starts with `Z`), deadline ~5 s | Use the zombie-tolerant pattern in testing.rs:1468-1484 (`live_rows`) |
| No terminal / no prompt | Double records `env` and whether `/dev/tty` can be opened (`( : < /dev/tty ) 2>/dev/null && echo tty || echo no-tty`). Assert `no-tty`, `GIT_TERMINAL_PROMPT=0`, `SSH_ASKPASS_REQUIRE=never`, `GIT_ASKPASS=` present-and-empty | Asserts fixture output, per CLAUDE.md. Caveat: under CI there may be no controlling tty anyway, so the `no-tty` assertion is only discriminating when the suite runs from a terminal |
| Unconfigured remote name | Fixture repo with no `origin` remote plus a sibling git repo **at `./origin`** inside the main worktree; assert no query happened (resolution refuses, nothing recorded) | Guards Pitfall 3 |

`ext::` transport is **not** a good double: it is blocked by default (`fatal: transport 'ext' not allowed`, exit 128) and needs `protocol.ext.allow=always`, a shape no real user has. [VERIFIED: local probe]

The pushed fixture template (`BAUDE_GIT_TEMPLATE_DIR`) copies the bare origin and rewrites the origin URL per copy (testing.rs:545-548, 559-572), so mutating a copy's bare `HEAD` is safe per test.

## Q5: Every test and call site that changes when #73 is removed

### Production code (baude-core/src/git.rs) [VERIFIED: Read git.rs:759-1238]
- **Delete:** `adopt_tracked_remote_head` (1097-1144), `TrackedUpstream` (1147-1151), `tracked_upstream` (1156-1201), and the call at 1077-1079.
- **Delete variant:** `DefaultBranchUnavailable::AmbiguousTrackedDefault { remote: String, targets: Vec<String> }` (770-773) and its Display arm (808-812). No match on it exists outside git.rs [VERIFIED: grep across baude-core, baude, bauded].
- **Rewrite Display:** `NoCandidate` currently reads verbatim:
  `"no verified local remote HEAD was found (tried {}) and the main branch tracks no verified remote branch; run \`git remote set-head {} -a\`"` (802-807).
  The clause "the main branch tracks no verified remote branch" describes #73 and must go. Keep the `git remote set-head <first remote> -a` hint (DEFR-04; the test at 4305 asserts `contains("git remote set-head origin -a")`).
- **Add variant** for the unfetched remote default, e.g. `UnfetchedRemoteDefault { remote, branch }` → "…remote <r> says its default branch is <b>, which is not fetched; run `git fetch <r>`…".
- **Generalize** `record_remote_head(snapshot, tracked: TrackedUpstream)` (1205-1238) to take `(remote, local_branch)` or a small struct, and rename its operation label from `"adopt tracked remote HEAD"` to something like `"record remote HEAD"`. That label appears in `UnsupportedCommand` text.
- Doc comment at 1203-1204 ("Record the adopted upstream…") and the comment at 1368 stay accurate apart from wording.
- `DefaultBranch` (750-755) is constructed only in git.rs (1058, 1232) [VERIFIED: grep], so adding a `source` field (Recorded / Remote / Corrected { from } / Fallback) is cheap. It gives the TUI the facts for its refresh message.

### Tests in `git.rs mod tests::default_branch` (4135-4420)
| Test (line) | Today | After |
|---|---|---|
| `main_upstream_remote_wins_and_slash_branch_is_preserved` (4138) | recorded HEADs | unchanged (offline) |
| `origin_is_deduplicated_fallback` (4153) | recorded | unchanged |
| `remote_tracking_fixture_records_no_remote_head` (4167) | shape guard | keep as-is |
| `pushed_repo_without_remote_head_adopts_tracked_upstream` (4194) | asserts adoption of `trunk` | **rewrite**: offline and online (unreachable URL) both refuse with `NoCandidate`; assert `refs/remotes/origin/HEAD` still absent. `trunk` is neither main nor master, so the fallback cannot hit |
| `adoption_records_remote_head_for_later_resolves` (4209) | adoption writes HEAD | **rewrite**: online resolve against a real bare remote records `refs/remotes/origin/<b>`; a following offline resolve takes it |
| `default_branch_in_a_linked_worktree_is_adopted` (4238) | #73 shape | **rewrite** to assert non-adoption (refusal, nothing written) |
| `main_worktree_upstream_outranks_a_linked_worktree` (~4267) | adoption ranking | **delete** (no ranking exists any more) or fold into a non-adoption assertion |
| `disagreeing_linked_worktrees_fail_closed` (~4285) | `AmbiguousTrackedDefault` | **rewrite** to `NoCandidate` + no write; keep the `set-head origin -a` string assertion |
| `remote_without_tracked_upstream_still_fails_closed` (~4325) | `NoCandidate` | unchanged |
| `adoption_never_rewrites_a_dangling_remote_head` (4340) | `DanglingTarget` | rename; offline/unreachable keeps `DanglingTarget`. Add an online twin where a reachable remote answer corrects the dangling HEAD |
| `detached_unborn_and_no_remote_are_unavailable` (~4360) | `NoCandidate` for no remote | unchanged offline. Online must not query an unconfigured `origin` |
| `malformed_and_dangling_remote_heads_fail_closed` (~4385) | offline | unchanged |
| ensure_default_worktree tests (4460-4610) and activation tests (~5293) | `remote_head` (recorded) | unchanged (offline, recorded) |

### baude TUI (baude/src/app.rs)
- `admit_repository` (2513ff) → the call at 2568 must become online **only** for an add. The refusal message suffix at 2581-2583 is verbatim `"default checkout unavailable: {error}; repair local remote HEAD metadata and reopen"`. Update it to point at the refresh: "…; fix it, then press r on the repository row". [VERIFIED: Read app.rs:2566-2585]
- `reconcile_legacy_session` (170) stays offline. Its role outcome changes only for repositories that relied on #73.
- `activate_branch_worktree` → git::activate_branch → resolve (git.rs:1868) stays offline. The pushed fixture (main tracking `origin/main`) still resolves through the **main-name fallback**. `removal_app` and the many `activate_branch_worktree` tests on `admission_repo` keep passing **only if offline includes the main/master fallback**. This is the strongest reason for the recommended offline order.
- Fixture guards stay: `admission_fixture_records_no_remote_head` (app.rs:9177-9192) runs before any resolve, so it still holds. Guards that run after an *online* add will now see `origin/HEAD` recorded. That is correct new behavior, and assertions should say so explicitly.
- Comment block at app.rs:9386-9389 ("Resolve-level adoption … is pinned in baude-core::git::tests::default_branch") must be rewritten.
- 38 `admission_repo(` and 6 `admission_repo_cloned(` uses [VERIFIED: grep -c]. Those that call `admit_repository` on a fresh repository go through the add path, so they run a real `ls-remote` against the local bare origin, as CONTEXT wants.

### bauded
- No `resolve_default_branch` caller [VERIFIED: grep]. Worktree tests (manager.rs ~5400-6410, api.rs ~2380) build the pushed shape with main tracking `origin/main` and go through activation. They are unaffected as long as offline keeps the main fallback.
- api.rs:9002 asserts a clone records `refs/remotes/origin/main`, which is unchanged.

### User-visible strings that change
1. `NoCandidate` Display (git.rs:802-807).
2. `AmbiguousTrackedDefault` Display removed (808-812).
3. New unfetched-default message (names `git fetch <remote>`).
4. app.rs:2582 suffix.
5. `UnsupportedCommand` operation label `"adopt tracked remote HEAD"` (git.rs:1223, 1227).
6. Help modal line `"  r           restart exited claude"` (ui.rs:2497) and the README key table row `` | `r` | eligible child | retry only the reopen/recovery action authorized for that durable checkout | `` (README.md:147), both for the new repository-row meaning of `r`.
7. README needs a short "how baude picks the default branch" paragraph near "The default checkout…" (README.md:506). Phase 26 owns the release-notes wording.

## Q-refresh: where the refresh binding fits

Current row keymap `sidebar_action` (app.rs:337-445) uses `Enter/l/→ w x X D r t e i v g a`. The global sidebar keys are `q j k n c ? z f`. `r` is [VERIFIED: Read app.rs:409-416]:

```rust
KeyCode::Char('r') => match view.kind {
    ActionKind::Remote => SidebarAction::RemoteRestart,
    _ => match view.capability {
        Some(lifecycle::LifecycleCapability::RetryReopen) => SidebarAction::RetryReopen,
        Some(lifecycle::LifecycleCapability::RetryRecovery) => SidebarAction::RetryRecovery,
        None => SidebarAction::Refuse(SidebarRefusal::RetryNotAuthorized),
    },
},
```

On a **repository parent row**, `view.capability` is borrowed from its default child (hierarchy.rs:490-500). `RetryReopen` (child `Inactive`) dispatches to `open_local_target`, exactly what `Enter` already does on that row (app.rs:6121, 6124). The README documents `r` only for an "eligible child".

**Recommendation:** `r` on a repository parent row means "refresh default branch from the remote". This covers both `ActionKind::Repository` and a repository whose health is `Unavailable` because its default failed, which is exactly the row a failed add leaves behind. No new key. Child rows keep `r` = retry, and remote rows keep `r` = restart. The cost is that `RetryRecovery` is no longer reachable from the parent row; it is still reachable from the child row directly beneath. `ActionKind::Unavailable` is shared by repository and checkout rows (hierarchy.rs:93-97), so the planner must make the repository case distinguishable. Either add an `ActionKind`/`ActionView` flag for "repository parent", or intercept `r` in `handle_sidebar_key` when `selected_id` is `SelId::Repository(_)` before `sidebar_action`. The flag is cleaner and keeps `sidebar_action` the single keymap (it is unit-testable). Name the binding in the plan for owner review, per CONTEXT.

Refresh flow (TUI): read the repository's `observed_main_worktree` → `discover_repository` → `ask_remote_default_branch`. On success, set health `Available`, and if no `PrimaryDefault` row exists, run the offline `admit_repository` to derive one; the HEAD is now recorded, so the offline path succeeds. Then show a message from `DefaultBranch.source` ("origin default is X", "origin/HEAD corrected from Y to X", "origin did not answer in 8 s; kept recorded Y", "…; using origin/main"). Honor the `PERSISTENCE_ACTION_REFUSAL` gate as the other mutating actions do (app.rs:6104-6116). **Moving an existing primary row to the corrected branch is Phase 24** (pinning). In Phase 23, refresh corrects git metadata and repository health only.

**Daemon parity:** add `POST /repositories/{key}/refresh-default`, keyed by `RepositoryKey` like `RemovalTarget::Repository` (removal.rs:49-53). Follow `execute_removal`'s documented pattern (api.rs:200-205): "The whole removal runs in one `spawn_blocking` closure … The manager lock is taken twice … No `MutexGuard` crosses an await". In this case: lock, read `observed_main_worktree`, unlock, run the online resolve, lock, update health and save. `create_session` holds the manager lock for its whole call (api.rs:341-343), so the network query must **not** run inside a manager method under that lock. A `remote.rs` client method (`refresh_default(key)`) plus a remote-row binding are optional for this phase. Remote rows already use `r` for restart. Flag this for the planner.

## Architecture Patterns

### System Architecture Diagram

```
 user: n <path> / clone done            user: r on repository row        daemon: POST /repositories/{k}/refresh-default
          │                                      │                                   │ (lock → read main path → unlock)
          ▼                                      ▼                                   ▼
 open_repo_session_via(route)          refresh_selected_repository()          spawn_blocking(...)
          │ repository new to state            │                                   │
          │ && route ∈ {Open, CloneCompletion}?│                                   │
          ├─ yes ─────────────┐                │                                   │
          │                   ▼                ▼                                   ▼
          │          ┌─────────── ask_remote_default_branch(snapshot)  [online] ───────────┐
          │          │ remotes = [main upstream remote, origin] ∩ configured remotes      │
          │          │ deadline = now + 8 s                                               │
          │          │ for r in remotes:                                                  │
          │          │   recorded = read+verify refs/remotes/r/HEAD                       │
          │          │   answer   = query_remote_head(r, deadline) ── git ls-remote ──►  remote
          │          │      Branch(X): verify refs/remotes/r/X ─ ok ─► record (if ≠) ─► Ok │
          │          │                                   └ missing ─► Err(Unfetched{r,X})  │
          │          │      NoSymref | Unreachable | TimedOut:                             │
          │          │         recorded verified ─► Ok (keep, never downgrade)             │
          │          │         recorded dangling/malformed ─► Err (fail closed)            │
          │          │ fallback: for r: r/main, r/master verified ─► record ─► Ok           │
          │          │ else Err(NoCandidate{remotes}) "run git remote set-head <r> -a"     │
          │          └────────────────────────────────────────────────────────────────────┘
          │ no (launch dir, known repo, activation, legacy)
          ▼
 resolve_default_branch(snapshot)  [offline, read-only]: recorded → r/main → r/master → NoCandidate
          │
          ▼
 ensure_default_worktree / activate_branch / role derivation (unchanged)
```

### Recommended structure (inside baude-core/src/git.rs; no new module required)
```
git.rs
├── DefaultBranch { remote, remote_ref, local_branch, local_ref, source }   # + source
├── DefaultBranchUnavailable                                               # − AmbiguousTrackedDefault, + UnfetchedRemoteDefault
├── pub fn resolve_default_branch(snapshot)            # offline: 1 → 3 → 4
├── pub fn ask_remote_default_branch(snapshot)         # online: 1+2 → 3 → 4, records
├── fn resolve_with(snapshot, Contact, bound)          # shared core; test hook for the bound
├── const REMOTE_QUERY_BOUND: Duration = 8 s
├── fn query_remote_head(repo, remote, deadline) -> RemoteAnswer   # setsid + killpg
├── fn parse_symref_head(stdout) -> Option<String>     # pure, unit-testable
├── fn configured_remote(repo, name) -> bool           # `git remote get-url` exit 0
└── fn record_remote_head(snapshot, remote, branch)    # generalized, verify done by caller
```

### Pattern 1: Offline resolver keeps today's shape minus adoption
The loop at git.rs:1021-1072 stays. Replace 1074-1080 with: `DanglingTarget` if seen; else the name fallback (`refs/remotes/<r>/main`, then `master`, per remote in order, verified with `verify_commit`) with **no write**; else `NoCandidate`.

### Pattern 2: Bounded query (sketch, std + libc only)
```rust
// Source: pattern from baude-core/src/meta.rs:2124-2131 (setsid pre_exec) and
// session.rs:852 (kill(-pgid)); env semantics from git prompt.c and ssh(1).
use std::os::unix::process::CommandExt;
let mut command = Command::new("git");
command.arg("-C").arg(repo)
    .args(["-c", "credential.interactive=false", "ls-remote", "--symref", "--end-of-options"])
    .arg(remote).arg("HEAD")
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GIT_ASKPASS", "")
    .env("SSH_ASKPASS_REQUIRE", "never")
    .env("GCM_INTERACTIVE", "never")
    .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
// SAFETY: setsid is async-signal-safe; the child leaves our controlling
// terminal and leads its own process group, so the group kill reaches ssh.
unsafe { command.pre_exec(|| if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) }); }
let mut child = command.spawn()?;              // spawn error -> Unreachable/UnsupportedCommand
let pid = child.id() as i32;
// drain stdout/stderr on threads -> mpsc
loop {
    if let Some(status) = child.try_wait()? { break /* parse */ }
    if Instant::now() >= deadline {
        unsafe { libc::kill(-pid, libc::SIGKILL) };   // whole group: git + ssh
        let _ = child.wait();                           // reap
        return RemoteAnswer::TimedOut;
    }
    std::thread::sleep(Duration::from_millis(20));
}
```

### Pattern 3: Online decision table
| recorded | answer | result | write? |
|---|---|---|---|
| any | `Branch(X)`, `refs/remotes/r/X` verifies | `X` (`source = Remote` or `Corrected{from}`) | yes, if different or missing |
| any | `Branch(X)`, not fetched | `Err(UnfetchedRemoteDefault{r, X})` naming `git fetch r` | no |
| verified Y | NoSymref / Unreachable / TimedOut | `Y` (`Recorded`) | no |
| dangling / malformed | NoSymref / Unreachable / TimedOut | today's `DanglingTarget` / `MalformedTarget` | no |
| missing | NoSymref / Unreachable / TimedOut | try next remote, then fallback `r/main`, `r/master` | yes (DEFR-03) |
| missing (all remotes) | no fallback ref | `Err(NoCandidate)` naming `git remote set-head <r> -a` | no |

### Anti-Patterns to Avoid
- **Consulting what any checkout or worktree is on or tracks.** That is #73; DEFR-04 forbids it. The main worktree's upstream may still choose *which remote* to ask (CONTEXT), never *which branch*.
- **`Child::kill()` on timeout.** It orphans ssh (verified). Kill the group.
- **Running the query on a name that is not a configured remote.** It is treated as a path (Pitfall 3).
- **Matching the first `ref:` line.** A non-bare remote also returns `refs/remotes/origin/HEAD` (verified).
- **Writing the HEAD before verifying the target.** `symbolic-ref` happily writes a dangling ref (verified).
- **Holding the daemon manager lock across the query.**
- **A per-remote 8 s bound.** Use one deadline per resolve.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Ref-name validity of a network-supplied branch | A Rust re-implementation of git's refname rules | `git check-ref-format refs/remotes/<r>/<b>` probe, then `verify_commit` (already uses `--end-of-options`) | git's rules have many cases (`..`, `@{`, trailing `.lock`, control chars) |
| Remote URL / insteadOf resolution | Reading `remote.<r>.url` yourself | `git -C <main> ls-remote … <remote-name>` and `git remote get-url <name>` for existence | git applies `insteadOf`, `pushurl` and `core.sshCommand` from repo config |
| Credential and ssh prompt handling | Custom askpass shims | The env/config set above + setsid | Each is a documented git/ssh switch |
| Process timeout crate | `wait-timeout`, `nix` | std `try_wait` + `libc::kill` | CONTEXT forbids new dependencies, and libc is already present |

**Key insight:** the remote query is the only network contact baude makes on open. Every way it could block or prompt (git prompt, credential helper GUI, ssh tty prompt, agent approval, hung transport) must be covered either by a switch or by the group kill.

## Common Pitfalls

### Pitfall 1: Orphaned ssh after timeout
**What goes wrong:** killing `git` leaves `ssh` running (PPID 1), holding a connection and possibly the stderr pipe.
**How to avoid:** setsid in `pre_exec`, then `kill(-pid, SIGKILL)`, then `wait()`.
**Warning signs:** a test's ssh-double pid survives the call. [VERIFIED: probe]

### Pitfall 2: Prompts painted over the TUI
**What goes wrong:** ssh or git open `/dev/tty` (inherited controlling terminal) and write a passphrase or host-key prompt into the ratatui screen, or the process stops on SIGTTIN.
**How to avoid:** setsid, plus `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS=""`, `SSH_ASKPASS_REQUIRE=never`, `credential.interactive=false`, `GCM_INTERACTIVE=never`.

### Pitfall 3: Unconfigured remote name resolved as a path
**What goes wrong:** the remote list always appends `origin` (git.rs:1017-1019) even when no such remote exists. `git ls-remote origin` then reads `./origin` relative to `-C`. Probe: a repo with no `origin` remote but a subdirectory repo named `origin` returned `ref: refs/heads/evil\tHEAD` with exit 0, while `git remote get-url origin` printed `error: No such remote 'origin'`, exit 2. [VERIFIED: probe]
**How to avoid:** query only names for which `git remote get-url -- <name>` (or `config --get remote.<name>.url`) succeeds. Keep the full list in `NoCandidate.remotes` for the message.

### Pitfall 4: Non-bare remotes return two `ref:` lines
**How to avoid:** accept only the line whose second field is exactly `HEAD`.

### Pitfall 5: Offline callers break if offline refuses without a recorded HEAD
**What goes wrong:** activation (`w`, daemon `POST /sessions` with `worktree`) and dozens of pushed-shape tests resolve without any prior add.
**How to avoid:** the offline resolver keeps the `main`/`master` name fallback (no write). That is not adoption: it is the DEFR-03 name rule, applied when the remote was not asked.

### Pitfall 6: Launch-directory admission is an "add" in code but must stay offline
**What goes wrong:** `open_repo_session_via(launch, LaunchDirectory)` runs during `restore` (app.rs:1652-1663), before the first frame. Treating "new to state" alone as an add would contact the remote at startup.
**How to avoid:** online only when the route is `Open` or `CloneCompletion` **and** no `SavedRepository` has that common dir. `LocalAdmissionRoute` (app.rs:55-59) is already threaded to `open_repo_session_via`; pass the decision into `admit_repository` (parameter or a separate entry point).

### Pitfall 7: The TUI event loop blocks during add
**What goes wrong:** `admit_repository` is synchronous on the UI thread. A slow or unapproved SSH remote freezes the TUI for up to the bound.
**How to avoid in Phase 23:** accept it, since it is bounded and only happens on add or refresh, and set a message before the query. A worker-thread refresh (the `pending_clones` mpsc pattern, app.rs:6646ff) is the upgrade path. Flagged in Open Questions.

### Pitfall 8: Zombie-aware liveness in tests
**What goes wrong:** `kill(pid, 0)` succeeds on a zombie, and in the `--linux` container PID 1 is `bash -c`, which may not reap adopted orphans promptly.
**How to avoid:** treat `stat` starting with `Z` as gone (testing.rs:1468-1484 pattern), with a deadline.

### Pitfall 9: Fixture realism regressions
**What goes wrong:** writing `refs/remotes/origin/HEAD` into the pushed fixture hides the add path. The repo already has guards: `remote_tracking_fixture_records_no_remote_head`, git.rs:4167, and `admission_fixture_records_no_remote_head`, app.rs:9177.
**How to avoid:** keep both guards. The ssh double must accept every appended argument and answer `-G`.

## Code Examples

### Parsing (pure; unit-test it with the probe outputs above)
```rust
// Source: format verified by local probe (git 2.54.0, 2.39.5)
fn parse_symref_head(stdout: &str) -> Option<&str> {
    let mut found = None;
    for line in stdout.lines() {
        let Some(rest) = line.strip_prefix("ref: ") else { continue };
        let Some((target, name)) = rest.split_once('\t') else { continue };
        if name != "HEAD" { continue; }                        // ignore refs/remotes/*/HEAD
        let branch = target.strip_prefix("refs/heads/").filter(|b| !b.is_empty())?;
        if found.is_some_and(|f| f != branch) { return None; } // conflicting answers
        found = Some(branch);
    }
    found
}
```

### Existing write path to generalize [VERIFIED: Read git.rs:1214-1224]
```rust
let remote_head = format!("refs/remotes/{remote}/HEAD");
let written = git_probe(
    &snapshot.main_worktree,
    &[
        OsStr::new("symbolic-ref"),
        OsStr::new("--"),
        OsStr::new(&remote_head),
        OsStr::new(&remote_ref),
    ],
    "adopt tracked remote HEAD",
)?;
```

### ssh double for timeout tests (accepts every argument)
```sh
#!/bin/sh
# git probes the OpenSSH variant with -G first; answer it, then hang like an
# agent waiting for approval.
for arg in "$@"; do [ "$arg" = "-G" ] && exit 0; done
echo "$$" > "$(dirname "$0")/ssh.pid"
printf '%s\n' "$@" > "$(dirname "$0")/ssh.args"
env > "$(dirname "$0")/ssh.env"
( : < /dev/tty ) 2>/dev/null && echo tty > "$(dirname "$0")/ssh.tty" || echo no-tty > "$(dirname "$0")/ssh.tty"
exec sleep 30
```
Wire it with `git config core.sshCommand <path>` and `git remote add origin ssh://example.invalid/team/repo.git` in the fixture repo. [VERIFIED: probe: captured args `-o`, `SendEnv=GIT_PROTOCOL`, `example.invalid`, `git-upload-pack '/team/repo.git'`]

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| #73: adopt the main/linked worktree's tracked upstream as remote HEAD | Remote-authoritative: recorded → ls-remote → main → master | This phase (v3.0) | Breaking (Phase 26 documents it) |
| `git remote set-head -a` as the only repair | baude records the verified ls-remote answer itself on add/refresh; the hint stays in the message | This phase | — |
| git ≥2.48 `remote.<name>.followRemoteHEAD` (fetch updates `refs/remotes/<r>/HEAD`) | Not relied on: the config is unset by default here (`git config --get remote.origin.followRemoteHEAD` → exit 1) and baude never fetches | — | [VERIFIED: probe for unset value; ASSUMED: feature version] |

## Runtime State Inventory

This phase changes behavior, not names. One category matters:

| Category | Items Found | Action Required |
|----------|-------------|------------------|
| Stored data | Users' git metadata: `refs/remotes/<r>/HEAD` already written by #73 adoption on earlier baude versions. Those are verified refs, so the offline resolver will keep using them until an add or refresh asks the remote. The 2026-11-29 live audit (CONTEXT): 55/58 match; nexia-fulfillment and nexia-fulfillment-database are stale; inbox-zero-local has none | Code only. DEFR-05 refresh corrects them; no data migration in this phase. Phase 25 owns state migration |
| Live service config | None. The daemon stores no default branch (`PrimaryDefault` never assigned, manager.rs:2584-2599) | none |
| OS-registered state | None. No launchd/systemd change | none |
| Secrets/env vars | None. New env vars are set on the child only | none |
| Build artifacts | None | none |

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | `git remote set-head -a` guesses by object id when the server lacks a symref | Alternatives / Q3 | Low: it only strengthens an already-locked decision |
| A2 | Servers older than git 1.8.4.3 omit the HEAD symref, so they fall into "no answer" | Q1 | Low: handled as `NoSymref` → fallback |
| A3 | The 1Password agent dialog stays visible after the kill and is harmless | Q2 | Low: UX only |
| A4 | An ssh ControlPersist master can hold the stderr pipe open | Q2 | Low: the defense is to not join stderr past the deadline |
| A5 | `credential.interactive` was added in git 2.47 (secondary sources) and is ignored on 2.39 | Q2 | Low: unknown `-c` keys are ignored |
| A6 | Offline resolution should keep the main/master fallback **without recording** | Pattern 1 / Pitfall 5 | Medium: if the owner wants offline to refuse, many activation tests and the daemon worktree path need an add first. Confirm in plan review |
| A7 | "Add" = route `Open`/`CloneCompletion` **and** repository new to state; launch directory stays offline even for a new repository | Pitfall 6 | Medium: CONTEXT lists launch-dir as re-admission; a never-seen repository launched-into will use the offline fallback or refuse with a "press r" hint |
| A8 | A recorded HEAD that verifies but disagrees with an **unfetched** remote answer refuses (fetch hint) rather than keeping the stale HEAD | Pattern 3 | Medium: CONTEXT's refusal rule is stated generally; the nexia-fulfillment case may hit this if `Fulfillment-17.20-Release` was never fetched |
| A9 | A reachable remote with no HEAD symref is treated like unreachable (fallback allowed) | Pattern 3 | Low |
| A10 | `followRemoteHEAD` arrived in git 2.48 | State of the Art | None for planning |

## Open Questions

1. **Offline fallback writes?** Recommendation: no write offline (A6). The recorded HEAD then keeps meaning "established on add or refresh".
2. **Blocking TUI during add/refresh (Pitfall 7).** Recommendation: synchronous with a pre-message in Phase 23; a worker thread is follow-up work.
3. **Daemon client binding.** The endpoint is required for parity. Is a TUI binding for remote rows wanted now? `r` is `RemoteRestart` there. Recommendation: endpoint + `remote.rs` method only; no remote-row key in this phase.
4. **Should the daemon ask the remote when it first stores a repository row?** It does not resolve a default at admission today. Recommendation: no (keeps `create_session`'s lock short); activation uses the offline fallback.
5. **Unfetched answer with a verified recorded HEAD (A8).** Recommendation: refuse with the fetch hint, per CONTEXT's literal rule. Name it in plan review.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| git (macOS) | everything | ✓ | 2.54.0 (Apple Git-157) | — |
| git (Linux gate image `rust:1-bookworm`) | `gate.sh --linux` | ✓ | 2.39.5 | — |
| rustc | build | ✓ | 1.100.1 | — |
| cargo-nextest | suite | ✓ | 0.9.152 local (CI pins 0.9.150) | — |
| Docker | `gate.sh --linux` | ✓ | 29.9.3 | — |
| OpenSSH client | ssh-remote behavior (not needed by tests; the double replaces it) | ✓ | OpenSSH_10.5p1 | — |
| `ps` with `-o stat=` | zombie-aware test liveness | ✓ | system | — |

**Missing dependencies with no fallback:** none.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `#[test]` under cargo-nextest (CI 0.9.150), doctests under `cargo test --doc` |
| Config file | `.config/nextest.toml` if present; gate driven by `scripts/gate.sh` |
| Quick run command | `cargo nextest run -p baude-core -E 'test(default_branch) | test(remote_head)'` |
| Full suite command | `scripts/gate.sh` and `scripts/gate.sh --linux` (required: platform process code) |

### Phase Requirements → Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| DEFR-01 | Recorded verified HEAD wins regardless of the main checkout's branch, offline and online-unreachable | unit (git.rs) + TUI admission (`admission_repo_cloned` + `git switch -c feature`) | `cargo nextest run -p baude-core -E 'test(default_branch)'`; `cargo nextest run -p baude -E 'test(admit_repository)'` | existing git.rs tests ✅; app-level switch case ❌ Wave 0 |
| DEFR-02 | Pushed shape → ls-remote → records `refs/remotes/origin/main` (assert with `git symbolic-ref`) | unit + TUI admission | same | ❌ Wave 0 |
| DEFR-02 | Bound honored; group killed; no tty; env set | unit with ssh double | `cargo nextest run -p baude-core -E 'test(remote_query)'` | ❌ Wave 0 |
| DEFR-02 | Parser: exact `HEAD`, ignores `refs/remotes/*/HEAD`, none/conflict → None, `refs/heads/` required | pure unit | `cargo nextest run -p baude-core -E 'test(parse_symref)'` | ❌ Wave 0 |
| DEFR-03 | Unreachable / timed-out / no-symref → `origin/main`, else `origin/master`, recorded | unit | quick command | ❌ Wave 0 |
| DEFR-04 | No candidate → message contains `git remote set-head origin -a`; main tracks feature + linked worktree on default → never adopted, nothing written; unconfigured `origin` never queried | unit (rewrites of the #73 tests) | quick command | rewrite ✅ (existing tests) |
| DEFR-05 | Recorded `main`, remote says `release` (fetched) → corrected on add and on refresh; unfetched → `git fetch origin` refusal; unreachable keeps recorded | unit + TUI `r` on repo row + daemon endpoint | `cargo nextest run -p baude -E 'test(refresh)'`; `cargo nextest run -p bauded -E 'test(refresh_default)'` | ❌ Wave 0 |
| DEFR-05 | `r` on a repository parent maps to refresh; child `r` unchanged; remote `r` unchanged | unit on `sidebar_action` | `cargo nextest run -p baude -E 'test(sidebar_action)'` | ❌ Wave 0 |

### Sampling Rate
- **Per task commit:** the quick command for the touched crate.
- **Per wave merge:** `scripts/gate.sh`.
- **Phase gate:** `scripts/gate.sh` and `scripts/gate.sh --linux` both green before `/gsd-verify-work`.

### Wave 0 Gaps
- [ ] `GitFixture::bare_remote(repo, remote, head_branch)` in git.rs tests: a real bare repo, a push, the remote added with its URL, bare `HEAD` settable (the current `remote_tracking` URL is deliberately nonexistent and stays as the "unreachable" shape).
- [ ] ssh-double helper (writes the script above under the fixture root; returns its path), shared by git.rs tests and, if needed, `baude_core::testing` (behind `test-support`) for app and daemon tests.
- [ ] Test-visible bound: `resolve_with(…, bound)` or a `#[cfg(test)]` override so timeout tests run in ~300 ms.
- [ ] Zombie-tolerant "pid gone" helper reuse (testing.rs `live_rows` is private to its test module; lift or duplicate minimally).
- [ ] RED tests first (`tdd_mode: true` in config.json).

## Security Domain

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no (baude handles no credentials; it must not trigger prompts) | git/ssh switches listed in Q2 |
| V3 Session Management | no | — |
| V4 Access Control | no | — |
| V5 Input Validation | **yes**: the branch name is supplied by the remote server | exact-field parse, `refs/heads/` prefix, `git check-ref-format`, `verify_commit` with `--end-of-options` before `symbolic-ref` |
| V6 Cryptography | no | — |
| V12/V14 Files and config (command execution) | **yes** | argument vectors only (no shell); `--end-of-options` before the remote name; query only configured remotes |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Malicious remote sends a crafted symref target (`refs/heads/../x`, control chars) | Tampering | Prefix check + `check-ref-format` + commit verification before writing `refs/remotes/<r>/HEAD` |
| Unconfigured remote name read as a local path (`./origin`) | Spoofing | `git remote get-url` gate (Pitfall 3) |
| Hung transport / unapproved agent sign | Denial of service | One ≈8 s deadline, group kill, reap |
| Prompt injection into the TUI terminal (ssh/git prompts on `/dev/tty`) | Tampering/Spoofing of UI | `setsid` + non-interactive env |
| Remote name starting with `-` interpreted as an option | Elevation via argument injection | `--end-of-options` (verified working on 2.39.5 and 2.54.0) |
| Credential helper GUI/OAuth popping during background work | Information disclosure / UX | `credential.interactive=false`, `GCM_INTERACTIVE=never`, `GIT_ASKPASS=""` |

## Sources

### Primary (HIGH confidence)
- Local probes this session: git 2.54.0 (macOS), git 2.39.5 (`rust:1-bookworm`): ls-remote output shapes, set-head behavior, setsid + killpg, ssh variant probe, unconfigured-remote path resolution.
- Code read this session: baude-core/src/git.rs 730-1290, 1290-1470, 1815-1900, 1960-2000, 3836-4430; baude/src/app.rs 53-78, 130-230, 270-460, 2490-2700, 5866-5960, 6060-6175, 6560-6680, 8985-9130, 9165-9200, 12325-12370; baude/src/hierarchy.rs 30-140, 480-575; bauded/src/manager.rs 2195-2440, 2560-2690; bauded/src/api.rs 25-75, 183-208, 315-346; baude-core/src/testing.rs 380-720, 1455-1500; baude-core/src/session.rs 836-935; baude-core/src/meta.rs 2115-2290; baude-core/src/lifecycle.rs 398-415.
- `man git-config` (git 2.54.0): `credential.interactive`. `man ssh` (OpenSSH_10.5p1): `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE`.
- https://raw.githubusercontent.com/git/git/master/prompt.c: `git_prompt` askpass and terminal order.

### Secondary (MEDIUM confidence)
- https://git-scm.com/docs/git-ls-remote: `--symref`, `--exit-code`, pattern tail matching.
- https://git-scm.com/docs/git-remote: `set-head -a` semantics and the fetch-first requirement.
- https://github.com/git-ecosystem/git-credential-manager/blob/main/docs/faq.md and https://raw.githubusercontent.com/microsoft/Git-Credential-Manager-Core/master/docs/configuration.md: `GCM_INTERACTIVE`.

### Tertiary (LOW confidence)
- Web search summaries placing `credential.interactive` in git 2.47.0 (https://github.com/nesquena/hermes-webui/pull/8085, https://github.com/777genius/universal-agent-plugins/pull/671).

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH. No new dependencies; the libc/setsid idiom already exists in the repo.
- Architecture: HIGH for core resolution and call-site impact (read and grepped). MEDIUM for the add-vs-offline boundary and the refresh binding (A6, A7, Q-refresh need owner confirmation).
- Pitfalls: HIGH. The orphaned ssh, two-`ref:` lines, unconfigured remote as a path and dangling symref writes were all reproduced.

**Research date:** 2026-11-30
**Valid until:** 2026-12-30 (stable domain; recheck if the Linux gate image's git changes major behavior)
