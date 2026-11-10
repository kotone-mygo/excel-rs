"""Rendered-screen acceptance for the startup CSV encoding option (#140).

The parser and process-boundary tests pin the option, exit codes and stderr;
this pins what a real terminal draws for `excel-rs --encoding big5 <csv>`:
decoded CJK in the grid and the canonical label in the status line. The
fixture is written with Python's Big5 codec to a temp file before launch, so
no binary fixture is committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py --size 160x24 scripts/pty_cases/csv_encoding_cli.py
"""

import atexit
import os
import tempfile
import time


FIXTURE = ""


def startup_arguments():
    """Write the Big5 fixture before launch and return the binary's argv."""
    global FIXTURE
    fd, FIXTURE = tempfile.mkstemp(prefix="excel-rs-pty-big5-", suffix=".csv")
    with os.fdopen(fd, "wb") as fixture:
        fixture.write("姓名,城市\n小明,台北\n".encode("big5"))
    atexit.register(cleanup)
    return ["--encoding", "big5", FIXTURE]


def cleanup():
    global FIXTURE
    if FIXTURE and os.path.exists(FIXTURE):
        os.unlink(FIXTURE)
    FIXTURE = ""


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    # `Screen.cell` slices by character index, which drifts on double-width CJK;
    # assert the rendered row text and the A-column start instead.
    header = screen.row(1) or ""
    check("row 1 shows the decoded headers", "姓名" in header and "城市" in header, screen)
    check(
        "decoded headers keep their column order",
        0 <= header.find("姓名") < header.find("城市"),
        screen,
    )
    row = screen.row(2) or ""
    check("row 2 shows the decoded values", "小明" in row and "台北" in row, screen)
    check(
        "decoded values keep their column order",
        0 <= row.find("小明") < row.find("台北"),
        screen,
    )
    check("A1 starts with the decoded header", screen.cell("A", 1).startswith("姓名"), screen)

    status = screen.status()
    check(
        "status reports the canonical label before the read-only hint",
        "（big5；唯讀格式，存檔請用 :w <檔名>.xlsx）" in status,
        screen,
    )
    check("status names the opened path", f"已開啟 {FIXTURE}" in status, screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
