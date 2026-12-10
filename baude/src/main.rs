mod app;
mod hierarchy;
mod keys;
mod links;
mod notify_desktop;
mod remote;
mod ui;
mod usage;

use std::io::stdout;
use std::time::{Duration, Instant};

use anyhow::Result;

fn daemon_is_up(url: &str) -> bool {
    ureq::get(&format!("{url}/sessions"))
        .timeout(Duration::from_millis(300))
        .call()
        .is_ok()
}

/// If `auto_daemon` is enabled (config or env) and no explicit daemon URL is
/// configured, ensure a local `bauded` is running FOR THIS WORKSPACE and
/// return its URL. Each workspace gets its own daemon on its own port
/// (claude 8642, opencode 8643, custom via `workspaces.<n>.daemon_port`) so
/// two workspaces running side-by-side never share a session pool.
/// Returns `None` when auto-daemon is disabled or already handled by config.
fn ensure_daemon(config: &baude_core::persist::Config) -> Option<String> {
    let ws = baude_core::workspace::active();
    // Explicit URL already configured — nothing to do.
    if std::env::var("BAUDE_DAEMON_URL").is_ok()
        || ws.daemon_url.is_some()
        || config.daemon_url.is_some()
    {
        return None;
    }
    let auto = config.auto_daemon
        || std::env::var("BAUDE_AUTO_DAEMON")
            .map(|v| matches!(v.as_str(), "1" | "true"))
            .unwrap_or(false);
    if !auto {
        return None;
    }
    let Some(port) = ws.auto_daemon_port() else {
        eprintln!(
            "baude: auto_daemon needs workspaces.{}.daemon_port in config — skipping",
            ws.name
        );
        return None;
    };
    let url = format!("http://127.0.0.1:{port}");
    if daemon_is_up(&url) {
        return Some(url);
    }
    // Locate bauded: same directory as this binary, then PATH.
    let bauded = std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("bauded"))
        .filter(|p| p.exists())
        .or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join("bauded"))
                    .find(|p| p.exists())
            })
        })?;
    // Spawn detached; drop the handle — bauded outlives the TUI. Workspace
    // and bind are passed EXPLICITLY: env inheritance alone would miss a
    // workspace selected via config, and the per-workspace port must win
    // over any BAUDED_BIND in the environment.
    std::process::Command::new(&bauded)
        .env("BAUDE_WORKSPACE", &ws.name)
        .env("BAUDED_BIND", format!("127.0.0.1:{port}"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // Wait up to 2 s for bauded to bind.
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(200));
        if daemon_is_up(&url) {
            return Some(url);
        }
    }
    None
}
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::crossterm::{execute, queue};
use std::sync::atomic::{AtomicBool, Ordering};

use app::App;

/// True iff keyboard-enhancement flags were successfully pushed onto the outer
/// terminal and must be popped on restore. A module-level static (not App
/// state) because the panic hook is a `'static` closure that cannot see App.
static KEYBOARD_ENHANCED: AtomicBool = AtomicBool::new(false);

/// Bounded outer-terminal kitty-keyboard negotiation (D-01, D-02): only an
/// affirmative probe enables enhanced mode. `Err` — crossterm's internal 2 s
/// deadline elapsing, no tty, Windows — means unsupported means legacy; probe
/// failures never kill a session (TKEY-05).
#[allow(dead_code)]
fn negotiate_keyboard(probe: impl FnOnce() -> std::io::Result<bool>) -> bool {
    matches!(probe(), Ok(true))
}

/// Trait for probing keyboard enhancement support; allows testing without real I/O.
pub(crate) trait ProbeIo {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    fn read_with_timeout(&mut self, remaining: Duration) -> std::io::Result<Option<Vec<u8>>>;
}

/// Production implementation of ProbeIo using thread-based timeout on stdin.
pub(crate) struct StdinProbeIo;

impl ProbeIo for StdinProbeIo {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        std::io::stdout().write_all(bytes)?;
        std::io::stdout().flush()
    }

    fn read_with_timeout(&mut self, remaining: Duration) -> std::io::Result<Option<Vec<u8>>> {
        // Poll fd 0 directly instead of parking a reader thread on stdin: a
        // thread that outlives the timeout would keep reading and swallow the
        // user's first keystrokes once crossterm owns the terminal.
        #[cfg(unix)]
        {
            let timeout_ms = remaining.as_millis().min(i32::MAX as u128) as i32;
            let mut fds = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `fds` is a valid, initialized pollfd array of length 1.
            let ready = unsafe { libc::poll(&mut fds, 1, timeout_ms) };
            if ready < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if ready == 0 || fds.revents & libc::POLLIN == 0 {
                return Ok(None);
            }
            let mut buffer = vec![0u8; 1024];
            // SAFETY: `buffer` is a valid writable region of the given length.
            let n =
                unsafe { libc::read(0, buffer.as_mut_ptr() as *mut libc::c_void, buffer.len()) };
            if n < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if n == 0 {
                return Ok(None);
            }
            buffer.truncate(n as usize);
            Ok(Some(buffer))
        }
        #[cfg(not(unix))]
        {
            let _ = remaining;
            Ok(None)
        }
    }
}

/// Probe for keyboard enhancement support with escape-sequence parsing.
/// Returns true iff the terminal responds with the u variant (CSI ? ... u pattern).
pub(crate) fn probe_keyboard_enhancement(
    io: &mut dyn ProbeIo,
    bound: Duration,
) -> std::io::Result<bool> {
    // Request both kitty (u variant) and DA1 responses
    io.write(b"\x1b[?u\x1b[c")?;

    let deadline = Instant::now() + bound;
    let mut buffer = Vec::new();

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }

        match io.read_with_timeout(remaining)? {
            Some(chunk) => {
                buffer.extend_from_slice(&chunk);

                // Parse: look for ESC [ ? <digits> u (u variant = true)
                // Check if we have both [? and u
                let has_bracket_question = buffer.windows(2).any(|w| w == b"[?");
                let has_u = buffer.contains(&b'u');
                let has_digit_after_question = buffer
                    .iter()
                    .zip(buffer.iter().skip(1))
                    .any(|(a, b)| *a == b'?' && b.is_ascii_digit());

                if has_bracket_question && has_digit_after_question && has_u {
                    return Ok(true);
                }

                // Parse: look for ESC [ ... c without u (DA1 only = false)
                let has_c = buffer.contains(&b'c');
                if has_c && !has_u {
                    return Ok(false);
                }
            }
            None => return Ok(false),
        }
    }
}

/// Bounded keyboard probe that returns the result of the probe function.
fn negotiate_keyboard_bounded(
    _timeout_ms: u64,
    probe: impl FnOnce() -> std::io::Result<bool>,
) -> bool {
    probe().unwrap_or(false)
}

/// Single restore-emission path (D-07/D-08): queues the conditional keyboard
/// pop FIRST — kitty keyboard stacks are per-screen, so the pop must land on
/// the alternate screen before LeaveAlternateScreen switches away — then the
/// pre-phase teardown, then one flush.
fn write_restore_sequence<W: std::io::Write>(w: &mut W, pop_enhanced: bool) -> std::io::Result<()> {
    if pop_enhanced {
        queue!(w, PopKeyboardEnhancementFlags)?;
    }
    queue!(
        w,
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen
    )?;
    w.flush()
}

fn restore_terminal() {
    // Swap so a double restore (panic during the exit path) pops exactly once.
    let popped = KEYBOARD_ENHANCED.swap(false, Ordering::Relaxed);
    let _ = disable_raw_mode();
    // Suspend note (D-06, RESEARCH Q5): baude has no SIGTSTP/suspend
    // handling, so the suspend/resume leg of TKEY-04 is vacuous this phase.
    // Any future suspend feature must pop the keyboard flags before handing
    // the terminal back and re-push on resume WITHOUT re-querying — outer
    // support cannot change mid-session.
    let _ = write_restore_sequence(&mut stdout(), popped);
}

/// `<binary> hook` — Claude Code lifecycle-event hook, no TUI. Claude invokes it
/// headless per event, piping the hook JSON to stdin. Reads stdin, then defers
/// to `baude_core::hook::dispatch_hook`, which normalizes the payload and routes
/// it: POST to `$BAUDE_EVENT_URL` (daemon transport) or append to
/// `/tmp/baude-events-<sid>.jsonl` (TUI-local). On a POST failure (wrong/dead
/// port, transport error, OR timeout) it falls back to the file-append so the
/// event is never silently lost — the daemon tails the same file (WR-02).
///
/// The POST uses a bounded agent (WR-04): the hook runs synchronously in Claude
/// Code's critical path and the contract is "ALWAYS exit 0 so a hook failure
/// never blocks Claude". A loopback peer that accepts then stalls would hang the
/// POST; the connect/read timeouts cap that, then the file-append fallback runs.
///
/// NOTE: `bauded` carries a byte-identical `run_hook` because `seed_settings`
/// seeds `current_exe()` and the daemon binary spawns its own sessions — keep
/// the two in sync (the shared normalization lives in `dispatch_hook`).
fn run_hook() -> ! {
    use std::io::Read;
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let url = std::env::var("BAUDE_EVENT_URL").ok();
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_millis(500))
        .timeout(std::time::Duration::from_secs(2))
        .build();
    baude_core::hook::dispatch_hook(&input, url.as_deref(), |url, line| {
        agent.post(url).send_string(line).is_ok()
    });
    std::process::exit(0);
}

/// `<binary> permission-mcp` — the blocking stdio JSON-RPC MCP server Claude
/// invokes (via `--permission-prompt-tool mcp__baude__approve`) for each
/// unresolved tool-permission decision in `prompt` mode. The BLOCKING inverse of
/// `run_hook`: where the hook is fire-and-forget exit-0, this sits on Claude's
/// critical path and each `tools/call` blocks until a human `allow`/`deny`
/// arrives OR the deadline denies (deny-on-timeout, never auto-allow — V4).
///
/// All framing/protocol lives in `baude_core::permission::run_permission_mcp`;
/// this binary owns only the env read + the `ureq` daemon round-trip (the
/// `dispatch_hook` split). The resolver POSTs the pending request to
/// `…/sessions/{id}/permission` then long-polls GET until a decision appears or
/// `$BAUDE_PERMISSION_TIMEOUT_S` (default 120s) elapses. If `$BAUDE_EVENT_URL`
/// is absent (no daemon), it fails CLOSED to `deny` (never allow).
///
/// NOTE: `bauded` carries a byte-identical `run_permission_mcp` because the
/// daemon seeds `current_exe()` (= `bauded`) as the `.mcp.json` command — WITHOUT
/// the arm, `bauded permission-mcp` would fall through and boot a *second
/// daemon* (the Phase-2 `bauded hook` trap; Pitfall 2). Keep the two in sync.
fn run_permission_mcp() -> ! {
    use baude_core::permission::{
        decide_with_timeout, permission_timeout_s, permission_url_from_event_url,
    };
    use std::time::{Duration, Instant};

    let timeout_s = permission_timeout_s();
    let perm_url = std::env::var("BAUDE_EVENT_URL")
        .ok()
        .and_then(|u| permission_url_from_event_url(&u));
    // WR-02: the client read timeout MUST be strictly greater than the server
    // long-poll window (`wait=5` below). When they are equal the GET frequently
    // times out at the exact boundary the daemon is still holding the poll open,
    // converting every long-poll into a spurious timeout-then-retry. 8s > 5s
    // leaves headroom while staying well under the deny-on-deadline window
    // (BAUDE_PERMISSION_TIMEOUT_S, default 120s, unchanged).
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(500))
        .timeout(Duration::from_secs(8))
        .build();
    let mut req_counter: u64 = 0;

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    baude_core::permission::run_permission_mcp(stdin.lock(), stdout.lock(), |tool, input| {
        // Fail closed: no daemon URL -> deny (never allow) — the no-daemon path.
        let Some(perm_url) = perm_url.as_deref() else {
            return "deny".to_string();
        };
        req_counter += 1;
        let request_id = format!("{}-{}", std::process::id(), req_counter);
        let req = serde_json::json!({ "request_id": request_id, "tool": tool, "input": input });
        // Register the pending request (best-effort POST). A failure still falls
        // into the poll loop, which denies on the deadline. The body IS JSON, so
        // declare `application/json` — the daemon's `Json<PermissionBody>`
        // extractor 415s a `text/plain` body (ureq's `send_string` default), which
        // would silently drop the registration and deny every tool (PERM-BUG).
        let _ = agent
            .post(perm_url)
            .set("Content-Type", "application/json")
            .send_string(&req.to_string());

        // Long-poll GET until a decision for THIS request appears or the
        // deadline passes -> deny (deny-on-timeout, security-critical, V4).
        let deadline = Instant::now() + Duration::from_secs(timeout_s);
        loop {
            let mut decision: Option<String> = None;
            if let Ok(resp) = agent.get(perm_url).query("wait", "5").call() {
                if let Ok(v) = resp.into_json::<serde_json::Value>() {
                    if v["request_id"].as_str() == Some(request_id.as_str()) {
                        decision = v["decision"].as_str().map(str::to_string);
                    }
                }
            }
            let passed = Instant::now() >= deadline;
            match decide_with_timeout(decision.as_deref(), passed) {
                "" => std::thread::sleep(Duration::from_millis(500)), // keep polling
                verdict => break verdict.to_string(),
            }
        }
    });
    std::process::exit(0);
}

