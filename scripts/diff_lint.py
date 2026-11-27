#!/usr/bin/env python3
"""Refuse a duplicated comment line in the staged diff.

A `replace.py` payload that copies a doc line writes the file back with the line
twice in a row and exits 0. rustfmt, clippy and the whole test suite accept it:
`8ee99c7` shipped the duplicated `apply_second_key` doc block, and the next
commit had to say "drop a duplicated doc line left by the previous refactor".

The rule is deliberately narrow — an added `//` line identical to the line
above it in the new file, at least 12 characters — because that shape is a
copy-paste artifact and almost never intentional code. Code lines are not
checked: two identical statements in a row are ordinary.

    ./scripts/diff_lint.py --staged     # the pre-commit hook, via check.sh
    ./scripts/diff_lint.py < patch      # a patch on stdin

`--staged` reads `git diff --cached -U3`; outside a repository (an unpacked
tarball, a CI checkout with nothing staged) it prints nothing and exits 0.
"""

import argparse
import subprocess
import sys

HUNK = "@@ "
COMMENT = "//"
SHORTEST = 12


def comment_line(line):
    """Whether a source line is a line (`//`) comment."""
    return line.strip().startswith(COMMENT)


def violations(patch):
    """(path, new line number, text) for every duplicated added comment line."""
    found = []
    path = None
    new_line = 0
    previous = None  # (text, whether it is in the new file) of the line above
    for raw in patch.splitlines():
        if raw.startswith("+++ "):
            target = raw[4:].strip()
            path = None if target == "/dev/null" else target.removeprefix("b/")
            previous = None
            continue
        if raw.startswith(HUNK):
            try:
                heading = raw.split("+", 1)[1]
                new_line = int(heading.split(",")[0].split(" ")[0])
            except (IndexError, ValueError):
                new_line = 0
            previous = None
            continue
        if path is None or not raw:
            continue
        marker, body = raw[0], raw[1:]
        if marker == "+":
            if (
                previous is not None
                and comment_line(body)
                and comment_line(previous)
                and body.strip() == previous.strip()
                and len(body.strip()) >= SHORTEST
            ):
                found.append((path, new_line, body))
            previous = body
            new_line += 1
        elif marker == "-":
            continue
        elif marker == "\\":
            continue
        else:
            previous = body
            new_line += 1
    return found


def staged_patch():
    """The patch the pre-commit hook is about to commit, or an empty string."""
    result = subprocess.run(
        ["git", "diff", "--cached", "-U3", "--no-color"],
        capture_output=True,
        text=True,
        check=False,
    )
    return result.stdout if result.returncode == 0 else ""


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Refuse a duplicated comment line in a patch."
    )
    parser.add_argument(
        "--staged",
        action="store_true",
        help="lint `git diff --cached` instead of reading stdin",
    )
    args = parser.parse_args(argv)
    patch = staged_patch() if args.staged else sys.stdin.read()
    found = violations(patch)
    for path, line, body in found:
        print(f"diff_lint: {path}:{line}: the comment above is the same line", file=sys.stderr)
        print(f"  {body.strip()}", file=sys.stderr)
    if found:
        print(
            "a duplicated line is what a copy-paste rewrite leaves behind; drop "
            "one (scripts/diff_lint.py)",
            file=sys.stderr,
        )
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
