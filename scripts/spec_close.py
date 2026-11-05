#!/usr/bin/env python3
"""Compose and post the closure comments for a finished spec.

Closing a spec means one comment per ticket plus one on the spec, each naming
the merge commit and the commits that landed. All of that is in git; only what
the ticket *did* needs writing.

    ./scripts/spec_close.py 109 110 111 108 --integration integration/108-range-edit \
        > .scratch/108-range-edit/CLOSE.md

Fill in the note under each heading, then post the lot:

    ./scripts/spec_close.py --dry-run --file .scratch/108-range-edit/CLOSE.md
    ./scripts/spec_close.py --apply   --file .scratch/108-range-edit/CLOSE.md

An issue with a live `ticket/<issue>-*` branch gets the ticket template; one
without gets the spec template.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys

COMMENT = re.compile(r"<!--.*?-->", re.DOTALL)
HEADING = re.compile(r"^## (\d+)\s*$", re.MULTILINE)


def git(*args: str) -> str:
    result = subprocess.run(
        ["git", *args], check=False, capture_output=True, text=True
    )
    return result.stdout.strip() if result.returncode == 0 else ""


def ticket_branch(issue: int) -> str | None:
    out = git("for-each-ref", "--format=%(refname:short)", f"refs/heads/ticket/{issue}-*")
    return out.splitlines()[0] if out else None


def merge_commit(integration: str, branch: str) -> str | None:
    return (
        git("log", integration, "--merges", "-1", "--format=%h", f"--grep={re.escape(branch)}")
        or None
    )


def merged_commits(merge: str) -> list[str]:
    out = git("log", "--no-merges", "--format=%h %s", "--reverse", f"{merge}^1..{merge}^2")
    return out.splitlines()


def bullet(commit: str) -> str:
    short, _, subject = commit.partition(" ")
    return f"- `{short}` {subject}"


def ticket_template(issue: int, integration: str, tip: str) -> list[str]:
    branch = ticket_branch(issue)
    merge = merge_commit(integration, branch) if branch else None
    lines = [f"## {issue}", "", "<!-- 一句話說明這個票落了什麼。 -->", ""]
    if merge:
        lines.append(f"已完成，併入 `{integration}`（merge `{merge}`）。")
    else:
        lines.append(f"已完成，併入 `{integration}`。")
        print(
            f"spec_close: no merge commit for {branch} on {integration}",
            file=sys.stderr,
        )
    commits = merged_commits(merge) if merge else []
    if commits:
        lines.append("")
        lines.extend(bullet(commit) for commit in commits)
    lines.append("")
    return lines


def spec_template(issue: int, integration: str, tip: str) -> list[str]:
    return [
        f"## {issue}",
        "",
        "<!-- 一句話說明規格整體落了什麼。 -->",
        "",
        f"規格已完成，合併於 `{integration}`（tip `{tip}`）。",
        "",
    ]


def parse_bodies(text: str) -> list[tuple[int, str]]:
    bodies: list[tuple[int, str]] = []
    matches = list(HEADING.finditer(text))
    for index, match in enumerate(matches):
        end = matches[index + 1].start() if index + 1 < len(matches) else len(text)
        body = COMMENT.sub("", text[match.end() : end]).strip()
        bodies.append((int(match.group(1)), body))
    return bodies


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Compose and post the closure comments for a finished spec."
    )
    parser.add_argument("issues", nargs="*", type=int, help="issues to close")
    parser.add_argument(
        "--spec",
        type=int,
        default=None,
        help="the spec issue, which gets the spec template instead of the ticket one",
    )
    parser.add_argument(
        "--integration",
        default=None,
        help="integration branch (default: the current branch when it is integration/*)",
    )
    parser.add_argument(
        "--file", default=None, help="read the filled-in template from this path"
    )
    parser.add_argument(
        "--dry-run", action="store_true", help="parse the template and print the bodies"
    )
    parser.add_argument(
        "--apply", action="store_true", help="close each issue with its body"
    )
    args = parser.parse_args(argv)

    if args.dry_run or args.apply:
        text = open(args.file, encoding="utf-8").read() if args.file else sys.stdin.read()
        bodies = parse_bodies(text)
        if not bodies:
            print("spec_close: no '## <issue>' sections in the template", file=sys.stderr)
            return 2
        empty = [issue for issue, body in bodies if not body]
        if empty:
            print(f"spec_close: no comment body for {empty}", file=sys.stderr)
            return 2
        for issue, body in bodies:
            print(f"===== #{issue} =====")
            print(body)
            print()
            if args.apply:
                result = subprocess.run(
                    ["gh", "issue", "close", str(issue), "--comment", body],
                    check=False,
                )
                if result.returncode != 0:
                    print(f"spec_close: closing #{issue} failed", file=sys.stderr)
                    return 1
        return 0

    if not args.issues:
        parser.error("give the issues to close, or pass --dry-run/--apply")
    if args.spec is None:
        parser.error("--spec is required to compose the template")
    if args.spec not in args.issues:
        args.issues.append(args.spec)
    integration = args.integration
    if integration is None:
        current = git("rev-parse", "--abbrev-ref", "HEAD")
        if not current.startswith("integration/"):
            print(
                "spec_close: --integration is required when HEAD is not integration/*",
                file=sys.stderr,
            )
            return 2
        integration = current
    tip = git("rev-parse", "--short", integration)
    if not tip:
        print(f"spec_close: unknown branch {integration}", file=sys.stderr)
        return 2

    lines: list[str] = []
    for issue in sorted(args.issues):
        if issue == args.spec:
            lines.extend(spec_template(issue, integration, tip))
        else:
            lines.extend(ticket_template(issue, integration, tip))
    sys.stdout.write("\n".join(lines) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