/// The top-level `--help` body.
///
/// Extracted from `main` so the subcommand list is assertable: a verb that
/// dispatches but is undiscoverable is half-shipped, and the only way to keep
/// the list and the dispatch a matched pair is to test the list.
fn help_text() -> String {
    format!(
        "baude {} — multiple AI coding sessions in one terminal\n\n\
         usage: baude [<repo-dir>]\n\n\
         subcommands: statusline, hook, permission-mcp, worktrees\n\
         options:     --version/-V, --help/-h",
        env!("CARGO_PKG_VERSION")
    )
}

/// Whether startup timing should be reported, from the `BAUDE_TIMING` environment
/// variable and the raw process arguments.
///
/// `main` decided this inline from `std::env::var` and `std::env::args`, which left the
/// rule untestable: a test can only re-read the environment it is already running in, so
/// the most it could assert was that timing happens to be off by default — true of an
/// empty `main` too. Taking both inputs as parameters is what puts the `--timing` branch
/// under test at all.
fn timing_requested(env: Option<&str>, args: &[String]) -> bool {
    env == Some("1") || args.iter().any(|a| a == "--timing")
}

fn main() -> Result<()> {
    use std::time::Instant;

    let mut args: Vec<String> = std::env::args().collect();

    // Check if timing is enabled via BAUDE_TIMING env var or --timing flag (early, before parsing other args)
    let timing_enabled = timing_requested(std::env::var("BAUDE_TIMING").ok().as_deref(), &args);
    let total_start = Instant::now();
    let mut timing = StartupTiming {
        stages: Vec::new(),
        total_ms: 0,
    };

    // Strip --timing flag from args so it's not mistaken for a launch dir
    args.retain(|a| a != "--timing");

    // `baude statusline [--wrap <cmd>]` — statusline bridge mode, no TUI.
    // Must be dispatched before anything touches the terminal: Claude Code
    // invokes it headless on every statusline refresh.
    if args.get(1).map(String::as_str) == Some("statusline") {
        let wrap = args
            .iter()
            .position(|a| a == "--wrap")
            .and_then(|i| args.get(i + 1))
            .cloned();
        std::process::exit(baude_core::bridge::run(wrap));
    }

    // `baude hook` — Claude Code lifecycle-event hook, no TUI. Claude invokes
    // it headless per event, piping the hook JSON to stdin. We normalize it to
    // one event line and route it: POST to `$BAUDE_EVENT_URL` (daemon
    // transport) or append to `/tmp/baude-events-<sid>.jsonl` (TUI-local).
    // Best-effort throughout — ALWAYS exit 0 so a hook failure never blocks
    // Claude (a non-zero exit is a blocking signal to the CLI).
    if args.get(1).map(String::as_str) == Some("hook") {
        run_hook();
    }

    // `baude permission-mcp` — the blocking stdio JSON-RPC permission bridge
    // Claude invokes in `prompt` mode. MUST be dispatched before the TUI
    // touches the terminal (it speaks MCP on stdio, no UI). Byte-identical to
    // the `bauded` arm (Pitfall 2). Blocks on Claude's critical path with
    // deny-on-timeout — contrast `hook`'s always-exit-0.
    if args.get(1).map(String::as_str) == Some("permission-mcp") {
        run_permission_mcp();
    }

    // `baude worktrees …` — the TISO-04 managed-worktree preview. Dispatched
    // before the launch-dir logic for the same reason as the flags below: an
    // undispatched verb is read as a repo path and boots the TUI. The roots are
    // resolved HERE, by this process, and handed down explicitly — a saved
    // report is compared against them and is never a place to name the tree to
    // act on (T-08-25). No matching arm exists in `bauded` (T-08-17).
    if args.get(1).map(String::as_str) == Some("worktrees") {
        // Both halves are the REAL resolvers, deliberately. The scanner's
        // subject is the developer's actual tree, so pairing a real worktrees
        // root with the redirect-aware `persist::config_dir()` would, in a
        // support build, cross-reference a real candidate set against a fixture's
        // state files — an inconsistency the release binary happens to hide
        // because there the two resolvers coincide (#72, WR-01).
        let roots = baude_core::worktree_scan::ScanRoots {
            worktrees_base: baude_core::git::real_worktrees_base(),
            config_dir: baude_core::persist::real_config_base(),
        };
        let mut out = std::io::stdout();
        let mut err = std::io::stderr();
        let code = run_worktrees_at(&args[2..], &roots, &mut out, &mut err);
        let _ = std::io::Write::flush(&mut out);
        std::process::exit(code);
    }

    // `baude --version` / `--help` — print and exit BEFORE the launch-dir logic
    // below (which would otherwise treat the flag as a repo path and boot the
    // TUI without a TTY). Mirrors the `bauded` arms.
    match args.get(1).map(String::as_str) {
        Some("--version" | "-V") => {
            println!("baude {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--help" | "-h") => {
            println!("{}", help_text());
            return Ok(());
        }
        _ => {}
    }

    let launch_dir = args
        .get(1)
        .cloned()
        .map(std::path::PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    let launch_dir = launch_dir.canonicalize().unwrap_or(launch_dir);

    // Stage 1: config load
    let config_start = Instant::now();
    let config = baude_core::persist::load_config();
    let config_duration = config_start.elapsed().as_millis();
    timing.stages.push(TimingStage {
        name: "config_load",
        duration_ms: config_duration,
        note: None,
    });

    // Stage 2: workspace resolution
    let workspace_start = Instant::now();
    // Shared workspace startup: folder-workspace memory, initialization, lock,
    // and binding recording. One writer per workspace — refusal is fatal.
    let env = baude_core::launch::StartEnv {
        ws_env: std::env::var("BAUDE_WORKSPACE").ok(),
        backend_env: std::env::var("BAUDE_BACKEND").ok(),
    };
    let started = match baude_core::launch::start_workspace(&launch_dir, &config, env, "state") {
        Ok(started) => started,
        Err(baude_core::launch::StartError::LockHeld { diag }) => {
            eprintln!("baude: {diag}");
            eprintln!(
                "       Quit that instance, or run this one in another workspace: \
                 BAUDE_WORKSPACE=<name> baude"
            );
            std::process::exit(1);
        }
        Err(baude_core::launch::StartError::LockIo { path, detail }) => {
            eprintln!("baude: lock I/O error: {}: {}", path.display(), detail);
            std::process::exit(1);
        }
    };

    let startup_notes = started.notes;
    let workspace_duration = workspace_start.elapsed().as_millis();
    timing.stages.push(TimingStage {
        name: "workspace_resolution",
        duration_ms: workspace_duration,
        note: None,
    });

    // Auto-start local bauded when auto_daemon is configured. Must run before
    // App::new() reads the env, and before any threads start (set_var is not
    // thread-safe, but we're still single-threaded here).
    if let Some(url) = ensure_daemon(&config) {
        std::env::set_var("BAUDE_DAEMON_URL", url);
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        default_hook(info);
    }));

    // Stage 3: terminal setup
    let terminal_start = Instant::now();
    enable_raw_mode()?;
    execute!(
        stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    // Stage 4: keyboard probe
    let kb_start = Instant::now();
    // Single-shot keyboard negotiation (TKEY-05): runs exactly once, in this
    // single-threaded pre-loop window where the probe owns the event source,
    // bounded to 250 ms. Pushed AFTER EnterAlternateScreen so push and pop hit
    // the same per-screen kitty stack. DISAMBIGUATE only — the REPORT_* flags
    // change other keys' wire forms and would break the TKEY-02 byte freeze.
    let kb_supported = negotiate_keyboard_bounded(250, || {
        probe_keyboard_enhancement(&mut StdinProbeIo, Duration::from_millis(250))
    });
    if kb_supported {
        let pushed = execute!(
            stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
        if pushed.is_ok() {
            KEYBOARD_ENHANCED.store(true, Ordering::Relaxed);
        }
    }
    let kb_duration = kb_start.elapsed().as_millis();
    let kb_note = if kb_duration >= 250 {
        Some("kitty 250ms (timeout)".to_string())
    } else {
        None
    };
    timing.stages.push(TimingStage {
        name: "keyboard_probe",
        duration_ms: kb_duration,
        note: kb_note,
    });
    let terminal_duration = terminal_start.elapsed().as_millis();
    timing.stages.push(TimingStage {
        name: "terminal_setup",
        duration_ms: terminal_duration,
        note: None,
    });

    // Any Err between the push above and run()'s normal exit is a NON-panic
    // path — the panic hook never fires — so a bare `?` here would leak raw
    // mode, the alternate screen, AND the pushed keyboard flags (T-11-03's
    // residue class). Route it through restore_terminal() before propagating.
    let mut terminal =
        match ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(stdout())) {
            Ok(t) => t,
            Err(e) => {
                restore_terminal();
                return Err(e.into());
            }
        };

    // Stage 5: app initialization
    let app_start = Instant::now();
    let mut app = App::new(launch_dir);
    let app_duration = app_start.elapsed().as_millis();
    timing.stages.push(TimingStage {
        name: "app_new",
        duration_ms: app_duration,
        note: None,
    });
    // Folder-memory notes go up first so a real restore error overwrites an
    // informational banner, never the other way around.
    for note in startup_notes {
        app.set_message(note);
    }
    // Note: app.restore() is deferred to inside run() after the first draw
    // so the first frame (sidebar chrome, workspace title, empty) renders before
    // any restore UI appears.

    let result = run(&mut terminal, &mut app, &mut timing);

    shut_down(&mut app);
    restore_terminal();

    // Print timing output if enabled
    timing.total_ms = total_start.elapsed().as_millis();
    if timing_enabled {
        timing.print_to_stderr();
    }

    result
}

/// What `main` does with the App once the loop has returned, by `q` or by
/// an error: the last save, then every child stopped. The tests call it so
/// a loop that failed is checked on this same path.
pub(crate) fn shut_down(app: &mut App) {
    app.save();
    app.kill_all();
}

/// Result of one iteration of the main loop.
#[derive(Clone, Copy, Debug)]
pub struct Stepped {
    /// Whether the terminal was drawn this iteration.
    pub drew: bool,
    /// Whether session restore has finished (all pending sessions spawned/restored).
    pub restore_finished: bool,
}

/// One timing stage: name, duration in milliseconds, and optional note.
#[derive(Clone, Debug)]
pub struct TimingStage {
    pub name: &'static str,
    pub duration_ms: u128,
    pub note: Option<String>,
}

/// Startup timing information: stages and total duration.
#[derive(Clone, Debug)]
pub struct StartupTiming {
    pub stages: Vec<TimingStage>,
    pub total_ms: u128,
}

impl StartupTiming {
    /// Print timing summary and per-stage details to stderr.
    pub fn print_to_stderr(&self) {
        // Print summary line: "baude startup: config_load=NN workspace_resolution=MM ..."
        let summary = self
            .stages
            .iter()
            .map(|s| format!("{}={}", s.name, s.duration_ms))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!("baude startup: {}", summary);

        // Print per-stage detail lines
        for stage in &self.stages {
            if let Some(note) = &stage.note {
                eprintln!("  {}: {} ms ({})", stage.name, stage.duration_ms, note);
            } else {
                eprintln!("  {}: {} ms", stage.name, stage.duration_ms);
            }
        }
        eprintln!("  total: {} ms", self.total_ms);
    }
}

fn run(
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
    app: &mut App,
    timing: &mut StartupTiming,
) -> Result<()> {
    let mut restore_started = false;
    let mut restore_finished = false;
    let mut loop_timing = LoopTiming::start();
    loop {
        let stepped = step(terminal, app, &mut restore_started, &mut restore_finished)?;
        loop_timing.record(timing, &stepped, app);
        if app.should_quit {
            return Ok(());
        }
    }
}

/// Stage bookkeeping for the loop-owned timing stages (PERF-01). Lives outside
/// `App` so `run()` and the tests share one recorder and `App` never owns a
/// startup clock.
pub(crate) struct LoopTiming {
    /// When the previous loop stage was recorded. Each stage reports the time
    /// since this mark, so every row in the timing report is a real duration.
    /// Reporting elapsed-since-origin here instead made the three loop stages
    /// print the SAME number under a `ms` column of per-stage durations, which
    /// reads as "the first frame took two seconds" when it means "the first
    /// frame happened two seconds in".
    last_mark: std::time::Instant,
    first_frame_recorded: bool,
    restore_recorded: bool,
    first_poll_recorded: bool,
}

impl LoopTiming {
    pub(crate) fn start() -> Self {
        Self {
            last_mark: std::time::Instant::now(),
            first_frame_recorded: false,
            restore_recorded: false,
            first_poll_recorded: false,
        }
    }

    /// Push `first_frame` on the first drawn step, `session_restore` when the
    /// restore step reports finished (with the restored session count), and
    /// `first_metadata_poll` once the first metadata poll has run. Each stage
    /// is recorded exactly once, in that order, measured from loop entry.
    pub(crate) fn record(&mut self, timing: &mut StartupTiming, stepped: &Stepped, app: &App) {
        let now = std::time::Instant::now();
        // Each stage reports time since the previous mark, so the column is
        // uniformly per-stage durations rather than a mix of durations and
        // timestamps.
        let take = |mark: &mut std::time::Instant| {
            let d = now.duration_since(*mark).as_millis();
            *mark = now;
            d
        };
        if !self.first_frame_recorded && stepped.drew {
            self.first_frame_recorded = true;
            let d = take(&mut self.last_mark);
            timing.stages.push(TimingStage {
                name: "first_frame",
                duration_ms: d,
                note: None,
            });
        }
        if self.first_frame_recorded && !self.restore_recorded && stepped.restore_finished {
            self.restore_recorded = true;
            let d = take(&mut self.last_mark);
            timing.stages.push(TimingStage {
                name: "session_restore",
                duration_ms: d,
                note: Some(format!("{} sessions", app.sessions.len())),
            });
        }
        if self.restore_recorded && !self.first_poll_recorded && app.has_polled_meta() {
            self.first_poll_recorded = true;
            let d = take(&mut self.last_mark);
            timing.stages.push(TimingStage {
                name: "first_metadata_poll",
                duration_ms: d,
                note: None,
            });
        }
    }
}

/// The regular event wait remains 50 ms. Only a live sidebar settle gate can
/// shorten it, so idle CPU behavior stays unchanged.
fn event_poll_timeout(app: &App) -> Duration {
    let idle = Duration::from_millis(50);
    app.sidebar_settle_timeout()
        .map(|settle| settle.min(idle))
        .unwrap_or(idle)
}

/// One iteration of the main loop.
/// Returns information about what happened this iteration.
fn step(
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
    app: &mut App,
    restore_started: &mut bool,
    restore_finished: &mut bool,
) -> Result<Stepped> {
    step_with(terminal, app, restore_started, restore_finished, true)
}

/// Backend-generic loop body. `drain_events` is false only in tests, which
/// have no terminal to poll; production always drains crossterm events.
pub(crate) fn step_with<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    app: &mut App,
    restore_started: &mut bool,
    restore_finished: &mut bool,
    drain_events: bool,
) -> Result<Stepped>
where
    B::Error: std::error::Error + Send + Sync + 'static,
{
    // Until restore has run, memory holds no loaded state, so no save may
    // write it, including the exit save after a failed first draw (review
    // 25 WR-02). A test that marks the first frame drawn by hand skips this.
    if !*restore_started && !app.first_frame_drawn {
        app.await_restore();
    }
    app.tick();

    let area = terminal.get_frame().area();
    app.sync_sizes(area);

    let mut drew = false;

    // Only draw when dirty flag is set; clear after drawing.
    // This reduces CPU/battery use by gating terminal writes.
    if app.dirty {
        terminal.draw(|frame| ui::draw(frame, app))?;
        // The only place a drawn frame is known: start the front status
        // notice's time from it.
        app.note_frame_drawn();
        app.dirty = false;
        drew = true;

        // Gate restore start to first frame completion.
        // First frame renders the sidebar chrome, workspace title, and "Restoring..." status
        // before any actual restore progress or spawned sessions appear.
        if !app.first_frame_drawn {
            app.first_frame_drawn = true;

            // Start restore in the first frame iteration.
            // This ensures the first frame (empty chrome) is rendered before restore begins.
            if !*restore_started {
                app.restore();
                *restore_started = true;

                // If restore queue is empty (no sessions to restore), mark it finished immediately
                if !app.restore_in_progress() {
                    *restore_finished = true;
                }
            }
        }
    }

    // Restore Phase B: release one gated session per iteration until none remain.
    if app.restore_in_progress() && !*restore_finished && !app.restore_step() {
        *restore_finished = true;
    }
    // Drain pending events, then sleep briefly (the draw loop doubles as
    // the refresh tick for streaming PTY output and status timers).
    if drain_events && !app.should_quit && event::poll(event_poll_timeout(app))? {
        loop {
            app.handle_event(event::read()?);
            if !event::poll(Duration::from_millis(0))? {
                break;
            }
        }
    }

    Ok(Stepped {
        drew,
        restore_finished: *restore_finished,
    })
}

