#!/usr/bin/env python3
"""Read-only check of the owner's live 3.0 state migration, criterion 2.

usage: python3 -I check-live-migration.py <mode> [options]

Modes:
  baseline   --config DIR --md OUT [--private DIR] [--rehearsal]
  preflight  --config DIR --workspaces LIST --binary PATH --sha256 HEX
  destination --dir DIR [--create] [--deny-extra DIR]... [--rehearsal]
  archive    --config DIR --dir DIR [--create] [--name NAME] [--private DIR]
             [--deny-extra DIR]... [--rehearsal]
  before     --config DIR --audit JSON --dispositions FILE --tui-binary PATH
             --daemon-binary PATH --workspaces LIST --out JSON [--tarball PATH]
             [--expect-audit N] [--private DIR] [--rehearsal]
  after      --config DIR --before JSON --files LIST --observed FILE
             --captures DIR --private-log PATH [--snapshot DIR | --rejudge DIR]
             [--private DIR] [--rehearsal]
  verdict-self-test --pair DIR

Route B, review cycle 3: there is no preview. No mode runs baude or bauded.
The only subprocesses are `git -C <repo> <read command>` with
GIT_OPTIONAL_LOCKS=0, `/usr/bin/tar` inside `archive` and `pgrep -x` inside
`preflight` and `before`. State files, suppression stores and config.json are
opened read-only; daemon-vapid.json is never opened; the tarball is read in
memory member by member, for state files only, and never extracted. No mode
prints an environment value or a config.json value.

Every audit candidate is `<state filename>:<checkout key>`. Stdout names rows
by id and checks by name; names, paths, branches, notices and GET /rows bodies
go only to the private directory, `--private` or
${BAUDE_LIVE_PRIVATE:-$HOME/.local/state/baude-v3-live}, or the
`--private-log` file. `--rehearsal` allows a temporary private directory and
tarball and prefixes every output line with `REHEARSAL `.

Each mode prints one `PASS <check>` or `FAIL <check>` line per check and exits
0 only after its final `<mode>: PASS` line; `after` ends `live check: PASS`.
"""
import argparse
import datetime
import fnmatch
import hashlib
import io
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile

SCRIPT = os.path.realpath(os.path.abspath(__file__))
PREFIX = ""
ROLES_DEMOTED = ("main", "managed_branch")
KINDS = ("moved", "same-row", "not-created", "held", "unusable-holder", "removed",
         "unresolved", "left")
OBSERVED_RE = re.compile(
    r"^(?P<id>\S+) default=(?P<default>checkout|not_created|held|unresolved|removed|none)"
    r" branch=(?P<branch>\S+) migration=(?P<migration>demoted|left|none)"
    r" why=(?P<why>yes|no)$"
)


# --- output -----------------------------------------------------------------

class Report:
    def __init__(self):
        self.failed = []

    def ok(self, name):
        say("PASS " + name)

    def fail(self, name):
        self.failed.append(name)
        say("FAIL " + name)

    def check(self, cond, name):
        if cond:
            self.ok(name)
        else:
            self.fail(name)
        return cond


def say(line):
    sys.stdout.write(PREFIX + line + "\n")
    sys.stdout.flush()


def refuse(name, code=1):
    say("FAIL " + name)
    sys.exit(code)


def finish(report, label):
    if report.failed:
        say("%s: FAIL" % label)
        sys.exit(1)
    say("%s: PASS" % label)
    sys.exit(0)


# --- paths --------------------------------------------------------------------

def home():
    return os.path.realpath(os.path.expanduser("~"))


def real(path):
    return os.path.realpath(os.path.abspath(path))


def resolve_nearest(path):
    """realpath of PATH, or of its nearest existing parent plus the rest."""
    path = os.path.abspath(path)
    rest = []
    probe = path
    while not os.path.lexists(probe):
        parent = os.path.dirname(probe)
        if parent == probe:
            break
        rest.insert(0, os.path.basename(probe))
        probe = parent
    return os.path.join(os.path.realpath(probe), *rest) if rest else os.path.realpath(probe)


def under(path, root):
    if not root:
        return False
    return path == root or path.startswith(root.rstrip(os.sep) + os.sep)


def repo_root():
    """This repository, found by walking up from the script for a .git entry."""
    probe = os.path.dirname(SCRIPT)
    while True:
        if os.path.lexists(os.path.join(probe, ".git")):
            return probe
        parent = os.path.dirname(probe)
        if parent == probe:
            return None
        probe = parent


def temp_roots():
    roots = ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders",
             "/private/tmp/claude-503"]
    tmpdir = os.environ.get("TMPDIR")
    if tmpdir:
        roots.append(tmpdir)
    out = []
    for root in roots:
        out.append(os.path.abspath(root).rstrip(os.sep) or os.sep)
        out.append(real(root))
    return sorted(set(out))


def denied_roots(rehearsal, extra=()):
    """The destination rule's denied roots, resolved."""
    h = home()
    roots = []
    if not rehearsal:
        roots += temp_roots()
    repo = repo_root()
    if repo:
        roots.append(real(repo))
    for rel in (".config/baude", "Desktop", "Documents", "Library/Mobile Documents",
                "Library/CloudStorage", "Dropbox", "Google Drive", "OneDrive"):
        roots.append(resolve_nearest(os.path.join(h, rel)))
    for item in extra:
        roots.append(resolve_nearest(item))
    return roots


def private_dir(arg, config, rehearsal, create=True):
    """The private directory, mode 0700, refused inside the repository, a
    temporary directory or the config directory."""
    if arg:
        path = arg
    else:
        env = os.environ.get("BAUDE_LIVE_PRIVATE")
        path = env if env else os.path.join(home(), ".local", "state", "baude-v3-live")
    path = os.path.abspath(path)
    resolved = resolve_nearest(path)
    repo = repo_root()
    if repo and under(resolved, real(repo)):
        refuse("private-dir inside-repository")
    if config and under(resolved, real(config)):
        refuse("private-dir inside-config")
    if not rehearsal and any(under(resolved, root) for root in temp_roots()):
        refuse("private-dir temporary")
    if create:
        os.makedirs(path, mode=0o700, exist_ok=True)
        os.chmod(path, 0o700)
    return path


def write_private(path, data, root=None):
    """Write DATA to PATH mode 0600 without following a link at PATH."""
    if isinstance(data, str):
        data = data.encode("utf-8", "surrogateescape")
    if root is not None and not under(resolve_nearest(path), real(root)):
        refuse("private-write outside-private")
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    try:
        os.fchmod(fd, 0o600)
        view = memoryview(data)
        while view:
            n = os.write(fd, view)
            view = view[n:]
    finally:
        os.close(fd)


