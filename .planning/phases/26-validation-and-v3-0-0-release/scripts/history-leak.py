#!/usr/bin/env python3
"""Find private audit names in everything a push would publish.

Plan 26-13. Run as `python3 -I history-leak.py <mode> ...`. Standard library
only; git is called through subprocess with GIT_OPTIONAL_LOCKS=0.

Modes:

  freeze --baseline JSON --repo DIR --out FILE [--rehearsal]
      Derive the token inventory once from plan 26-07's private
      audit-baseline.json and write it mode 0600. A different inventory
      already at FILE is never replaced.

  check --tokens FILE --repo DIR --base REF --candidate REF
        [--published-ns NS] [--rehearsal]
      Scan every commit, every NUL-delimited tree entry of those commits and
      every blob that `<candidate> --not <base> --remotes --glob=NS/*` adds.

  redact-worktree --tokens FILE --repo DIR --base REF
      Replace each token in the tracked files at HEAD, longest first, by
      `[private <id> <field>]`.

  blob-map --tokens FILE --repo DIR --base REF --candidate REF --out FILE
           [--published-ns NS] [--rehearsal]
      Store the redacted bytes of every new blob that holds a token and
      write `<old oid> TAB <new oid>` lines for scrub-history.sh.

Output never carries a token or a path. A hit names the candidate id, the
field, the kind, a 12-character oid and `p:<12-char sha256 of the path
bytes>`; the path itself goes only to a 0600 file in the private directory.
"""

import argparse
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys

PROTECTED = ("main", "master", "HEAD", "gsd/v3.0-pinned-default-rows", "gsd/v3.0-release")
FIELDS = (
    ("repository", ("repository", "repository_name")),
    ("main_worktree", ("main_worktree",)),
    ("checkout_path", ("checkout_path", "path")),
    ("recorded_branch", ("recorded_branch",)),
    ("live_head", ("live_head",)),
)
BRANCH_FIELDS = ("recorded_branch", "live_head")
MIN_TOKEN = 4
GIT_ENV = dict(os.environ, GIT_OPTIONAL_LOCKS="0", LC_ALL="C")


def out(line):
    sys.stdout.write(line + "\n")
    sys.stdout.flush()


def refuse(reason, code=2):
    out(f"FAIL {reason}")
    sys.exit(code)


def git(repo, *args, check=True, data=None):
    r = subprocess.run(["git", "-C", repo, *args], input=data, capture_output=True, env=GIT_ENV)
    if check and r.returncode != 0:
        # git's stderr can name a ref or a path; report only the verb.
        refuse(f"git {args[0]} exit={r.returncode}")
    return r


def sha12(data):
    return hashlib.sha256(data).hexdigest()[:12]


def path_id(path_bytes):
    return "p:" + sha12(path_bytes)


def utc_stamp():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")


def private_dir():
    env = os.environ.get("BAUDE_LIVE_PRIVATE")
    path = env if env else os.path.join(os.path.expanduser("~"), ".local", "state", "baude-v3-live")
    return os.path.realpath(path)


def under(path, root):
    path = os.path.realpath(path)
    root = os.path.realpath(root)
    return path == root or path.startswith(root.rstrip(os.sep) + os.sep)


def ensure_private_dir(path):
    os.makedirs(path, mode=0o700, exist_ok=True)
    os.chmod(path, 0o700)


def write_private(path, data):
    if isinstance(data, str):
        data = data.encode("utf-8", "surrogateescape")
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    try:
        os.fchmod(fd, 0o600)
        view = memoryview(data)
        while view:
            n = os.write(fd, view)
            view = view[n:]
    finally:
        os.close(fd)


def require_private_target(path, rehearsal, what):
    if rehearsal:
        return
    if not under(os.path.dirname(os.path.abspath(path)) or ".", private_dir()):
        refuse(f"{what}-outside-private")


def common_dir(path):
    r = subprocess.run(
        ["git", "-C", path, "rev-parse", "--path-format=absolute", "--git-common-dir"],
        capture_output=True, env=GIT_ENV,
    )
    if r.returncode != 0:
        return None
    return os.path.realpath(r.stdout.decode("utf-8", "surrogateescape").strip())


# ---------------------------------------------------------------- freeze