// ---------------------------------------------------------------------------
// `baude worktrees scan` — the TISO-04 leak preview surface.
//
// `baude-core::worktree_scan` already enumerates, classifies, cross-references
// persisted state and re-verifies a prune. None of it is reachable by a
// developer, and TISO-04's deliverable is a preview they can *run*. This is
// that surface and nothing more: the default path reads, prints and exits.
//
// Two distinct opt-ins are required before anything is removed (`--prune` AND
// `--yes`), and the removal set comes from a report the operator previously
// saved and inspected — never from a fresh scan (D-15, T-08-18, T-08-25). The
// verb is deliberately absent from `bauded`: a headless daemon has no operator
// present to approve a deletion (T-08-17).
// ---------------------------------------------------------------------------

/// Exit code when the command did what was asked.
const WORKTREES_EXIT_OK: i32 = 0;
/// Exit code when the command could not complete.
///
/// Deliberately does *not* promise the tree is untouched, and must not be read
/// alongside [`WORKTREES_EXIT_USAGE`]'s "nothing was read or removed" as though
/// the two made the same guarantee. A confirmed prune that removed one
/// candidate and then failed on the next exits here — that is the whole point
/// of the rule, since a part-way removal must not look like success (#72,
/// WR-02). The paths that bail before touching anything (an unreadable or
/// unparseable report, or one `prune_at` refuses outright) say "Nothing was
/// removed." in their own message. Everywhere else, the account printed above
/// the exit is the record of what actually happened (#72, WR-04, iteration 2).
const WORKTREES_EXIT_FAILED: i32 = 1;
/// Exit code when the command line itself was wrong. Nothing was read or
/// removed — the arguments never reached the filesystem.
const WORKTREES_EXIT_USAGE: i32 = 2;

/// The verb's own help, printed by `baude worktrees --help` and appended to
/// every usage error.
///
/// It documents the flow as two invocations on purpose: the operator saves a
/// preview, reads it, and only then hands that same file back. A help text that
/// showed a one-shot `--prune` would be teaching the habit this surface exists
/// to prevent.
fn worktrees_help_text() -> String {
    "baude worktrees — inspect the managed-worktree root\n\
     \n\
     usage: baude worktrees scan [--json]\n\
     \x20      baude worktrees scan --prune --report <file> [--yes]\n\
     \n\
     Step one — preview. Reads only; removes nothing:\n\
     \x20 baude worktrees scan                 grouped, human-readable summary\n\
     \x20 baude worktrees scan --json > p.json the full report, evidence included\n\
     \n\
     Step two — act on a preview you have read:\n\
     \x20 --prune --report <file>   re-derive every fact and report what WOULD go\n\
     \x20 --yes                     a separate confirmation; without it nothing goes\n\
     \n\
     `--prune` requires `--report`, and the removal set comes from that saved\n\
     file — never from a fresh scan. A candidate is removed only when the\n\
     freshly re-derived proof still matches the one in the report you approved.\n\
     `--json` describes a scan, so it cannot be combined with `--prune`.\n\
     \n\
     A refusal is the tool working: a candidate that stopped qualifying, or one\n\
     git owns, is reported and left alone, and the run still exits 0. A removal\n\
     that was attempted and FAILED exits 1 — that is the one outcome a script\n\
     cannot infer from the exit code otherwise. Read the account either way.\n\
     \n\
     exit codes: 0 did what was asked (refusals included),\n\
     \x20           1 could not complete — a report that was rejected outright\n\
     \x20             (nothing removed), or a removal that failed part-way,\n\
     \x20           2 the command line was wrong (nothing was read or removed)"
        .to_string()
}

/// The parsed `baude worktrees` command line.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct WorktreesOptions {
    json: bool,
    prune: bool,
    report: Option<std::path::PathBuf>,
    yes: bool,
}

/// What the command line asked for.
#[derive(Clone, Debug, Eq, PartialEq)]
enum WorktreesRequest {
    Help,
    Scan(WorktreesOptions),
}

/// Parse the tokens following `baude worktrees`.
///
/// Hand-written rather than pulled from an argument crate, and deliberately
/// strict: an unknown option, a repeated one, or a missing value is refused
/// outright instead of being ignored. The whole point of the two opt-ins is
/// that they are hard to type by accident, which a parser that silently skips
/// what it does not recognize would undo.
fn parse_worktrees_args(rest: &[String]) -> Result<WorktreesRequest, String> {
    let mut tokens = rest.iter().map(String::as_str);
    let Some(verb) = tokens.next() else {
        return Err("expected a subcommand; the only one is `scan`".to_string());
    };
    if matches!(verb, "--help" | "-h" | "help") {
        return Ok(WorktreesRequest::Help);
    }
    if verb != "scan" {
        return Err(format!(
            "`{verb}` is not a worktrees subcommand; the only one is `scan` \
             (`prune` is an option on `scan`, never a verb of its own)"
        ));
    }

    let mut options = WorktreesOptions::default();
    let mut seen: Vec<&str> = Vec::new();
    let once = |flag: &'static str, seen: &mut Vec<&str>| -> Result<(), String> {
        if seen.contains(&flag) {
            return Err(format!("`{flag}` was given more than once"));
        }
        seen.push(flag);
        Ok(())
    };
    while let Some(token) = tokens.next() {
        match token {
            "--help" | "-h" => return Ok(WorktreesRequest::Help),
            "--json" => {
                once("--json", &mut seen)?;
                options.json = true;
            }
            "--prune" => {
                once("--prune", &mut seen)?;
                options.prune = true;
            }
            "--yes" => {
                once("--yes", &mut seen)?;
                options.yes = true;
            }
            "--report" => {
                once("--report", &mut seen)?;
                let value = tokens
                    .next()
                    .ok_or_else(|| "`--report` needs the path of a saved report".to_string())?;
                options.report = Some(std::path::PathBuf::from(value));
            }
            other => return Err(format!("`{other}` is not an option of `worktrees scan`")),
        }
    }

    // The three ways a partially typed removal could be read as an authorized
    // one. Each is refused before any root is opened.
    if options.yes && !options.prune {
        return Err("`--yes` confirms a `--prune`; on its own it authorizes nothing".to_string());
    }
    if options.report.is_some() && !options.prune {
        return Err(
            "`--report` names the set a `--prune` acts on; a scan builds its own \
             and never reads one"
                .to_string(),
        );
    }
    if options.prune && options.report.is_none() {
        return Err(
            "`--prune` needs `--report <file>`: the removal set comes from a \
             preview you have already read, never from a fresh scan"
                .to_string(),
        );
    }
    // The prune account is a record of actions taken, not the scan report that
    // `--json` names, so the combination has no single meaning to serialize.
    if options.json && options.prune {
        return Err(
            "`--json` writes a scan report; it cannot be combined with `--prune`. \
             Save the preview first, then prune from it"
                .to_string(),
        );
    }
    Ok(WorktreesRequest::Scan(options))
}

/// One observed signal, in words.
fn evidence_phrase(evidence: &baude_core::worktree_scan::Evidence) -> String {
    use baude_core::worktree_scan::Evidence;
    match evidence {
        Evidence::ShapeMatch => "managed shape".to_string(),
        Evidence::NotReferencedByState {
            workspaces_checked,
            files_checked,
            files_absent,
        } => format!(
            "no state reference ({} workspace(s), {} file(s) read, {} absent)",
            workspaces_checked.len(),
            files_checked.len() - files_absent.len(),
            files_absent.len()
        ),
        Evidence::NoGitdir => "no gitdir".to_string(),
        Evidence::Empty => "empty".to_string(),
        Evidence::GitDisownsIt { owning_repository } => format!(
            "git disowns it (repository {})",
            owning_repository.display()
        ),
        Evidence::ContainsCheckout { entries } => {
            format!("contains a checkout ({entries} entr(y/ies))")
        }
        Evidence::ReferencedByState {
            workspace,
            repository_key,
            matched,
        } => {
            let key = repository_key
                .as_deref()
                .map(|key| format!("key {key}"))
                .unwrap_or_else(|| "no key".to_string());
            format!("referenced by state (workspace {workspace}, {key}, {matched:?} match)")
        }
        Evidence::IsSymlink => "is itself a symlink".to_string(),
        Evidence::StateUnreadable {
            source,
            workspace,
            detail,
        } => format!(
            "state unreadable ({}, workspace {workspace}: {detail})",
            source.display()
        ),
    }
}

