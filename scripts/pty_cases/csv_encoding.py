"""Rendered-screen acceptance for CSV encoding detection and override (#143).

`csv_encoding_cli.py` pins the startup `--encoding` option; this case pins the
other two user-visible paths from ADR-0032: opening a Big5 CSV with no flag
(UTF-8 fails, detection reports `自動偵測 big5`) and then overriding it in the
app with `:e ++enc=cp950` (canonical `big5` in the status line, no detection
notice). The grid must show decoded CJK in both cases. The fixture is written
with Python's Big5 codec to a temp file before launch, so no binary fixture is
committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py --size 160x24 scripts/pty_cases/csv_encoding.py
"""

import atexit
import os
import tempfile
import time


FIXTURE = ""
CONTENT = (
    "姓名,電話,地址,金額,日期,備註\n"
    "陳怡君,02-2345-6789,台北市中山區南京東路三段100號,12500,2024-01-02,已付款\n"
    "林志明,04-2233-4455,台中市西屯區台灣大道二段99號,8800,2024-01-03,待確認\n"
)


def startup_arguments():
    """Write the Big5 fixture before launch and return the binary's argv."""
    global FIXTURE
    fd, FIXTURE = tempfile.mkstemp(prefix="excel-rs-pty-auto-big5-", suffix=".csv")
    with os.fdopen(fd, "wb") as fixture:
        fixture.write(CONTENT.encode("big5"))
    atexit.register(cleanup)
    return [FIXTURE]


def cleanup():
    global FIXTURE
    if FIXTURE and os.path.exists(FIXTURE):
        os.unlink(FIXTURE)
    FIXTURE = ""


def decoded_grid(screen, check, when):
    """Assert the decoded CJK is on screen, with the auto-detect explanation."""
    # `Screen.cell` slices by character index, which drifts on double-width CJK;
    # assert the rendered row text and its order instead.
    header = screen.row(1) or ""
    check(
        f"{when}: row 1 shows the decoded headers",
        "姓名" in header and "電話" in header,
        screen,
    )
    check(
        f"{when}: decoded headers keep their column order",
        0 <= header.find("姓名") < header.find("電話"),
        screen,
    )
    # The default column width clips the long address after six CJK characters;
    # that visible prefix is enough to prove the field decoded as one field.
    row = screen.row(2) or ""
    check(
        f"{when}: row 2 shows the decoded values",
        "陳怡君" in row and "台北市中山區" in row,
        screen,
    )
    check(
        f"{when}: decoded values keep their column order",
        0 <= row.find("陳怡君") < row.find("台北市中山區"),
        screen,
    )


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    decoded_grid(screen, check, "auto detect")

    status = screen.status()
    check(
        "status discloses the detected encoding",
        "（自動偵測 big5；唯讀格式，存檔請用 :w <檔名>.xlsx）" in status,
        screen,
    )
    check("status names the opened path", f"已開啟 {FIXTURE}" in status, screen)

    # Override the detection in the app: canonical `big5`, no detection notice.
    s.type(f":e ++enc=cp950 {FIXTURE}")
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    decoded_grid(screen, check, "explicit override")
    status = screen.status()
    check(
        "override reports the canonical label before the read-only hint",
        "（big5；唯讀格式，存檔請用 :w <檔名>.xlsx）" in status,
        screen,
    )
    check("override is not reported as detection", "自動偵測" not in status, screen)
    check("override does not echo the alias", "cp950" not in status, screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
