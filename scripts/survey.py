#!/usr/bin/env python3
"""Count what a review or an ADR quotes, so nobody counts it by hand.

A review that counted with its own `python3` heredocs shipped six wrong numbers
in the 2026-11-23 session (32 fns that were 31, 46 branches that were 40, a
"36 test" contract that was 80+), and the next session spent twelve calls
re-deriving the fact sheet. Every subcommand prints one `key=value` line per
file, in a shape that can be pasted into a review, an ADR or a commit body —
and names the definition it used, so a disagreement is about the rule, not the
arithmetic.

    ./scripts/survey.py lines                 # prod / test / total per file
    ./scripts/survey.py fns src/app.rs        # fn definitions, and the public split
    ./scripts/survey.py fields src/app.rs AppState
    ./scripts/survey.py tests                 # `#[test]` functions per file

`lines` splits at the file's internal `#[cfg(test)] mod`; a file under
`src/tests/`, `src/tests.rs` and `src/test_support.rs` counts as all test.
`fns` counts `fn` definitions (nested ones included) and splits `pub`,
`pub(crate)` and the rest. `fields` counts the named struct's fields, ignoring
doc comments and attributes. `tests` counts `#[test]` lines.
"""

import argparse
import os
import re
import sys

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOURCE = os.path.join(REPO, "src")

FUNCTION = re.compile(
    r"^\s*(pub(?:\((?P<restricted>\w+)\))?\s+)?"
    r"(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+\"[^\"]+\"\s+)?"
    r"fn\s+(?P<name>\w+)"
)
FIELD = re.compile(r"^\s+(pub(?:\(\w+\))?\s+)?[a-z_]\w*\s*:\s")
STRUCT = r"^(?:pub(?:\(\w+\))?\s+)?struct\s+{name}\b"


def read(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


def all_files(paths):
    """The Rust files to survey: the arguments, or every file under src/."""
    if paths:
        return list(paths)
    found = []
    for directory, _, names in os.walk(SOURCE):
        for name in sorted(names):
            if name.endswith(".rs"):
                found.append(os.path.join(directory, name))
    return sorted(found)


def is_test_file(path):
    """A file whose lines are all test surface."""
    relative = os.path.relpath(os.path.abspath(path), REPO)
    return (
        relative.startswith(os.path.join("src", "tests") + os.sep)
        or relative == os.path.join("src", "tests.rs")
        or relative == os.path.join("src", "test_support.rs")
    )


def test_module_start(lines):
    """The line of the `#[cfg(test)]` that opens the file's own test module."""
    for index, line in enumerate(lines):
        if line.strip() != "#[cfg(test)]":
            continue
        for following in lines[index + 1 : index + 3]:
            stripped = following.strip()
            if not stripped:
                continue
            if stripped.startswith("mod "):
                return index
            break
    return len(lines)


def line_counts(path):
    """(production, test, total) lines for one file."""
    lines = read(path).splitlines()
    if is_test_file(path):
        return 0, len(lines), len(lines)
    boundary = test_module_start(lines)
    return boundary, len(lines) - boundary, len(lines)


def function_counts(text):
    """(all, pub, pub(crate)) `fn` definitions in one file's text."""
    total = public = restricted = 0
    for line in text.splitlines():
        match = FUNCTION.match(line)
        if match is None:
            continue
        total += 1
        if match.group("restricted") == "crate":
            restricted += 1
        elif match.group(1):
            public += 1
    return total, public, restricted


def field_counts(text, name):
    """(all, pub) fields of `struct name`, or None when the struct is absent."""
    lines = text.splitlines()
    start = None
    for index, line in enumerate(lines):
        if re.match(STRUCT.format(name=re.escape(name)), line.strip()):
            start = index
            break
    if start is None:
        return None
    total = public = 0
    for line in lines[start + 1 :]:
        if line.rstrip() == "}":
            break
        stripped = line.strip()
        if not stripped or stripped.startswith(("//", "#[")):
            continue
        match = FIELD.match(line)
        if match is not None:
            total += 1
            if match.group(1):
                public += 1
    return total, public


def test_count(text):
    return sum(1 for line in text.splitlines() if line.strip() == "#[test]")


def survey_lines(paths):
    totals = [0, 0, 0]
    for path in all_files(paths):
        production, test, total = line_counts(path)
        totals = [totals[0] + production, totals[1] + test, totals[2] + total]
        print(f"{os.path.relpath(path, REPO)} prod={production} test={test} total={total}")
    print(f"TOTAL prod={totals[0]} test={totals[1]} total={totals[2]}")


def survey_fns(paths):
    totals = [0, 0, 0]
    for path in all_files(paths):
        total, public, restricted = function_counts(read(path))
        totals = [totals[0] + total, totals[1] + public, totals[2] + restricted]
        print(f"{os.path.relpath(path, REPO)} fns={total} pub={public} pub_crate={restricted}")
    print(f"TOTAL fns={totals[0]} pub={totals[1]} pub_crate={totals[2]}")


def survey_fields(path, name):
    counts = field_counts(read(path), name)
    if counts is None:
        print(f"survey.py: {path} has no `struct {name}`", file=sys.stderr)
        return 2
    total, public = counts
    print(f"{os.path.relpath(path, REPO)}:{name} fields={total} pub={public}")
    return 0


def survey_tests(paths):
    total = 0
    for path in all_files(paths):
        count = test_count(read(path))
        total += count
        print(f"{os.path.relpath(path, REPO)} tests={count}")
    print(f"TOTAL tests={total}")


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Count lines, fns, fields and tests for a quotable number."
    )
    commands = parser.add_subparsers(dest="command", required=True)
    lines = commands.add_parser("lines", help="production / test / total lines")
    lines.add_argument("paths", nargs="*")
    lines.set_defaults(run=lambda args: survey_lines(args.paths))
    fns = commands.add_parser("fns", help="fn definitions, with the public split")
    fns.add_argument("paths", nargs="*")
    fns.set_defaults(run=lambda args: survey_fns(args.paths))
    fields = commands.add_parser("fields", help="a struct's field count")
    fields.add_argument("path")
    fields.add_argument("struct")
    fields.set_defaults(run=lambda args: survey_fields(args.path, args.struct))
    tests = commands.add_parser("tests", help="`#[test]` functions")
    tests.add_argument("paths", nargs="*")
    tests.set_defaults(run=lambda args: survey_tests(args.paths))
    args = parser.parse_args(argv)
    try:
        result = args.run(args)
    except OSError as error:
        print(f"survey.py: {error}", file=sys.stderr)
        return 2
    return result or 0


if __name__ == "__main__":
    sys.exit(main())
