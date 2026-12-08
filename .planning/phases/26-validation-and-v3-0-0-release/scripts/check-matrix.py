#!/usr/bin/env python3
"""Validate the criterion 1 route-by-shape matrix cell by cell.

Usage: python3 -I check-matrix.py MATRIX NEXTEST_LIST --filter-out FILE

MATRIX is 26-CRITERION-1-MATRIX.md. NEXTEST_LIST is the output of
`cargo nextest list -p baude --message-format oneline`, one
`<binary id> <test path>` line per test.

Checks, each failure printed as a FAIL line:
- rows: the table's first column is exactly ROUTES, in that order.
- cell <row> <column>: each shape cell holds exactly one `t:<name>`, one
  non-empty `disk:` note and one non-empty `git:` note, in that order.
- missing <name> / ambiguous <name>: every named test resolves to exactly one
  list line whose test path ends `::<name>`.
- distinct: at least MIN_DISTINCT distinct test names.

On success it writes FILE with `test(=<full test path>)` for each distinct
name joined by ` | `, FILE.count with their number, and prints
`matrix ok rows=<n> cells=<n> tests=<n>`.

Standard library only.
"""

import argparse
import re
import sys

ROUTES = [
    "R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8a", "R8b",
    "P1", "P2", "back", "P2b", "P2c", "P3", "P4", "P5", "P6", "M1",
]
HEADER = ["Route", "What it proves", "Clone", "git init"]
SHAPES = ["Clone", "git init"]
MIN_DISTINCT = 30

NAME = re.compile(r"`t:([A-Za-z0-9_]+)`")


def split_row(line):
    """The cells of one Markdown table line, outer pipes dropped."""
    body = line.strip()
    if body.startswith("|"):
        body = body[1:]
    if body.endswith("|"):
        body = body[:-1]
    return [cell.strip() for cell in re.split(r"(?<!\\)\|", body)]


def plain(text):
    """A first-column label with Markdown emphasis and code marks removed."""
    return text.replace("`", "").replace("*", "").strip()


def table(lines):
    """The header and body rows of the single table that has HEADER."""
    tables = []
    current = []
    for line in lines:
        if line.lstrip().startswith("|"):
            current.append(line)
        elif current:
            tables.append(current)
            current = []
    if current:
        tables.append(current)
    matching = [t for t in tables if [plain(c) for c in split_row(t[0])] == HEADER]
    return matching


def check_cell(text):
    """The test name of a cell, or the reason the cell is malformed."""
    names = NAME.findall(text)
    if len(names) != 1:
        return None, f"{len(names)} t: names"
    name_at = text.find("`t:")
    disk_at = text.find("disk:")
    git_at = text.find("git:")
    if text.count("disk:") != 1 or text.count("git:") != 1:
        return None, "needs exactly one disk: and one git: note"
    if not name_at < disk_at < git_at:
        return None, "order must be t:, disk:, git:"
    disk = text[disk_at + len("disk:"):git_at].strip()
    git = text[git_at + len("git:"):].strip()
    if not disk:
        return None, "empty disk: note"
    if not git:
        return None, "empty git: note"
    return names[0], None


def check(matrix_text, list_text):
    """Every FAIL line, the distinct names in first-seen order, and the
    resolved test path of each."""
    fails = []
    found = table(matrix_text.splitlines())
    if len(found) != 1:
        return [f"FAIL table: {len(found)} tables with header {HEADER}"], [], {}, 0
    rows = found[0]
    if len(rows) < 2 or not set(rows[1].replace("|", "").strip()) <= set("-: "):
        return ["FAIL table: no separator line under the header"], [], {}, 0
    body = [split_row(line) for line in rows[2:]]
    labels = [plain(cells[0]) if cells else "" for cells in body]
    if labels != ROUTES:
        fails.append(f"FAIL rows: expected {ROUTES}, found {labels}")

    names = []
    cells_checked = 0
    for cells in body:
        label = plain(cells[0]) if cells else "?"
        if len(cells) != len(HEADER):
            fails.append(f"FAIL cell {label} *: {len(cells)} columns, expected {len(HEADER)}")
            continue
        for column in SHAPES:
            text = cells[HEADER.index(column)]
            name, reason = check_cell(text)
            cells_checked += 1
            if reason:
                fails.append(f"FAIL cell {label} {column}: {reason}")
            elif name not in names:
                names.append(name)

    paths = [line.split()[-1] for line in list_text.splitlines() if line.strip()]
    resolved = {}
    for name in names:
        hits = [path for path in paths if path.endswith("::" + name)]
        if not hits:
            fails.append(f"FAIL missing {name}")
        elif len(hits) > 1:
            fails.append(f"FAIL ambiguous {name}: {hits}")
        else:
            resolved[name] = hits[0]

    if len(names) < MIN_DISTINCT:
        fails.append(f"FAIL distinct: {len(names)} distinct tests, at least {MIN_DISTINCT} required")
    return fails, names, resolved, cells_checked


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("matrix")
    parser.add_argument("nextest_list")
    parser.add_argument("--filter-out", required=True)
    args = parser.parse_args(argv)

    with open(args.matrix, encoding="utf-8") as handle:
        matrix_text = handle.read()
    with open(args.nextest_list, encoding="utf-8") as handle:
        list_text = handle.read()

    fails, names, resolved, cells = check(matrix_text, list_text)
    for line in fails:
        print(line)
    if fails:
        return 1

    terms = [f"test(={resolved[name]})" for name in names]
    with open(args.filter_out, "w", encoding="utf-8") as handle:
        handle.write(" | ".join(terms))
    with open(args.filter_out + ".count", "w", encoding="utf-8") as handle:
        handle.write(f"{len(terms)}\n")
    print(f"matrix ok rows={len(ROUTES)} cells={cells} tests={len(terms)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
