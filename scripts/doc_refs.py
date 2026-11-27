#!/usr/bin/env python3
"""Refuse a new `src/foo.rs:123` reference in the repo's documents.

`docs/agents/module-map.md` states the rule — symbols are names, not line
numbers, because an offset rots within one commit — and the documents still
carry a hundred of them from before the rule. This is the ratchet: each file
may keep what it has, and the total only shrinks as refs are converted to
`path` or `path::symbol`. ADR-0051's `src/app.rs:2073–2487` was already wrong
when it was written.

    ./scripts/doc_refs.py            # exit 1 when a file grew past its baseline
    ./scripts/doc_refs.py --list     # per-file counts, the refs included
    ./scripts/doc_refs.py --new-baseline   # print the dict to paste below

The guard runs in `./scripts/check.sh` through `scripts/doc_refs_test.py`, so
the pre-commit hook and CI both refuse a new one.
"""

import argparse
import os
import re
import sys

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REF = re.compile(r"\b(src/[\w./-]+\.rs):(\d+)\b")

# Frozen 2026-11-27. A file may lose refs freely; adding one is the failure.
BASELINES = {
    "docs/adr/0023-range-edit.md": 3,
    "docs/adr/0024-excel-grid-and-used-range.md": 2,
    "docs/adr/0025-streaming-xlsx-reader.md": 1,
    "docs/adr/0031-viewport-measurement.md": 3,
    "docs/adr/0039-merged-row-span.md": 3,
    "docs/adr/0040-document-owner.md": 7,
    "docs/adr/0042-save-plan.md": 11,
    "docs/adr/0048-cell-fill.md": 2,
    "docs/adr/0051-overlay-module.md": 3,
    "docs/adr/0052-status-seam.md": 3,
    "docs/adr/0053-write-out-seam.md": 5,
    "docs/adr/0054-commit-report.md": 4,
    "docs/adr/0055-format-reader-table.md": 5,
    "docs/adr/0056-repeat-form-table.md": 15,
    "docs/adr/0060-cell-alignment.md": 42,
}


def documents():
    """Every tracked document the rule covers, as repo-relative paths."""
    found = ["AGENTS.md", "CODING_STANDARDS.md", "GLOSSARY.md", "README.md"]
    docs = os.path.join(REPO, "docs")
    for directory, _, names in os.walk(docs):
        for name in sorted(names):
            if name.endswith(".md"):
                found.append(os.path.relpath(os.path.join(directory, name), REPO))
    return sorted(path for path in found if os.path.isfile(os.path.join(REPO, path)))


def refs_in(text):
    """The `src/*.rs:<line>` references in one document, in file order."""
    return [match.group(0) for match in REF.finditer(text)]


def count(path):
    try:
        with open(os.path.join(REPO, path), encoding="utf-8") as handle:
            return refs_in(handle.read())
    except OSError:
        return []


def audit(baselines=None):
    """(path, refs, allowed) for every file over its baseline."""
    allowed = BASELINES if baselines is None else baselines
    over = []
    for path in documents():
        refs = count(path)
        limit = allowed.get(path, 0)
        if len(refs) > limit:
            over.append((path, refs, limit))
    return over


def report(over):
    for path, refs, limit in over:
        print(
            f"doc_refs: {path} has {len(refs)} src/*.rs:<line> reference(s), "
            f"baseline {limit}",
            file=sys.stderr,
        )
        for ref in refs:
            print(f"  {ref}", file=sys.stderr)
    if over:
        print(
            "cite `path` or `path::symbol` instead: an offset rots within one "
            "commit (docs/agents/module-map.md § intro)",
            file=sys.stderr,
        )
    return 1 if over else 0


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Ratchet the src/*.rs:<line> references in the documents."
    )
    parser.add_argument("--list", action="store_true", help="show every count")
    parser.add_argument(
        "--new-baseline",
        action="store_true",
        help="print the BASELINES dict for the current tree",
    )
    args = parser.parse_args(argv)
    if args.new_baseline:
        print("BASELINES = {")
        for path in documents():
            refs = count(path)
            if refs:
                print(f'    "{path}": {len(refs)},')
        print("}")
        return 0
    if args.list:
        total = 0
        for path in documents():
            refs = count(path)
            total += len(refs)
            if refs:
                print(f"{len(refs):3d}  {path}")
        print(f"{total:3d}  TOTAL")
        return 0
    return report(audit())


if __name__ == "__main__":
    sys.exit(main())
