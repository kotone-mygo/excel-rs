"""Rendered-screen acceptance for the multi-format read-only boundary (ADR-0028).

The loader and Harness tests pin the model and the status string; this pins what
a real terminal draws: a committed `.xls` opened from the positional argument,
the read-only notice, a known cell, and the refusal to save back to `.xls`.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/multi_format_open.py --size 120x90 \
    --args tests/fixtures/xls/types.xls
"""

import time

FIXTURE = "tests/fixtures/xls/types.xls"


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check(
        "opening a .xls says it is read-only",
        "唯讀格式，存檔請用 :w <檔名>.xlsx" in screen.status(),
        screen,
    )
    check("the opened path is on the status line", FIXTURE in screen.status(), screen)
    check("types.xls B1 reads 42", screen.cell("B", 1) == "42", screen)

    s.type(f":w {FIXTURE}")
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    check(
        "the first :w of an opened .xls warns about the rebuild",
        "存檔只保留值與公式" in screen.status(),
        screen,
    )
    check(
        "the warning is not the save-target refusal yet",
        "只有 .xlsx 能存" not in screen.status(),
        screen,
    )

    s.type(f":w {FIXTURE}")
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    check(
        "saving back to .xls is refused",
        "只有 .xlsx 能存" in screen.status(),
        screen,
    )
    check(
        "the refusal does not claim a save",
        "已存檔" not in screen.status(),
        screen,
    )

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
