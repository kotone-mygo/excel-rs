"""Rendered-screen acceptance for CSV write-back (#166, ADR-0037).

Opens a UTF-8 CSV with CRLF, edits a cell, `:w` overwrites the source file,
and the saved bytes are read back from disk: the grid shows the new value, the
file still has CRLF and no BOM, and `:e` reopens the written file with the same
values. A CSV target is not read-only any more, so no save hint is drawn.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/csv_write_back.py
"""

import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

CSV = ""


def startup_size():
    """The documented acceptance width for this case."""
    return (120, 24)


def startup_arguments():
    """Write a UTF-8 + CRLF fixture before launch and return the binary's argv."""
    global CSV
    CSV = support.new_csv(
        "excel-rs-pty-csv-write-", "name,value\r\nalice,42\r\n".encode("utf-8")
    )
    return [CSV]


def _bytes():
    with open(CSV, "rb") as fixture:
        return fixture.read()


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check(
        "opening a CSV does not call it read-only",
        "唯讀格式" not in screen.status(),
        screen,
    )
    check("the CSV opens", f"已開啟 {CSV}" in screen.status(), screen)
    check("alice is in the grid", screen.cell("A", 2) == "alice", screen)
    check("42 is in the grid", screen.cell("B", 2) == "42", screen)

    # Append to A2, commit with Esc, then write back with `:w`.
    s.keys("j", "a")
    s.type("!")
    s.keys("Escape")
    screen = s.screen()
    check("the edited value is drawn", screen.cell("A", 2) == "alice!", screen)

    s.keys(":", "w", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("the status line reports the save", "已存檔" in screen.status(), screen)
    check(
        "the saved bytes keep CRLF and gain no BOM",
        _bytes() == b"name,value\r\nalice!,42\r\n",
        screen,
    )

    # Reopen the file from disk and check the value came back.
    s.type(f":e {CSV}")
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("the written CSV reopens", f"已開啟 {CSV}" in screen.status(), screen)
    check("the reopened value survives", screen.cell("A", 2) == "alice!", screen)
    check("the reopened number survives", screen.cell("B", 2) == "42", screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