def guard_output(path, config):
    """An --md, --out or --private-log path never lands in the config dir."""
    resolved = resolve_nearest(path)
    if config and under(resolved, real(config)):
        refuse("output inside-config")
    return resolved


# --- reading --------------------------------------------------------------------

def read_bytes(path):
    with open(path, "rb") as handle:
        return handle.read()


def sha_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def sha_text(text):
    return hashlib.sha256(text.encode("utf-8", "surrogateescape")).hexdigest()


def is_state_name(name):
    if name.startswith("."):
        return False
    return fnmatch.fnmatchcase(name, "state-*.json") or fnmatch.fnmatchcase(name, "daemon-state-*.json")


def is_daemon(name):
    return name.startswith("daemon-state-")


def workspace_of(name):
    stem = name[:-len(".json")]
    return stem[len("daemon-state-"):] if is_daemon(name) else stem[len("state-"):]


def state_names(directory):
    try:
        names = os.listdir(directory)
    except OSError:
        return []
    out = []
    for name in names:
        if is_state_name(name) and stat.S_ISREG(os.lstat(os.path.join(directory, name)).st_mode):
            out.append(name)
    return sorted(out)


def suppression_names(directory):
    try:
        names = os.listdir(directory)
    except OSError:
        return []
    return sorted(n for n in names if fnmatch.fnmatchcase(n, "suppressed-admissions-*.json"))


def path_of(value):
    if isinstance(value, list):
        return os.fsdecode(bytes(value))
    if value is None:
        return None
    return str(value)


def parse_state(data):
    doc = json.loads(data)
    state = doc.get("state") or {}
    return doc.get("schema_version"), state.get("repositories") or [], state.get("checkouts") or []


def short(branch):
    if branch is None:
        return None
    return branch[len("refs/heads/"):] if branch.startswith("refs/heads/") else branch


def row_view(row):
    return {
        "key": row.get("key"),
        "repository_key": row.get("repository_key"),
        "role": row.get("role"),
        "observed_branch": row.get("observed_branch"),
        "observed_path": path_of(row.get("observed_path")),
        "managed_by_baude": bool(row.get("managed_by_baude")),
    }


def repo_name(main):
    main = (main or "").rstrip(os.sep)
    return os.path.basename(main) or main


# --- git ------------------------------------------------------------------------

def git_bin():
    return shutil.which("git") or "/usr/bin/git"


def git_env():
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env["GIT_OPTIONAL_LOCKS"] = "0"
    env["GIT_TERMINAL_PROMPT"] = "0"
    return env


def git_read(repo, *args):
    """(exit code, stdout) of a git read command in REPO; (-1, "") on error."""
    try:
        out = subprocess.run([git_bin(), "-C", repo] + list(args), stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, env=git_env(), timeout=10)
    except Exception:
        return -1, ""
    return out.returncode, out.stdout.decode("utf-8", "surrogateescape")


def git_version():
    try:
        out = subprocess.run([git_bin(), "--version"], stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, env=git_env(), timeout=10)
    except Exception:
        return ""
    return out.stdout.decode("utf-8", "replace").strip()


def recorded_heads(main):
    """{remote: short target} of every recorded refs/remotes/<remote>/HEAD."""
    rc, out = git_read(main, "for-each-ref", "--format=%(refname) %(symref)", "refs/remotes")
    if rc != 0:
        return None
    heads = {}
    for line in out.splitlines():
        parts = line.split(" ", 1)
        if len(parts) != 2 or not parts[1]:
            continue
        ref, target = parts
        if not ref.endswith("/HEAD"):
            continue
        remote = ref[len("refs/remotes/"):-len("/HEAD")]
        prefix = "refs/remotes/%s/" % remote
        heads[remote] = target[len(prefix):] if target.startswith(prefix) else target
    return heads


def repo_capture(main):
    capture = {}
    for name, args in (
        ("worktrees", ("worktree", "list", "--porcelain")),
        ("refs", ("for-each-ref", "--format=%(refname) %(objectname) %(symref)",
                  "refs/heads", "refs/remotes")),
        ("remotes", ("remote",)),
        ("branch_remotes", ("config", "--get-regexp", r"^branch\..*\.remote$")),
    ):
        rc, out = git_read(main, *args)
        if name == "branch_remotes" and rc == 1:
            rc, out = 0, ""
        capture[name] = out if rc == 0 else "<git exit %d>" % rc
    return capture


def head_capture(path):
    rc, sym = git_read(path, "symbolic-ref", "-q", "HEAD")
    symbolic = sym.strip() if rc == 0 else ("" if rc == 1 else "<git exit %d>" % rc)
    rc, commit = git_read(path, "rev-parse", "HEAD")
    return {"symbolic": symbolic, "commit": commit.strip() if rc == 0 else "<git exit %d>" % rc}


# --- tarball --------------------------------------------------------------------

def tar_state_members(tarball, base):
    """{state file: sha256} for members `<base>/<state file>`, read in memory."""
    found = {}
    with tarfile.open(tarball, "r:gz") as archive:
        for member in archive.getmembers():
            name = member.name
            if name.startswith("./"):
                name = name[2:]
            parts = name.split("/")
            if len(parts) != 2 or parts[0] != base or not is_state_name(parts[1]):
                continue
            if not member.isfile():
                continue
            handle = archive.extractfile(member)
            found[parts[1]] = sha_bytes(handle.read())
    return found


# --- preflight ------------------------------------------------------------------

def load_config_json(config):
    path = os.path.join(config, "config.json")
    if not os.path.exists(path):
        return None, True
    try:
        with open(path, "rb") as handle:
            return json.load(handle), True
    except Exception:
        return None, False


def preflight_checks(report, config, workspaces, rehearsal):
    h = home()
    xdg = os.environ.get("XDG_CONFIG_HOME")
    if rehearsal:
        base = real(xdg) if xdg else real(os.path.join(h, ".config"))
        report.check(real(config) == os.path.join(base, "baude"), "xdg")
    else:
        xdg_ok = (xdg is None) or real(xdg) == real(os.path.join(h, ".config"))
        report.check(xdg_ok and real(config) == real(os.path.join(h, ".config", "baude")), "xdg")
    report.check("BAUDE_DAEMON_URL" not in os.environ, "daemon-url-env")
    auto = os.environ.get("BAUDE_AUTO_DAEMON")
    report.check(auto is None or auto not in ("1", "true"), "auto-daemon-env")
    doc, readable = load_config_json(config)
    if not readable:
        report.fail("config-readable")
        doc = {}
    doc = doc if isinstance(doc, dict) else {}
    report.check(doc.get("daemon_url") is None, "config-daemon-url")
    report.check(doc.get("auto_daemon") is not True, "config-auto-daemon")
    spaces = doc.get("workspaces") if isinstance(doc.get("workspaces"), dict) else {}
    for ws in workspaces:
        entry = spaces.get(ws) if isinstance(spaces.get(ws), dict) else {}
        report.check(entry.get("daemon_url") is None, "workspace-daemon-url " + ws)
    if rehearsal:
        say("SKIP no-baude-process")
        say("SKIP no-bauded-process")
    else:
        for name in ("baude", "bauded"):
            try:
                rc = subprocess.run(["pgrep", "-x", name], stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL, timeout=10).returncode
            except Exception:
                rc = -1
            report.check(rc == 1, "no-%s-process" % name)


