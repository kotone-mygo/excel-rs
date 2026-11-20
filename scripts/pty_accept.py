#!/usr/bin/env python3
"""Drive the real TUI in a terminal and assert what it renders.

Behaviour tests assert `TestBackend` buffers; this drives the debug binary
inside tmux and captures the rendered pane, so layout, wrap, spill, overlays
and the status line are checked against what a terminal actually shows.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/smoke.py

A case is a module with `def case(session, check)`: `session` sends keys and
captures the screen, `check(name, cond)` records a PASS/FAIL and dumps the
screen on FAIL. Start a spec's own case from `scripts/pty_cases/smoke.py`.
A case may also define `def startup_arguments() -> list[str]`; when `--args`
is not given, its return value is the binary's argv (so a case can write a
fixture to a temp file before launch).

tmux is required. `HOME`/`XDG_CONFIG_HOME`/`XDG_DATA_HOME` point at a temp dir,
so a case never reads or writes the real config and log.
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_BIN = os.path.join(ROOT, "target", "debug", "excel-rs")
DEFAULT_SIZE = (100, 24)
KEY_STEP = 0.18
TYPE_STEP = 0.08
COLUMN_LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"


class Screen:
    """One `capture-pane` result, plus the parsing cases need."""

    def __init__(self, lines: list[str]) -> None:
        self.lines = lines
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
                if "A" in found and len(found) > 1:
                    self._columns = found
                    break
        if self._columns is None:
            raise LookupError("grid column header row not found on screen")
        return self._columns

    def row(self, number: int) -> str | None:
        """Text of the data row carrying this 1-based row number, or None."""
        prefix = f"│{number}"
        for line in self.lines:
            if not line.startswith(prefix):
                continue
            rest = line[len(prefix) : len(prefix) + 1]
            if not rest.isdigit():
                return line
        return None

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

    def screen(self) -> Screen:
        return Screen(self._tmux("capture-pane", "-p", "-t", self.name).stdout.splitlines())

    def screen_ansi(self) -> str:
        """Raw pane capture including SGR escapes (colour acceptance)."""
        return self._tmux("capture-pane", "-p", "-e", "-t", self.name).stdout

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
    parser.add_argument("case", help="case module defining case(session, check)")
    parser.add_argument(
        "--bin", default=DEFAULT_BIN, help="binary to drive (default: target/debug/excel-rs)"
    )
    parser.add_argument(
        "--size", type=parse_size, default=DEFAULT_SIZE, help="terminal size WxH (default: 100x24)"
    )
    parser.add_argument(
        "--args",
        default="",
        help="arguments passed to the binary (default: the case's startup_arguments)",
    )
    parser.add_argument(
        "--ready",
        default="excel-rs",
        help="wait for this marker before the case runs (default: excel-rs; empty skips)",
    )
    parser.add_argument(
        "--keep",
        action="store_true",
        help="leave the tmux session running and print how to attach",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    module = load_case(args.case)
    case = module.case
    arguments = shlex.split(args.args)
    if not arguments:
        startup = getattr(module, "startup_arguments", None)
        if callable(startup):
            arguments = [str(argument) for argument in startup()]
    session = Session(
        binary=args.bin,
        size=args.size,
        arguments=arguments,
        ready=args.ready,
        keep=args.keep,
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
        case(session, check)
    finally:
        if args.keep:
            print(f"\ntmux session left running: tmux attach -t {session.name}")
            print(f"isolated HOME: {session.home}")
        else:
            session.close()

    print()
    if failed:
        print(f"FAILED: {len(failed)} of {len(passed) + len(failed)} check(s)")
        for name in failed:
            print(f"  - {name}")
        return 1
    print(f"OK: {len(passed)} check(s) passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
