#!/usr/bin/env python3
"""Drive the real TUI in a terminal and assert what it renders.

Behaviour tests assert `TestBackend` buffers; this drives the debug binary
inside tmux and captures the rendered pane, so layout, wrap, spill, overlays
and the status line are checked against what a terminal actually shows.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/smoke.py
    ./scripts/pty_accept.py --all scripts/pty_cases

This script drives whatever binary is at `target/debug/excel-rs`; it does not
build. A run refuses to start when that binary is older than the newest
`src/**/*.rs` (the screen would not be the one you just wrote) or missing, so a
rendered-screen verdict always names a fresh binary. `--allow-stale` lifts that
for an unpacked release binary, whose file need not be newer than the checkout.

A case is a module with `def case(session, check)`: `session` sends keys and
captures the screen, `check(name, cond)` records a PASS/FAIL and dumps the
screen on FAIL. `session.click(column, row)` sends a real SGR left click at
0-based screen coordinates, so hit-testing is checked against the terminal's own
geometry. Start a spec's own case from `scripts/pty_cases/smoke.py`.
`session.styled_screen()` returns the same capture with the escapes, so a case
can assert what a terminal paints (`style_at(x, y)`, `cell_style("B", 5)`,
`header_style("C")`) instead of parsing SGR by hand.
A case may also declare its launch environment; `--size`/`--args` override:

- `def startup_arguments() -> list[str]`: the binary's argv (so a case can
  write a fixture to a temp file before launch).
- `def startup_size() -> tuple[int, int]`: the terminal size, when a layout
  only holds at one width.
- `def startup_sizes() -> list[tuple[int, int]]`: several sizes; the case runs
  once per size.

A case without a size declaration runs at 100x24. `--all DIR` runs every case
module in DIR (`*_support.py` excluded), each at its declared size and argv, so
a full run is one command.

tmux is required. `HOME`/`XDG_CONFIG_HOME`/`XDG_DATA_HOME` point at a temp dir,
so a case never reads or writes the real config and log.
"""

from __future__ import annotations

import argparse
import dataclasses
import importlib.util
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import traceback
import unicodedata

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_BIN = os.path.join(ROOT, "target", "debug", "excel-rs")
DEFAULT_SIZE = (100, 24)
KEY_STEP = 0.18
TYPE_STEP = 0.08
COLUMN_LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"

ANSI_CSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")


@dataclasses.dataclass
class Style:
    """What a terminal paints in one cell: the SGR state, not the colour name."""

    fg: str | None = None  # the escape's parameters, e.g. "38;5;15" or "38;2;192;0;0"
    bg: str | None = None
    bold: bool = False
    reverse: bool = False
    underline: bool = False


def char_width(char: str) -> int:
    """Display cells one character occupies (the rule `src/text.rs` uses)."""
    if unicodedata.combining(char):
        return 0
    return 2 if unicodedata.east_asian_width(char) in ("W", "F") else 1


def strip_sgr(raw: str) -> str:
    """The text a terminal paints, with every escape sequence removed."""
    return ANSI_CSI.sub("", raw)


def sgr_colour(values: list[str], index: int) -> tuple[str, int]:
    """(the colour parameters, how many values after `index` they consume)."""
    following = values[index + 1] if index + 1 < len(values) else ""
    if following == "5" and index + 2 < len(values):
        return ";".join(values[index : index + 3]), 2
    if following == "2" and index + 4 < len(values):
        return ";".join(values[index : index + 5]), 4
    return values[index], 0


def apply_sgr(style: Style, params: str) -> Style:
    """The state after one `ESC [ params m`, applied to `style`."""
    values = params.split(";") if params else ["0"]
    state = dataclasses.replace(style)
    index = 0
    while index < len(values):
        value = values[index] or "0"
        if value == "0":
            state = Style()
        elif value == "1":
            state.bold = True
        elif value == "22":
            state.bold = False
        elif value == "4":
            state.underline = True
        elif value == "24":
            state.underline = False
        elif value == "7":
            state.reverse = True
        elif value == "27":
            state.reverse = False
        elif value == "39":
            state.fg = None
        elif value == "49":
            state.bg = None
        elif value in ("38", "48"):
            colour, consumed = sgr_colour(values, index)
            if value == "38":
                state.fg = colour
            else:
                state.bg = colour
            index += consumed
        index += 1
    return state