def mode_preflight(args):
    report = Report()
    workspaces = [w for w in args.workspaces.split(",") if w]
    preflight_checks(report, args.config, workspaces, args.rehearsal)
    try:
        digest = sha_file(args.binary)
    except OSError:
        digest = ""
    report.check(digest == args.sha256.lower(), "binary")
    finish(report, "preflight")


# --- destination and archive ----------------------------------------------------

def destination_rule(report, directory, create, extra, rehearsal):
    """Apply the rule; return (resolved, stat) on PASS, else None."""
    directory = os.path.abspath(directory)
    roots = denied_roots(rehearsal, extra)
    resolved = resolve_nearest(directory)
    if any(under(resolved, root) for root in roots):
        report.fail("destination-denied")
        return None
    if os.path.lexists(directory) and not os.path.isdir(directory):
        report.fail("destination-not-dir")
        return None
    if create and not os.path.lexists(directory):
        os.makedirs(directory, mode=0o700)
        os.chmod(directory, 0o700)
        resolved = resolve_nearest(directory)
        if any(under(resolved, root) for root in denied_roots(rehearsal, extra)):
            report.fail("destination-denied")
            return None
    report.ok("destination-allowed")
    st = os.stat(resolved) if os.path.isdir(resolved) else None
    return resolved, st


def mode_destination(args):
    report = Report()
    destination_rule(report, args.dir, args.create, args.deny_extra or [], args.rehearsal)
    finish(report, "destination")


def archive_mode(args):
    report = Report()
    config = os.path.abspath(args.config)
    private = private_dir(args.private, config, args.rehearsal)
    ruled = destination_rule(report, args.dir, args.create, args.deny_extra or [], args.rehearsal)
    if ruled is None:
        finish(report, "archive")
    resolved, checked = ruled
    if checked is None:
        report.fail("archive-dir-missing")
        finish(report, "archive")
    name = args.name or datetime.datetime.now(datetime.timezone.utc).strftime("baude-config-%Y%m%dT%H%M%SZ.tgz")
    if "/" in name or name in (".", "..") or not name:
        report.fail("archive-name")
        finish(report, "archive")
    try:
        dfd = os.open(resolved, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    except OSError:
        report.fail("archive-dir-moved")
        finish(report, "archive")
    try:
        opened = os.fstat(dfd)
        if (opened.st_dev, opened.st_ino) != (checked.st_dev, checked.st_ino):
            report.fail("archive-dir-moved")
            finish(report, "archive")
        report.ok("archive-dir-same")
        try:
            fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600,
                         dir_fd=dfd)
        except FileExistsError:
            report.fail("archive-exists")
            finish(report, "archive")
        except OSError as error:
            if error.errno in (40, 62):  # ELOOP on a planted link
                report.fail("archive-exists")
            else:
                report.fail("archive-create")
            finish(report, "archive")
        report.ok("archive-exclusive")
        ok = False
        try:
            os.fchmod(fd, 0o600)
            source = real(config) if os.path.exists(config) else config
            parent, base = os.path.dirname(source), os.path.basename(source)
            try:
                rc = subprocess.run(["/usr/bin/tar", "-czf", "-", "-C", parent, base], stdout=fd,
                                    stderr=subprocess.DEVNULL, timeout=600).returncode
            except Exception:
                rc = -1
            if rc == 0:
                os.fsync(fd)
                ok = True
        finally:
            os.close(fd)
        if not ok:
            try:
                os.unlink(name, dir_fd=dfd)
            except OSError:
                pass
            report.fail("archive-tar")
            finish(report, "archive")
        report.ok("archive-tar")
        rfd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=dfd)
        rst = os.fstat(rfd)
        report.check(stat.S_ISREG(rst.st_mode) and (rst.st_mode & 0o777) == 0o600, "archive-mode")
        tarball = os.path.join(resolved, name)
        with os.fdopen(rfd, "rb") as handle:
            data = handle.read()
    finally:
        os.close(dfd)
    try:
        members = tar_state_members_bytes(data, base)
        report.ok("archive-listable")
    except Exception:
        report.fail("archive-listable")
        finish(report, "archive")
    for state in state_names(config):
        live = sha_file(os.path.join(config, state))
        report.check(members.get(state) == live, "archive-member " + state)
    if not report.failed:
        write_private(os.path.join(private, "tarball.txt"), tarball + "\n", private)
        say("tarball " + tarball)
    finish(report, "archive")


def tar_state_members_bytes(data, base):
    found = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for member in archive.getmembers():
            name = member.name[2:] if member.name.startswith("./") else member.name
            parts = name.split("/")
            if len(parts) != 2 or parts[0] != base or not is_state_name(parts[1]):
                continue
            if member.isfile():
                found[parts[1]] = sha_bytes(archive.extractfile(member).read())
    return found


def tarball_checks(report, tarball, config, rehearsal, names):
    """before's tarball proof: mode, place, listing and state members."""
    if not tarball or not os.path.isfile(tarball) or os.path.islink(tarball):
        report.fail("tarball-present")
        return None
    report.ok("tarball-present")
    report.check((os.stat(tarball).st_mode & 0o777) == 0o600, "tarball-mode")
    resolved = real(tarball)
    report.check(not any(under(os.path.dirname(resolved), root)
                         for root in denied_roots(rehearsal)), "tarball-place")
    base = os.path.basename(real(config))
    try:
        members = tar_state_members(resolved, base)
        report.ok("tarball-listable")
    except Exception:
        report.fail("tarball-listable")
        return None
    for state in names:
        report.check(members.get(state) == sha_file(os.path.join(config, state)),
                     "tarball-member " + state)
    return members


# --- baseline -------------------------------------------------------------------

