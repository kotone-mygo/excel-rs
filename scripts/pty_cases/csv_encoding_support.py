"""Shared fixture and screen assertions for the CSV encoding PTY cases (#137).

`csv_encoding_cli.py` and `csv_encoding_cli_eq.py` pin the two startup
spellings of the same option; `csv_encoding.py` pins auto detection and the
in-app override. They share one fixture writer and the decoded-grid checks so
the cases differ only in how they launch or override.

The fixture is written with Python's Big5 codec to a temp file before launch,
so no binary fixture is committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py --size 160x24 scripts/pty_cases/csv_encoding_cli.py
"""

import atexit
import os
import tempfile
import time


# The temp fixture created by `write_big5_fixture`; case modules read this
# after `startup_arguments()` has run.
FIXTURE = ""

# Two decoded CJK columns: enough to prove the grid order, short enough that
# the default column width shows every field.
SIMPLE_TEXT = "姓名,城市\n小明,台北\n"

# The auto-detection fixture (#141): several CJK columns where the address is
# clipped by the default column width after six characters.
AUTO_TEXT = (
    "姓名,電話,地址,金額,日期,備註\n"
    "陳怡君,02-2345-6789,台北市中山區南京東路三段100號,12500,2024-01-02,已付款\n"
    "林志明,04-2233-4455,台中市西屯區台灣大道二段99號,8800,2024-01-03,待確認\n"
)


def write_big5_fixture(prefix, text):
    """Write `text` with Python's Big5 codec to a temp `.csv`; return its path."""
    global FIXTURE
    fd, FIXTURE = tempfile.mkstemp(prefix=prefix, suffix=".csv")
    with os.fdopen(fd, "wb") as fixture:
        fixture.write(text.encode("big5"))
    atexit.register(cleanup)
    return FIXTURE


def cleanup():
    """Remove the temp fixture created for this case."""
    global FIXTURE
    if FIXTURE and os.path.exists(FIXTURE):
        os.unlink(FIXTURE)
    FIXTURE = ""


def check_decoded_rows(screen, check, when, headers, values):
    """Assert the rendered header/value rows show the decoded CJK in order."""
    # `Screen.cell` slices by character index, which drifts on double-width CJK;
    # assert the rendered row text and its order instead.
    header = screen.row(1) or ""
    check(
        f"{when}: row 1 shows the decoded headers",
        all(heading in header for heading in headers),
        screen,
    )
    check(
        f"{when}: decoded headers keep their column order",
        0 <= header.find(headers[0]) < header.find(headers[1]),
        screen,
    )
    row = screen.row(2) or ""
    check(
        f"{when}: row 2 shows the decoded values",
        all(value in row for value in values),
        screen,
    )
    check(
        f"{when}: decoded values keep their column order",
        0 <= row.find(values[0]) < row.find(values[1]),
        screen,
    )


def check_status(screen, check, path, notice, when="open"):
    """Assert the opened path and the encoding notice (#166: no read-only hint)."""
    status = screen.status()
    check(
        f"{when}: status reports the canonical label",
        f"（{notice}）" in status,
        screen,
    )
    check(
        f"{when}: a CSV is not called read-only",
        "唯讀格式" not in status,
        screen,
    )
    check(f"{when}: status names the opened path", f"已開啟 {path}" in status, screen)


def check_not_detected(screen, check, when="override"):
    """Assert the status line does not claim the encoding was detected."""
    check(
        f"{when}: is not reported as detection",
        "自動偵測" not in screen.status(),
        screen,
    )


def quit(session, check):
    """Leave the TUI with `:q!` and assert the process is gone."""
    session.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not session.running())
