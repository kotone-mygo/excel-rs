"""Rendered-screen acceptance for cell fill (#200 / ADR-0048).

The behaviour tests pin the semantics in a `TestBackend`; this drives the real
TUI and checks what a terminal actually paints: the fill colour reaches the
cell as an SGR background, the status line reports the command, the cursor
hint keeps the background instead of replacing it (the reverse attribute is
added on top of the same colour), and the Insert text cursor stays a white
block on a filled cell (the cell-level hint is not applied to the editing
cell).

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/cell_fill.py
"""

import re
import time

# `:bg yellow` 的預設 RGB（#FFEB9C），SGR 背景色的參數序列。
YELLOW_BG = "48;2;255;235;156"


SGR = re.compile(r"\x1b\[([0-9;]*)m")


def sgr_run_before(raw: str, text: str) -> str:
    """The contiguous run of SGR sequences immediately before `text`."""
    for match in re.finditer(re.escape(text), raw):
        run = re.search(r"((?:\x1b\[[0-9;]*m)+)$", raw[: match.start()])
        if run is not None:
            return run.group(1)
    return ""


def is_reversed(run: str) -> bool:
    """Does the accumulated SGR state include the reverse attribute?"""
    return any("7" in params.split(";") for params in SGR.findall(run))


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # --- A1 填色：狀態列、文字與畫面底色 ------------------------------------
    s.keys("i")
    s.type("done")
    s.keys("Escape")
    s.keys(":")
    s.type("bg yellow")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("fill reports 已填色 A1", "已填色 A1" in screen.status(), screen)
    check("A1 keeps its text", screen.cell("A", 1) == "done", screen)

    # 游標移開：填色格以填色顯示，沒有任何反白。
    s.keys("j")
    s.keys("j")
    time.sleep(0.3)
    run = sgr_run_before(s.screen_ansi(), "done")
    check("the filled cell paints a yellow background", YELLOW_BG in run, s.screen())
    check("a plain filled cell is not reversed", not is_reversed(run), s.screen())

    # 游標移回填色格：反白提示疊在同一個填色上，不是蓋掉它。
    s.keys("k")
    s.keys("k")
    time.sleep(0.3)
    screen = s.screen()
    check("cursor reports A1", "Sheet1!A1" in screen.status(), screen)
    run = sgr_run_before(s.screen_ansi(), "done")
    check("the cursor keeps the fill background", YELLOW_BG in run, screen)
    check("the cursor adds reverse on top of the fill", is_reversed(run), screen)

    # --- Insert 的文字游標在填色上仍看得見 ----------------------------------
    # 回歸：填色格的游標提示是 REVERSED；若套到整個編輯格，白底文字游標會
    # 被反轉成黑底而和底色一起消失。編輯格只留填色，游標是白底方塊。
    s.keys("i")
    s.type("x")
    time.sleep(0.3)
    screen = s.screen()
    check("Insert shows the typed text", screen.cell("A", 1).startswith("x"), screen)
    row = next(
        (line for line in s.screen_ansi().splitlines() if line.startswith("│1")),
        "",
    )
    check(
        "the text cursor is a white block on the filled cell",
        "48;5;15" in row,
        screen,
    )
    check(
        "the editing cell carries no reverse hint",
        not any("7" in params.split(";") for params in SGR.findall(row)),
        screen,
    )
    s.keys("Escape")
    time.sleep(0.3)

    # --- 選取矩形填色：狀態列範圍 ------------------------------------------
    s.keys("g", "g")
    s.keys("l")
    s.keys("v")
    s.keys("j")
    time.sleep(0.3)
    s.keys(":")
    s.type("bg #FFC7CE")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("the selection reports 已填色 B1:B2", "已填色 B1:B2" in screen.status(), screen)
    check("success leaves Visual", "[N]" in screen.status(), screen)
    check(
        "the hex colour paints B1 and B2",
        "48;2;255;199;206" in s.screen_ansi(),
        screen,
    )

    # --- 清除與乾淨離開 ------------------------------------------------------
    # `gg` 只到首列、保持欄，所以先 `0` 回 A 欄再右移到 B。
    s.keys("g", "g")
    s.keys("0")
    s.keys("l")
    s.keys("v")
    s.keys("j")
    s.keys(":")
    s.type("bg none")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("clearing reports 已清除填色 B1:B2", "已清除填色 B1:B2" in screen.status(), screen)

    s.keys(":")
    s.keys("q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