def live_head(path):
    rc, out = git_read(path, "symbolic-ref", "-q", "HEAD")
    if rc == 0:
        return out.strip()
    rc, out = git_read(path, "rev-parse", "--short", "HEAD")
    return ("detached " + out.strip()) if rc == 0 else "unreadable"


def mode_baseline(args):
    report = Report()
    config = os.path.abspath(args.config)
    private = private_dir(args.private, config, args.rehearsal)
    record = os.path.join(private, "audit-baseline.json")
    if os.path.lexists(record):
        refuse("baseline-exists")
    md = guard_output(args.md, config)
    candidates = []
    files = []
    for name in state_names(config):
        data = read_bytes(os.path.join(config, name))
        try:
            schema, repositories, checkouts = parse_state(data)
        except Exception:
            report.fail("state-readable " + name)
            continue
        files.append({"file": name, "schema": schema, "sha256": sha_bytes(data)})
        if schema != 3:
            say("NOTE migrated %s schema %s skipped" % (name, schema))
            continue
        repos = {r.get("key"): r for r in repositories}
        for row in checkouts:
            if row.get("role") != "primary_default":
                continue
            repo = repos.get(row.get("repository_key")) or {}
            main = path_of(repo.get("observed_main_worktree"))
            path = path_of(row.get("observed_path"))
            branch = row.get("observed_branch")
            reason = None
            heads = recorded_heads(main) if main else None
            if branch is None:
                reason = "detached"
            elif heads is None:
                reason = "unreadable"
            elif not heads:
                reason = "no-recorded-head"
            elif short(branch) not in set(heads.values()):
                reason = "off-recorded-head"
            if reason is None:
                continue
            place = "main" if main and path and real(path) == real(main) else "linked"
            candidates.append({
                "id": "%s:%s" % (name, row.get("key")),
                "file": name,
                "workspace": workspace_of(name),
                "store": "daemon" if is_daemon(name) else "tui",
                "key": row.get("key"),
                "repository_key": row.get("repository_key"),
                "repository_name": repo_name(main),
                "main_worktree": main,
                "path": path,
                "recorded_branch": branch,
                "recorded_heads": heads or {},
                "live_head": live_head(path) if path else "unreadable",
                "managed_by_baude": bool(row.get("managed_by_baude")),
                "place": place,
                "reason": reason,
            })
    doc = {
        "created": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "checker": sha_file(SCRIPT),
        "config": real(config),
        "files": files,
        "candidates": candidates,
    }
    write_private(record, json.dumps(doc, indent=2, sort_keys=True) + "\n", private)
    lines = ["# Audit baseline, full, private", "",
             "| id | repository | main worktree | path | recorded branch | live HEAD | baude-made | place | reason |",
             "|---|---|---|---|---|---|---|---|---|"]
    for c in candidates:
        lines.append("| %s | %s | %s | %s | %s | %s | %s | %s | %s |" % (
            c["id"], c["repository_name"], c["main_worktree"], c["path"], c["recorded_branch"],
            c["live_head"], "yes" if c["managed_by_baude"] else "no", c["place"], c["reason"]))
    write_private(os.path.join(private, "audit-baseline.md"), "\n".join(lines) + "\n", private)
    write_private(os.path.join(private, "dispositions.template.txt"),
                  "".join("%s ?\n" % c["id"] for c in candidates), private)
    tui = sum(1 for c in candidates if c["store"] == "tui")
    daemon = len(candidates) - tui
    out = [
        "# Phase 26: audit candidates by stable id",
        "",
        "Status: pending owner disposition at plan 26-10 Task 2",
        "",
        "Written read-only by `scripts/check-live-migration.py baseline`. A candidate is a",
        "`primary_default` row in a schema 3 state file that is detached, whose repository records",
        "no `refs/remotes/<remote>/HEAD`, or whose recorded branch is not the target of any",
        "recorded remote HEAD. That is a display heuristic only: it predicts no outcome. The",
        "verdict for each audited id comes from what the owner's own run shows, judged by `after`.",
        "",
        "Ids are `<state filename>:<checkout key>`, taken from the file and the row, so a rerun",
        "cannot reassign one. Repository names, paths and branches are in the private list,",
        "`audit-baseline.md` in the private directory, never here. The owner gives every id one",
        "line in the private `dispositions.txt`: `<id> audit` or `<id> exclude <reason>`.",
        "",
        "Candidates: %d, %d from TUI stores and %d from daemon stores." % (len(candidates), tui, daemon),
        "",
        "| id | place | baude-made | reason |",
        "|---|---|---|---|",
    ]
    for c in candidates:
        out.append("| `%s` | %s | %s | %s |" % (
            c["id"], c["place"], "yes" if c["managed_by_baude"] else "no", c["reason"]))
    migrated = [f["file"] for f in files if f["schema"] != 3]
    out += ["", "State files read: %d. Already migrated and skipped: %s." % (
        len(files), ", ".join("`%s`" % m for m in migrated) if migrated else "none"), ""]
    fd = os.open(md, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o644)
    with os.fdopen(fd, "w") as handle:
        handle.write("\n".join(out))
    for c in candidates:
        say("candidate %s place=%s baude-made=%s reason=%s" % (
            c["id"], c["place"], "yes" if c["managed_by_baude"] else "no", c["reason"]))
    say("candidates %d tui=%d daemon=%d" % (len(candidates), tui, daemon))
    finish(report, "baseline")


# --- dispositions ---------------------------------------------------------------

def read_dispositions(report, path, candidate_ids, expect):
    """Validate the owner's dispositions; return the audit ids in order."""
    seen = {}
    bad = []
    try:
        text = read_bytes(path).decode("utf-8", "replace")
    except OSError:
        report.fail("dispositions unreadable")
        return []
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        words = line.split()
        ident = words[0]
        verb = words[1] if len(words) > 1 else ""
        well_formed = (verb == "audit" and len(words) == 2) or (verb == "exclude" and len(words) >= 3)
        if ident not in candidate_ids or not well_formed or ident in seen:
            bad.append(ident)
        seen.setdefault(ident, []).append(verb)
    for ident in candidate_ids:
        if ident not in seen:
            bad.append(ident)
    for ident in sorted(set(bad)):
        report.fail("dispositions " + ident)
    if not bad:
        report.ok("dispositions")
    audit = [i for i in candidate_ids if seen.get(i) == ["audit"]]
    report.check(len(audit) == expect, "dispositions audit-count")
    return audit


# --- before ---------------------------------------------------------------------

def managed_root():
    data = os.environ.get("XDG_DATA_HOME")
    base = data if data else os.path.join(home(), ".local", "share")
    return os.path.join(base, "baude", "worktrees")


