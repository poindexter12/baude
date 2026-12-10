"""Drive a baude TUI binary in a real pty and advance on observed frames.

usage: python3 -I drive_tui.py <baude-binary> <launch-dir> <out-prefix> [admit|quit]
           [--wait-first TEXT] [--wait-marker FILE TEXT]
           [--no-marker FILE TEXT --settle SECONDS] [--show-all] [--deadline SECONDS]

The environment is passed through unchanged; the caller builds it, under
`env -i`, with every path in scratch. The child runs in <launch-dir> with
<launch-dir> as its argument, in a 50 by 300 pty.

Every step replays the output through the sibling screen.py model and waits
until the expected text is on screen or --deadline seconds, default 20, pass.
A missed deadline is written as `timeout_<step>=true` and fails the run.

- The first wait is for --wait-first TEXT, else for a non-blank bottom line.
- `admit`, the default: send `n`, wait for the modal title
  `new session — repo path or github url`, send Enter, wait until the bottom
  line differs from the one before Enter, then quit.
- `quit`: only the first wait, then quit.
- --wait-marker FILE TEXT: after the first wait, keep pumping and reading FILE
  until it holds a tab-separated `<pid> <lstart> <cwd>` line whose cwd is TEXT,
  before any quit key; records `marker_after=<seconds>` or `timeout_marker=true`.
- --no-marker FILE TEXT --settle S: after the first wait, keep pumping for S
  seconds and record `marker_absent=true` when no such line appeared, else
  `marker_absent=false`.
- --show-all: a TUI launched outside a saved repository scopes its sidebar to
  the launch folder and hides other rows behind `<dir> · N more · f to show`.
  When that hint is on screen after the first frame, and again just before
  quit, press Ctrl-Q and `f` and wait until the hint is gone, so the screen
  shows every row; records `show_all=<presses>` or `timeout_show_all=true`.
  The first wait then ends on the hint or on --wait-first TEXT, and TEXT is
  waited for again after `f`.
- Quit is Ctrl-Q, which steps out to the sidebar, then `q`. Just before Ctrl-Q
  `alive_before_quit` is recorded from waitpid(WNOHANG).

Writes <out>.raw, the byte stream; <out>.txt, an ANSI-stripped copy; and
<out>.marks, one name=value line per mark: byte offsets `first_frame`,
`before_n`, `before_enter` and `before_quit`, `alive_before_quit`,
`exit_status`, the marker fields and any `timeout_<step>`. Exits 0 only when no
deadline passed and the TUI exited 0.
"""
import fcntl
import importlib.util
import os
import pty
import re
import select
import struct
import sys
import termios
import time

ROWS, COLS = 50, 300
MODAL_TITLE = "new session — repo path or github url"
SHOW_ALL_HINT = " more · f to show"
SETTLE_QUIET = 0.5
KEY_GAP = 0.4

# The import must leave no __pycache__ beside the scripts: c5.sh refuses to
# build HEAD from a working tree that is not clean.
sys.dont_write_bytecode = True
_here = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("c5_screen", os.path.join(_here, "screen.py"))
_screen = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_screen)
Screen = _screen.Screen


def usage(message):
    sys.stderr.write(f"drive_tui.py: {message}\n")
    sys.stderr.write(__doc__.split("\n\n")[1] + "\n")
    sys.exit(2)


def parse(argv):
    if len(argv) < 3:
        usage("missing arguments")
    opts = {
        "binary": argv[0],
        "launch": argv[1],
        "out": argv[2],
        "mode": "admit",
        "wait_first": None,
        "wait_marker": None,
        "no_marker": None,
        "settle": None,
        "show_all": False,
        "deadline": 20.0,
    }
    rest = argv[3:]
    i = 0
    while i < len(rest):
        arg = rest[i]
        if arg in ("admit", "quit"):
            opts["mode"] = arg
            i += 1
        elif arg == "--wait-first" and i + 1 < len(rest):
            opts["wait_first"] = rest[i + 1]
            i += 2
        elif arg == "--wait-marker" and i + 2 < len(rest):
            opts["wait_marker"] = (rest[i + 1], rest[i + 2])
            i += 3
        elif arg == "--no-marker" and i + 2 < len(rest):
            opts["no_marker"] = (rest[i + 1], rest[i + 2])
            i += 3
        elif arg == "--settle" and i + 1 < len(rest):
            opts["settle"] = float(rest[i + 1])
            i += 2
        elif arg == "--show-all":
            opts["show_all"] = True
            i += 1
        elif arg == "--deadline" and i + 1 < len(rest):
            opts["deadline"] = float(rest[i + 1])
            i += 2
        else:
            usage(f"unknown or incomplete argument {arg!r}")
    if opts["wait_marker"] and opts["no_marker"]:
        usage("--wait-marker and --no-marker are exclusive")
    if opts["no_marker"] and opts["settle"] is None:
        usage("--no-marker needs --settle")
    return opts


