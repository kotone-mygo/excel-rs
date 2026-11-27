#!/usr/bin/env python3
"""Rewrite a file region, refusing to pass a mistyped anchor off as a no-op.

A heredoc that does `text.replace(old, new)` writes the file back unchanged
when `old` does not match, and exits 0 either way: #201 lost a step to a
Japanese 実 typed for 實, and nothing failed. This script asserts every anchor
is really there, replaces it, writes atomically, and reports the diffstat.

    ./scripts/replace.py src/app.rs --old 'foo(a)' --new 'foo(b)'
    ./scripts/replace.py src/app.rs src/io.rs --old 'foo(' --new 'bar('
    ./scripts/replace.py src/app.rs --old 'a' --new 'A' --old 'b' --new 'B'
    ./scripts/replace.py src/app.rs --old-file target/old.txt \\
        --new-file target/new.txt --count 2
    ./scripts/replace.py src/app.rs --lines 120:135 --new-file target/block.txt
    ./scripts/replace.py src/app.rs --old 'old()' --new 'new()' --all --dry-run

`--old`/`--new` take the text on the command line (short, single-line edits);
`--old-file`/`--new-file` read it from a file, which avoids shell quoting for
multi-line or CJK blocks (`--new ""` deletes). Repeat `--old`/`--new` for
several anchors in one write, and name several files to apply them to each:
every count is checked on every file before anything is written, so a batch is
all-or-nothing. The default is exactly one occurrence per file per anchor;
`--count N` demands N and `--all` replaces every one. `--lines A:B` replaces a
1-based inclusive line range instead of an anchor. On a `.rs` inside a Cargo
package the result must parse, so a rewrite that drops a brace is refused
rather than written; `--no-parse-check` skips that. A mismatch, an empty
`--old`, or an unreadable file exits non-zero and leaves the file alone.
`--dry-run` prints the unified diff without writing.
"""

import argparse
import difflib
import os
import re
import shutil
import subprocess
import sys
import tempfile


class Refusal(Exception):
    """A rewrite that must not be written; the message is the reason."""


# rustfmt's stderr when it does not understand `skip_children` (older builds).
CONFIG_REJECTED = ("invalid key=val pair", "can't set", "unknown option")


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