def line_styles(raw: str) -> list[tuple[int, int, Style]]:
    """(display column, width, Style) for every cell of one captured line."""
    style = Style()
    column = 0
    found = []
    index = 0
    while index < len(raw):
        match = ANSI_CSI.match(raw, index)
        if match is not None:
            sequence = match.group(0)
            if sequence.endswith("m"):
                style = apply_sgr(style, sequence[2:-1])
            index = match.end()
            continue
        char = raw[index]
        width = char_width(char)
        if width > 0:
            found.append((column, width, dataclasses.replace(style)))
            column += width
        index += 1
    return found


def binary_banner(path: str) -> str:
    """The binary a verdict belongs to, so a stale run is visible in the log."""
    if not os.path.isfile(path):
        return f"binary: {os.path.abspath(path)} (missing)"
    stamp = time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(os.path.getmtime(path)))
    return f"binary: {os.path.abspath(path)} ({stamp})"


def binary_problem(path: str) -> str | None:
    """Why this binary does not match the tree, or None when it does."""
    if not os.path.isfile(path):
        return f"{os.path.abspath(path)} does not exist"
    newest = None
    for directory, _, names in os.walk(os.path.join(ROOT, "src")):
        for name in names:
            if name.endswith(".rs"):
                mtime = os.path.getmtime(os.path.join(directory, name))
                newest = mtime if newest is None else max(newest, mtime)
    if newest is not None and newest > os.path.getmtime(path):
        return (
            f"{os.path.abspath(path)} is older than the newest src/**/*.rs; "
            "the screen it draws is not this tree"
        )
    return None


class Screen:
    """One `capture-pane` result, plus the parsing cases need.

    `lines` is what a terminal paints; `ansi` is the same capture with its SGR
    sequences, when the caller asked for `Session.styled_screen()`. Style
    lookups need the second, so they raise on a plain capture rather than
    returning a default that would quietly pass.
    """

    def __init__(self, lines: list[str], ansi: list[str] | None = None) -> None:
        self.lines = lines
        self.ansi = ansi
        self._columns: dict[str, int] | None = None

    def __str__(self) -> str:
        return "\n".join(self.lines)

    def columns(self) -> dict[str, int]:
        """Column letter -> x offset, read off the grid header row."""
        if self._columns is None:
            for line in self.lines:
                found = {
                    letter: line.index(f" {letter} ")
                    for letter in COLUMN_LETTERS
                    if f" {letter} " in line
                }
                # Any two letters identify the header row; requiring "A" broke
                # a scrolled view, where A is the first column to leave.
                if len(found) > 1:
                    self._columns = found
                    break
        if self._columns is None:
            raise LookupError("grid column header row not found on screen")
        return self._columns

    def line_of(self, number: int) -> int | None:
        """Physical line index of the data row carrying this 1-based number."""
        prefix = f"│{number}"
        for index, line in enumerate(self.lines):
            if not line.startswith(prefix):
                continue
            rest = line[len(prefix) : len(prefix) + 1]
            if not rest.isdigit():
                return index
        return None

    def row(self, number: int) -> str | None:
        """Text of the data row carrying this 1-based row number, or None."""
        index = self.line_of(number)
        return self.lines[index] if index is not None else None

    def styles(self, index: int) -> list[tuple[int, int, Style]]:
        """(column, width, Style) for every cell of one screen line."""
        if self.ansi is None:
            raise LookupError(
                "this capture has no escapes: use Session.styled_screen()"
            )
        return line_styles(self.ansi[index])

    def style_at(self, x: int, y: int) -> Style:
        """What the terminal paints at 0-based display cell `(x, y)`."""
        cells = self.styles(y)
        for column, width, style in cells:
            if column <= x < column + width:
                return style
        return cells[-1][2] if cells else Style()

    def header_style(self, column: str) -> Style:
        """The style a column's header letter is painted with (the grid's row 1)."""
        marker = f" {column} "
        line = self.lines[1] if len(self.lines) > 1 else ""
        if marker in line:
            return self.style_at(line.index(marker) + 1, 1)
        # A marker can disappear when the header wraps a letter, but `columns()`
        # still knows where it is if the letter is on screen at all.
        columns = self.columns()
        if column in columns:
            return self.style_at(columns[column] + 1, 1)
        raise LookupError(f"column {column} is not on the header row")

    def cell_style(self, column: str, number: int) -> Style:
        """The style of a grid cell's first painted cell, e.g. `cell_style("B", 5)`."""
        index = self.line_of(number)
        if index is None:
            raise LookupError(f"row {number} is not on screen")
        columns = self.columns()
        start = columns[column]
        later = sorted(x for x in columns.values() if x > start)
        end = later[0] if later else start + 12
        plain = self.lines[index]
        fallback = None
        for x, _, style in self.styles(index):
            if x < start or x >= end:
                continue
            if fallback is None:
                fallback = style
            if x < len(plain) and plain[x] != " ":
                return style
        return fallback if fallback is not None else Style()

    def cell(self, column: str, number: int) -> str:
        """Text drawn inside one data cell: from this column to the next."""
        line = self.row(number)
        if line is None:
            return ""
        columns = self.columns()
        start = columns[column]
        later = sorted(x for x in columns.values() if x > start)
        return line[start : later[0] if later else start + 12].strip()

    def status(self) -> str:
        """The status line, whichever mode it reports."""
        for line in reversed(self.lines):
            if line.startswith(("[N]", "[V]", "[I]")):
                return line
        return ""