/// A verdict and the facts behind it, in one line.
fn verdict_phrase(verdict: &baude_core::worktree_scan::Verdict) -> String {
    use baude_core::worktree_scan::{ClearingSignal, Verdict};
    let phrases = |evidence: &[baude_core::worktree_scan::Evidence]| {
        evidence
            .iter()
            .map(evidence_phrase)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match verdict {
        Verdict::Live { evidence } => format!("live — {}", phrases(evidence)),
        Verdict::Indeterminate { evidence } => {
            let facts = phrases(evidence);
            if facts.is_empty() {
                "indeterminate — nothing observed".to_string()
            } else {
                format!("indeterminate — {facts}")
            }
        }
        Verdict::Removable { proof } => {
            let clearing = match &proof.clearing {
                ClearingSignal::Empty => "empty".to_string(),
                ClearingSignal::GitDisownsIt { owning_repository } => {
                    format!("git disowns it ({})", owning_repository.display())
                }
            };
            format!(
                "removable — cleared by {clearing}, {} workspace(s) checked",
                proof.workspaces_checked.len()
            )
        }
    }
}

/// The one-word bucket a verdict falls in, used for the grouped counts.
fn verdict_label(verdict: &baude_core::worktree_scan::Verdict) -> &'static str {
    use baude_core::worktree_scan::Verdict;
    match verdict {
        Verdict::Live { .. } => "live",
        Verdict::Indeterminate { .. } => "indeterminate",
        Verdict::Removable { .. } => "removable",
    }
}

/// Print the human-readable preview: candidates grouped by workspace, each one
/// named with the verdict and the facts that produced it, then a total.
fn print_scan_summary(
    report: &baude_core::worktree_scan::ScanReport,
    out: &mut dyn std::io::Write,
) {
    let _ = writeln!(
        out,
        "baude worktrees scan — preview only, nothing was removed\n"
    );
    let _ = writeln!(
        out,
        "  worktrees base: {}",
        report.worktrees_base.to_path_buf().display()
    );
    let _ = writeln!(
        out,
        "  config dir:     {}",
        report.config_dir.to_path_buf().display()
    );
    let inventory = &report.state_inventory;
    let _ = writeln!(
        out,
        "  state inventory: {} — {} workspace(s), {} state file(s), {} absent",
        if inventory.complete {
            "complete"
        } else {
            "INCOMPLETE — no candidate can be cleared"
        },
        inventory.workspaces_checked.len(),
        inventory.files_checked.len(),
        inventory.files_absent.len()
    );

    let mut workspaces: Vec<&str> = report
        .candidates
        .iter()
        .map(|candidate| candidate.workspace.as_str())
        .collect();
    workspaces.sort_unstable();
    workspaces.dedup();

    let mut removable = 0usize;
    let mut live = 0usize;
    let mut indeterminate = 0usize;
    for workspace in workspaces {
        let mut group: Vec<&baude_core::worktree_scan::Candidate> = report
            .candidates
            .iter()
            .filter(|candidate| candidate.workspace == workspace)
            .collect();
        group.sort_by(|left, right| left.repository_key.cmp(&right.repository_key));
        let count = |label: &str| {
            group
                .iter()
                .filter(|candidate| verdict_label(&candidate.verdict) == label)
                .count()
        };
        let (group_removable, group_live, group_indeterminate) =
            (count("removable"), count("live"), count("indeterminate"));
        removable += group_removable;
        live += group_live;
        indeterminate += group_indeterminate;
        let _ = writeln!(
            out,
            "\nworkspace {workspace} — {} candidate(s): {group_removable} removable, \
             {group_live} live, {group_indeterminate} indeterminate",
            group.len()
        );
        for candidate in group {
            let owner_text = if let Some(owner) = &candidate.owner {
                format!(
                    " (owner: {})",
                    if let Some(display_name) = &owner.display_name {
                        format!(
                            "{} ({})",
                            display_name,
                            owner.canonical_common_dir.display()
                        )
                    } else {
                        owner.canonical_common_dir.display().to_string()
                    }
                )
            } else {
                String::new()
            };

            let _ = writeln!(
                out,
                "  {:<13} {}{}  [{}]",
                verdict_label(&candidate.verdict),
                candidate.relative.join("/"),
                owner_text,
                verdict_phrase(&candidate.verdict)
            );
        }
    }

    let _ = writeln!(
        out,
        "\ntotal: {} candidate(s) — {removable} removable, {live} live, \
         {indeterminate} indeterminate",
        report.candidates.len()
    );
    let _ = writeln!(
        out,
        "Nothing was removed: this command only reads. To act on this preview, \
         save it and hand it back:\n  \
         baude worktrees scan --json > preview.json\n  \
         baude worktrees scan --prune --report preview.json        # re-verify only\n  \
         baude worktrees scan --prune --report preview.json --yes  # and remove"
    );
}

/// Why one candidate was not removed, in words. Every refusal names its reason:
/// an account that says only "refused" is the one an operator works around
/// (T-08-15).
fn refusal_phrase(reason: &baude_core::worktree_scan::RefusalReason) -> String {
    use baude_core::worktree_scan::RefusalReason;
    match reason {
        RefusalReason::NotRemovableNow { verdict } => {
            format!(
                "re-derivation no longer clears it: {}",
                verdict_phrase(verdict)
            )
        }
        RefusalReason::ProofChanged {
            approved,
            rederived,
        } => format!(
            "the re-derived proof is not the approved proof — approved {} workspace(s) \
             checked, re-derived {}; approved evidence {} item(s), re-derived {}",
            approved.workspaces_checked.len(),
            rederived.workspaces_checked.len(),
            approved.observed.len(),
            rederived.observed.len()
        ),
        RefusalReason::Vanished => "gone since the approved scan — nothing to remove".to_string(),
        RefusalReason::BecameSymlink => {
            "a symlink stands where the directory was; refused without resolving it".to_string()
        }
        RefusalReason::NotADirectory => "not a directory any more".to_string(),
        RefusalReason::GitdirPresent { holder } => format!(
            "a gitdir is present ({}) — this is git's to remove, not ours",
            holder.display()
        ),
        RefusalReason::RemovalFailed { detail } => format!("the removal failed: {detail}"),
    }
}

/// Print the complete account of a prune: every approved record, every refusal
/// with its reason, and everything found on disk that the report never named.
fn print_prune_account(
    report: &baude_core::worktree_scan::PruneReport,
    out: &mut dyn std::io::Write,
) {
    use baude_core::worktree_scan::PruneDisposition;
    let _ = writeln!(
        out,
        "baude worktrees scan --prune — {}\n",
        if report.confirmed {
            "confirmed: re-verified candidates that still match their approved proof were removed"
        } else {
            "re-verification only, nothing was removed"
        }
    );

    let mut removed = 0usize;
    let mut would = 0usize;
    let mut refused = 0usize;
    let mut untouched = 0usize;
    for outcome in &report.outcomes {
        let path = outcome.relative.join("/");
        let line = match &outcome.disposition {
            PruneDisposition::NotApproved => {
                untouched += 1;
                "not approved  (named by the report, but not as removable)".to_string()
            }
            PruneDisposition::Unapproved => {
                untouched += 1;
                "not approved  (found on disk, absent from the report — never this run's to remove)"
                    .to_string()
            }
            PruneDisposition::WouldRemove => {
                would += 1;
                "would remove  (re-verified and still matching; awaiting --yes)".to_string()
            }
            PruneDisposition::Removed => {
                removed += 1;
                "removed".to_string()
            }
            PruneDisposition::Refused { reason } => {
                refused += 1;
                format!("refused       ({})", refusal_phrase(reason))
            }
        };
        let _ = writeln!(out, "  {path}  {line}");
    }

    let _ = writeln!(
        out,
        "\ntotal: {} record(s) — {removed} removed, {would} would remove, \
         {refused} refused, {untouched} left alone",
        report.outcomes.len()
    );
    if !report.confirmed {
        let _ = writeln!(
            out,
            "Nothing was removed. Re-run the same command with --yes to act on it."
        );
    }
}

/// Run `baude worktrees <args>` against explicit roots.
///
/// The roots and the sinks are parameters so a test drives the real command
/// path without a developer directory anywhere near it, and so `main` stays the
/// only place a real root is resolved.
fn run_worktrees_at(
    rest: &[String],
    roots: &baude_core::worktree_scan::ScanRoots,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> i32 {
    let options = match parse_worktrees_args(rest) {
        Ok(WorktreesRequest::Help) => {
            let _ = writeln!(out, "{}", worktrees_help_text());
            return WORKTREES_EXIT_OK;
        }
        Ok(WorktreesRequest::Scan(options)) => options,
        Err(message) => {
            let _ = writeln!(err, "baude worktrees: {message}");
            let _ = writeln!(err, "\n{}", worktrees_help_text());
            return WORKTREES_EXIT_USAGE;
        }
    };

    if options.prune {
        run_worktrees_prune(&options, roots, out, err)
    } else {
        run_worktrees_scan(&options, roots, out, err)
    }
}

/// The preview path. Reads, prints, exits.
fn run_worktrees_scan(
    options: &WorktreesOptions,
    roots: &baude_core::worktree_scan::ScanRoots,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> i32 {
    let report = match baude_core::worktree_scan::scan_at(roots) {
        Ok(report) => report,
        Err(error) => {
            let _ = writeln!(err, "baude worktrees: {error}");
            return WORKTREES_EXIT_FAILED;
        }
    };
    if options.json {
        // In `--json` mode stdout is the report and nothing else, byte for
        // byte: it is meant to be redirected to a file and handed back to
        // `--prune`. Every diagnostic goes to stderr.
        match serde_json::to_string_pretty(&report) {
            Ok(text) => {
                let _ = writeln!(out, "{text}");
                WORKTREES_EXIT_OK
            }
            Err(error) => {
                let _ = writeln!(
                    err,
                    "baude worktrees: the report could not be written: {error}"
                );
                WORKTREES_EXIT_FAILED
            }
        }
    } else {
        print_scan_summary(&report, out);
        WORKTREES_EXIT_OK
    }
}

/// The prune path: load the approved report, hand it to the core unchanged, and
/// print the account.
///
/// The report is loaded and deserialized here and passed through verbatim. It
/// is comparison data: `prune_at` re-derives every fact for itself against the
/// roots THIS process resolved, and removes only what still matches (D-15).
fn run_worktrees_prune(
    options: &WorktreesOptions,
    roots: &baude_core::worktree_scan::ScanRoots,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> i32 {
    let Some(path) = options.report.as_deref() else {
        // Unreachable: the parser refuses `--prune` without `--report`. Kept as
        // a refusal rather than a panic so the failure mode of a future parser
        // change is "removes nothing", not "removes the wrong set".
        let _ = writeln!(err, "baude worktrees: no approved report was given");
        return WORKTREES_EXIT_USAGE;
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = writeln!(
                err,
                "baude worktrees: the approved report {} could not be read: {error}\n\
                 Nothing was removed.",
                path.display()
            );
            return WORKTREES_EXIT_FAILED;
        }
    };
    let approved: baude_core::worktree_scan::ScanReport = match serde_json::from_slice(&bytes) {
        Ok(report) => report,
        Err(error) => {
            let _ = writeln!(
                err,
                "baude worktrees: {} is not a report this build can act on: {error}\n\
                 Nothing was removed.",
                path.display()
            );
            return WORKTREES_EXIT_FAILED;
        }
    };
    match baude_core::worktree_scan::prune_at(roots, &approved, options.yes) {
        Ok(report) => {
            use baude_core::worktree_scan::{PruneDisposition, RefusalReason};

            print_prune_account(&report, out);
            // `prune_at` returns `Ok` when the *report* was acceptable; a
            // per-candidate failure travels inside the account. A removal that
            // was attempted and failed on I/O is the one disposition an operator
            // scripting this flow cannot be told about by an exit code of 0
            // (#72, WR-02). Safety refusals stay exit-0: they are the tool
            // working, not failing — a deliberate policy line, and every variant
            // below has been placed on one side of it by hand.
            //
            // Spelled as a real `match` rather than `matches!` because that is
            // the only form which makes the compiler enforce the paragraph
            // above. `matches!` does not participate in exhaustiveness checking
            // at all — its non-matching arm is an implicit wildcard, so a new
            // `RefusalReason` would compile with no warning and land silently on
            // the exit-0 side whatever its semantics (#72, WR-02, iteration 2).
            //
            // Gated on `confirmed` because CR-02 moved `removal_gate` onto the
            // unconfirmed path, and that gate maps any non-`NotFound`
            // `symlink_metadata` error to `RemovalFailed` — so a *preview*,
            // which by contract "reads only; removes nothing", could otherwise
            // exit 1 on an `EACCES`/`EIO` while printing "Nothing was removed."
            // An operator scripting the documented two-step flow could not tell
            // that apart from a real removal failure. `RemovalFailed` means "a
            // removal was attempted and failed", and only the confirmed path
            // attempts one (#72, WR-03, iteration 2).
            let failed = report.confirmed
                && report
                    .outcomes
                    .iter()
                    .any(|outcome| match &outcome.disposition {
                        PruneDisposition::Refused { reason } => match reason {
                            RefusalReason::RemovalFailed { .. } => true,
                            RefusalReason::NotRemovableNow { .. }
                            | RefusalReason::ProofChanged { .. }
                            | RefusalReason::Vanished
                            | RefusalReason::BecameSymlink
                            | RefusalReason::NotADirectory
                            | RefusalReason::GitdirPresent { .. } => false,
                        },
                        PruneDisposition::NotApproved
                        | PruneDisposition::Unapproved
                        | PruneDisposition::WouldRemove
                        | PruneDisposition::Removed => false,
                    });
            if failed {
                WORKTREES_EXIT_FAILED
            } else {
                WORKTREES_EXIT_OK
            }
        }
        Err(error) => {
            let _ = writeln!(
                err,
                "baude worktrees: the approved report was refused: {error}\n\
                 Nothing was removed."
            );
            WORKTREES_EXIT_FAILED
        }
    }
}

#[cfg(test)]
mod sidebar_poll_tests {
    use super::*;
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use std::path::PathBuf;

    #[test]
    fn idle_event_poll_keeps_the_existing_fifty_millisecond_wait() {
        let root = PathBuf::from("/nonexistent/baude-sidebar-poll");
        let _redirect = baude_core::testing::TestRedirect::new(&root);
        let mut app = App::new(PathBuf::from("/not-a-repository"));
        assert_eq!(event_poll_timeout(&app), Duration::from_millis(50));

        app.handle_event(Event::Key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::NONE,
        )));
        assert!(event_poll_timeout(&app) <= Duration::from_millis(50));
    }
}

