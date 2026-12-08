#!/usr/bin/env python3
"""Format guard for the v3.0.0 release text.

Usage:
    python3 -I check-release-text.py <squash file> <pr body file>
    python3 -I check-release-text.py --self-test <squash file> <pr body file>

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

import re
import sys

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


def main(argv):
    if len(argv) == 3 and argv[0] == "--self-test":
        problems = guard_self_test(read_text(argv[1]), read_text(argv[2]))
        for problem in problems:
            print(f"FAIL self-test {problem}")
        if problems:
            return 1
        print("self-test ok")
        return 0
    if len(argv) == 2 and not argv[0].startswith("-"):
        return guard(argv[0], argv[1])
    print(__doc__.strip().split("\n\n")[1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
