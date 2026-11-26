"""Rendered-screen acceptance for the multi-format read-only boundary (ADR-0028).

The loader and Harness tests pin the model and the status string; this pins what
a real terminal draws: a committed `.xls` opened from the positional argument,
the read-only notice, a known cell, and the refusal to save back to `.xls`.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/multi_format_open.py
"""

import time

FIXTURE = "tests/fixtures/xls/types.xls"


def startup_size():
    """The fixture is wide; the read-only notice needs the columns."""
    return (120, 90)


def startup_arguments():
    """Open the committed .xls fixture from the positional argument."""
    return [FIXTURE]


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
        "saving back to .xls is refused before the rebuild warning",
        "只有 .xlsx 與 .csv 能存" in screen.status(),
        screen,
    )
    check(
        "the refusal does not claim a save",
        "已存檔" not in screen.status(),
        screen,
    )
    check(
        "the rejected target did not consume the rebuild warning",
        "存檔保留值、公式、合併、填色、字色與對齊" not in screen.status(),
        screen,
    )

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
