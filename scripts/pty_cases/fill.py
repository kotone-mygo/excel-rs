"""Rendered-screen acceptance for fill (ADR-0043 / #194).

The behaviour tests pin the semantics; this pins what the terminal shows: a
one-cell number series filling down, the success status line and cursor, one
undo for the whole fill, and a text seed refused with Visual kept.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/fill.py
"""

import time


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # --- A1=1, A2=2: select A1:A10 and fill 3..10 ---------------------------
    s.keys("i")
    s.type("1")
    s.keys("Escape")
    s.keys("j")
    s.keys("i")
    s.type("2")
    s.keys("Escape")
    s.keys("g", "g")
    s.keys("v")
    for _ in range(9):
        s.keys("j")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "visual selection A1:A10",
        "[V]" in screen.status() and "Sheet1!A1:A10" in screen.status(),
        screen,
    )

    s.keys("f")
    time.sleep(0.3)
    screen = s.screen()
    check("fill reports 已填滿 8 格", "已填滿 8 格" in screen.status(), screen)
    check("success returns to Normal", "[N]" in screen.status(), screen)
    check("cursor stays on A10", "Sheet1!A10" in screen.status(), screen)
    check("A3 continues the series", screen.cell("A", 3) == "3", screen)
    check("A10 ends the series", screen.cell("A", 10) == "10", screen)
    check(
        "seeds are untouched",
        screen.cell("A", 1) == "1" and screen.cell("A", 2) == "2",
        screen,
    )

    # --- one undo reverts the whole fill ------------------------------------
    s.keys("u")
    time.sleep(0.3)
    screen = s.screen()
    check("one undo reports 已復原 填滿 8 格", "已復原 填滿 8 格" in screen.status(), screen)
    check("undo clears the filled cells", screen.cell("A", 3) == "", screen)

    # --- text seed is refused, Visual is kept -------------------------------
    s.keys("g", "g")
    s.keys("l")
    s.keys("i")
    s.type("abc")
    s.keys("Escape")
    s.keys("v")
    s.keys("j")
    s.keys("j")
    time.sleep(0.3)
    screen = s.screen()
    check("visual selection B1:B3", "Sheet1!B1:B3" in screen.status(), screen)

    s.keys("f")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "refusal explains the supported types",
        "只支援數字、日期與公式；要複製請用 y／p" in screen.status(),
        screen,
    )
    check("refusal keeps Visual", "[V]" in screen.status(), screen)
    check(
        "refusal writes nothing",
        screen.cell("B", 2) == "" and screen.cell("B", 3) == "",
        screen,
    )

    # --- clean exit ----------------------------------------------------------
    s.keys("q")
    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