def launch_folder(repositories, candidates_in_file):
    holding = {c["repository_key"] for c in candidates_in_file}
    mains = []
    for repo in sorted(repositories, key=lambda r: r.get("key") or 0):
        main = path_of(repo.get("observed_main_worktree"))
        if main and os.path.isdir(main):
            mains.append((repo.get("key") in holding, main))
    for held, main in mains:
        if not held:
            return main
    return mains[0][1] if mains else None


def mode_before(args):
    report = Report()
    config = os.path.abspath(args.config)
    private = private_dir(args.private, config, args.rehearsal)
    out_path = guard_output(args.out, config)
    audit_doc = json.loads(read_bytes(args.audit))
    candidates = {c["id"]: c for c in audit_doc.get("candidates", [])}
    audit_ids = read_dispositions(report, args.dispositions, list(candidates), args.expect_audit)
    with open(args.dispositions, "rb") as handle:
        dispositions_sha = sha_bytes(handle.read())
    names = state_names(config)
    parsed = {}
    raw = {}
    for name in names:
        raw[name] = read_bytes(os.path.join(config, name))
        try:
            parsed[name] = parse_state(raw[name])
        except Exception:
            report.fail("state-readable " + name)
    audited = []
    for ident in audit_ids:
        c = candidates[ident]
        rows = parsed.get(c["file"], (None, [], []))[2]
        row = next((r for r in rows if r.get("key") == c["key"]), None)
        if c["file"] not in parsed or row is None:
            report.fail("missing " + ident)
            continue
        report.ok("present " + ident)
        audited.append((c, row))
    workspaces = [w for w in args.workspaces.split(",") if w]
    preflight_checks(report, config, workspaces, args.rehearsal)
    inputs = {
        "config_root_sha256": sha_text(real(config)),
        "managed_root_sha256": sha_text(managed_root()),
        "git_path_sha256": sha_text(git_bin()),
        "git_version_sha256": sha_text(git_version()),
        "tui_binary_sha256": sha_file(args.tui_binary) if os.path.isfile(args.tui_binary) else "",
        "daemon_binary_sha256": sha_file(args.daemon_binary) if os.path.isfile(args.daemon_binary) else "",
        "BAUDE_BACKEND_set": "BAUDE_BACKEND" in os.environ,
        "BAUDE_PERMISSION_MODE_set": "BAUDE_PERMISSION_MODE" in os.environ,
    }
    report.check(bool(inputs["tui_binary_sha256"]), "tui-binary")
    report.check(bool(inputs["daemon_binary_sha256"]), "daemon-binary")
    tarball = args.tarball
    if not tarball:
        try:
            tarball = read_bytes(os.path.join(private, "tarball.txt")).decode().strip()
        except OSError:
            tarball = None
    members = tarball_checks(report, tarball, config, args.rehearsal, names)
    state_hashes = {n: sha_bytes(raw[n]) for n in names}
    suppression = {n: sha_file(os.path.join(config, n)) for n in suppression_names(config)}
    git = {}
    heads = {}
    for c, row in audited:
        main = c["main_worktree"]
        if main not in git:
            git[main] = repo_capture(main)
            report.check(not any(v.startswith("<git exit") for v in git[main].values()),
                         "git-capture " + c["id"])
        path = path_of(row.get("observed_path"))
        heads[c["id"]] = dict(head_capture(path), path=path)
        report.check(not any(v.startswith("<git exit") for v in heads[c["id"]].values()
                             if v), "head-capture " + c["id"])
    launch = sorted({c["file"] for c, _ in audited})
    observe = [c["id"] for c, _ in audited if not is_daemon(c["file"])]
    capture = [f for f in launch if is_daemon(f)]
    rows_before = {c["id"]: row_view(row) for c, row in audited}
    primary_names = {}
    folders = {}
    for name in launch:
        _, repositories, checkouts = parsed[name]
        names_by_key = {r.get("key"): repo_name(path_of(r.get("observed_main_worktree")))
                        for r in repositories}
        holders = sorted({r.get("repository_key") for r in checkouts
                          if r.get("role") == "primary_default"})
        primary_names[name] = [[k, names_by_key.get(k, "")] for k in holders]
        folders[name] = launch_folder(repositories, [c for c in candidates.values()
                                                     if c["file"] == name])
    if report.failed:
        say("before: FAIL")
        sys.exit(1)
    doc = {
        "checker": sha_file(SCRIPT),
        "created": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "rehearsal": bool(args.rehearsal),
        "config": real(config),
        "inputs": inputs,
        "dispositions_sha256": dispositions_sha,
        "tarball": real(tarball),
        "tarball_base": os.path.basename(real(config)),
        "tarball_members": members,
        "state_hashes": state_hashes,
        "suppression_hashes": suppression,
        "audit": [dict(id=c["id"], file=c["file"], key=c["key"],
                       repository_key=c["repository_key"], main_worktree=c["main_worktree"],
                       name=c["repository_name"]) for c, _ in audited],
        "rows_before": rows_before,
        "primary_names_before": primary_names,
        "launch": launch,
        "observe": observe,
        "capture": capture,
        "launch_folders": folders,
        "git": git,
        "heads": heads,
    }
    write_private(out_path, json.dumps(doc, indent=2, sort_keys=True) + "\n")
    observed_dir = os.path.join(private, "observed")
    os.makedirs(observed_dir, mode=0o700, exist_ok=True)
    os.chmod(observed_dir, 0o700)
    write_private(os.path.join(observed_dir, "observed.template.txt"),
                  "".join("%s default=? branch=? migration=? why=?\n" % i for i in observe), private)
    for label, items in (("launch", launch), ("observe", observe), ("capture", capture)):
        say(label + ":" + (" " + ",".join(items) if items else ""))
    say("before: PASS")
    sys.exit(0)


# --- verdict --------------------------------------------------------------------

def parse_observed_line(line):
    match = OBSERVED_RE.match(line.strip())
    if not match:
        return None
    d = match.groupdict()
    return {"default": d["default"], "branch": d["branch"], "migration": d["migration"],
            "why": d["why"], "daemon": False, "checkout_key": None}


def describe_from_rows_entry(entry):
    """The observed fields of one GET /rows repository entry."""
    default = entry.get("default")
    migration = entry.get("migration")
    branch = (default or {}).get("branch")
    why = bool((default or {}).get("reason")) or bool((migration or {}).get("reason"))
    return {
        "default": (default or {}).get("state") if default else "none",
        "branch": branch if branch else "-",
        "migration": (migration or {}).get("state") if migration else "none",
        "why": "yes" if why else "no",
        "daemon": True,
        "checkout_key": (default or {}).get("checkout_key"),
    }