class Session:
    """A detached tmux session running the binary."""

    def __init__(
        self,
        binary: str = DEFAULT_BIN,
        size: tuple[int, int] = DEFAULT_SIZE,
        arguments: list[str] | None = None,
        ready: str = "excel-rs",
        keep: bool = False,
    ) -> None:
        self.binary = binary
        self.size = size
        self.arguments = list(arguments or [])
        self.ready = ready
        self.keep = keep
        self.name = f"excel-rs-pty-{os.getpid()}"
        self.home = tempfile.mkdtemp(prefix="excel-rs-pty-")

    def start(self) -> "Screen":
        if not os.path.exists(self.binary):
            raise SystemExit(
                f"missing binary: {self.binary}\nrun ./scripts/cargo.sh build"
            )
        if not shutil.which("tmux"):
            raise SystemExit("tmux is required")
        command = " ".join(
            [
                "env",
                # Colour acceptance must not inherit the runner's NO_COLOR.
                "-u",
                "NO_COLOR",
                f"HOME={shlex.quote(self.home)}",
                f"XDG_CONFIG_HOME={shlex.quote(self.home)}",
                f"XDG_DATA_HOME={shlex.quote(self.home)}",
                "TERM=xterm-256color",
                shlex.quote(self.binary),
                *map(shlex.quote, self.arguments),
            ]
        )
        self._tmux("kill-session", "-t", self.name)
        self._tmux(
            "new-session",
            "-d",
            "-s",
            self.name,
            "-x",
            str(self.size[0]),
            "-y",
            str(self.size[1]),
            command,
        )
        return self.wait_ready()

    def close(self) -> None:
        self._tmux("kill-session", "-t", self.name)
        shutil.rmtree(self.home, ignore_errors=True)

    def running(self) -> bool:
        """True while the session, and so the binary, is alive."""
        return self._tmux("has-session", "-t", self.name).returncode == 0

    def kill(self) -> None:
        """SIGKILL the pane's process, simulating a crash (no cleanup runs)."""
        pane = self._tmux("list-panes", "-t", self.name, "-F", "#{pane_pid}")
        pids = pane.stdout.split()
        if pane.returncode != 0 or not pids:
            raise RuntimeError(f"cannot find the pane pid for {self.name}")
        os.kill(int(pids[0]), signal.SIGKILL)

    def wait_gone(self, timeout: float = 5.0) -> bool:
        """Wait until the session (and so the binary) is gone; return whether it is."""
        deadline = time.time() + timeout
        while time.time() < deadline:
            if not self.running():
                return True
            time.sleep(0.1)
        return not self.running()

    def wait_ready(self, timeout: float = 6.0) -> "Screen":
        """Wait for the `ready` marker, then return the screen either way."""
        deadline = time.time() + timeout
        screen = self.screen()
        while (
            self.ready
            and self.ready not in str(screen)
            and time.time() < deadline
        ):
            time.sleep(0.1)
            screen = self.screen()
        return screen

    def keys(self, *keys: str) -> None:
        """Send tmux key names in order, e.g. `keys("v", "j", "C-c")`."""
        for key in keys:
            self._tmux("send-keys", "-t", self.name, key)
            time.sleep(KEY_STEP)

    def type(self, text: str) -> None:
        """Send text as literal characters, one at a time."""
        for char in text:
            self._tmux("send-keys", "-t", self.name, "-l", char)
            time.sleep(TYPE_STEP)

    def click(self, column: int, row: int) -> None:
        """Left-click at 0-based screen `(column, row)`, like `MouseEvent`.

        `send-keys -l` writes the SGR bytes straight into the pane, so tmux's
        client-to-pane translation never runs: the payload is 1-based and each
        event must arrive as one complete sequence (a lone ESC turns into an
        Escape keypress). ADR-0057.
        """
        for final in ("M", "m"):
            self._tmux(
                "send-keys",
                "-t",
                self.name,
                "-l",
                f"\x1b[<0;{column + 1};{row + 1}{final}",
            )
            time.sleep(KEY_STEP)

    def screen(self) -> Screen:
        return Screen(self._tmux("capture-pane", "-p", "-t", self.name).stdout.splitlines())

    def styled_screen(self) -> Screen:
        """A capture that also carries the escapes, for `style_at`/`cell_style`."""
        raw = self.screen_ansi().splitlines()
        return Screen([strip_sgr(line) for line in raw], raw)

    def screen_ansi(self) -> str:
        """Raw pane capture including SGR escapes (colour acceptance)."""
        return self._tmux("capture-pane", "-p", "-e", "-t", self.name).stdout

    def raw_row(self, number: int) -> str:
        """The ANSI line for the data row carrying this 1-based row number.

        The row-number cell is styled since ADR-0061, so the raw line no longer
        starts with `│<number>`. Match on the plain text and take the raw line
        at the same index.
        """
        plain = self.screen().lines
        raw = self.screen_ansi().splitlines()
        for index, line in enumerate(plain):
            if line.startswith(f"│{number}"):
                return raw[index] if index < len(raw) else ""
        return ""

    def _tmux(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["tmux", *args], check=False, capture_output=True, text=True
        )


