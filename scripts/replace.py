#!/usr/bin/env python3
"""Rewrite a file region, refusing to pass a mistyped anchor off as a no-op.

A heredoc that does `text.replace(old, new)` writes the file back unchanged
when `old` does not match, and exits 0 either way: #201 lost a step to a
Japanese 実 typed for 實, and nothing failed. This script asserts the old text
is really there, replaces it, writes atomically, and reports the diffstat.

    ./scripts/replace.py src/app.rs --old 'foo(a)' --new 'foo(b)'
    ./scripts/replace.py src/app.rs --old-file target/old.txt \\
        --new-file target/new.txt --count 2
    ./scripts/replace.py src/app.rs --old 'old()' --new 'new()' --all --dry-run

`--old`/`--new` take the text on the command line (short, single-line edits);
`--old-file`/`--new-file` read it from a file, which avoids shell quoting for
multi-line or CJK blocks (`--new ""` deletes). The default is exactly one
occurrence; `--count N` demands N and `--all` replaces every one. A mismatch,
an empty `--old`, or an unreadable file exits non-zero and leaves the file
alone. `--dry-run` prints the unified diff without writing.
"""

import argparse
import difflib
import os
import shutil
import sys
import tempfile


def read_text(path):
    """Read UTF-8 text without touching line endings."""
    with open(path, encoding="utf-8", newline="") as handle:
        return handle.read()


def write_atomically(path, text):
    """Replace `path` with `text` in one step, keeping its mode."""
    directory = os.path.dirname(os.path.abspath(path))
    handle, temporary = tempfile.mkstemp(dir=directory, prefix=".replace-")
    try:
        with os.fdopen(handle, "w", encoding="utf-8", newline="") as output:
            output.write(text)
        shutil.copymode(path, temporary)
        os.replace(temporary, path)
    except BaseException:
        if os.path.exists(temporary):
            os.unlink(temporary)
        raise


def diffstat(before, after):
    """(added, removed) line counts for the replacement."""
    added = removed = 0
    for line in difflib.unified_diff(
        before.splitlines(), after.splitlines(), lineterm="", n=0
    ):
        if line.startswith("+") and not line.startswith("+++"):
            added += 1
        elif line.startswith("-") and not line.startswith("---"):
            removed += 1
    return added, removed


def unified_diff(path, before, after):
    return "".join(
        difflib.unified_diff(
            before.splitlines(keepends=True),
            after.splitlines(keepends=True),
            fromfile=f"a/{path}",
            tofile=f"b/{path}",
            n=3,
        )
    )


def positive_int(text):
    """`--count` value: a positive integer."""
    try:
        value = int(text)
    except ValueError:
        raise argparse.ArgumentTypeError("expected a positive integer") from None
    if value < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return value


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="Assert the old text is there, replace it, write atomically."
    )
    parser.add_argument("path", help="file to rewrite (UTF-8)")
    old = parser.add_mutually_exclusive_group(required=True)
    old.add_argument("--old", metavar="TEXT", help="text to replace (non-empty)")
    old.add_argument("--old-file", metavar="PATH", help="read the old text from PATH")
    new = parser.add_mutually_exclusive_group(required=True)
    new.add_argument("--new", metavar="TEXT", help="replacement text (may be empty)")
    new.add_argument("--new-file", metavar="PATH", help="read the replacement from PATH")
    how_many = parser.add_mutually_exclusive_group()
    how_many.add_argument(
        "--count",
        type=positive_int,
        metavar="N",
        help="require exactly N occurrences (default: 1)",
    )
    how_many.add_argument(
        "--all",
        action="store_true",
        help="replace every occurrence (at least one must be there)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="print the unified diff and write nothing",
    )
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    try:
        before = read_text(args.path)
    except OSError as error:
        print(f"replace.py: {error}", file=sys.stderr)
        return 2
    except UnicodeDecodeError as error:
        print(f"replace.py: {args.path}: {error}", file=sys.stderr)
        return 2

    try:
        old = args.old if args.old is not None else read_text(args.old_file)
        new = args.new if args.new is not None else read_text(args.new_file)
    except OSError as error:
        print(f"replace.py: {error}", file=sys.stderr)
        return 2
    if not old:
        print("replace.py: the old text is empty; nothing to anchor on", file=sys.stderr)
        return 2

    found = before.count(old)
    expected = None if args.all else (1 if args.count is None else args.count)
    if expected is not None and found != expected:
        print(
            f"replace.py: {args.path} contains {found} occurrence(s) of the old "
            f"text, expected {expected}; nothing written",
            file=sys.stderr,
        )
        return 1
    if expected is None and found == 0:
        print(
            f"replace.py: {args.path} contains no occurrence of the old text; "
            "nothing written",
            file=sys.stderr,
        )
        return 1

    after = before.replace(old, new)
    added, removed = diffstat(before, after)
    if args.dry_run:
        sys.stdout.write(unified_diff(args.path, before, after))
        print(f"{args.path}: would replace {found} occurrence(s) (+{added} -{removed})")
        return 0

    try:
        write_atomically(args.path, after)
    except OSError as error:
        print(f"replace.py: {error}", file=sys.stderr)
        return 2
    print(f"{args.path}: replaced {found} occurrence(s) (+{added} -{removed})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