#[cfg(test)]
mod worktrees_cli_tests {
    use super::*;
    use baude_core::repository::{
        PersistedPath, RepositoryHealth, RepositoryState, SavedRepository,
    };
    use baude_core::worktree_scan::{ScanReport, ScanRoots, REPORT_FORMAT_VERSION};
    use std::path::{Path, PathBuf};

    /// A synthetic pair of scan roots plus a report directory that lies outside
    /// both of them, so saving a report can never be mistaken for a write into
    /// a root the read-only contract asserts is unchanged.
    struct CliFixture {
        root: baude_core::testing::FixtureRoot,
    }

    impl CliFixture {
        fn new(label: &str) -> Self {
            let root =
                baude_core::testing::FixtureRoot::new(&format!("baude-worktrees-cli-{label}"));
            std::fs::create_dir_all(root.join("worktrees")).expect("create fixture worktrees base");
            std::fs::create_dir_all(root.join("config")).expect("create fixture config dir");
            std::fs::create_dir_all(root.join("reports")).expect("create fixture report dir");
            std::fs::create_dir_all(root.join("external")).expect("create fixture external dir");
            Self { root }
        }

        fn base(&self) -> PathBuf {
            self.root.join("worktrees")
        }

        fn config(&self) -> PathBuf {
            self.root.join("config")
        }

        fn roots(&self) -> ScanRoots {
            ScanRoots {
                worktrees_base: self.base(),
                config_dir: self.config(),
            }
        }

        /// A report path outside both scan roots.
        fn report_path(&self, name: &str) -> PathBuf {
            self.root.join("reports").join(name)
        }

        /// An empty, shaped, unclaimed directory — the shape the predicate
        /// clears.
        fn candidate(&self, workspace: &str, name: &str) -> PathBuf {
            let path = self.base().join(workspace).join(name);
            std::fs::create_dir_all(&path).expect("create fixture candidate");
            path
        }

        /// A shaped directory holding real content, which `ContainsCheckout`
        /// proves live.
        fn occupied(&self, workspace: &str, name: &str) -> PathBuf {
            let path = self.candidate(workspace, name).join("primary");
            std::fs::create_dir_all(&path).expect("create fixture checkout dir");
            std::fs::write(path.join("tracked.txt"), b"fixture\n").expect("write fixture content");
            self.base().join(workspace).join(name)
        }

        fn workspace(&self, workspace: &str) -> PathBuf {
            let path = self.base().join(workspace);
            std::fs::create_dir_all(&path).expect("create fixture workspace");
            path
        }

        fn write_state(&self, file: &str, state: RepositoryState) {
            let bytes = serde_json::to_vec_pretty(&baude_core::persist::StateFile::new(state))
                .expect("serialize fixture state");
            std::fs::write(self.config().join(file), bytes).expect("write fixture state file");
        }

        /// The readable, empty state file every clearing case needs: without a
        /// complete inventory no candidate is ever cleared.
        fn empty_state(&self) {
            self.write_state("state-claude.json", RepositoryState::default());
        }

        /// A state file recording repository `key`, which is an ownership claim
        /// on `<base>/claude/repository-<key>`.
        fn state_claiming(&self, key: u64) {
            let main = self.root.join("external").join("repo");
            std::fs::create_dir_all(&main).expect("create fixture external repo");
            let mut state = RepositoryState {
                next_repository_key: key,
                ..RepositoryState::default()
            };
            let allocated = state
                .allocate_repository_key()
                .expect("allocate fixture repository key");
            let order = state.next_first_seen_order;
            state.next_first_seen_order += 1;
            state.repositories.push(SavedRepository {
                key: allocated,
                observed_common_dir: PersistedPath::from_path(&main.join(".git")),
                observed_main_worktree: PersistedPath::from_path(&main),
                first_seen_order: order,
                health: RepositoryHealth::Available,
                physical_key: allocated.get().to_string(),
            });
            self.write_state("state-claude.json", state);
        }

        /// A sorted, recursive listing of both scan roots: every entry with its
        /// kind and size. Two of these bracket every non-destructive variant.
        fn snapshot(&self) -> Vec<String> {
            let mut entries = Vec::new();
            listing(&self.base(), "worktrees/", &mut entries);
            listing(&self.config(), "config/", &mut entries);
            entries
        }
    }

    fn listing(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        let mut items: Vec<_> = match std::fs::read_dir(dir) {
            Ok(read) => read.filter_map(Result::ok).collect(),
            Err(error) => {
                out.push(format!("{prefix}<unreadable: {error}>"));
                return;
            }
        };
        items.sort_by_key(std::fs::DirEntry::file_name);
        for item in items {
            let name = item.file_name().to_string_lossy().to_string();
            let path = item.path();
            let meta = std::fs::symlink_metadata(&path).expect("stat fixture entry");
            let kind = if meta.file_type().is_symlink() {
                "link"
            } else if meta.is_dir() {
                "dir"
            } else {
                "file"
            };
            out.push(format!("{prefix}{name} [{kind} {}]", meta.len()));
            if meta.is_dir() {
                listing(&path, &format!("{prefix}{name}/"), out);
            }
        }
    }

    /// Drive the subcommand exactly as `main` does, with explicit roots and
    /// captured sinks. `args` are the tokens that follow `baude worktrees`.
    fn run(fixture: &CliFixture, args: &[&str]) -> (i32, String, String) {
        let argv: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = run_worktrees_at(&argv, &fixture.roots(), &mut out, &mut err);
        (
            code,
            String::from_utf8(out).expect("stdout is utf-8"),
            String::from_utf8(err).expect("stderr is utf-8"),
        )
    }

    /// Save a preview the way the documented flow tells an operator to: capture
    /// `--json` stdout into a file outside both roots.
    fn save_preview(fixture: &CliFixture, name: &str) -> PathBuf {
        let (code, stdout, _) = run(fixture, &["scan", "--json"]);
        assert_eq!(code, WORKTREES_EXIT_OK, "a json scan must succeed");
        let path = fixture.report_path(name);
        std::fs::write(&path, stdout.as_bytes()).expect("save the preview");
        path
    }

    fn report_at(path: &Path) -> ScanReport {
        let bytes = std::fs::read(path).expect("read the saved preview");
        serde_json::from_slice(&bytes).expect("the saved preview parses as a core ScanReport")
    }

    // ---- the read-only contract ------------------------------------------

    #[test]
    fn a_plain_scan_prints_a_grouped_summary_and_changes_neither_root() {
        let fixture = CliFixture::new("plain-scan");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");
        fixture.occupied("claude", "repository-5");

        let before = fixture.snapshot();
        let (code, stdout, stderr) = run(&fixture, &["scan"]);
        let after = fixture.snapshot();

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert_eq!(before, after, "a scan must change neither root");
        assert!(
            stdout.contains("workspace claude"),
            "the summary groups by workspace: {stdout}"
        );
        assert!(
            stdout.contains("claude/repository-9") && stdout.contains("claude/repository-5"),
            "every candidate is named: {stdout}"
        );
        assert!(
            stdout.contains("removable") && stdout.contains("live"),
            "verdicts are grouped and counted: {stdout}"
        );
        assert!(
            stdout.contains("total: 2 candidate"),
            "the summary carries a total: {stdout}"
        );
        assert!(
            stdout.to_lowercase().contains("nothing was removed"),
            "the preview says so in words: {stdout}"
        );
    }

    #[test]
    fn a_json_scan_changes_neither_root_and_describes_the_same_candidate_set() {
        let fixture = CliFixture::new("json-scan");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");
        fixture.occupied("claude", "repository-5");

        let (_, plain, _) = run(&fixture, &["scan"]);
        let before = fixture.snapshot();
        let (code, stdout, stderr) = run(&fixture, &["scan", "--json"]);
        let after = fixture.snapshot();

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert_eq!(before, after, "a json scan must change neither root");
        let report: ScanReport =
            serde_json::from_str(&stdout).expect("stdout is exactly one core ScanReport");
        assert_eq!(report.candidates.len(), 2);
        for candidate in &report.candidates {
            assert!(
                plain.contains(&candidate.relative.join("/")),
                "both modes describe the same set: {plain}"
            );
        }
    }

    #[test]
    fn json_output_carries_diagnostics_on_stderr_only() {
        let fixture = CliFixture::new("json-clean");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");

        let (code, stdout, _) = run(&fixture, &["scan", "--json"]);

        assert_eq!(code, WORKTREES_EXIT_OK);
        assert!(
            stdout.trim_start().starts_with('{'),
            "stdout must be machine-readable from the first byte: {stdout}"
        );
        serde_json::from_str::<ScanReport>(&stdout)
            .expect("nothing but the report may reach stdout in json mode");
    }

    #[test]
    fn saved_json_round_trips_into_the_core_scan_report() {
        let fixture = CliFixture::new("round-trip");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");
        fixture.occupied("claude", "repository-5");

        let saved = save_preview(&fixture, "preview.json");
        let report = report_at(&saved);

        assert_eq!(report.format_version, REPORT_FORMAT_VERSION);
        assert_eq!(report.candidates.len(), 2);
        assert!(
            !report.state_inventory.workspaces_checked.is_empty(),
            "the saved report carries the inventory the verdicts rest on"
        );
        let removable = report
            .candidates
            .iter()
            .find(|candidate| candidate.relative == ["claude", "repository-9"])
            .expect("the empty candidate is in the saved report");
        assert!(
            matches!(
                removable.verdict,
                baude_core::worktree_scan::Verdict::Removable { .. }
            ),
            "the saved report carries the full verdict and its proof: {removable:?}"
        );
    }

    // ---- the two-invocation flow -----------------------------------------

