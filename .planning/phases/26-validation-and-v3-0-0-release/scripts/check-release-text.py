#!/usr/bin/env python3
"""Format guard for the v3.0.0 release text.

Usage:
    python3 -I check-release-text.py <squash file> <pr body file>
    python3 -I check-release-text.py notes <squash file> <source>...
    python3 -I check-release-text.py merged <squash file> <message file> <pr number>
    python3 -I check-release-text.py release-tree --repo DIR <merge> <head> --version X.Y.Z
    python3 -I check-release-text.py same-body <expected file> <found file>
    python3 -I check-release-text.py --self-test <squash file> <pr body file>

The default mode prints `release text ok`. `notes` compares the 3.0.0 section
of CHANGELOG.md, the release PR body and the GitHub Release body with the
curated text and prints `release notes ok`. `merged` compares main's squash
commit message with the curated text and prints `merged message ok`.
`release-tree` proves a release head adds only release metadata to the
feature merge commit and prints `release tree ok`. `same-body` compares two PR
bodies after CRLF and trailing-newline normalization only and prints
`body same`, or the first differing line number and never the line.

This is a format guard, not a parser. It mirrors three functions of
release-please v17.6.0 `src/commit.ts`, the version that
googleapis/release-please-action@v5 depends on:

- `preprocessCommitMessage`: the PR body's text after the first
  BEGIN marker substring and before the first END marker substring after it,
  taken by plain substring split and trimmed, replaces the commit message.
- `splitMessages`: nested-commit blocks are split out first, then the main
  text is split before every blank line followed by a conventional type.
- `postProcessCommits`: a note is rebuilt by joining its lines with spaces
  until the first empty line, a later line starting `#### `, `* ` or `- `
  switching to an indented extended form.

Passing here does not prove release-please parses the text the same way. The
generated notes are proven separately, by the `notes` mode in plan 26-12.

The script reads only the files it is given and prints no environment value.
Exit codes: 0 pass, 1 a check failed, 2 usage error.
"""

import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap

TITLE = "feat!: pin default rows to the default branch and migrate state to schema 4"
TITLE_SUFFIX = re.compile(r" \(#\d+\)$")
FOOTER_PREFIX = "BREAKING CHANGE: "
FIX_PREFIX = "fix: "

# The marker words are assembled so this file can be read without tripping a
# substring search for them.
OVERRIDE_BEGIN = "BEGIN_" + "COMMIT_OVERRIDE"
OVERRIDE_END = "END_" + "COMMIT_OVERRIDE"
NESTED_BEGIN = "BEGIN_" + "NESTED_COMMIT"
NESTED_END = "END_" + "NESTED_COMMIT"
HYPHEN_BREAKING = "BREAKING" + "-CHANGE:"

FOOTER_FRAGMENTS = [
    "schema 4",
    ".schema3.bak",
    "unsupported state schema version 4",
    "copy",
    "pinned to the default branch",
    "local evidence",
    "recorded remote HEAD",
    "verified recorded",
    "no verified recorded HEAD",
    "invalid recorded HEAD",
    "git remote set-head <remote> -a",
    "git fetch <remote>",
    "older than 3.0",
]

# splitMessages, release-please v17.6.0: the lookahead is copied verbatim.
CONVENTIONAL_SPLIT = re.compile(
    r"\r?\n\r?\n(?=(?:feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(?:\(.*?\))?: )"
)
EXTENDED_CONTEXT = re.compile(r"^#### |^[*-] ")


def read_text(path):
    with open(path, "rb") as handle:
        return handle.read().decode("utf-8").replace("\r\n", "\n")


def preprocess_commit_message(body):
    """preprocessCommitMessage: substring split, element 1, then element 0, trimmed."""
    parts = body.split(OVERRIDE_BEGIN)
    after = parts[1] if len(parts) > 1 else ""
    return after.split(OVERRIDE_END)[0].strip()


def split_messages(message):
    """splitMessages: nested-commit blocks first, then conventional paragraphs."""
    parts = message.split(NESTED_BEGIN)
    messages = [parts[0]]
    for part in parts[1:]:
        pieces = part.split(NESTED_END)
        messages.append(pieces[0])
        messages[0] = messages[0] + NESTED_END.join(pieces[1:])
    conventional = [piece for piece in CONVENTIONAL_SPLIT.split(messages[0]) if piece]
    return conventional + messages[1:]


def post_process_note(text):
    """postProcessCommits' note rebuild for one note text."""
    rebuilt = ""
    index = 0
    extended = False
    for chunk in re.split(r"\r?\n", text):
        if index > 0 and EXTENDED_CONTEXT.match(chunk) and not extended:
            rebuilt = rebuilt.strip() + "\n"
            extended = True
        if chunk == "":
            break
        if extended:
            rebuilt += "    " + chunk + "\n"
        else:
            rebuilt += chunk + " "
        index += 1
    return rebuilt.strip()


def strip_title_suffix(text):
    lines = text.split("\n")
    lines[0] = TITLE_SUFFIX.sub("", lines[0])
    return "\n".join(lines)