class Driver:
    def __init__(self, fd, pid):
        self.fd, self.pid = fd, pid
        self.buf = bytearray()
        self.screen = Screen(ROWS, COLS)
        self.eof = False
        self.status = None
        self.last_byte_at = time.monotonic()

    def pump(self, seconds):
        """Read for up to `seconds`; return True when new bytes arrived."""
        got = False
        end = time.monotonic() + seconds
        while not self.eof:
            left = end - time.monotonic()
            if left <= 0:
                break
            ready, _, _ = select.select([self.fd], [], [], min(left, 0.05))
            if not ready:
                continue
            try:
                chunk = os.read(self.fd, 65536)
            except OSError:
                chunk = b""
            if not chunk:
                self.eof = True
                break
            self.buf.extend(chunk)
            self.screen.feed(chunk)
            self.last_byte_at = time.monotonic()
            got = True
        return got

    def lines(self):
        return self.screen.lines()

    def bottom(self):
        for line in reversed(self.lines()):
            if line.strip():
                return line
        return ""

    def on_screen(self, text):
        return any(text in line for line in self.lines())

    def wait(self, predicate, deadline, quiet=SETTLE_QUIET):
        """Pump until `predicate` holds and either output has been quiet for
        `quiet` seconds or the predicate has held for three times that, so a
        TUI that keeps redrawing still settles; or until `deadline` passes.
        Returns True when the predicate held."""
        end = time.monotonic() + deadline
        held_since = None
        while time.monotonic() < end:
            self.pump(0.1)
            now = time.monotonic()
            if predicate():
                held_since = held_since or now
                if now - self.last_byte_at >= quiet or now - held_since >= 3 * quiet:
                    return True
            else:
                held_since = None
                if self.eof:
                    return False
        return predicate()

    def alive(self):
        if self.status is not None:
            return False
        try:
            wpid, status = os.waitpid(self.pid, os.WNOHANG)
        except ChildProcessError:
            return False
        if wpid == 0:
            return True
        self.status = status
        return False


def marker_seen(path, cwd):
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as handle:
            for line in handle:
                fields = line.rstrip("\n").split("\t")
                if len(fields) >= 3 and fields[2] == cwd:
                    return True
    except FileNotFoundError:
        return False
    return False


