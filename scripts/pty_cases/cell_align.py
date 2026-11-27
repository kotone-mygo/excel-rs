"""Rendered-screen acceptance for horizontal alignment (ADR-0060).

The behaviour tests pin the semantics in a `TestBackend`; this drives the real
TUI and checks what a terminal actually paints: `:align` moves the text inside
the cell, `:align none` puts it back, a right-aligned overflowing text borrows
the left neighbour (the head lands there, not to the right), the aligned cell
edits in a pane bounded to the cell, and the caret block survives a trip
through Insert at the cell's right edge.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/cell_align.py
"""

import time

# 一個 12 欄寬的格放 3 欄的字：左、置中、靠右的位移差。
CENTER_SHIFT = (12 - 3) // 2
RIGHT_SHIFT = 12 - 3


def text_x(raw: str, needle: str) -> int:
    """The x offset of `needle` in a captured screen line."""
    return raw.index(needle)


def case(s, check):
    s.wait_ready()
    s.keys("i")
    s.type("abc")
    s.keys("Escape")
    time.sleep(0.3)
    screen = s.screen()
    check("the cell keeps its text", screen.cell("A", 1) == "abc", screen)
    line = screen.row(1)
    left_x = text_x(line, "abc")

    s.keys(":")
    s.type("align center")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("centre reports 已置中 A1", "已置中 A1" in screen.status(), screen)
    centre_x = text_x(screen.row(1), "abc")
    check(
        f"centred text moves {CENTER_SHIFT} columns right",
        centre_x - left_x == CENTER_SHIFT,
        screen,
    )

    s.keys(":")
    s.type("align right")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("right reports 已靠右 A1", "已靠右 A1" in screen.status(), screen)
    right_x = text_x(screen.row(1), "abc")
    check(
        f"right-aligned text moves {RIGHT_SHIFT} columns right",
        right_x - left_x == RIGHT_SHIFT,
        screen,
    )

    s.keys(":")
    s.type("align none")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("clearing reports 已清除對齊 A1", "已清除對齊 A1" in screen.status(), screen)
    check(
        "the clearing puts the text back on the left edge",
        text_x(screen.row(1), "abc") == left_x,
        screen,
    )

    # --- 靠右的溢出往左借欄：字首落在 B、尾段貼齊 C 的右緣 -------------------
    s.keys("g", "g")
    s.keys("j")
    s.keys("l", "l")
    s.keys("i")
    s.type("0123456789abcdefghij")
    s.keys("Escape")
    s.keys(":")
    s.type("align right")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("the overflow source is C2", "已靠右 C2" in screen.status(), screen)
    check(
        "the right-aligned overflow shows its head in the left neighbour",
        screen.cell("B", 2) == "01234567",
        screen,
    )
    check(
        "the tail fills the source cell",
        screen.cell("C", 2) == "89abcdefghij",
        screen,
    )
    check(
        "the left neighbour beyond the run stays empty",
        screen.cell("A", 2) == "",
        screen,
    )

    # --- 對齊格在 Insert 時以格寬排版，游標是白底方塊 -------------------------
    s.keys("g", "g")
    s.keys("j")
    s.keys("l", "l")
    s.keys("i")
    s.keys("End")
    time.sleep(0.3)
    screen = s.screen()
    check("Insert still reports [I]", "[I]" in screen.status(), screen)
    row = next(
        (line for line in s.screen_ansi().splitlines() if line.startswith("│2")),
        "",
    )
    check("the editing line is still drawn", row != "", screen)
    check("the text cursor is a white block", "48;5;15" in row, screen)
    check(
        "the aligned buffer keeps its text to the cell's right edge",
        "01234567" in row and "89abcdefghij" in row,
        screen,
    )
    s.keys("Escape")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "confirming keeps the alignment",
        screen.cell("C", 2) == "89abcdefghij",
        screen,
    )


    # --- 靠右的編輯狀態：往左鋪到段左緣、在那裡折行（2026-11-27 修訂） -------
    # C4 的 60 個 f：編輯中兩條行、結束在同一個右緣；送出後是往左溢出的單行。
    # `gg` 只把列移到第 1 列（欄不變），`0` 才是行首。
    s.keys("g", "g")
    s.keys("0")
    s.keys("j", "j", "j")
    s.keys("l", "l")
    s.keys(":")
    s.type("align right")
    s.keys("Enter")
    time.sleep(0.3)
    s.keys("i")
    s.type("f" * 60)
    time.sleep(0.4)
    screen = s.screen()
    row4 = screen.row(4) or ""
    row5 = screen.row(5) or ""
    check(
        "editing shows the whole buffer",
        row4.count("f") + row5.count("f") == 60,
        screen,
    )
    check(
        "both wrapped lines end at the same right edge",
        "f" in row4 and "f" in row5 and row4.rindex("f") == row5.rindex("f"),
        screen,
    )
    s.keys("Escape")
    time.sleep(0.4)
    screen = s.screen()
    check(
        "confirming collapses to the committed leftward spill",
        "f" not in (screen.row(5) or ""),
        screen,
    )