def verdict(desc, a, r, primaries):
    """The outcome kind DESC and the saved rows agree on, or (None, rule).

    A is the audited row after the run, R the same row before it and
    PRIMARIES the repository's primary_default rows after the run."""
    state = desc["default"]
    branch = None if desc["branch"] == "-" else desc["branch"]
    demoted = a["role"] in ROLES_DEMOTED
    a_is_only_primary = (len(primaries) == 1 and primaries[0]["key"] == a["key"]
                         and a["observed_path"] == r["observed_path"])
    if state == "checkout":
        if len(primaries) != 1:
            return None, "checkout needs exactly one primary_default row, found %d" % len(primaries)
        p = primaries[0]
        if short(p["observed_branch"]) != branch:
            return None, "checkout names a branch the primary row is not on"
        if desc["daemon"] and desc["checkout_key"] != p["key"]:
            return None, "checkout_key does not name the primary row"
        if p["key"] == a["key"]:
            if a["observed_path"] == r["observed_path"]:
                return "same-row", "the audited row is the default at its path"
            return None, "the audited row is primary at another path"
        if demoted:
            return "moved", "the audited row was demoted and another row is the default"
        return None, "the audited row is neither the default nor demoted"
    if state == "not_created":
        if primaries:
            return None, "not_created with a primary_default row"
        if not demoted:
            return None, "not_created but the audited row was not demoted"
        return "not-created", "no primary row and the audited row demoted"
    if state == "held":
        if not primaries and demoted:
            if desc["daemon"] and desc["checkout_key"] is not None:
                return None, "held with no retained row names a checkout_key"
            return "held", "no primary row and the audited row demoted"
        if a_is_only_primary:
            if desc["daemon"] and desc["checkout_key"] != a["key"]:
                return None, "held retained row is not the audited row"
            return "unusable-holder", "the audited row is retained at its path"
        return None, "held matches neither a demoted row nor a retained holder"
    if state == "removed":
        if primaries or not demoted:
            return None, "removed needs no primary row and the audited row demoted"
        return "removed", "no primary row and the audited row demoted"
    if state == "unresolved":
        if a_is_only_primary:
            return "unresolved", "the audited row is kept primary at its path"
        return None, "unresolved needs the audited row kept primary at its path"
    if state == "none":
        if a_is_only_primary:
            return "left", "the audited row is kept primary at its path"
        return None, "none needs the audited row kept primary at its path"
    return None, "unknown default state"


def judge(desc, a, r, primaries):
    """[(check, ok, detail)] for verdict, migration-line and why."""
    kind, rule = verdict(desc, a, r, primaries)
    results = [("verdict", kind is not None, kind or "", rule)]
    if kind is None:
        return results
    need_migration = {"held": "demoted", "removed": "demoted", "left": "left"}.get(kind)
    results.append(("migration-line", need_migration is None or desc["migration"] == need_migration,
                    kind, "needs migration=%s" % need_migration if need_migration else "no requirement"))
    need_why = kind in ("held", "unusable-holder", "removed", "unresolved", "left")
    results.append(("why", (not need_why) or desc["why"] == "yes", kind,
                    "needs why=yes" if need_why else "no requirement"))
    return results


# --- after ----------------------------------------------------------------------

class PrivateLog:
    def __init__(self, path):
        self.lines = []
        self.path = path

    def add(self, text):
        self.lines.append(text)

    def flush(self):
        write_private(self.path, "\n".join(self.lines) + "\n")


def head_counts(text):
    head = text.split("; backup at", 1)[0]
    def count(pattern):
        m = re.search(pattern, head)
        return int(m.group(1)) if m else 0
    return (count(r"moved (\d+) default row"), count(r"demoted (\d+)"), count(r"left (\d+) as"))