def check_squash(squash, failures):
    lines = squash.split("\n")
    if TITLE_SUFFIX.sub("", lines[0]) != TITLE:
        failures.append("title: the first line is not the locked title")
    if len(lines) < 2 or lines[1] != "":
        failures.append("title: the second line is not blank")

    footers = [i for i, line in enumerate(lines) if line.startswith(FOOTER_PREFIX)]
    if len(footers) != 1:
        failures.append(f"footer: {len(footers)} lines start the breaking footer, expected 1")
    else:
        at = footers[0]
        footer = lines[at][len(FOOTER_PREFIX):]
        if at == 0 or lines[at - 1] != "":
            failures.append("footer: no blank line before the breaking footer")
        if at + 1 < len(lines) and lines[at + 1] != "":
            failures.append("footer: the breaking footer is not followed by a blank line or the end")
        parts = split_messages(strip_title_suffix(squash).strip())
        feat = next((part for part in parts if part.startswith("feat!: ")), "")
        position = feat.find("\n" + FOOTER_PREFIX)
        if position < 0:
            failures.append("footer: the breaking footer is not in the feat! part")
        else:
            note_text = feat[position + 1 + len(FOOTER_PREFIX):]
            rebuilt = post_process_note(note_text)
            if rebuilt != footer:
                failures.append("footer: the rebuilt breaking note differs from the footer line, "
                                "so the footer is not one paragraph")
            if note_text.rstrip("\n") != footer:
                failures.append("footer: text follows the breaking footer inside the feat! part")
        for fragment in FOOTER_FRAGMENTS:
            if fragment not in footer:
                failures.append(f"footer: missing fragment {fragment!r}")

    fixes = [i for i, line in enumerate(lines)
             if line.startswith(FIX_PREFIX) and "restore" in line and i > 0 and lines[i - 1] == ""]
    if not fixes:
        failures.append("fix: no fix: line about the restore after a blank line")


def check_forbidden(label, text, failures):
    for marker in (HYPHEN_BREAKING, NESTED_BEGIN, NESTED_END):
        if marker in text:
            failures.append(f"forbidden: {label} contains {marker}")


def check_split(label, text, failures):
    parts = split_messages(text)
    if len(parts) != 2:
        failures.append(f"split: {label} splits into {len(parts)} parts, expected 2")
    elif not (parts[0].startswith("feat!: ") and parts[1].startswith(FIX_PREFIX)):
        failures.append(f"split: {label} parts do not start feat!: and fix:")
    return parts


def check_body(squash, body, failures):
    begins = body.count(OVERRIDE_BEGIN)
    ends = body.count(OVERRIDE_END)
    if begins != 1:
        failures.append(f"override: the begin marker occurs {begins} times, expected 1")
    if ends != 1:
        failures.append(f"override: the end marker occurs {ends} times, expected 1")
    if begins >= 1 and ends >= 1 and body.find(OVERRIDE_END) < body.find(OVERRIDE_BEGIN):
        failures.append("override: the end marker comes before the begin marker")
    override = preprocess_commit_message(body)
    expected = strip_title_suffix(squash).strip()
    if override != expected:
        failures.append("override: the extracted override differs from the squash text")
    return override


def check(squash, body):
    failures = []
    check_squash(squash, failures)
    check_forbidden("the squash text", squash, failures)
    check_forbidden("the PR body", body, failures)
    squash_parts = check_split("the squash text", strip_title_suffix(squash).strip(), failures)
    override = check_body(squash, body, failures)
    override_parts = check_split("the override", override, failures)
    if override_parts != squash_parts:
        failures.append("split: the override's parts differ from the squash text's")
    return failures


def guard(squash_path, body_path):
    failures = check(read_text(squash_path), read_text(body_path))
    for failure in failures:
        print(f"FAIL {failure}")
    if failures:
        return 1
    print("release text ok")
    return 0