def derive_tokens(baseline, repo):
    me = common_dir(repo)
    entries = []
    seen = set()
    dropped = {"short": 0, "self": 0, "protected": 0}
    for cand in baseline.get("candidates", []):
        cid = cand.get("id")
        if not cid:
            refuse("baseline-candidate-without-id")
        mw = cand.get("main_worktree") or ""
        is_self = bool(mw) and me is not None and common_dir(mw) == me
        for field, keys in FIELDS:
            value = None
            for key in keys:
                if cand.get(key):
                    value = cand[key]
                    break
            if not value:
                continue
            if field in BRANCH_FIELDS and value.startswith("refs/heads/"):
                value = value[len("refs/heads/"):]
            if is_self:
                dropped["self"] += 1
                continue
            if value in PROTECTED:
                dropped["protected"] += 1
                continue
            if len(value) < MIN_TOKEN:
                dropped["short"] += 1
                continue
            if value in seen:
                continue
            seen.add(value)
            entries.append({"token": value, "id": cid, "field": field})
    return entries, dropped


def freeze(args):
    require_private_target(args.out, args.rehearsal, "out")
    raw = open(args.baseline, "rb").read()
    baseline = json.loads(raw)
    entries, dropped = derive_tokens(baseline, args.repo)
    doc = {
        "baseline_sha256": hashlib.sha256(raw).hexdigest(),
        "tokens": entries,
    }
    data = (json.dumps(doc, indent=1, sort_keys=True) + "\n").encode("utf-8")
    if os.path.lexists(args.out):
        try:
            old = json.loads(open(args.out, "rb").read())
            same = old.get("tokens") == entries
        except (OSError, ValueError):
            same = False
        if not same:
            refuse("frozen-differs", 1)
        out(f"freeze: PASS tokens={len(entries)} sha={sha12(open(args.out, 'rb').read())} unchanged")
        return 0
    if not args.rehearsal:
        ensure_private_dir(private_dir())
    write_private(args.out, data)
    out(
        f"dropped: short={dropped['short']} self={dropped['self']} protected={dropped['protected']}"
    )
    out(f"freeze: PASS tokens={len(entries)} sha={sha12(data)}")
    return 0


# ---------------------------------------------------------------- tokens


class Tokens:
    def __init__(self, path, repo, base):
        if not path:
            refuse("tokens-required")
        raw = open(path, "rb").read()
        self.frozen = sha12(raw)
        entries = json.loads(raw).get("tokens", [])
        out(f"frozen: {self.frozen}")
        base_paths = git(repo, "ls-tree", "-r", "-z", "--name-only", "--full-tree", base).stdout.split(b"\0")
        kept, dropped = [], 0
        for e in entries:
            tok = e["token"].encode("utf-8")
            public = git(repo, "grep", "-q", "-F", "-e", e["token"], base, "--", ".", check=False)
            if public.returncode not in (0, 1):
                refuse(f"git grep exit={public.returncode}")
            if public.returncode == 0 or any(tok in p for p in base_paths):
                dropped += 1
                continue
            kept.append((tok, e["id"], e["field"]))
        out(f"dropped-at-base: {dropped}")
        kept.sort(key=lambda t: (-len(t[0]), t[0]))
        self.entries = kept
        self.regex = re.compile(b"|".join(re.escape(t[0]) for t in kept)) if kept else None

    def __len__(self):
        return len(self.entries)

    def hits(self, data):
        if self.regex is None or not self.regex.search(data):
            return []
        return [(cid, field) for tok, cid, field in self.entries if tok in data]

    def redact(self, data):
        if self.regex is None:
            return data, 0
        table = {tok: f"[private {cid} {field}]".encode("utf-8") for tok, cid, field in self.entries}
        return self.regex.subn(lambda m: table[m.group(0)], data)


# ---------------------------------------------------------------- range


def exclusions(args):
    ex = [args.base, "--remotes"]
    if getattr(args, "published_ns", None):
        ex.append(f"--glob={args.published_ns.rstrip('/')}/*")
    return ex


def new_range(args):
    ex = exclusions(args)
    commits = git(args.repo, "rev-list", "--reverse", args.candidate, "--not", *ex).stdout.split()
    objs = git(args.repo, "rev-list", "--objects", "--no-object-names", args.candidate, "--not", *ex).stdout
    blobs = set()
    if objs.strip():
        checked = git(args.repo, "cat-file", "--batch-check=%(objectname) %(objecttype)", data=objs).stdout
        for line in checked.splitlines():
            parts = line.split()
            if len(parts) == 2 and parts[1] == b"blob":
                blobs.add(parts[0])
    return commits, blobs