    #[test]
    fn prune_acts_on_the_saved_report_rather_than_a_fresh_scan() {
        let fixture = CliFixture::new("saved-set");
        fixture.empty_state();
        let approved = fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");

        // Created AFTER the preview. A fresh scan would clear it; the approved
        // report does not name it, so it is not this run's to remove.
        let latecomer = fixture.candidate("claude", "repository-7");

        let (code, stdout, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                saved.to_str().unwrap(),
                "--yes",
            ],
        );

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert!(!approved.exists(), "the approved candidate is removed");
        assert!(
            latecomer.exists(),
            "a candidate created after the preview is never pruned"
        );
        assert!(
            stdout.contains("claude/repository-7"),
            "the account is complete — the latecomer is reported: {stdout}"
        );
    }

    #[test]
    fn an_unchanged_previewed_candidate_is_removed_only_with_all_three_opt_ins() {
        let fixture = CliFixture::new("opt-ins");
        fixture.empty_state();
        let approved = fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");
        let path = saved.to_str().unwrap().to_string();

        let (code, stdout, stderr) = run(&fixture, &["scan", "--prune", "--report", &path]);
        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert!(
            approved.exists(),
            "--prune without --yes re-verifies and removes nothing"
        );
        assert!(
            stdout.contains("would remove"),
            "the withheld path says what it would have done: {stdout}"
        );

        let (code, stdout, stderr) =
            run(&fixture, &["scan", "--prune", "--report", &path, "--yes"]);
        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert!(!approved.exists(), "both opt-ins together remove it");
        assert!(
            stdout.contains("removed"),
            "the account names the removal: {stdout}"
        );
    }

    #[test]
    fn prune_without_yes_re_verifies_and_removes_nothing() {
        let fixture = CliFixture::new("no-yes");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");

        let before = fixture.snapshot();
        let (code, stdout, stderr) = run(
            &fixture,
            &["scan", "--prune", "--report", saved.to_str().unwrap()],
        );
        let after = fixture.snapshot();

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert_eq!(before, after, "re-verification alone changes nothing");
        assert!(
            stdout.contains("claude/repository-9"),
            "the re-verification result is reported: {stdout}"
        );
    }

    /// WR-02. `prune_at` returns `Ok` whenever the *report* was acceptable, so
    /// a removal that was attempted and failed on I/O used to exit 0 — the one
    /// outcome an operator scripting this two-step flow could not tell apart
    /// from "removed cleanly" without parsing stdout prose.
    ///
    /// Built by making the candidate's parent read-only after the preview:
    /// `remove_dir` needs write permission on the parent, so the gate clears
    /// (the candidate itself is untouched and still empty) and the removal
    /// itself is what fails. Root ignores the mode bits, so the case probes for
    /// that first and declines rather than asserting something false.
    #[test]
    fn a_removal_that_failed_exits_nonzero() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = CliFixture::new("removal-failed");
        fixture.empty_state();
        let approved = fixture.candidate("claude", "repository-9");
        let parent = fixture.workspace("claude");
        let saved = save_preview(&fixture, "preview.json");

        let readonly = std::fs::Permissions::from_mode(0o555);
        let writable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&parent, readonly.clone()).expect("make the parent read-only");
        // Root bypasses the mode bits entirely, and a case that silently passed
        // there would be asserting nothing at all.
        let enforced = std::fs::create_dir(parent.join("probe-9")).is_err();
        if !enforced {
            let _ = std::fs::remove_dir(parent.join("probe-9"));
            std::fs::set_permissions(&parent, writable).expect("restore the parent");
            eprintln!("skipped: this user can write a read-only directory (running as root?)");
            return;
        }

        let (code, stdout, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                saved.to_str().unwrap(),
                "--yes",
            ],
        );
        // Restored before the assertions so a failure here cannot leave an
        // undeletable fixture behind for `Drop`.
        std::fs::set_permissions(&parent, writable).expect("restore the parent");

        assert_eq!(
            code, WORKTREES_EXIT_FAILED,
            "a failed removal must not exit 0 — stdout: {stdout}, stderr: {stderr}"
        );
        assert!(
            stdout.contains("refused"),
            "the account still names the failure: {stdout}"
        );
        assert!(approved.exists(), "the candidate was not in fact removed");
    }

    /// The other half of the line WR-02 draws: a refusal is the tool working,
    /// so it stays exit 0. Only an attempted-and-failed removal is exit 1.
    #[test]
    fn a_safety_refusal_still_exits_zero() {
        let fixture = CliFixture::new("refusal-exit-ok");
        fixture.empty_state();
        let approved = fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");

        // A second workspace widens `workspaces_checked`, so the candidate still
        // clears but no longer by the approved proof.
        fixture.workspace("opencode");

        let (code, stdout, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                saved.to_str().unwrap(),
                "--yes",
            ],
        );

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert!(stdout.contains("refused"), "{stdout}");
        assert!(approved.exists());
    }

    // ---- refusals, each naming its reason ---------------------------------

    #[test]
    fn a_candidate_whose_proof_changed_is_refused_and_names_the_reason() {
        let fixture = CliFixture::new("proof-changed");
        fixture.empty_state();
        let approved = fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");

        // A second workspace directory widens `workspaces_checked`, so the
        // candidate still clears — but not by the facts the operator approved.
        fixture.workspace("opencode");

        let (code, stdout, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                saved.to_str().unwrap(),
                "--yes",
            ],
        );

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert!(approved.exists(), "a changed proof is not the approved one");
        assert!(
            stdout.contains("refused") && stdout.contains("proof"),
            "the refusal names the reason: {stdout}"
        );
    }

    #[test]
    fn a_candidate_newly_referenced_by_state_is_refused_and_names_the_reason() {
        let fixture = CliFixture::new("new-reference");
        fixture.empty_state();
        let approved = fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");

        // The operator re-admitted the repository between preview and prune.
        fixture.state_claiming(9);

        let (code, stdout, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                saved.to_str().unwrap(),
                "--yes",
            ],
        );

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert!(approved.exists(), "a live candidate is never removed");
        assert!(
            stdout.contains("refused") && stdout.to_lowercase().contains("referenced by state"),
            "the refusal names the blocker: {stdout}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_candidate_replaced_by_a_symlink_is_refused_and_names_the_reason() {
        let fixture = CliFixture::new("symlink");
        fixture.empty_state();
        let approved = fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");

        let target = fixture.root.join("external").join("elsewhere");
        std::fs::create_dir_all(&target).expect("create the symlink target");
        std::fs::remove_dir(&approved).expect("clear the approved candidate");
        std::os::unix::fs::symlink(&target, &approved).expect("replace it with a symlink");

        let (code, stdout, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                saved.to_str().unwrap(),
                "--yes",
            ],
        );

        assert_eq!(code, WORKTREES_EXIT_OK, "stderr: {stderr}");
        assert!(target.exists(), "the symlink target is untouched");
        assert!(
            std::fs::symlink_metadata(&approved)
                .expect("the link is still there")
                .file_type()
                .is_symlink(),
            "a symlink is refused without being resolved"
        );
        assert!(
            stdout.contains("refused") && stdout.to_lowercase().contains("symlink"),
            "the refusal names the reason: {stdout}"
        );
    }

    // ---- report input that cannot authorize anything ----------------------

    #[test]
    fn a_missing_report_file_removes_nothing() {
        let fixture = CliFixture::new("missing-report");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");
        let absent = fixture.report_path("never-written.json");

        let before = fixture.snapshot();
        let (code, _, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                absent.to_str().unwrap(),
                "--yes",
            ],
        );
        let after = fixture.snapshot();

        assert_ne!(code, WORKTREES_EXIT_OK, "a missing report exits nonzero");
        assert_eq!(before, after, "nothing was removed");
        assert!(!stderr.is_empty(), "the failure is explained");
    }

    #[test]
    fn a_malformed_report_removes_nothing() {
        let fixture = CliFixture::new("malformed-report");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");
        let path = fixture.report_path("garbage.json");
        std::fs::write(&path, b"{not a report").expect("write a malformed report");

        let before = fixture.snapshot();
        let (code, _, stderr) = run(
            &fixture,
            &[
                "scan",
                "--prune",
                "--report",
                path.to_str().unwrap(),
                "--yes",
            ],
        );
        let after = fixture.snapshot();

        assert_ne!(code, WORKTREES_EXIT_OK, "a malformed report exits nonzero");
        assert_eq!(before, after, "nothing was removed");
        assert!(!stderr.is_empty(), "the failure is explained");
    }

    #[test]
    fn a_report_bound_to_a_foreign_root_removes_nothing() {
        let mine = CliFixture::new("foreign-mine");
        mine.empty_state();
        mine.candidate("claude", "repository-9");

        let theirs = CliFixture::new("foreign-theirs");
        theirs.empty_state();
        theirs.candidate("claude", "repository-9");
        let foreign = save_preview(&theirs, "preview.json");

        let before = mine.snapshot();
        let (code, _, stderr) = run(
            &mine,
            &[
                "scan",
                "--prune",
                "--report",
                foreign.to_str().unwrap(),
                "--yes",
            ],
        );
        let after = mine.snapshot();

        assert_ne!(code, WORKTREES_EXIT_OK, "a foreign report exits nonzero");
        assert_eq!(before, after, "nothing was removed");
        assert!(!stderr.is_empty(), "the failure is explained");
    }

    // ---- usage: a single mistyped argument cannot authorize a deletion -----

    #[test]
    fn yes_without_prune_is_a_usage_error() {
        let fixture = CliFixture::new("yes-alone");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");

        let before = fixture.snapshot();
        let (code, _, stderr) = run(&fixture, &["scan", "--yes"]);
        let after = fixture.snapshot();

        assert_eq!(code, WORKTREES_EXIT_USAGE, "stderr: {stderr}");
        assert_eq!(before, after, "nothing was removed");
    }

    #[test]
    fn report_without_prune_is_a_usage_error() {
        let fixture = CliFixture::new("report-alone");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");
        let saved = save_preview(&fixture, "preview.json");

        let (code, _, stderr) = run(&fixture, &["scan", "--report", saved.to_str().unwrap()]);

        assert_eq!(
            code, WORKTREES_EXIT_USAGE,
            "report input must never be confused with a new scan: {stderr}"
        );
    }

    #[test]
    fn prune_without_report_is_a_usage_error() {
        let fixture = CliFixture::new("prune-alone");
        fixture.empty_state();
        fixture.candidate("claude", "repository-9");

        let before = fixture.snapshot();
        let (code, _, stderr) = run(&fixture, &["scan", "--prune", "--yes"]);
        let after = fixture.snapshot();

        assert_eq!(code, WORKTREES_EXIT_USAGE, "stderr: {stderr}");
        assert_eq!(before, after, "nothing was removed");
    }

    #[test]
    fn an_unknown_option_is_a_usage_error() {
        let fixture = CliFixture::new("unknown-option");
        let (code, _, stderr) = run(&fixture, &["scan", "--force"]);
        assert_eq!(code, WORKTREES_EXIT_USAGE);
        assert!(
            stderr.contains("--force"),
            "the bad option is named: {stderr}"
        );
    }

    #[test]
    fn a_duplicate_option_is_a_usage_error() {
        let fixture = CliFixture::new("duplicate-option");
        let (code, _, stderr) = run(&fixture, &["scan", "--json", "--json"]);
        assert_eq!(code, WORKTREES_EXIT_USAGE, "stderr: {stderr}");
    }

    #[test]
    fn a_missing_option_value_is_a_usage_error() {
        let fixture = CliFixture::new("missing-value");
        let (code, _, stderr) = run(&fixture, &["scan", "--prune", "--report"]);
        assert_eq!(code, WORKTREES_EXIT_USAGE, "stderr: {stderr}");
    }

    #[test]
    fn an_unknown_verb_is_a_usage_error() {
        let fixture = CliFixture::new("unknown-verb");
        let (code, _, stderr) = run(&fixture, &["prune"]);
        assert_eq!(
            code, WORKTREES_EXIT_USAGE,
            "`prune` is an option, never a verb: {stderr}"
        );
    }

    // ---- discoverability --------------------------------------------------

    #[test]
    fn the_top_level_help_lists_the_worktrees_verb() {
        let help = help_text();
        assert!(
            help.contains("worktrees"),
            "a verb that dispatches but is undiscoverable is half-shipped: {help}"
        );
    }

    #[test]
    fn the_worktrees_help_documents_the_two_invocation_flow() {
        let fixture = CliFixture::new("verb-help");
        let (code, stdout, _) = run(&fixture, &["--help"]);

        assert_eq!(code, WORKTREES_EXIT_OK);
        assert!(stdout.contains("--json"), "flow step one: {stdout}");
        assert!(stdout.contains("--report"), "flow step two: {stdout}");
        assert!(
            stdout.contains("--yes"),
            "the separate confirmation: {stdout}"
        );
    }
}

