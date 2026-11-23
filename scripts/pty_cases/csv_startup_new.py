"""Rendered-screen acceptance for a missing .csv at startup (#166, ADR-0037).

A `.csv` positional argument that does not exist is a new document whose save
target is that path (same rule as `.xlsx`): the status line says `新檔：<path>`,
nothing is written until `:w`, the written file is UTF-8 without a BOM, and a
second launch with the now-existing file reopens the value.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/csv_startup_new.py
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
    """Reserve a `.csv` path, then remove it so startup sees a missing file."""
    global CSV
    CSV = support.new_file("excel-rs-pty-csv-startup-", ".csv")
    os.unlink(CSV)
    return [CSV]


def case(s, check):
    screen = s.start()
    check("a missing .csv starts a new document", s.running(), screen)
    check("the status line names the save target", f"新檔：{CSV}" in screen.status(), screen)
    check("the new document does not exist yet", not os.path.exists(CSV), screen)

    s.keys("i")
    s.type("hello")
    s.keys("Escape")
    s.keys(":", "w", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("the status line reports the save", "已存檔" in screen.status(), screen)
    with open(CSV, "rb") as fixture:
        check(
            "a new CSV is UTF-8 without a BOM and LF",
            fixture.read() == b"hello\n",
            screen,
        )

    s.keys(":", "q", "Enter")
    check(":q leaves after the save", s.wait_gone(), s.screen())

    screen = s.start()
    check("the now-existing .csv opens", f"已開啟 {CSV}" in screen.status(), screen)
    check("the written value survives the relaunch", screen.cell("A", 1) == "hello", screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
