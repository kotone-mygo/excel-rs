"""Rendered-screen acceptance for CSV encoding detection and override (#143).

`csv_encoding_cli.py` pins the startup `--encoding` option; this case pins the
other two user-visible paths from ADR-0032: opening a Big5 CSV with no flag
(UTF-8 fails, detection reports `自動偵測 big5`) and then overriding it in the
app with `:e ++enc=cp950` (canonical `big5` in the status line, no detection
notice). The grid must show decoded CJK in both cases. The fixture and the
decoded-row assertions live in `csv_encoding_support.py`.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/csv_encoding.py
"""

import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import csv_encoding_support as support


def startup_size():
    """The documented acceptance width for this case."""
    return (160, 24)


def startup_arguments():
    """Write the Big5 fixture before launch and return the binary's argv."""
    path = support.write_big5_fixture("excel-rs-pty-auto-big5-", support.AUTO_TEXT)
    return [path]


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    support.check_decoded_rows(
        screen,
        check,
        "auto detect",
        headers=("姓名", "電話"),
        values=("陳怡君", "台北市中山區"),
    )
    support.check_status(screen, check, support.FIXTURE, "自動偵測 big5")

    # Override the detection in the app: canonical `big5`, no detection notice.
    s.type(f":e ++enc=cp950 {support.FIXTURE}")
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    support.check_decoded_rows(
        screen,
        check,
        "explicit override",
        headers=("姓名", "電話"),
        values=("陳怡君", "台北市中山區"),
    )
    support.check_status(screen, check, support.FIXTURE, "big5", when="override")
    support.check_not_detected(screen, check)
    check("override does not echo the alias", "cp950" not in screen.status(), screen)
    support.quit(s, check)