def line_range(text):
    """`--lines` value: `A:B`, 1-based and inclusive, with A <= B."""
    match = re.fullmatch(r"(\d+):(\d+)", text or "")
    if match is None:
        raise argparse.ArgumentTypeError("expected A:B (1-based, inclusive)")
    first, last = int(match.group(1)), int(match.group(2))
    if first < 1 or last < first:
        raise argparse.ArgumentTypeError("expected 1 <= A <= B")
    return first, last


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="Assert the old text is there, replace it, write atomically."
    )
    parser.add_argument("path", nargs="+", help="file(s) to rewrite (UTF-8)")
    parser.add_argument(
        "--old",
        action="append",
        metavar="TEXT",
        help="text to replace (non-empty); repeat to pair with the next --new",
    )
    parser.add_argument(
        "--old-file",
        action="append",
        metavar="PATH",
        help="read an old text from PATH; repeat in pair order",
    )
    parser.add_argument(
        "--new",
        action="append",
        metavar="TEXT",
        help="replacement text (may be empty); repeat in pair order",
    )
    parser.add_argument(
        "--new-file",
        action="append",
        metavar="PATH",
        help="read a replacement from PATH; repeat in pair order",
    )
    parser.add_argument(
        "--lines",
        type=line_range,
        metavar="A:B",
        help="replace the 1-based inclusive line range A:B instead of an anchor",
    )
    how_many = parser.add_mutually_exclusive_group()
    how_many.add_argument(
        "--count",
        type=positive_int,
        metavar="N",
        help="require exactly N occurrences per file and anchor (default: 1)",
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
    parser.add_argument(
        "--no-parse-check",
        action="store_true",
        help="write a .rs result even when rustfmt cannot parse it",
    )
    return parser.parse_args(argv)


def read_anchors(args):
    """The (old texts, new texts) pair lists; a usage error raises Refusal."""
    if args.old and args.old_file:
        raise Refusal("give every anchor as --old or as --old-file, not both")
    if args.new and args.new_file:
        raise Refusal("give every replacement as --new or as --new-file, not both")
    olds = list(args.old or [])
    news = list(args.new or [])
    if args.old_file:
        olds = [read_text(path) for path in args.old_file]
    if args.new_file:
        news = [read_text(path) for path in args.new_file]
    return olds, news


def newline_hint(text, old):
    """A hint when the anchor differs from the file only by a trailing newline."""
    if len(old) > 1 and old.endswith("\n") and text.count(old[:-1]):
        return (
            " (it matches after ignoring a trailing newline: a heredoc adds one,"
            " `printf '%s'` does not)"
        )
    if not old.endswith("\n") and text.count(old + "\n"):
        return " (the file has the text with a trailing newline)"
    return ""


def apply_anchors(text, olds, news, expected, every):
    """Replace every anchor in order; return (text, total occurrences)."""
    total = 0
    for index, (old, new) in enumerate(zip(olds, news), 1):
        found = text.count(old)
        where = f"anchor {index} of {len(olds)}: " if len(olds) > 1 else ""
        if every and found == 0:
            raise Refusal(f"{where}contains no occurrence of the old text")
        if not every and found != expected:
            raise Refusal(
                f"{where}contains {found} occurrence(s) of the old text, "
                f"expected {expected}{newline_hint(text, old)}"
            )
        text = text.replace(old, new)
        total += found
    return text, total


def apply_lines(text, lines, new):
    """Replace the 1-based inclusive range `lines` with `new`."""
    first, last = lines
    pieces = text.splitlines(keepends=True)
    if last > len(pieces):
        raise Refusal(f"has {len(pieces)} line(s); --lines asks for {first}:{last}")
    if not new.endswith("\n") and last < len(pieces):
        raise Refusal(
            "the replacement has no trailing newline and the range is not at the "
            "end of the file"
        )
    return "".join(pieces[: first - 1]) + new + "".join(pieces[last:])


def cargo_edition(path):
    """The edition of the Cargo package above `path`, or None outside a package."""
    directory = os.path.dirname(os.path.abspath(path))
    while True:
        manifest = os.path.join(directory, "Cargo.toml")
        if os.path.isfile(manifest):
            try:
                text = read_text(manifest)
            except (OSError, UnicodeDecodeError):
                return None
            match = re.search(r'^\s*edition\s*=\s*"([^"]+)"', text, re.MULTILINE)
            return match.group(1) if match else "2021"
        parent = os.path.dirname(directory)
        if parent == directory:
            return None
        directory = parent


def parse_failure(path, text):
    """rustfmt's complaint about `text`, or None when it parses or cannot be checked."""
    if not path.endswith(".rs"):
        return None
    edition = cargo_edition(path)
    if edition is None:
        return None
    if shutil.which("rustfmt") is None:
        return None
    with tempfile.TemporaryDirectory(prefix="replace-") as directory:
        candidate = os.path.join(directory, "candidate.rs")
        with open(candidate, "w", encoding="utf-8", newline="") as handle:
            handle.write(text)
        # `skip_children` keeps rustfmt on this file: it resolves `mod` against
        # the filesystem, which a candidate in a temp dir cannot satisfy.
        complaint = rustfmt_complaint(candidate, edition, skip_children=True)
        if complaint is not None and any(
            marker in complaint for marker in CONFIG_REJECTED
        ):
            # An old rustfmt without the option: parse the file alone anyway,
            # and treat "cannot resolve a child module" as unjudgeable.
            complaint = rustfmt_complaint(candidate, edition, skip_children=False)
            if complaint is not None and "failed to resolve mod" in complaint:
                return None
    if complaint is None:
        return None
    # Name the file the caller asked about, not the temporary candidate.
    return complaint.replace(candidate, path)


def rustfmt_complaint(candidate, edition, skip_children):
    """The rustfmt verdict on `candidate`: None when it parses."""
    command = ["rustfmt", "--emit", "stdout", "--edition", edition]
    if skip_children:
        command += ["--config", "skip_children=true"]
    command.append(candidate)
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    if result.returncode == 0:
        return None
    return (result.stderr or result.stdout).strip() or (
        f"rustfmt exited {result.returncode}"
    )


def describe(path, before, after, occurrences, pairs, lines):
    """The one-line report for one rewritten file."""
    added, removed = diffstat(before, after)
    if lines is not None:
        return f"{path}: replaced lines {lines[0]}-{lines[1]} (+{added} -{removed})"
    if pairs > 1:
        return (
            f"{path}: replaced {occurrences} occurrence(s) across {pairs} anchors "
            f"(+{added} -{removed})"
        )
    return f"{path}: replaced {occurrences} occurrence(s) (+{added} -{removed})"


def main(argv=None):
    args = parse_args(argv)
    try:
        olds, news = read_anchors(args)
    except OSError as error:
        print(f"replace.py: {error}", file=sys.stderr)
        return 2
    except Refusal as refusal:
        print(f"replace.py: {refusal}", file=sys.stderr)
        return 2

    if args.lines is not None:
        if len(args.path) != 1:
            print("replace.py: --lines rewrites one file", file=sys.stderr)
            return 2
        if olds:
            print("replace.py: --lines takes no --old/--old-file", file=sys.stderr)
            return 2
        if len(news) != 1:
            print("replace.py: --lines needs exactly one --new/--new-file", file=sys.stderr)
            return 2
        if args.count is not None or args.all:
            print("replace.py: --lines takes no --count/--all", file=sys.stderr)
            return 2
    else:
        if not olds:
            print("replace.py: give --old/--old-file (or --lines)", file=sys.stderr)
            return 2
        if len(olds) != len(news):
            print(
                f"replace.py: {len(olds)} anchor(s) but {len(news)} replacement(s)",
                file=sys.stderr,
            )
            return 2
        if any(not old for old in olds):
            print("replace.py: an old text is empty; nothing to anchor on", file=sys.stderr)
            return 2

    expected = None if args.all else (1 if args.count is None else args.count)
    plans = []
    for path in args.path:
        try:
            before = read_text(path)
        except OSError as error:
            print(f"replace.py: {error}", file=sys.stderr)
            return 2
        except UnicodeDecodeError as error:
            print(f"replace.py: {path}: {error}", file=sys.stderr)
            return 2
        try:
            if args.lines is not None:
                after = apply_lines(before, args.lines, news[0])
                occurrences = 1
            else:
                after, occurrences = apply_anchors(
                    before, olds, news, expected, args.all
                )
        except Refusal as refusal:
            print(f"replace.py: {path}: {refusal}; nothing written", file=sys.stderr)
            return 1
        if not args.no_parse_check:
            complaint = parse_failure(path, after)
            if complaint is not None:
                if parse_failure(path, before) is None:
                    print(
                        f"replace.py: {path}: the rewritten text does not parse; "
                        f"nothing written\n{indent(complaint)}",
                        file=sys.stderr,
                    )
                    return 2
                print(
                    f"replace.py: {path}: warning: the file does not parse before "
                    "or after the rewrite",
                    file=sys.stderr,
                )
        plans.append((path, before, after, occurrences))

    if args.dry_run:
        for path, before, after, occurrences in plans:
            sys.stdout.write(unified_diff(path, before, after))
            line = describe(path, before, after, occurrences, len(news), args.lines)
            print(line.replace(": replaced ", ": would replace ", 1))
        return 0

    for path, before, after, occurrences in plans:
        try:
            write_atomically(path, after)
        except OSError as error:
            print(f"replace.py: {error}", file=sys.stderr)
            return 2
        print(describe(path, before, after, occurrences, len(news), args.lines))
    return 0


def indent(text):
    """Indent a multi-line diagnostic under its heading."""
    return "\n".join(f"  {line}" for line in text.splitlines())


if __name__ == "__main__":
    sys.exit(main())