def load_case(path: str):
    spec = importlib.util.spec_from_file_location("pty_case", path)
    if spec is None or spec.loader is None:
        raise SystemExit(f"cannot load case: {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    case = getattr(module, "case", None)
    if not callable(case):
        raise SystemExit(f"{path} must define `def case(session, check)`")
    return module


def parse_size(text: str) -> tuple[int, int]:
    try:
        width, height = (int(part) for part in text.lower().split("x", 1))
    except ValueError:
        raise argparse.ArgumentTypeError("expected WxH, e.g. 100x24") from None
    return (width, height)


def parse_args(argv: list[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Drive the real TUI in a terminal and assert what it renders."
    )
    parser.add_argument(
        "case", nargs="*", help="case module(s) defining case(session, check)"
    )
    parser.add_argument(
        "--all",
        metavar="DIR",
        help="run every case module in DIR (each at its declared size and argv)",
    )
    parser.add_argument(
        "--bin", default=DEFAULT_BIN, help="binary to drive (default: target/debug/excel-rs)"
    )
    parser.add_argument(
        "--allow-stale",
        action="store_true",
        help="run even when --bin is older than src/**/*.rs (an unpacked release binary)",
    )
    parser.add_argument(
        "--size",
        type=parse_size,
        default=None,
        help=(
            "terminal size WxH; overrides the case's startup_size(s) "
            "(default: the case's, else 100x24)"
        ),
    )
    parser.add_argument(
        "--args",
        default="",
        help="arguments passed to the binary; overrides the case's startup_arguments",
    )
    parser.add_argument(
        "--ready",
        default="excel-rs",
        help="wait for this marker before the case runs (default: excel-rs; empty skips)",
    )
    parser.add_argument(
        "--keep",
        action="store_true",
        help="leave the tmux session running and print how to attach (single run only)",
    )
    return parser.parse_args(argv)


def collect_cases(args: argparse.Namespace) -> list[str]:
    """The case modules to run: the positional ones, or every module in --all."""
    if args.all:
        if args.case:
            raise SystemExit("give either case modules or --all DIR, not both")
        directory = args.all
        if not os.path.isdir(directory):
            raise SystemExit(f"not a directory: {directory}")
        paths = sorted(
            os.path.join(directory, name)
            for name in os.listdir(directory)
            if name.endswith(".py")
            and not name.endswith("_support.py")
            and not name.startswith("_")
        )
        if not paths:
            raise SystemExit(f"no case modules in {directory}")
        return paths
    if not args.case:
        raise SystemExit("give a case module, or --all DIR")
    return list(args.case)


def case_sizes(module, explicit: tuple[int, int] | None) -> list[tuple[int, int]]:
    """The terminal sizes to run a case at: `--size`, else the case's declaration."""
    if explicit is not None:
        return [explicit]
    plural = getattr(module, "startup_sizes", None)
    declared = list(plural()) if callable(plural) else None
    if declared is None:
        single = getattr(module, "startup_size", None)
        declared = [single()] if callable(single) else [DEFAULT_SIZE]
    sizes = []
    for pair in declared:
        try:
            width, height = (int(part) for part in pair)
        except (TypeError, ValueError):
            raise SystemExit(
                f"bad startup size {pair!r}; expected (width, height)"
            ) from None
        if width <= 0 or height <= 0:
            raise SystemExit(f"bad startup size {pair!r}; expected positive")
        sizes.append((width, height))
    return sizes


def case_arguments(module, explicit: str) -> list[str]:
    """The binary's argv: `--args`, else the case's startup_arguments."""
    arguments = shlex.split(explicit)
    if not arguments:
        startup = getattr(module, "startup_arguments", None)
        if callable(startup):
            arguments = [str(argument) for argument in startup()]
    return arguments


def run_once(
    module, size: tuple[int, int], arguments: list[str], options: argparse.Namespace
) -> tuple[list[str], list[str]]:
    """Run one case at one size; return (passed, failed) check names."""
    session = Session(
        binary=options.bin,
        size=size,
        arguments=arguments,
        ready=options.ready,
        keep=options.keep,
    )
    passed: list[str] = []
    failed: list[str] = []

    def check(name: str, cond: bool, screen: Screen | None = None) -> None:
        if cond:
            passed.append(name)
            print(f"PASS  {name}")
            return
        failed.append(name)
        print(f"FAIL  {name}")
        for line in (screen if screen is not None else session.screen()).lines:
            print(f"      |{line.rstrip()}")

    session.start()
    try:
        module.case(session, check)
    except Exception as error:  # a broken case must not abort a batch run
        failed.append(f"case raised {type(error).__name__}: {error}")
        traceback.print_exc()
    finally:
        if options.keep:
            print(f"\ntmux session left running: tmux attach -t {session.name}")
            print(f"isolated HOME: {session.home}")
        else:
            session.close()
    return passed, failed


def main(argv: list[str] | None = None) -> int:
    # Keep batch output in order under a pipe (CI); stderr is unbuffered.
    sys.stdout.reconfigure(line_buffering=True)
    args = parse_args(argv)
    problem = binary_problem(args.bin)
    if problem is not None and not args.allow_stale:
        raise SystemExit(
            f"pty_accept: {problem}\n"
            "run ./scripts/check_pty.sh (it builds first) or pass --allow-stale"
        )
    print(binary_banner(args.bin))
    runs: list[tuple[str, tuple[int, int], object]] = []
    for path in collect_cases(args):
        module = load_case(path)
        for size in case_sizes(module, args.size):
            runs.append((path, size, module))
    if args.keep and len(runs) != 1:
        raise SystemExit(f"--keep needs exactly one run; this is {len(runs)}")
    if not runs:
        raise SystemExit("nothing to run")

    started = time.monotonic()
    total_passed = 0
    failures: list[tuple[str, tuple[int, int], list[str]]] = []
    arguments: dict[str, list[str]] = {}
    for path, size, module in runs:
        if len(runs) > 1:
            print(f"\n== {path} ({size[0]}x{size[1]})")
        # Resolve argv right before the run: `startup_arguments` may write a
        # fixture that its module hands to `case()` through a global (see
        # csv_encoding_support.FIXTURE), so resolving every case up front would
        # leave the earlier cases pointing at the last fixture.
        if path not in arguments:
            arguments[path] = case_arguments(module, args.args)
        passed, failed = run_once(module, size, arguments[path], args)
        total_passed += len(passed)
        print()
        if failed:
            failures.append((path, size, failed))
            print(f"FAILED: {len(failed)} of {len(passed) + len(failed)} check(s)")
            for name in failed:
                print(f"  - {name}")
        else:
            print(f"OK: {len(passed)} check(s) passed")

    if len(runs) == 1 and not failures:
        return 0
    elapsed = time.monotonic() - started
    failed_checks = sum(len(failed) for _, _, failed in failures)
    print(
        f"\n== {len(runs)} run(s) in {elapsed:.0f}s: "
        f"{total_passed} check(s) passed, {failed_checks} failed"
    )
    if failures:
        for path, size, _ in failures:
            print(f"  - {path} ({size[0]}x{size[1]})")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
