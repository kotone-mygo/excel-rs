#!/usr/bin/env python3
"""Tick the covered lines of a spec checklist.

A spec checklist (`.scratch/<spec>/CHECKLIST.md`, docs/agents/spec-workflow.md)
is the tickable contract: the implementer ticks a line when it covered it, and
the orchestrator reads what is left with `grep -c '^- \\[ \\]'`. Ticking by hand
is a one-line edit per item; ticking a block is a script, and every session
wrote its own. This is that script.

    ./scripts/tick.py .scratch/193-row-measurement/CHECKLIST.md --list
    ./scripts/tick.py CHECKLIST.md --section '#193' 'MeasurementSession'
    ./scripts/tick.py CHECKLIST.md 'delete' 'AppState::save'
    ./scripts/tick.py CHECKLIST.md --section '## Testing decisions'
    ./scripts/tick.py CHECKLIST.md --all

With patterns, an item is ticked only when its marker line contains **all** of
them. `--all` ticks every open item in scope and is the only way to do that: an
empty pattern list is a usage error, so a forgotten pattern cannot silently
check off a whole spec. `--section` narrows the scope to the block under the
first heading whose text contains the argument, ending at the next heading of
the same or a higher level. Patterns match the `- [ ]` line itself, not an
item's continuation lines.

It prints what it ticked and how many items stay open in scope, and exits 1
when nothing matched, so a typo cannot pass as a no-op. Everything outside the
ticked markers is left byte-for-byte alone.
"""

from __future__ import annotations

import argparse
import re
import sys

ITEM = re.compile(r"^(\s*)- \[ \] ?(.*)$")
HEADING = re.compile(r"^(#+)\s+(.*\S)\s*$")


def find_scope(lines: list[str], section: str | None) -> tuple[int, int] | None:
    """Return [start, end) line indices for the requested section."""
    if section is None:
        return 0, len(lines)
    for index, line in enumerate(lines):
        match = HEADING.match(line)
        if match and section in match.group(2):
            level = len(match.group(1))
            end = len(lines)
            for later in range(index + 1, len(lines)):
                other = HEADING.match(lines[later])
                if other and len(other.group(1)) <= level:
                    end = later
                    break
            return index + 1, end
    return None


def open_items(lines: list[str], start: int, end: int) -> list[int]:
    return [i for i in range(start, end) if ITEM.match(lines[i])]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Tick covered lines of a spec checklist.",
    )
    parser.add_argument("checklist", help="path to CHECKLIST.md")
    parser.add_argument(
        "patterns",
        nargs="*",
        metavar="PATTERN",
        help="tick only items whose marker line contains every pattern",
    )
    parser.add_argument(
        "--section",
        metavar="TEXT",
        help="scope to the block under the first heading containing TEXT",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="print the open items in scope instead of ticking them",
    )
    parser.add_argument(
        "--all",
        action="store_true",
        help="tick every open item in scope (required when no pattern is given)",
    )
    args = parser.parse_args(argv)
    if args.all and args.patterns:
        parser.error("--all takes no patterns")
    if args.all and args.list:
        parser.error("--all and --list are exclusive")
    if not (args.all or args.list or args.patterns):
        parser.error("give PATTERN..., or --all to tick every open item")

    try:
        with open(args.checklist, encoding="utf-8") as handle:
            lines = handle.readlines()
    except OSError as error:
        print(f"tick.py: {error}", file=sys.stderr)
        return 2

    found = find_scope(lines, args.section)
    if found is None:
        print(f"tick.py: no heading contains {args.section!r}", file=sys.stderr)
        return 2
    start, end = found
    scope = f"§ {args.section}" if args.section else "the file"
    candidates = open_items(lines, start, end)

    if args.list:
        for index in candidates:
            print(f"{index + 1}: {lines[index].rstrip()}")
        print(f"{len(candidates)} open in {scope}")
        return 0

    if args.all:
        chosen = list(candidates)
    else:
        chosen = [
            index
            for index in candidates
            if all(pattern in lines[index] for pattern in args.patterns)
        ]
    if not chosen:
        if args.all:
            message = f"no open item in {scope}"
        else:
            matched = " ".join(repr(pattern) for pattern in args.patterns)
            message = (
                f"nothing matched {matched} in {scope} "
                f"({len(candidates)} open item(s) there)"
            )
        print(f"tick.py: {message}", file=sys.stderr)
        return 1

    for index in chosen:
        item = ITEM.match(lines[index])
        assert item is not None
        lines[index] = f"{item.group(1)}- [x] {item.group(2)}\n"
        print(f"{index + 1}: - [x] {item.group(2).strip()}")

    with open(args.checklist, "w", encoding="utf-8") as handle:
        handle.writelines(lines)

    left = len(open_items(lines, start, end))
    how = " (--all)" if args.all else ""
    print(
        f"ticked {len(chosen)} of {len(candidates)} open{how}, "
        f"{left} left in {scope}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