def message_of(repo, commit):
    raw = git(repo, "cat-file", "commit", commit.decode()).stdout
    _, _, msg = raw.partition(b"\n\n")
    return msg


def tree_entries(repo, commit):
    """(oid, type, path bytes) for every entry of the commit's full tree."""
    raw = git(repo, "ls-tree", "-r", "-z", "--full-tree", commit.decode()).stdout
    for rec in raw.split(b"\0"):
        if not rec:
            continue
        meta, sep, path = rec.partition(b"\t")
        if not sep:
            refuse("ls-tree-record")
        parts = meta.split(b" ")
        if len(parts) != 3:
            refuse("ls-tree-record")
        yield parts[2], parts[1], path


def read_blobs(repo, oids):
    """Yield (oid, bytes) through one `git cat-file --batch`."""
    proc = subprocess.Popen(
        ["git", "-C", repo, "cat-file", "--batch"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=GIT_ENV,
    )
    try:
        for oid in oids:
            proc.stdin.write(oid + b"\n")
            proc.stdin.flush()
            header = proc.stdout.readline().split()
            if len(header) != 3 or header[1] != b"blob":
                refuse("cat-file-batch")
            size = int(header[2])
            data = proc.stdout.read(size)
            proc.stdout.read(1)
            yield oid, data
    finally:
        proc.stdin.close()
        proc.wait()


def scan(args, tokens):
    """Return (fails, path_records, stats, blob_hits).

    fails: list of report lines; path_records: private TSV rows;
    blob_hits: {blob oid: bytes} of new blobs holding a token.
    """
    commits, blobs = new_range(args)
    fails, records = [], []
    queued = {}
    path_cache = {}
    msg_hits = []
    path_hits = []
    npaths = 0
    for c in commits:
        c12 = c.decode()[:12]
        for cid, field in tokens.hits(message_of(args.repo, c)):
            fails.append(f"FAIL leak {cid} {field} commit-message {c12} -")
            msg_hits.append(c12)
        for oid, otype, path in tree_entries(args.repo, c):
            npaths += 1
            if path not in path_cache:
                path_cache[path] = tokens.hits(path)
            for cid, field in path_cache[path]:
                pid = path_id(path)
                fails.append(f"FAIL leak {cid} {field} path {c12} {pid}")
                records.append((b"path", c, pid, cid, field, path))
                path_hits.append((c12, pid))
            if otype == b"blob" and oid in blobs:
                queued.setdefault(oid, []).append(path)
    blob_hits = {}
    for oid, data in read_blobs(args.repo, list(queued)):
        found = tokens.hits(data)
        if found:
            blob_hits[oid] = data
        for cid, field in found:
            fails.append(f"FAIL leak {cid} {field} blob {oid.decode()[:12]} -")
            for path in queued[oid]:
                records.append((b"blob", oid, path_id(path), cid, field, path))
    stats = {
        "commits": len(commits),
        "blobs": len(queued),
        "paths": npaths,
        "msg_hits": msg_hits,
        "path_hits": path_hits,
    }
    return fails, records, stats, blob_hits


def record_paths(records):
    if not records:
        return
    pdir = os.path.join(private_dir(), "history-leak")
    ensure_private_dir(private_dir())
    ensure_private_dir(pdir)
    rows = []
    seen = set()
    for kind, oid, pid, cid, field, path in records:
        key = (kind, oid, pid, cid, field)
        if key in seen:
            continue
        seen.add(key)
        rows.append(b"\t".join([kind, oid, pid.encode(), cid.encode(), field.encode(), path]) + b"\n")
    write_private(os.path.join(pdir, utc_stamp() + ".tsv"), b"".join(rows))


def check(args):
    tokens = Tokens(args.tokens, args.repo, args.base)
    fails, records, stats, _ = scan(args, tokens)
    for line in dict.fromkeys(fails):
        out(line)
    record_paths(records)
    if fails:
        out(
            f"history-leak: FAIL commits={stats['commits']} blobs={stats['blobs']} paths={stats['paths']}"
            f" tokens={len(tokens)} frozen={tokens.frozen} hits={len(dict.fromkeys(fails))}"
        )
        return 1
    out(
        f"history-leak: PASS commits={stats['commits']} blobs={stats['blobs']} paths={stats['paths']}"
        f" tokens={len(tokens)} frozen={tokens.frozen}"
    )
    return 0


# ---------------------------------------------------------------- redact


def redact_worktree(args):
    tokens = Tokens(args.tokens, args.repo, args.base)
    if git(args.repo, "status", "--porcelain").stdout.strip():
        refuse("dirty", 1)
    top = git(args.repo, "rev-parse", "--show-toplevel").stdout.decode("utf-8", "surrogateescape").strip()
    staged = git(args.repo, "ls-files", "-s", "-z").stdout.split(b"\0")
    failed = False
    changed = 0
    for rec in staged:
        if not rec:
            continue
        meta, _, path = rec.partition(b"\t")
        mode = meta.split(b" ")[0]
        pid = path_id(path)
        if tokens.hits(path):
            out(f"FAIL path HEAD {pid}")
            failed = True
        if mode == b"160000":
            continue
        full = os.path.join(top.encode("utf-8", "surrogateescape"), path)
        if mode == b"120000":
            if tokens.hits(os.readlink(full)):
                out(f"FAIL symlink {pid}")
                failed = True
            continue
        data = open(full, "rb").read()
        if not tokens.hits(data):
            continue
        new, count = tokens.redact(data)
        if tokens.hits(new):
            out(f"FAIL residue {pid}")
            failed = True
            continue
        with open(full, "wb") as fh:
            fh.write(new)
        changed += 1
        out(f"REDACTED {pid} {count}")
    if failed:
        out("redact-worktree: FAIL")
        return 1
    out(f"redact-worktree: PASS files={changed}")
    return 0


# ---------------------------------------------------------------- blob-map


def blob_map(args):
    require_private_target(args.out, args.rehearsal, "out")
    tokens = Tokens(args.tokens, args.repo, args.base)
    fails, records, stats, blob_hits = scan(args, tokens)
    record_paths(records)
    bad = False
    for c12 in dict.fromkeys(stats["msg_hits"]):
        out(f"FAIL commit-message {c12}")
        bad = True
    for c12, pid in dict.fromkeys(stats["path_hits"]):
        out(f"FAIL path {c12} {pid}")
        bad = True
    if bad:
        out("blob-map: FAIL")
        return 1
    lines = []
    for oid in sorted(blob_hits):
        new, _ = tokens.redact(blob_hits[oid])
        if tokens.hits(new):
            out(f"FAIL residue {oid.decode()[:12]}")
            return 1
        stored = git(args.repo, "hash-object", "-w", "--stdin", data=new).stdout.strip()
        lines.append(oid + b"\t" + stored + b"\n")
    if not args.rehearsal:
        ensure_private_dir(private_dir())
    write_private(args.out, b"".join(lines))
    out(f"blob-map: PASS blobs={len(lines)} frozen={tokens.frozen}")
    return 0


# ---------------------------------------------------------------- main


def main(argv):
    p = argparse.ArgumentParser(prog="history-leak.py")
    sub = p.add_subparsers(dest="mode", required=True)

    f = sub.add_parser("freeze")
    f.add_argument("--baseline", required=True)
    f.add_argument("--repo", required=True)
    f.add_argument("--out", required=True)
    f.add_argument("--rehearsal", action="store_true")

    for name in ("check", "blob-map"):
        c = sub.add_parser(name)
        c.add_argument("--tokens")
        c.add_argument("--repo", required=True)
        c.add_argument("--base", required=True)
        c.add_argument("--candidate", required=True)
        c.add_argument("--published-ns")
        c.add_argument("--rehearsal", action="store_true")
        if name == "blob-map":
            c.add_argument("--out", required=True)

    r = sub.add_parser("redact-worktree")
    r.add_argument("--tokens")
    r.add_argument("--repo", required=True)
    r.add_argument("--base", required=True)

    args = p.parse_args(argv)
    if args.mode != "freeze" and not args.tokens:
        refuse("tokens-required")
    if args.mode == "freeze":
        return freeze(args)
    if args.mode == "check":
        return check(args)
    if args.mode == "redact-worktree":
        return redact_worktree(args)
    return blob_map(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
