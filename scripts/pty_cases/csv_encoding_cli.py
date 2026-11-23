"""Rendered-screen acceptance for the startup CSV encoding option (#140).

The parser and process-boundary tests pin the option, exit codes and stderr;
this pins what a real terminal draws for `excel-rs --encoding big5 <csv>`:
decoded CJK in the grid and the canonical label in the status line. The
fixture and the decoded-row assertions are shared with the `--encoding=big5`
case in `csv_encoding_cli_eq.py`.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/csv_encoding_cli.py
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import csv_encoding_support as support


def startup_size():
    """The documented acceptance width for this case."""
    return (160, 24)


def startup_arguments():
    """Write the Big5 fixture before launch and return the binary's argv."""
    path = support.write_big5_fixture("excel-rs-pty-big5-", support.SIMPLE_TEXT)
    return ["--encoding", "big5", path]


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    support.check_decoded_rows(
        screen,
        check,
        "startup",
        headers=("姓名", "城市"),
        values=("小明", "台北"),
    )
    check(
        "A1 starts with the decoded header",
        screen.cell("A", 1).startswith("姓名"),
        screen,
    )
    support.check_status(screen, check, support.FIXTURE, "big5")
    support.quit(s, check)