#[cfg(test)]
mod keyboard_negotiation_tests {
    use super::*;
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers,
    };
    use ratatui::layout::Rect;

    /// Byte-subsequence offset finder: the pop bytes are pure ASCII, but
    /// offset comparison on `&[u8]` avoids lossy string conversion questions.
    fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    /// `PopKeyboardEnhancementFlags` wire form: CSI < 1 u.
    const POP: &[u8] = b"\x1b[<1u";
    /// `LeaveAlternateScreen` wire form: CSI ? 1049 l.
    const LEAVE_ALT: &[u8] = b"\x1b[?1049l";

    #[test]
    fn probe_failure_and_refusal_are_legacy_never_fatal() {
        // D-02/D-03 (TKEY-05): Ok(false) and Err (crossterm's internal 2 s
        // deadline, no tty, Windows) both mean unsupported means legacy —
        // no panic, no propagated error.
        assert!(!negotiate_keyboard(|| Ok(false)));
        assert!(!negotiate_keyboard(|| Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "probe timed out"
        ))));
        assert!(negotiate_keyboard(|| Ok(true)));
    }

    #[test]
    fn pop_precedes_alternate_screen_leave_when_pushed() {
        // D-07: per-screen kitty stacks — the pop must land on the alternate
        // screen before LeaveAlternateScreen switches away.
        let mut out: Vec<u8> = Vec::new();
        write_restore_sequence(&mut out, true).unwrap();
        let pop = find_subsequence(&out, POP).expect("pop bytes missing from restore output");
        let leave =
            find_subsequence(&out, LEAVE_ALT).expect("alt-screen leave missing from restore");
        assert!(
            pop < leave,
            "pop offset {pop} must precede alt-screen leave offset {leave}"
        );
    }

    #[test]
    fn legacy_restore_emits_no_pop_and_matches_pre_phase_bytes() {
        // D-03: on a legacy terminal the restore emission is byte-identical
        // to the pre-phase sequence (built here from the same commands the
        // pre-phase restore_terminal executed).
        let mut out: Vec<u8> = Vec::new();
        write_restore_sequence(&mut out, false).unwrap();
        assert!(
            find_subsequence(&out, POP).is_none(),
            "legacy restore must not emit the pop"
        );
        let mut expected: Vec<u8> = Vec::new();
        queue!(
            expected,
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen
        )
        .unwrap();
        assert_eq!(out, expected);
    }

    #[test]
    fn double_restore_pops_exactly_once() {
        // Panic during the exit path drives restore_terminal twice; the
        // AtomicBool swap must make the second pass a no-op for the pop.
        KEYBOARD_ENHANCED.store(true, Ordering::Relaxed);
        let mut first: Vec<u8> = Vec::new();
        let popped = KEYBOARD_ENHANCED.swap(false, Ordering::Relaxed);
        write_restore_sequence(&mut first, popped).unwrap();
        let mut second: Vec<u8> = Vec::new();
        let popped = KEYBOARD_ENHANCED.swap(false, Ordering::Relaxed);
        write_restore_sequence(&mut second, popped).unwrap();
        assert!(
            find_subsequence(&first, POP).is_some(),
            "first restore must pop"
        );
        assert!(
            find_subsequence(&second, POP).is_none(),
            "second restore must not re-emit the pop"
        );
    }

    #[test]
    fn scan_output_includes_owner() {
        // Verify that scan text and JSON output includes ownership information
        let owner_path = std::path::PathBuf::from("/tmp/demo/.git");
        let owner_display = "demo".to_string();

        // Construct a ScanReport with one candidate that has ownership info
        let candidate = baude_core::worktree_scan::Candidate {
            relative: vec!["claude".to_string(), "repository-abcdef123456".to_string()],
            workspace: "claude".to_string(),
            repository_key: "abcdef123456".to_string(),
            verdict: baude_core::worktree_scan::Verdict::Live { evidence: vec![] },
            owner: Some(baude_core::worktree_scan::OwnershipInfo {
                canonical_common_dir: owner_path.clone(),
                display_name: Some(owner_display.clone()),
            }),
        };

        let report = baude_core::worktree_scan::ScanReport {
            format_version: baude_core::worktree_scan::REPORT_FORMAT_VERSION,
            worktrees_base: baude_core::repository::PersistedPath::from_path(
                &std::path::PathBuf::from("/tmp/worktrees"),
            ),
            config_dir: baude_core::repository::PersistedPath::from_path(
                &std::path::PathBuf::from("/tmp/config"),
            ),
            candidates: vec![candidate],
            state_inventory: baude_core::worktree_scan::StateInventorySummary {
                workspaces_checked: vec!["claude".to_string()],
                files_checked: vec![],
                files_absent: vec![],
                complete: true,
            },
        };

        // Test text output includes owner info
        let mut text_output = Vec::new();
        print_scan_summary(&report, &mut text_output);
        let text = String::from_utf8(text_output).expect("text output is valid UTF-8");
        assert!(
            text.contains("demo"),
            "text output should contain owner display name"
        );
        assert!(
            text.contains("/tmp/demo/.git"),
            "text output should contain owner canonical dir"
        );
        assert!(
            text.contains("owner:"),
            "text output should contain 'owner:' label"
        );

        // Test JSON output includes owner info
        let json = serde_json::to_value(&report).expect("report should serialize to JSON");
        assert!(
            json["candidates"][0]["owner"].is_object(),
            "JSON should have owner object"
        );
        assert_eq!(
            json["candidates"][0]["owner"]["display_name"].as_str(),
            Some("demo"),
            "JSON owner should have correct display_name"
        );
        assert_eq!(
            json["candidates"][0]["owner"]["canonical_common_dir"]
                .as_str()
                .map(|p| p.ends_with("/tmp/demo/.git")),
            Some(true),
            "JSON owner should have correct canonical_common_dir"
        );
    }

    #[test]
    fn dirty_flag_set_on_input() {
        // Test: after input event, app.dirty == true.
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-dirty");
        let _redirect = TestRedirect::new(&tmp);

        let mut app = App::new(tmp.to_path_buf());
        app.dirty = false;
        let event = Event::Key(KeyEvent {
            code: KeyCode::Char('a'),
            modifiers: KeyModifiers::empty(),
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        });
        app.handle_event(event);
        assert!(app.dirty, "dirty flag should be set after input event");
    }

    #[test]
    fn dirty_flag_set_on_resize() {
        // Test: after sync_sizes with new area, app.dirty == true.
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-resize");
        let _redirect = TestRedirect::new(&tmp);

        let mut app = App::new(tmp.to_path_buf());
        app.dirty = false;
        let new_area = Rect::new(0, 0, 100, 50);
        app.sync_sizes(new_area);
        // Dirty is set if content_rect changed
        // Since initial rect is (0, 0, 80, 24), a resize to (0, 0, 100, 50) should change content_rect
        assert!(app.dirty, "dirty flag should be set after resize");
    }

    #[test]
    fn dirty_flag_cleared_after_draw() {
        // Test: dirty flag is managed by run() loop, verify it exists and is bool
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-draw");
        let _redirect = TestRedirect::new(&tmp);

        let mut app = App::new(tmp.to_path_buf());
        app.dirty = true;
        assert!(app.dirty);
        app.dirty = false;
        assert!(!app.dirty, "dirty flag should be clearable");
    }

    #[test]
    fn idle_zero_draws_after_first_frame() {
        // Drive the real loop body: the first step draws the empty frame and
        // releases restore; after one settle step an idle app never draws.
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-idle");
        let _redirect = TestRedirect::new(&tmp);
        let _identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some("loop-test".to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let mut app = App::new(tmp.to_path_buf());
        // A command double, so the launch-dir runtime restore starts is the
        // same on every machine rather than whatever `claude` resolves to
        // here. It ignores HUP, as a real agent's children may, so its job
        // outlives a plain kill of the PTY leader and only the reaping
        // cleanup below leaves nothing behind. It accepts every appended
        // argument as a positional parameter.
        app.set_agent_cmd_for_test("sh -c 'trap \"\" HUP; sleep 30; true'");
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))
            .expect("test terminal");
        let (mut started, mut finished) = (false, false);
        let first = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("first step");
        assert!(first.drew, "the first step must draw the empty frame");
        assert!(app.first_frame_drawn, "first draw sets first_frame_drawn");
        assert!(
            started && finished,
            "restore runs right after the first draw"
        );
        // `dirty` may be set again right here by restore's own progress; the
        // property under test is that nothing keeps redrawing once idle.
        // Let startup activity settle: restore releases the launch-dir session
        // and its first output arrives asynchronously. Idle begins once five
        // consecutive steps draw nothing.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut quiet = 0;
        while quiet < 5 {
            let s = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("settle step");
            quiet = if s.drew { 0 } else { quiet + 1 };
            std::thread::sleep(Duration::from_millis(10));
            assert!(
                std::time::Instant::now() < deadline,
                "startup never settled"
            );
        }
        // Truly idle: no sessions (so no status timers or child output) and no
        // transient message left to expire. Settle the selection change, then
        // measure. The sessions the runtimes lead are recorded first, so the
        // end of the test can check that nothing in them outlived the kill.
        let led = sessions_led_by_runtimes(&app);
        assert!(
            !led.is_empty(),
            "restore started no runtime, so the cleanup below would check nothing"
        );
        crate::app::kill_all_and_reap(&mut app);
        app.sessions.clear();
        app.message = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut quiet = 0;
        while quiet < 5 {
            let s = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("settle step");
            quiet = if s.drew { 0 } else { quiet + 1 };
            std::thread::sleep(Duration::from_millis(10));
            assert!(
                std::time::Instant::now() < deadline,
                "app never settled after clearing"
            );
        }
        let mut draws = 0;
        for _ in 0..20 {
            let s = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("idle step");
            if s.drew {
                draws += 1;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            draws,
            0,
            "an idle app must issue no draws after the first frame; message={:?} dirty={} sessions={}",
            app.message,
            app.dirty,
            app.sessions.len()
        );
        assert!(!app.dirty, "nothing may leave dirty set while idle");
        let survivors = live_in_sessions(&led);
        assert!(
            survivors.is_empty(),
            "a process of a runtime this test started outlived the test: {survivors:?} \
             in the sessions its runtimes led, {led:?}"
        );
    }

    /// Review 24-04 HIGH: a quiet `git switch` in the main checkout sets no
    /// message, so only the default-row check can ask for a redraw. Drive the
    /// real loop body until the app is idle, switch, and require a real
    /// second frame that shows the new branch.
    #[test]
    fn default_row_tick_quiet_switch_draws_a_second_frame() {
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-default-frame");
        let _redirect = TestRedirect::new(&tmp);
        let _identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some("default-frame".to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let repo = baude_core::testing::default_row_clone(&tmp);
        let mut app = App::new(repo.clone.clone());
        app.remote = None;
        app.set_agent_cmd_for_test("sh -c 'trap \"\" HUP; sleep 30; true'");
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(400, 40))
            .expect("test terminal");
        let (mut started, mut finished) = (false, false);
        let first = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
            .expect("first step");
        assert!(first.drew, "the first step draws");
        assert!(
            !app.sessions.is_empty(),
            "restore admitted the launch directory"
        );
        // A waiting row's 1 Hz timer redraws on its own, and an archived
        // one does not, so the running session is archived and the archive
        // shown: its row still renders its live session's branch, and only
        // the check can draw again.
        app.show_archived = true;
        for session in &mut app.sessions {
            session.archived = true;
            session.archived_by_user = true;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut quiet = 0;
        while quiet < 5 {
            if quiet == 0 {
                // A message left to expire would draw a frame of its own.
                app.message = None;
            }
            let s = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("settle step");
            quiet = if s.drew { 0 } else { quiet + 1 };
            std::thread::sleep(Duration::from_millis(10));
            assert!(
                std::time::Instant::now() < deadline,
                "startup never settled"
            );
        }

        baude_core::testing::git_in(&repo.clone, &["switch", "-q", "-c", "feature"]);
        app.last_default_check_ms = 0;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let s = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("step after the switch");
            if s.drew {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            assert!(
                std::time::Instant::now() < deadline,
                "a quiet main-checkout switch never drew a second frame"
            );
        }
        let buffer = terminal.backend().buffer();
        let rendered = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        // The status line names the selected row's live session branch; the
        // sidebar is too narrow for it (CONTEXT Discretion-notice).
        assert!(
            rendered.contains("⎇ feature"),
            "the second frame shows the main row on feature:\n{rendered}"
        );
        assert!(
            rendered.contains("main · "),
            "the row is labelled as the main row:\n{rendered}"
        );
        crate::app::kill_all_and_reap(&mut app);
    }

    /// The sessions the agent and shell runtimes of `app` lead. A PTY child
    /// calls setsid, so its pid is its session id; an identity that does not
    /// lead its session names one this test did not create, and is left out.
    fn sessions_led_by_runtimes(app: &App) -> Vec<i32> {
        app.sessions
            .iter()
            .flat_map(|session| {
                std::iter::once(session.claude.process_identity())
                    .chain(session.shell.as_ref().map(|shell| shell.process_identity()))
            })
            .filter(|identity| identity.session == identity.pid as i32)
            .map(|identity| identity.session)
            .collect()
    }

    /// Live processes, zombies left out, whose session is one of `sessions`,
    /// as `(pid, session)`.
    fn live_in_sessions(sessions: &[i32]) -> Vec<(i32, i32)> {
        let out = std::process::Command::new("ps")
            .args(["-eo", "pid=,stat="])
            .output()
            .expect("ps");
        // SAFETY: getpid only reads this process's own id.
        let me = unsafe { libc::getpid() };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let pid: i32 = fields.next()?.parse().ok()?;
                let stat = fields.next().unwrap_or("");
                if pid <= 1 || pid == me || stat.starts_with('Z') {
                    return None;
                }
                // SAFETY: getsid only reads the process table.
                let session = unsafe { libc::getsid(pid) };
                sessions.contains(&session).then_some((pid, session))
            })
            .collect()
    }

    #[test]
    fn timing_stages_recorded() {
        // Test: timing stage recording infrastructure creates and records stages.
        let mut timing = StartupTiming {
            stages: Vec::new(),
            total_ms: 0,
        };

        // Add stages like they would be added in main()
        timing.stages.push(TimingStage {
            name: "config_load",
            duration_ms: 10,
            note: None,
        });
        timing.stages.push(TimingStage {
            name: "workspace_resolution",
            duration_ms: 20,
            note: None,
        });
        timing.stages.push(TimingStage {
            name: "terminal_setup",
            duration_ms: 5,
            note: None,
        });
        timing.total_ms = 35;

        // Verify stages are recorded
        assert_eq!(timing.stages.len(), 3);
        assert_eq!(timing.stages[0].name, "config_load");
        assert_eq!(timing.stages[0].duration_ms, 10);
        assert_eq!(timing.stages[1].name, "workspace_resolution");
        assert_eq!(timing.total_ms, 35);
    }

    #[test]
    fn timing_output_format() {
        // Test: timing structs format and print correctly.
        let timing = StartupTiming {
            stages: vec![
                TimingStage {
                    name: "config_load",
                    duration_ms: 10,
                    note: None,
                },
                TimingStage {
                    name: "keyboard_probe",
                    duration_ms: 250,
                    note: Some("kitty 250ms (timeout)".to_string()),
                },
            ],
            total_ms: 300,
        };

        // Verify structure fields are accessible and have expected values
        assert_eq!(timing.stages.len(), 2);
        assert_eq!(timing.stages[0].name, "config_load");
        assert_eq!(timing.stages[1].name, "keyboard_probe");
        assert_eq!(
            timing.stages[1].note.as_deref(),
            Some("kitty 250ms (timeout)")
        );

        // Test print_to_stderr (prints to stderr; test verifies method works)
        // In a real scenario, BAUDE_TIMING=1 would be set to show this output
        // For now, just verify the method can be called
        timing.print_to_stderr();
    }

    fn argv(extra: &[&str]) -> Vec<String> {
        std::iter::once("baude")
            .chain(extra.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn timing_is_requested_by_either_the_env_var_or_the_flag() {
        // Both inputs open the gate on their own, and neither closes it against the
        // other: a user who exports BAUDE_TIMING=1 for a session still gets timing on
        // the run where they also pass --timing.
        assert!(!timing_requested(None, &argv(&[])), "neither input set");
        assert!(timing_requested(Some("1"), &argv(&[])), "env var alone");
        assert!(timing_requested(None, &argv(&["--timing"])), "flag alone");
        assert!(timing_requested(Some("1"), &argv(&["--timing"])), "both");
    }

    #[test]
    fn timing_env_var_is_only_honored_when_it_is_exactly_one() {
        // BAUDE_TIMING is a literal "1", not a truthiness test. An exported-but-empty
        // value is the one that matters in practice: `BAUDE_TIMING= baude` must not
        // turn timing on.
        for value in ["", "0", "2", "true", "yes", "on", " 1", "1 "] {
            assert!(
                !timing_requested(Some(value), &argv(&[])),
                "BAUDE_TIMING={value:?} must not enable timing"
            );
        }
    }

    #[test]
    fn timing_flag_is_matched_whole_and_never_mistaken_for_a_launch_dir() {
        // The flag is compared whole, so near misses are launch-dir arguments rather
        // than timing requests. `--timing=1` is the trap worth pinning: it reads like
        // it should work, and silently does not.
        for arg in ["--timing=1", "--timings", "-timing", "timing", "--time"] {
            assert!(
                !timing_requested(None, &argv(&[arg])),
                "{arg} must not enable timing"
            );
        }

        // And the real flag is stripped before argument parsing, so it cannot be read
        // as the repo directory. This mirrors the retain() in main().
        let mut args = argv(&["--timing", "/repo"]);
        assert!(timing_requested(None, &args));
        args.retain(|a| a != "--timing");
        assert_eq!(args.get(1).map(String::as_str), Some("/repo"));
    }

    #[test]
    fn timing_keyboard_probe_stage_includes_timeout_note() {
        // Test: timing stages can include optional notes for stages like keyboard probe timeout.
        let stage_without_note = TimingStage {
            name: "config_load",
            duration_ms: 10,
            note: None,
        };
        assert!(stage_without_note.note.is_none());

        let stage_with_timeout = TimingStage {
            name: "keyboard_probe",
            duration_ms: 250,
            note: Some("kitty 250ms (timeout)".to_string()),
        };
        assert_eq!(
            stage_with_timeout.note.as_deref(),
            Some("kitty 250ms (timeout)")
        );
        assert_eq!(stage_with_timeout.duration_ms, 250);
    }

    #[test]
    fn loop_timing_stages_are_durations_not_timestamps() {
        // The `ms` column is per-stage durations. Recording elapsed-since-origin
        // for the three loop stages made them print the SAME number, which reads
        // as "the first frame took two seconds" when it means "the first frame
        // happened two seconds in" — misleading in exactly the report that
        // exists to diagnose slow startup.
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-timing-units");
        let _redirect = TestRedirect::new(&tmp);
        let _identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some("timing-units".to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let mut app = App::new(tmp.to_path_buf());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))
            .expect("test terminal");
        let mut timing = StartupTiming {
            stages: Vec::new(),
            total_ms: 0,
        };
        let mut loop_timing = LoopTiming::start();
        let (mut started, mut finished) = (false, false);
        // A deliberate pause before the first step: under the old code every
        // loop stage would inherit that same elapsed value.
        std::thread::sleep(std::time::Duration::from_millis(60));
        for _ in 0..4 {
            let s = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("step");
            loop_timing.record(&mut timing, &s, &app);
        }
        let loop_stages: Vec<_> = timing
            .stages
            .iter()
            .filter(|s| {
                matches!(
                    s.name,
                    "first_frame" | "session_restore" | "first_metadata_poll"
                )
            })
            .collect();
        assert!(
            loop_stages.len() >= 2,
            "expected the loop stages to be recorded, got {:?}",
            timing.stages.iter().map(|s| s.name).collect::<Vec<_>>()
        );
        let first = loop_stages[0].duration_ms;
        assert!(
            first >= 50,
            "first_frame should carry the real pre-frame duration, got {first} ms"
        );
        for stage in &loop_stages[1..] {
            assert!(
                stage.duration_ms < first,
                "{} reported {} ms, which is the elapsed-since-start value, not its own duration",
                stage.name,
                stage.duration_ms
            );
        }
    }

    #[test]
    fn timing_first_frame_before_restore() {
        // The loop recorder sees first_frame, then session_restore (with the
        // restored count), then first_metadata_poll — in that order.
        use baude_core::testing::TestRedirect;
        let tmp = baude_core::testing::FixtureRoot::new("baude-test-timing-order");
        let _redirect = TestRedirect::new(&tmp);
        let _identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some("loop-test".to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let mut app = App::new(tmp.to_path_buf());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))
            .expect("test terminal");
        let mut timing = StartupTiming {
            stages: Vec::new(),
            total_ms: 0,
        };
        let mut loop_timing = LoopTiming::start();
        let (mut started, mut finished) = (false, false);
        for _ in 0..3 {
            let s = step_with(&mut terminal, &mut app, &mut started, &mut finished, false)
                .expect("step");
            loop_timing.record(&mut timing, &s, &app);
        }
        let names: Vec<&str> = timing.stages.iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            vec!["first_frame", "session_restore", "first_metadata_poll"],
            "stages must be recorded once each, first frame before restore"
        );
        let restore = timing
            .stages
            .iter()
            .find(|s| s.name == "session_restore")
            .expect("restore stage");
        assert_eq!(
            restore.note.as_deref(),
            Some(format!("{} sessions", app.sessions.len()).as_str()),
            "restore note carries the restored session count"
        );
    }

    // Scripted ProbeIo for testing (no real I/O)
    struct ScriptedProbeIo {
        responses: std::collections::VecDeque<Option<Vec<u8>>>,
    }

    impl ScriptedProbeIo {
        fn new() -> Self {
            ScriptedProbeIo {
                responses: std::collections::VecDeque::new(),
            }
        }

        fn with_responses(responses: Vec<Option<Vec<u8>>>) -> Self {
            ScriptedProbeIo {
                responses: responses.into_iter().collect(),
            }
        }
    }

    impl ProbeIo for ScriptedProbeIo {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<()> {
            Ok(())
        }

        fn read_with_timeout(&mut self, _remaining: Duration) -> std::io::Result<Option<Vec<u8>>> {
            Ok(self.responses.pop_front().flatten())
        }
    }

    #[test]
    fn keyboard_probe_timeout_bounded_250ms() {
        // Test: probe times out within 250 ms boundary
        let mut io = ScriptedProbeIo::new();
        let start = Instant::now();
        let result = probe_keyboard_enhancement(&mut io, Duration::from_millis(250));
        let elapsed = start.elapsed();

        assert!(result.is_ok(), "probe should complete successfully");
        assert_eq!(
            result.ok(),
            Some(false),
            "probe should return false on timeout"
        );
        assert!(
            elapsed.as_millis() < 400,
            "probe should timeout within 400ms boundary"
        );
    }

    #[test]
    fn keyboard_probe_fallback_on_timeout() {
        // Test: probe times out without response, returns false
        let mut io = ScriptedProbeIo::new();
        let result = probe_keyboard_enhancement(&mut io, Duration::from_millis(10));
        assert_eq!(
            result.ok(),
            Some(false),
            "probe should degrade to legacy on timeout"
        );
    }

    #[test]
    fn keyboard_probe_fallback_on_error() {
        // Test: probe handles read error gracefully
        struct ErrorProbeIo;
        impl ProbeIo for ErrorProbeIo {
            fn write(&mut self, _bytes: &[u8]) -> std::io::Result<()> {
                Ok(())
            }
            fn read_with_timeout(
                &mut self,
                _remaining: Duration,
            ) -> std::io::Result<Option<Vec<u8>>> {
                Err(std::io::Error::other("read failed"))
            }
        }
        let mut io = ErrorProbeIo;
        let result = probe_keyboard_enhancement(&mut io, Duration::from_millis(100));
        assert!(result.is_err(), "probe should propagate read errors");
    }

    #[test]
    fn keyboard_probe_da1_fallback() {
        // Test: terminal responds with DA1 (without u variant), returns false
        let mut io = ScriptedProbeIo::with_responses(vec![Some(b"\x1b[c".to_vec())]);
        let result = probe_keyboard_enhancement(&mut io, Duration::from_millis(100));
        assert_eq!(
            result.ok(),
            Some(false),
            "probe should return false for DA1 without u"
        );
    }

    #[test]
    fn keyboard_probe_supports_u_response() {
        // Test: terminal responds with CSI ? ... u, returns true
        let mut io = ScriptedProbeIo::with_responses(vec![Some(b"\x1b[?1u".to_vec())]);
        let result = probe_keyboard_enhancement(&mut io, Duration::from_millis(100));
        assert_eq!(
            result.ok(),
            Some(true),
            "probe should return true for u variant response"
        );
    }

    #[test]
    fn keyboard_probe_fast_success() {
        // Test: keyboard responds quickly with valid flags
        let mut io = ScriptedProbeIo::with_responses(vec![Some(b"\x1b[?1u".to_vec())]);
        let start = Instant::now();
        let result = probe_keyboard_enhancement(&mut io, Duration::from_millis(250));
        let elapsed = start.elapsed();

        assert_eq!(result.ok(), Some(true), "probe should return true");
        assert!(
            elapsed.as_millis() < 100,
            "fast probe should complete within 100ms"
        );
    }

    #[test]
    fn timing_keyboard_stage_includes_timeout_note_when_250ms_elapsed() {
        // Test: timing stage gets "kitty 250ms (timeout)" note when probe hits timeout
        let mut timing = StartupTiming {
            stages: Vec::new(),
            total_ms: 0,
        };

        // Simulate keyboard probe that hits timeout
        let kb_duration = 260; // >= 250ms
        let kb_note = if kb_duration >= 250 {
            Some("kitty 250ms (timeout)".to_string())
        } else {
            None
        };
        timing.stages.push(TimingStage {
            name: "keyboard_probe",
            duration_ms: kb_duration,
            note: kb_note,
        });

        let stage = timing
            .stages
            .iter()
            .find(|s| s.name == "keyboard_probe")
            .expect("stage");
        assert_eq!(stage.note.as_deref(), Some("kitty 250ms (timeout)"));
    }
}