def guard_self_test(squash, body):
    """Each mutation must be refused for the expected reason; the originals pass."""
    problems = []
    original = check(squash, body)
    if original:
        problems.append(f"the originals were refused: {original}")

    lines = squash.split("\n")
    footer_at = next(i for i, line in enumerate(lines) if line.startswith(FOOTER_PREFIX))
    footer = lines[footer_at]
    cut = footer.find(". ", len(footer) // 2) + 1
    fix_at = next(i for i, line in enumerate(lines) if line.startswith(FIX_PREFIX))

    def with_lines(new_lines):
        return "\n".join(new_lines)

    def synced(new_squash):
        # Keep the override equal to the mutated squash text so the refusal
        # comes from the squash rule under test, not from an override mismatch.
        return new_squash, body.replace(squash.strip(), strip_title_suffix(new_squash).strip())

    squash_mutations = {
        "a blank line inside the breaking paragraph": (
            with_lines(lines[:footer_at] + [footer[:cut], "", footer[cut + 1:]] + lines[footer_at + 1:]),
            "footer:",
        ),
        "a - extra line directly after the footer": (
            with_lines(lines[:footer_at + 1] + ["- extra"] + lines[footer_at + 1:]),
            "footer:",
        ),
        "the fix: piece removed": (
            with_lines(lines[:fix_at - 1] + lines[fix_at + 1:]),
            "fix:",
        ),
        "a docs paragraph appended": (
            squash.rstrip("\n") + "\n\ndocs(26): x\n",
            "split:",
        ),
        "a hyphenated breaking line in the squash text": (
            with_lines(lines[:fix_at] + [HYPHEN_BREAKING + " x", ""] + lines[fix_at:]),
            "forbidden:",
        ),
    }
    cases = {name: (synced(text), expect) for name, (text, expect) in squash_mutations.items()}

    end_line = "\n" + OVERRIDE_END
    at = body.find(OVERRIDE_BEGIN)
    one_word = body[:at] + body[at:].replace(" default row now stays ", " default row now remains ", 1)
    body_mutations = {
        "an override that differs by one word": (one_word, "override:"),
        "a missing end marker": (body.replace(end_line, ""), "override:"),
        "a second begin marker in the prose": (
            body.replace("## Merging\n", "## Merging\n\nThe text after " + OVERRIDE_BEGIN + " is used.\n", 1),
            "override:",
        ),
        "a nested-commit line in the body": (
            body.replace("## Merging\n", "## Merging\n\n" + NESTED_BEGIN + "\n", 1),
            "forbidden:",
        ),
    }
    for name, (mutated, expect) in body_mutations.items():
        cases[name] = ((squash, mutated), expect)

    for name, ((mutated_squash, mutated_body), expect) in cases.items():
        if (mutated_squash, mutated_body) == (squash, body):
            problems.append(f"mutation did not change anything: {name}")
            continue
        found = check(mutated_squash, mutated_body)
        if not found:
            problems.append(f"accepted: {name}")
        elif not any(failure.startswith(expect) for failure in found):
            problems.append(f"refused for another reason: {name}: {found}")
        else:
            print(f"refused: {name}")
    return problems


# ---------------------------------------------------------------------------
# notes: the generated 3.0.0 section, compared, not grepped
# ---------------------------------------------------------------------------

NOTES_VERSION = "3.0.0"
NOTE_HEADINGS = ["### ⚠ BREAKING CHANGES", "### Features", "### Bug Fixes"]
TRAILING_LINK = re.compile(r" \(\[[^\]]*\]\([^)]*\)\)$")


def curated_parts(squash):
    """The title, footer and fix texts the generated notes must carry."""
    lines = squash.split("\n")
    title = TITLE_SUFFIX.sub("", lines[0])[len("feat!: "):]
    footer = next((line[len(FOOTER_PREFIX):] for line in lines if line.startswith(FOOTER_PREFIX)), "")
    fix = next((line[len(FIX_PREFIX):] for line in lines if line.startswith(FIX_PREFIX)), "")
    return title, footer, fix


def extract_section(text, version=NOTES_VERSION):
    """From the first `## [<version>](` line up to the next `## [`, `---` or the end."""
    lines = text.replace("\r\n", "\n").split("\n")
    start = next((i for i, line in enumerate(lines) if line.startswith(f"## [{version}](")), None)
    if start is None:
        return None
    section = [lines[start].rstrip()]
    for line in lines[start + 1:]:
        if line.startswith("## [") or line.rstrip() == "---":
            break
        section.append(line.rstrip())
    while section and section[-1] == "":
        section.pop()
    return section


def collapse(text):
    return " ".join(text.split())


def strip_links(text):
    previous = None
    while previous != text:
        previous = text
        text = TRAILING_LINK.sub("", text)
    return text


def short_diff(expected, found):
    wrap = textwrap.TextWrapper(width=72, break_long_words=False, break_on_hyphens=False)
    diff = difflib.unified_diff(wrap.wrap(expected), wrap.wrap(found), "expected", "found", lineterm="", n=1)
    return "\n".join("    " + line for line in diff)


def check_notes(squash, sources):
    """sources: (label, text) pairs. Returns the failures, each a printable string."""
    failures = []
    sections = []
    for label, text in sources:
        section = extract_section(text)
        if section is None:
            failures.append(f"notes: {label} has no {NOTES_VERSION} section")
        else:
            sections.append((label, section))
    if not sections:
        return failures
    first_label, first = sections[0]
    for label, section in sections[1:]:
        if section != first:
            diff = difflib.unified_diff(first, section, first_label, label, lineterm="", n=1)
            failures.append(f"notes: {label} differs from {first_label}\n"
                            + "\n".join("    " + line for line in diff))

    headings = [line for line in first if line.startswith("### ")]
    if headings != NOTE_HEADINGS:
        failures.append(f"notes: the subsections are {headings}, expected {NOTE_HEADINGS}")
    bullets = {}
    current = None
    for line in first[1:]:
        if line.startswith("### "):
            current = line
            bullets.setdefault(current, [])
        elif line == "":
            continue
        elif current is None:
            failures.append(f"notes: a line before the first subsection: {line[:60]!r}")
        elif line.startswith("* "):
            bullets[current].append(line[2:])
        else:
            failures.append(f"notes: a line that is not a bullet under {current}: {line[:60]!r}")
    title, footer, fix = curated_parts(squash)
    expected = dict(zip(NOTE_HEADINGS, [footer, title, fix]))
    for heading, want in expected.items():
        found = bullets.get(heading, [])
        if len(found) != 1:
            failures.append(f"notes: {heading} has {len(found)} bullets, expected 1")
            continue
        got = collapse(strip_links(found[0]))
        if got != collapse(want):
            failures.append(f"notes: the {heading} bullet differs from the curated text\n"
                            + short_diff(collapse(want), got))
    return failures


def notes(squash_path, source_paths):
    sources = [(path, read_text(path)) for path in source_paths]
    failures = check_notes(read_text(squash_path), sources)
    for failure in failures:
        print(f"FAIL {failure}")
    if failures:
        return 1
    print("release notes ok")
    return 0


# ---------------------------------------------------------------------------
# merged: main's squash commit message against the curated text
# ---------------------------------------------------------------------------

def normalize_lines(text):
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").split("\n")]
    while lines and lines[-1] == "":
        lines.pop()
    return lines


def check_merged(squash, message, pr_number):
    """Returns None when equal, else (line number, expected line, found line)."""
    expected = normalize_lines(squash)
    expected[0] = f"{TITLE} (#{pr_number})"
    found = normalize_lines(message)
    if expected == found:
        return None
    for index in range(max(len(expected), len(found))):
        want = expected[index] if index < len(expected) else "<end of message>"
        got = found[index] if index < len(found) else "<end of message>"
        if want != got:
            return index + 1, want, got
    return None


def merged(squash_path, message_path, pr_number):
    result = check_merged(read_text(squash_path), read_text(message_path), pr_number)
    if result is None:
        print("merged message ok")
        return 0
    line, want, got = result
    print(f"FAIL merged message differs at line {line}")
    print(f"    expected: {want}")
    print(f"    found:    {got}")
    return 1


# ---------------------------------------------------------------------------
# same-body: two PR bodies, byte-equal after CRLF and trailing newlines
# ---------------------------------------------------------------------------

def body_difference(expected_bytes, found_bytes):
    """None when the bodies are the same, else the first differing line number."""
    expected = expected_bytes.decode("utf-8").replace("\r\n", "\n").rstrip("\n")
    found = found_bytes.decode("utf-8").replace("\r\n", "\n").rstrip("\n")
    if expected == found:
        return None
    a, b = expected.split("\n"), found.split("\n")
    for index, (left, right) in enumerate(zip(a, b)):
        if left != right:
            return index + 1
    return min(len(a), len(b)) + 1


def same_body(expected_path, found_path):
    with open(expected_path, "rb") as handle:
        expected = handle.read()
    with open(found_path, "rb") as handle:
        found = handle.read()
    line = body_difference(expected, found)
    if line is None:
        print("body same")
        return 0
    print(f"body differs at line {line}")
    return 1


# ---------------------------------------------------------------------------
# release-tree: the release head is the feature merge plus release metadata
# ---------------------------------------------------------------------------

CARGO_TOMLS = ["Cargo.toml", "baude-core/Cargo.toml", "baude/Cargo.toml", "bauded/Cargo.toml"]
MANIFEST = ".release-please-manifest.json"
ALLOWED_PATHS = set(CARGO_TOMLS) | {MANIFEST, "CHANGELOG.md", "Cargo.lock"}
REQUIRED_PATHS = set(CARGO_TOMLS) | {MANIFEST}
WORKSPACE_PACKAGES = {"baude", "baude-core", "bauded"}
VERSION_ARG = re.compile(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?$")
SEMVER = re.compile(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?")
VERSION_LINE = re.compile(r'^version = "[^"]*"$')
RELEASE_MARKER = "x-release-please-version"


class GitError(Exception):
    pass


def git(repo, *args):
    result = subprocess.run(["git", "-C", repo, *args], capture_output=True)
    return result


def git_ok(repo, *args):
    result = git(repo, *args)
    if result.returncode != 0:
        raise GitError(f"git {args[0]} exited {result.returncode}: "
                       + result.stderr.decode("utf-8", "replace").strip()[:200])
    return result.stdout


def raw_entries(repo, base, head):
    """diff-tree -r -z --raw --no-renames: (old mode, new mode, status, path) records."""
    out = git_ok(repo, "diff-tree", "-r", "-z", "--raw", "--no-renames", base, head)
    tokens = out.split(b"\0")
    entries = []
    index = 0
    while index < len(tokens) and tokens[index]:
        header = tokens[index].decode("utf-8")
        path = tokens[index + 1].decode("utf-8")
        if not header.startswith(":"):
            raise GitError(f"unexpected diff-tree record {header[:40]!r}")
        old_mode, new_mode, _old, _new, status = header[1:].split(" ")
        entries.append((old_mode, new_mode, status, path))
        index += 2
    return entries


def check_cargo_toml(path, old, new, version, failures):
    old_lines, new_lines = old.split("\n"), new.split("\n")
    if len(old_lines) != len(new_lines):
        failures.append(f"{path}: lines were added or removed")
        return
    changed = 0
    for number, (before, after) in enumerate(zip(old_lines, new_lines), start=1):
        if before == after:
            continue
        changed += 1
        is_version = VERSION_LINE.match(before) and VERSION_LINE.match(after)
        is_marked = RELEASE_MARKER in before and RELEASE_MARKER in after
        if not (is_version or is_marked):
            failures.append(f"{path}:{number}: a line other than the version changed")
            continue
        found = SEMVER.findall(after)
        if not found or any(value != version for value in found):
            failures.append(f"{path}:{number}: the version is {found}, expected {version}")
            continue
        if SEMVER.sub(version, before) != after:
            failures.append(f"{path}:{number}: more than the version changed")
    if changed == 0:
        failures.append(f"{path}: no version line changed")


def lock_blocks(text):
    header, blocks, current = [], [], None
    for line in text.split("\n"):
        if line == "[[package]]":
            current = [line]
            blocks.append(current)
        elif current is None:
            header.append(line)
        else:
            current.append(line)
    return header, blocks


def lock_name(block):
    for line in block:
        if line.startswith('name = "'):
            return line[len('name = "'):-1]
    return None


def check_lock(old, new, version, failures):
    old_header, old_blocks = lock_blocks(old)
    new_header, new_blocks = lock_blocks(new)
    if old_header != new_header:
        failures.append("Cargo.lock: the header changed")
    if [lock_name(b) for b in old_blocks] != [lock_name(b) for b in new_blocks]:
        failures.append("Cargo.lock: packages were added, removed or reordered")
        return
    for before, after in zip(old_blocks, new_blocks):
        if before == after:
            continue
        name = lock_name(before)
        if name not in WORKSPACE_PACKAGES:
            failures.append(f"Cargo.lock: package {name} changed")
            continue
        if len(before) != len(after):
            failures.append(f"Cargo.lock: package {name} gained or lost lines")
            continue
        for line_before, line_after in zip(before, after):
            if line_before == line_after:
                continue
            if not (VERSION_LINE.match(line_before) and VERSION_LINE.match(line_after)):
                failures.append(f"Cargo.lock: package {name} changed more than its version")
            elif line_after != f'version = "{version}"':
                failures.append(f"Cargo.lock: package {name} is {line_after}, expected {version}")


def check_manifest(old, new, version, failures):
    try:
        before, after = json.loads(old), json.loads(new)
    except ValueError as error:
        failures.append(f"{MANIFEST}: not JSON: {error}")
        return
    if not isinstance(before, dict) or not isinstance(after, dict) or set(before) != set(after):
        failures.append(f"{MANIFEST}: its keys changed")
        return
    for key in before:
        if key == ".":
            if after[key] != version:
                failures.append(f"{MANIFEST}: . is {after[key]}, expected {version}")
        elif before[key] != after[key]:
            failures.append(f"{MANIFEST}: {key} changed")


def check_changelog(old, new, version, failures):
    old_lines, new_lines = old.split("\n"), new.split("\n")
    heading = f"## [{version}]("
    starts = [i for i, line in enumerate(new_lines) if line.startswith(heading)]
    if len(starts) != 1:
        failures.append(f"CHANGELOG.md: {len(starts)} sections start {heading}, expected 1")
        return
    at = starts[0]
    added = len(new_lines) - len(old_lines)
    if added <= 0:
        failures.append("CHANGELOG.md: no block was added")
        return
    if new_lines[:at] != old_lines[:at] or new_lines[at + added:] != old_lines[at:]:
        failures.append("CHANGELOG.md: the old lines are not the new lines minus one contiguous "
                        f"block starting {heading}")
        return
    if any(line.startswith("## [") for line in new_lines[at + 1:at + added]):
        failures.append("CHANGELOG.md: the added block holds more than one section")
    previous_top = next((i for i, line in enumerate(old_lines) if line.startswith("## [")), None)
    if previous_top is not None and previous_top != at:
        failures.append("CHANGELOG.md: the added block is not directly above the previous top section")


def check_release_tree(repo, merge, head, version):
    failures = []
    for name, rev in (("feature merge commit", merge), ("release head", head)):
        if git(repo, "rev-parse", "--verify", "--quiet", f"{rev}^{{commit}}").returncode != 0:
            failures.append(f"ancestry: the {name} {rev} is not a commit")
    if failures:
        return failures
    ancestry = git(repo, "merge-base", "--is-ancestor", merge, head)
    if ancestry.returncode == 1:
        failures.append(f"ancestry: {head} does not descend from {merge}")
    elif ancestry.returncode != 0:
        failures.append(f"ancestry: merge-base exited {ancestry.returncode}")

    entries = raw_entries(repo, merge, head)
    if not entries:
        failures.append("entry: the release head changes nothing")
    clean = set()
    for old_mode, new_mode, status, path in entries:
        if status != "M" or old_mode != "100644" or new_mode != "100644":
            failures.append(f"entry {path} {old_mode} {new_mode} {status}")
        elif path in ALLOWED_PATHS:
            clean.add(path)
        if path not in ALLOWED_PATHS:
            failures.append(f"path {path} is not release metadata")
    changed = {path for _old, _new, _status, path in entries}
    for path in sorted(REQUIRED_PATHS - changed):
        failures.append(f"path {path} did not change")

    for path in sorted(clean):
        old = git_ok(repo, "show", f"{merge}:{path}").decode("utf-8")
        new = git_ok(repo, "show", f"{head}:{path}").decode("utf-8")
        if path in CARGO_TOMLS:
            check_cargo_toml(path, old, new, version, failures)
        elif path == "Cargo.lock":
            check_lock(old, new, version, failures)
        elif path == MANIFEST:
            check_manifest(old, new, version, failures)
        elif path == "CHANGELOG.md":
            check_changelog(old, new, version, failures)
    return failures


def release_tree(argv):
    repo, version, positional = None, None, []
    index = 0
    while index < len(argv):
        if argv[index] == "--repo" and index + 1 < len(argv):
            repo = argv[index + 1]
            index += 2
        elif argv[index] == "--version" and index + 1 < len(argv):
            version = argv[index + 1]
            index += 2
        else:
            positional.append(argv[index])
            index += 1
    if repo is None or version is None or len(positional) != 2 or not VERSION_ARG.match(version):
        return usage()
    try:
        failures = check_release_tree(repo, positional[0], positional[1], version)
    except GitError as error:
        print(f"FAIL git: {error}")
        return 1
    for failure in failures:
        print(f"FAIL {failure}")
    if failures:
        return 1
    print("release tree ok")
    return 0


# ---------------------------------------------------------------------------
# self-test groups for notes, merged, same-body and release-tree
# ---------------------------------------------------------------------------

LINKS = (" ([#999](https://github.com/poindexter12/baude/issues/999))"
         " ([abcdef0](https://github.com/poindexter12/baude/commit/abcdef0))")
SECTION_HEADING = ("## [3.0.0](https://github.com/poindexter12/baude/compare/v2.9.0...v3.0.0)"
                   " (2026-12-31)")
OLDER_SECTION = ("## [2.9.0](https://github.com/poindexter12/baude/compare/v2.8.6...v2.9.0)"
                 " (2026-12-01)\n\n\n### Features\n\n* resolve the default branch from the remote"
                 " and add r to refresh it ([#151](https://github.com/poindexter12/baude/issues/151))\n")


def synthesized_section(squash):
    title, footer, fix = curated_parts(squash)
    return [SECTION_HEADING, "", "", NOTE_HEADINGS[0], "", f"* {footer}", "",
            NOTE_HEADINGS[1], "", f"* {title}{LINKS}", "", NOTE_HEADINGS[2], "", f"* {fix}{LINKS}"]


def wrapped_sources(section_lines):
    section = "\n".join(section_lines)
    changelog = f"# Changelog\n\n{section}\n\n{OLDER_SECTION}"
    release_pr = (":robot: I have created a release *beep* *boop*\n---\n\n\n" + section
                  + "\n\n---\nThis PR was generated with [Release Please]"
                  "(https://github.com/googleapis/release-please). See [documentation]"
                  "(https://github.com/googleapis/release-please#release-please).\n")
    release = section + "\n"
    return [("CHANGELOG.md", changelog), ("release PR body", release_pr), ("GitHub Release body", release)]


def notes_self_test(squash, problems):
    section = synthesized_section(squash)
    found = check_notes(squash, wrapped_sources(section))
    if found:
        problems.append(f"notes: the synthesized sources were refused: {found}")
    title, footer, fix = curated_parts(squash)
    breaking_at = section.index(f"* {footer}")
    features_at = section.index(NOTE_HEADINGS[1])
    first_sentence = footer[:footer.index(". ") + 1]

    def everywhere(lines):
        return wrapped_sources(lines)

    def one_word(sources):
        label, text = sources[0]
        return [(label, text.replace(" stays where it is ", " stays where it was ", 1))] + sources[1:]

    cases = {
        "the breaking bullet missing": (everywhere(section[:breaking_at] + section[breaking_at + 1:]),
                                         "notes: ### ⚠ BREAKING CHANGES has 0 bullets"),
        "the breaking bullet cut after its first sentence": (
            everywhere(section[:breaking_at] + [f"* {first_sentence}"] + section[breaking_at + 1:]),
            "notes: the ### ⚠ BREAKING CHANGES bullet differs"),
        "an extra Documentation subsection": (
            everywhere(section + ["", "### Documentation", "", f"* add the upgrading section{LINKS}"]),
            "notes: the subsections are"),
        "a second Features bullet": (
            everywhere(section[:features_at + 2] + [f"* another feature{LINKS}"] + section[features_at + 2:]),
            "notes: ### Features has 2 bullets"),
        "one source differing by one word": (one_word(everywhere(section)), "notes: release PR body differs"),
        "a source with no 3.0.0 section": (
            everywhere(section)[:2] + [("GitHub Release body", OLDER_SECTION)],
            "notes: GitHub Release body has no 3.0.0 section"),
    }
    for name, (sources, expect) in cases.items():
        record(problems, f"notes: {name}", check_notes(squash, sources), expect)


def merged_self_test(squash, problems):
    lines = squash.split("\n")
    curated = "\n".join([f"{TITLE} (#999)"] + lines[1:])
    if check_merged(squash, curated, "999") is not None:
        problems.append("merged: the curated text with the PR suffix was refused")
    if check_merged(squash, curated.replace("\n", "\r\n") + "\r\n\r\n", "999") is not None:
        problems.append("merged: the curated text with CRLF and trailing blank lines was refused")
    default_body = (f"{TITLE} (#999)\n\n* feat(26-01): name demoted repositories in the migration notice\n\n"
                    "* docs(26-05): add the upgrading to 3.0 section\n")
    cases = {
        "a body of GitHub's default commit-subject bullets": check_merged(squash, default_body, "999"),
        "a title without the PR suffix": check_merged(squash, squash, "999"),
    }
    for name, result in cases.items():
        if result is None:
            problems.append(f"accepted: merged: {name}")
        else:
            print(f"refused: merged: {name}, at line {result[0]}")


def same_body_self_test(body, problems):
    original = body.encode("utf-8")
    passes = {
        "CRLF line ends": body.replace("\n", "\r\n").encode("utf-8"),
        "two extra trailing newlines": (body + "\n\n").encode("utf-8"),
    }
    for name, found in passes.items():
        if body_difference(original, found) is not None:
            problems.append(f"same-body: refused {name}")
    lines = body.split("\n")
    cases = {
        "one changed word": body.replace("squash-merges", "merges", 1),
        "a trailing space on one line": "\n".join(lines[:2] + [lines[2] + " "] + lines[3:]),
        "one line removed": "\n".join(lines[:2] + lines[3:]),
    }
    for name, text in cases.items():
        if text == body:
            problems.append(f"same-body: the mutation changed nothing: {name}")
            continue
        line = body_difference(original, text.encode("utf-8"))
        if line is None:
            problems.append(f"accepted: same-body: {name}")
        else:
            print(f"refused: same-body: {name}, at line {line}")


def record(problems, name, failures, expect):
    if not failures:
        problems.append(f"accepted: {name}")
    elif not any(failure.startswith(expect) for failure in failures):
        problems.append(f"refused for another reason: {name}: {failures}")
    else:
        print(f"refused: {name}")


SCRATCH_ENV = {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}


def scratch_git(repo, *args, stdin=None):
    env = dict(os.environ, **SCRATCH_ENV)
    result = subprocess.run(
        ["git", "-C", repo, "-c", "user.name=self-test", "-c", "user.email=self-test@example.invalid",
         "-c", "commit.gpgsign=false", "-c", "core.hooksPath=" + os.devnull, *args],
        capture_output=True, env=env, input=stdin)
    if result.returncode != 0:
        raise GitError(f"scratch git {args[0]} exited {result.returncode}: "
                       + result.stderr.decode("utf-8", "replace").strip()[:200])
    return result.stdout.decode("utf-8").strip()


SCRATCH_CHANGELOG_TOP = ("## [3.0.0](https://github.com/poindexter12/baude/compare/v2.9.0...v3.0.0)"
                         " (2026-12-31)\n\n\n### Features\n\n* pin default rows\n\n")


def scratch_tree(version, release_block=""):
    """The files of the scratch repository at `version`."""
    def crate(name):
        return f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2021"\n'
    lock_package = '[[package]]\nname = "{0}"\nversion = "{1}"\n'
    lock = ("# This file is automatically generated by Cargo.\n# It is not intended for manual editing.\n"
            "version = 4\n\n"
            + "\n".join(lock_package.format(name, version) for name in ("baude", "baude-core", "bauded"))
            + "\n" + lock_package.format("serde", "1.0.200"))
    changelog = ("# Changelog\n\n" + release_block
                 + "## [2.9.0](https://github.com/poindexter12/baude/compare/v2.8.6...v2.9.0) (2026-12-01)\n\n\n"
                 "### Features\n\n* resolve the default branch from the remote\n* add r to refresh it\n\n"
                 "## [2.8.6](https://github.com/poindexter12/baude/compare/v2.8.5...v2.8.6) (2026-11-29)\n\n\n"
                 "### Bug Fixes\n\n* refuse another workspace's managed worktrees\n")
    return {
        "Cargo.toml": ('[workspace]\nmembers = ["baude-core", "baude", "bauded"]\nresolver = "2"\n\n'
                       '[workspace.dependencies]\nserde = "1"\n'
                       f'baude-core = {{ path = "baude-core", version = "={version}" }} # x-release-please-version\n'),
        "baude-core/Cargo.toml": crate("baude-core"),
        "baude/Cargo.toml": crate("baude"),
        "bauded/Cargo.toml": crate("bauded"),
        "Cargo.lock": lock,
        MANIFEST: f'{{\n  ".": "{version}"\n}}\n',
        "CHANGELOG.md": changelog,
        "src/lib.rs": "pub fn answer() -> u32 {\n    42\n}\n",
    }


def release_tree_self_test(problems):
    scratch = tempfile.mkdtemp(prefix="check-release-text-", dir=os.environ.get("TMPDIR") or "/tmp")
    try:
        repo = os.path.join(scratch, "repo")
        os.mkdir(repo)
        scratch_git(repo, "init", "-q")

        def write(files):
            for path, text in files.items():
                full = os.path.join(repo, path)
                os.makedirs(os.path.dirname(full), exist_ok=True)
                if os.path.islink(full):
                    os.unlink(full)
                with open(full, "w", encoding="utf-8") as handle:
                    handle.write(text)
            scratch_git(repo, "add", "-A")

        def commit(name):
            scratch_git(repo, "commit", "-q", "--allow-empty", "-m", name)
            return scratch_git(repo, "rev-parse", "HEAD")

        write(scratch_tree("2.9.0"))
        base = commit("base")
        release = scratch_tree("3.0.0", SCRATCH_CHANGELOG_TOP)

        def from_base(name, files=None, after_add=None):
            scratch_git(repo, "checkout", "-q", "-f", "--detach", base)
            if files is not None:
                write(files)
            if after_add is not None:
                after_add()
            return commit(name)

        def changed(path, old, new, files=None):
            files = dict(release if files is None else files)
            assert old in files[path], (path, old)
            files[path] = files[path].replace(old, new, 1)
            return files

        def symlink_changelog():
            oid = scratch_git(repo, "hash-object", "-w", "CHANGELOG.md")
            scratch_git(repo, "update-index", "--cacheinfo", f"120000,{oid},CHANGELOG.md")

        good = from_base("release", release)
        found = check_release_tree(repo, base, good, "3.0.0")
        if found:
            problems.append(f"release-tree: the correct release commit was refused: {found}")
        else:
            print("accepted: release-tree: the correct release commit")
        if not check_release_tree(repo, good, base, "3.0.0"):
            problems.append("accepted: release-tree: a head that does not descend from the merge")
        else:
            print("refused: release-tree: a head that does not descend from the merge")

        cases = {
            "a src/lib.rs change": (
                from_base("lib", changed("src/lib.rs", "42", "43")), "path src/lib.rs"),
            "the serde version changed in Cargo.lock": (
                from_base("serde", changed("Cargo.lock", "1.0.200", "1.0.201")), "Cargo.lock: package serde"),
            "a non-version line changed in a crate manifest": (
                from_base("edition", changed("baude/Cargo.toml", 'edition = "2021"', 'edition = "2024"')),
                "baude/Cargo.toml:4: a line other than the version"),
            "a line removed from the 2.9.0 section": (
                from_base("changelog", changed("CHANGELOG.md", "* add r to refresh it\n", "")),
                "CHANGELOG.md: the old lines"),
            "an extra file": (
                from_base("extra", dict(release, **{"NOTES.md": "notes\n"})), "entry NOTES.md 000000 100644 A"),
            "versions bumped to 3.0.1 under --version 3.0.0": (
                from_base("patch", scratch_tree("3.0.1", SCRATCH_CHANGELOG_TOP.replace("3.0.0", "3.0.1"))),
                "Cargo.toml:7: the version is ['3.0.1'], expected 3.0.0"),
            "the release commit with chmod=+x on Cargo.toml": (
                from_base("chmod", release,
                          lambda: scratch_git(repo, "update-index", "--chmod=+x", "Cargo.toml")),
                "entry Cargo.toml 100644 100755 M"),
            "a mode-only change": (
                from_base("mode", None,
                          lambda: scratch_git(repo, "update-index", "--chmod=+x", "Cargo.toml")),
                "entry Cargo.toml 100644 100755 M"),
            "the release commit with CHANGELOG.md a symlink holding the same text": (
                from_base("symlink", release, symlink_changelog), "entry CHANGELOG.md 100644 120000 T"),
        }
        for name, (head, expect) in cases.items():
            record(problems, f"release-tree: {name}", check_release_tree(repo, base, head, "3.0.0"), expect)
    except GitError as error:
        problems.append(f"release-tree: scratch repository: {error}")
    finally:
        shutil.rmtree(scratch, ignore_errors=True)


def self_test(squash, body):
    problems = guard_self_test(squash, body)
    notes_self_test(squash, problems)
    merged_self_test(squash, problems)
    same_body_self_test(body, problems)
    release_tree_self_test(problems)
    return problems


def usage():
    print(__doc__.strip().split("\n\n")[1], file=sys.stderr)
    return 2


def main(argv):
    if len(argv) == 3 and argv[0] == "--self-test":
        problems = self_test(read_text(argv[1]), read_text(argv[2]))
        for problem in problems:
            print(f"FAIL self-test {problem}")
        if problems:
            return 1
        print("self-test ok")
        return 0
    if len(argv) >= 3 and argv[0] == "notes":
        return notes(argv[1], argv[2:])
    if len(argv) == 4 and argv[0] == "merged":
        if not argv[3].isdigit():
            return usage()
        return merged(argv[1], argv[2], argv[3])
    if argv and argv[0] == "release-tree":
        return release_tree(argv[1:])
    if len(argv) == 3 and argv[0] == "same-body":
        return same_body(argv[1], argv[2])
    if len(argv) == 2 and not argv[0].startswith("-"):
        return guard(argv[0], argv[1])
    return usage()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