def mode_after(args):
    report = Report()
    config = os.path.abspath(args.config)
    private = private_dir(args.private, config, args.rehearsal)
    log_path = guard_output(args.private_log, config)
    log = PrivateLog(log_path)
    say("checker " + sha_file(SCRIPT))
    rejudge = args.rejudge
    if rejudge:
        say("rejudge")
    before = json.loads(read_bytes(args.before))
    files = sorted(f for f in args.files.split(",") if f)
    report.check(files == sorted(before["launch"]), "covered")

    # The judged bytes: live state or the snapshot's copy.
    if rejudge:
        snap = os.path.abspath(rejudge)
        state_dir = os.path.join(snap, "state")
        meta = json.loads(read_bytes(os.path.join(snap, "git-after.json")))
        listing = meta["listing"]
    else:
        state_dir = config
        listing = sorted(os.listdir(config))
    judged = {}
    for name in listing:
        if is_state_name(name) or (name.endswith(".schema3.bak") and is_state_name(name[:-len(".schema3.bak")])):
            path = os.path.join(state_dir, name)
            if os.path.isfile(path):
                judged[name] = read_bytes(path)

    tar_members = {}
    tar_ok = True
    try:
        tar_members = tar_state_members(before["tarball"], before["tarball_base"])
    except Exception:
        tar_ok = False

    for name in files:
        data = judged.get(name)
        schema = None
        if data is not None:
            try:
                schema = parse_state(data)[0]
            except Exception:
                schema = None
        report.check(schema == 4, "schema4 " + name)
        backup = judged.get(name + ".schema3.bak")
        report.check(backup is not None, "backup-present " + name)
        member = tar_members.get(name)
        report.check(backup is not None and member is not None and sha_bytes(backup) == member,
                     "backup-equals-tarball " + name)
        report.check(member is not None and member == before["state_hashes"].get(name),
                     "tarball-equals-before " + name)
        temps = [n for n in listing if n.startswith(".%s.schema4.tmp-" % name)
                 or n.startswith(".%s.schema3.bak.tmp-" % name)]
        report.check(not temps, "no-temp " + name)
    for name, digest in sorted(before["state_hashes"].items()):
        if name in files:
            continue
        data = judged.get(name)
        report.check(data is not None and sha_bytes(data) == digest, "unlaunched-unchanged " + name)

    # Git, live or from the snapshot.
    if rejudge:
        git_now = meta["git"]
        heads_now = meta["heads"]
    else:
        git_now = {main: repo_capture(main) for main in before["git"]}
        heads_now = {i: dict(head_capture(h["path"]), path=h["path"])
                     for i, h in before["heads"].items()}
    same_git = git_now == before["git"]
    if not same_git:
        for main in before["git"]:
            for field, value in before["git"][main].items():
                if git_now.get(main, {}).get(field) != value:
                    log.add("git-unchanged differs: %s %s" % (main, field))
    report.check(same_git, "git-unchanged")
    for ident, h in sorted(before["heads"].items()):
        report.check(heads_now.get(ident) == h, "head-unchanged " + ident)

    # Descriptions, from the observation file and the daemon captures.
    observed = {}
    observed_bad = set()
    try:
        text = read_bytes(args.observed).decode("utf-8", "replace")
    except OSError:
        text = ""
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        ident = line.split()[0]
        desc = parse_observed_line(line)
        if desc is None or ident in observed:
            observed_bad.add(ident)
            continue
        observed[ident] = desc
    audit = before["audit"]
    audit_ids = {c["id"] for c in audit}
    for ident in sorted(set(observed) - audit_ids):
        report.fail("observed " + ident)
    kinds = {}
    for c in audit:
        ident = c["id"]
        name = c["file"]
        rows = []
        if judged.get(name) is not None:
            try:
                rows = parse_state(judged[name])[2]
            except Exception:
                rows = []
        a_row = next((row for row in rows if row.get("key") == c["key"]), None)
        if a_row is None:
            report.fail("missing " + ident)
            continue
        if is_daemon(name):
            rows_path = os.path.join(args.captures, "daemon-%s.rows.json" % workspace_of(name))
            desc = None
            try:
                body = json.loads(read_bytes(rows_path))
                entry = next((e for e in body.get("repositories", [])
                              if e.get("repository_key") == c["repository_key"]), None)
                if entry is not None:
                    desc = describe_from_rows_entry(entry)
                    log.add("rows %s %s" % (ident, json.dumps(entry, sort_keys=True)))
            except Exception:
                desc = None
        else:
            desc = None if ident in observed_bad else observed.get(ident)
        if desc is None:
            report.fail("observed " + ident)
            continue
        report.ok("observed " + ident)
        a = row_view(a_row)
        r = before["rows_before"][ident]
        primaries = [row_view(x) for x in rows if x.get("role") == "primary_default"
                     and x.get("repository_key") == c["repository_key"]]
        results = judge(desc, a, r, primaries)
        for check, ok, kind, rule in results:
            log.add("%s %s %s: %s; description %s branch %s migration %s why %s; row role %s" % (
                check, ident, "ok" if ok else "refused", rule, desc["default"], desc["branch"],
                desc["migration"], desc["why"], a["role"]))
            if check == "verdict":
                if ok:
                    kinds[ident] = kind
                    report.ok("verdict %s %s" % (ident, kind))
                else:
                    report.fail("verdict " + ident)
            else:
                report.check(ok, "%s %s" % (check, ident))

    # Notices and log lines, per launched file.
    for name in files:
        file_kinds = [kinds.get(c["id"]) for c in audit if c["file"] == name]
        want_moved = sum(1 for k in file_kinds if k in ("moved", "not-created"))
        want_demoted = sum(1 for k in file_kinds if k in ("held", "removed"))
        want_left = sum(1 for k in file_kinds if k in ("unresolved", "left"))
        text = None
        if is_daemon(name):
            err = os.path.join(args.captures, "daemon-%s.err" % workspace_of(name))
            try:
                lines = [l for l in read_bytes(err).decode("utf-8", "replace").splitlines()
                         if l.startswith("state migration: ")]
            except OSError:
                lines = []
            text = lines[0] if len(lines) == 1 else None
        else:
            notice = os.path.join(args.captures, "notice-%s.txt" % name)
            try:
                text = " ".join(read_bytes(notice).decode("utf-8", "replace").split())
            except OSError:
                text = None
        ok = False
        if text and "backup at " in text and (name + ".schema3.bak") in text:
            moved, demoted, left = head_counts(text)
            ok = moved >= want_moved and demoted >= want_demoted and left >= want_left
            log.add("notice %s: %s" % (name, text))
        report.check(ok, "notice " + name)
        if is_daemon(name):
            shared = {}
            for key, label in before["primary_names_before"].get(name, []):
                shared[label] = shared.get(label, 0) + 1
            for c in audit:
                if c["file"] != name or kinds.get(c["id"]) is None:
                    continue
                kind = kinds[c["id"]]
                word = {"held": "demoted", "removed": "demoted",
                        "unresolved": "left", "left": "left"}.get(kind)
                if word is None:
                    continue
                if shared.get(c["name"], 0) > 1:
                    say("NOTE name-shared " + c["id"])
                    continue
                report.check(bool(text) and ("; %s %s: " % (word, c["name"])) in text,
                             "clause " + c["id"])

    if args.snapshot:
        snap = os.path.abspath(args.snapshot)
        if not under(resolve_nearest(snap), real(private)):
            report.fail("snapshot-outside-private")
        elif os.path.lexists(snap):
            report.fail("snapshot-exists")
        else:
            os.makedirs(os.path.join(snap, "state"), mode=0o700)
            os.chmod(snap, 0o700)
            for name, data in judged.items():
                if is_state_name(name) or name[:-len(".schema3.bak")] in files:
                    write_private(os.path.join(snap, "state", name), data, private)
            write_private(os.path.join(snap, "git-after.json"), json.dumps(
                {"git": git_now, "heads": heads_now, "listing": listing}, indent=2,
                sort_keys=True) + "\n", private)
            report.ok("snapshot")

    say("RECOVERY tarball-readable %s" % ("PASS" if tar_ok else "FAIL"))
    for name in files:
        member = tar_members.get(name)
        say("RECOVERY tarball-member %s %s" % (
            name, "PASS" if member and member == before["state_hashes"].get(name) else "FAIL"))
        backup = judged.get(name + ".schema3.bak")
        say("RECOVERY backup %s %s" % (
            name, "PASS" if backup is not None and sha_bytes(backup) == before["state_hashes"].get(name)
            else "FAIL"))
    log.flush()
    if report.failed:
        say("live check: FAIL")
        sys.exit(1)
    say("live check: PASS")
    sys.exit(0)


# --- verdict self-test ------------------------------------------------------------