def main():
    opts = parse(sys.argv[1:])
    binary, launch, out = opts["binary"], opts["launch"], opts["out"]
    deadline = opts["deadline"]
    pid, fd = pty.fork()
    if pid == 0:
        try:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
            os.chdir(launch)
            os.execv(binary, [binary, launch])
        finally:
            os._exit(127)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    d = Driver(fd, pid)
    marks = {}
    timeouts = []
    started = time.monotonic()

    presses = 0

    def show_all():
        """Press f while the folder-context hint hides rows."""
        nonlocal presses
        if not opts["show_all"] or not d.on_screen(SHOW_ALL_HINT):
            return True
        time.sleep(KEY_GAP)
        os.write(fd, b"\x11")  # Ctrl-Q: the sidebar owns f
        d.pump(KEY_GAP)
        os.write(fd, b"f")
        presses += 1
        return d.wait(lambda: not d.on_screen(SHOW_ALL_HINT), deadline)

    # First frame: the keyboard probe waits 250 ms, then restore and the first draw.
    text = opts["wait_first"]
    if text and opts["show_all"]:
        first = d.wait(lambda: d.on_screen(text) or d.on_screen(SHOW_ALL_HINT), deadline)
    elif text:
        first = d.wait(lambda: d.on_screen(text), deadline)
    else:
        first = d.wait(lambda: bool(d.bottom().strip()), deadline)
    if first and opts["show_all"]:
        if not show_all():
            timeouts.append("show_all")
        if text and not d.on_screen(text):
            first = d.wait(lambda: d.on_screen(text), deadline)
    marks["first_frame"] = len(d.buf)
    marks["first_frame_after"] = f"{time.monotonic() - started:.2f}"
    if not first:
        timeouts.append("first")

    if first and opts["mode"] == "admit":
        marks["before_n"] = len(d.buf)
        time.sleep(KEY_GAP)  # past the 150 ms sidebar settle gate
        os.write(fd, b"n")
        if not d.wait(lambda: d.on_screen(MODAL_TITLE), deadline):
            timeouts.append("modal")
        marks["before_enter"] = len(d.buf)
        before = d.bottom()
        os.write(fd, b"\r")
        if not d.wait(lambda: d.bottom() != before, deadline):
            timeouts.append("enter")

    if first and opts["wait_marker"]:
        path, cwd = opts["wait_marker"]
        begin = time.monotonic()
        end = begin + deadline
        seen = marker_seen(path, cwd)
        while not seen and time.monotonic() < end and not d.eof:
            d.pump(0.2)
            seen = marker_seen(path, cwd)
        if seen:
            # Recorded the moment this invocation's session command wrote its line.
            marks["marker_after"] = f"{time.monotonic() - begin:.2f}"
            d.wait(lambda: True, 2.0)  # let the frame that follows the start settle
        else:
            timeouts.append("marker")

    if first and opts["no_marker"]:
        path, cwd = opts["no_marker"]
        end = time.monotonic() + opts["settle"]
        seen = marker_seen(path, cwd)
        while not seen and time.monotonic() < end and not d.eof:
            d.pump(0.2)
            seen = marker_seen(path, cwd)
        marks["marker_absent"] = "false" if seen else "true"

    if first and opts["show_all"]:
        if not show_all() and "show_all" not in timeouts:
            timeouts.append("show_all")
        marks["show_all"] = presses
    marks["before_quit"] = len(d.buf)
    marks["alive_before_quit"] = "true" if d.alive() else "false"
    if marks["alive_before_quit"] == "true":
        time.sleep(KEY_GAP)
        os.write(fd, b"\x11")  # Ctrl-Q: step out to the sidebar
        d.pump(KEY_GAP)
        os.write(fd, b"q")
        end = time.monotonic() + deadline
        while time.monotonic() < end and d.alive():
            d.pump(0.1)
            if d.eof:
                time.sleep(0.05)
        if d.alive():
            timeouts.append("quit")
            os.kill(pid, 9)
            _, d.status = os.waitpid(pid, 0)
    d.pump(0.2)
    if d.status is None:
        try:
            _, d.status = os.waitpid(pid, 0)
        except ChildProcessError:
            pass
    os.close(fd)

    exit_status = os.waitstatus_to_exitcode(d.status) if d.status is not None else "unknown"
    marks["exit_status"] = exit_status
    for step in timeouts:
        marks[f"timeout_{step}"] = "true"

    with open(out + ".raw", "wb") as handle:
        handle.write(bytes(d.buf))
    text = re.sub(rb"\x1b\[[0-9;:?<>=]*[ -/]*[@-~]", b"\n", bytes(d.buf))
    text = re.sub(rb"\x1b\][^\x07]*\x07", b"", text)
    text = re.sub(rb"\x1b[()][A-Za-z0-9]", b"", text)
    text = re.sub(rb"\x1b[=>78]", b"", text)
    with open(out + ".txt", "wb") as handle:
        handle.write(text)
    with open(out + ".marks", "w", encoding="utf-8") as handle:
        for key, value in marks.items():
            handle.write(f"{key}={value}\n")
    print(f"bytes={len(d.buf)} " + " ".join(f"{k}={v}" for k, v in marks.items()))
    sys.exit(0 if not timeouts and exit_status == 0 else 1)


if __name__ == "__main__":
    main()