def verdict_self_test(args):
    report = Report()
    pair = os.path.abspath(args.pair)
    before_rows = parse_state(read_bytes(os.path.join(pair, "v2-bytes", "state-c5.json")))[2]
    after_rows = parse_state(read_bytes(os.path.join(pair, "xdg", "baude", "state-c5.json")))[2]
    r_raw = next(row for row in before_rows if row.get("role") == "primary_default")
    key, rk = r_raw.get("key"), r_raw.get("repository_key")
    r = row_view(r_raw)
    migrated = [row_view(x) for x in after_rows]
    a_migrated = next(x for x in migrated if x["key"] == key)
    if a_migrated["role"] not in ROLES_DEMOTED:
        report.fail("self-test fixture the migrated audited row is not demoted")
        finish(report, "verdict-self-test")
    fresh = max(x["key"] for x in migrated) + 1

    def variant(kept_primary=False, new_main=False):
        rows = [dict(x) for x in migrated]
        a = next(x for x in rows if x["key"] == key)
        if kept_primary:
            a["role"] = "primary_default"
            a["observed_path"] = r["observed_path"]
        if new_main:
            rows.append({"key": fresh, "repository_key": rk, "role": "primary_default",
                         "observed_branch": "refs/heads/main",
                         "observed_path": r["observed_path"] + "-default",
                         "managed_by_baude": True})
        prim = [x for x in rows if x["role"] == "primary_default" and x["repository_key"] == rk]
        return a, prim

    def desc(default, branch, migration="none", why="no", daemon=False, checkout_key=None):
        return {"default": default, "branch": branch, "migration": migration, "why": why,
                "daemon": daemon, "checkout_key": checkout_key}

    own = short(a_migrated["observed_branch"]) or "-"
    positives = [
        ("not-created", variant(), desc("not_created", "main")),
        ("same-row", variant(kept_primary=True), desc("checkout", own)),
        ("moved", variant(new_main=True), desc("checkout", "main")),
        ("held", variant(), desc("held", "main", "demoted", "yes")),
        ("unusable-holder", variant(kept_primary=True), desc("held", "main", "none", "yes")),
        ("removed", variant(), desc("removed", "-", "demoted", "yes")),
        ("unresolved", variant(kept_primary=True), desc("unresolved", "-", "none", "yes")),
        ("left", variant(kept_primary=True), desc("none", "-", "left", "yes")),
    ]
    kinds = set()
    for want, (a, prim), d in positives:
        results = judge(d, a, r, prim)
        failed = [c for c, ok, _, _ in results if not ok]
        got = results[0][2]
        if not failed and got == want:
            kinds.add(want)
            report.ok("self-test kind " + want)
        else:
            report.fail("self-test kind %s got %s" % (want, got or "refused " + ",".join(failed)))
    refusals = [
        ("checkout-without-primary", variant(), desc("checkout", "main"), "verdict"),
        ("checkout-other-branch", variant(new_main=True), desc("checkout", "other"), "verdict"),
        ("not-created-with-primary", variant(new_main=True), desc("not_created", "main"), "verdict"),
        ("removed-still-primary", variant(kept_primary=True),
         desc("removed", "-", "demoted", "yes"), "verdict"),
        ("unresolved-demoted", variant(), desc("unresolved", "-", "none", "yes"), "verdict"),
        ("held-migration-none", variant(), desc("held", "main", "none", "yes"), "migration-line"),
        ("none-migration-none", variant(kept_primary=True), desc("none", "-", "none", "yes"),
         "migration-line"),
        ("held-why-no", variant(), desc("held", "main", "demoted", "no"), "why"),
        ("daemon-checkout-key-other", variant(new_main=True),
         desc("checkout", "main", daemon=True, checkout_key=key), "verdict"),
    ]
    refused = 0
    for label, (a, prim), d, want in refusals:
        failed = [c for c, ok, _, _ in judge(d, a, r, prim) if not ok]
        if failed == [want]:
            refused += 1
            report.ok("self-test refuses %s %s" % (label, want))
        else:
            report.fail("self-test refuses %s got %s" % (label, ",".join(failed) or "accepted"))
    bad_line = "state-c5.json:%s default=maybe branch=- migration=none why=no" % key
    if parse_observed_line(bad_line) is None:
        refused += 1
        report.ok("self-test refuses observation-word observed")
    else:
        report.fail("self-test refuses observation-word got accepted")
    if report.failed:
        finish(report, "verdict-self-test")
    say("verdict-self-test: PASS kinds=%d refusals=%d" % (len(kinds), refused))
    sys.exit(0)


# --- main -----------------------------------------------------------------------

def main(argv):
    global PREFIX
    parser = argparse.ArgumentParser(prog="check-live-migration.py")
    sub = parser.add_subparsers(dest="mode")

    p = sub.add_parser("baseline")
    p.add_argument("--config", required=True)
    p.add_argument("--md", required=True)
    p.add_argument("--private")
    p.add_argument("--rehearsal", action="store_true")

    p = sub.add_parser("preflight")
    p.add_argument("--config", required=True)
    p.add_argument("--workspaces", required=True)
    p.add_argument("--binary", required=True)
    p.add_argument("--sha256", required=True)
    p.add_argument("--rehearsal", action="store_true", help=argparse.SUPPRESS)

    p = sub.add_parser("destination")
    p.add_argument("--dir", required=True)
    p.add_argument("--create", action="store_true")
    p.add_argument("--deny-extra", action="append")
    p.add_argument("--rehearsal", action="store_true")

    p = sub.add_parser("archive")
    p.add_argument("--config", required=True)
    p.add_argument("--dir", required=True)
    p.add_argument("--create", action="store_true")
    p.add_argument("--name")
    p.add_argument("--private")
    p.add_argument("--deny-extra", action="append")
    p.add_argument("--rehearsal", action="store_true")

    p = sub.add_parser("before")
    p.add_argument("--config", required=True)
    p.add_argument("--audit", required=True)
    p.add_argument("--dispositions", required=True)
    p.add_argument("--tui-binary", required=True)
    p.add_argument("--daemon-binary", required=True)
    p.add_argument("--workspaces", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--tarball")
    p.add_argument("--expect-audit", type=int, default=8)
    p.add_argument("--private")
    p.add_argument("--rehearsal", action="store_true")

    p = sub.add_parser("after")
    p.add_argument("--config", required=True)
    p.add_argument("--before", required=True)
    p.add_argument("--files", required=True)
    p.add_argument("--observed", required=True)
    p.add_argument("--captures", required=True)
    p.add_argument("--private-log", required=True)
    group = p.add_mutually_exclusive_group()
    group.add_argument("--snapshot")
    group.add_argument("--rejudge")
    p.add_argument("--private")
    p.add_argument("--rehearsal", action="store_true")

    p = sub.add_parser("verdict-self-test")
    p.add_argument("--pair", required=True)

    args = parser.parse_args(argv)
    if args.mode is None:
        parser.print_usage()
        return 2
    if getattr(args, "rehearsal", False):
        PREFIX = "REHEARSAL "
    handler = {
        "baseline": mode_baseline,
        "preflight": mode_preflight,
        "destination": mode_destination,
        "archive": archive_mode,
        "before": mode_before,
        "after": mode_after,
        "verdict-self-test": verdict_self_test,
    }[args.mode]
    handler(args)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
