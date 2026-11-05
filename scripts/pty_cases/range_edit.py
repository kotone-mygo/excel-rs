"""Rendered-screen acceptance for range edit (ADR-0023).

The behaviour tests pin the semantics; this pins what the terminal shows:
preview inside the whole rectangle, the entry and confirm status lines, one
undo for the region, cancel leaving no writes, and `.` replay at a new origin.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/range_edit.py
"""

import time


def every(screen, rows, columns, pred):
    return all(pred(screen.cell(c, r)) for r in rows for c in columns)


def case(s, check):
    screen = s.wait_ready()
    columns = screen.columns()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # --- 3x2 range edit: i + x preview -> Esc confirm -> undo ----------------
    s.keys("v", "j", "j", "l")
    screen = s.screen()
    check(
        "visual selection A1:B3",
        "[V]" in screen.status() and "Sheet1!A1:B3" in screen.status(),
        screen,
    )

    s.keys("i")
    screen = s.screen()
    check(
        "entry status shows 範圍編輯 3x2",
        "範圍編輯 3x2" in screen.status() and "[I]" in screen.status(),
        screen,
    )

    s.type("x")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "preview shows x in all six rectangle cells",
        every(screen, (1, 2, 3), "AB", lambda v: v.startswith("x")),
        screen,
    )

    s.keys("Escape")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "Esc confirms and reports 已套用 6 格",
        "已套用 6 格" in screen.status() and "[N]" in screen.status(),
        screen,
    )
    check(
        "confirmed cells keep x",
        every(screen, (1, 2, 3), "AB", lambda v: v.startswith("x")),
        screen,
    )
    check("cursor stays on active cell B3", "Sheet1!B3" in screen.status(), screen)

    s.keys("u")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "one undo reverts the whole rectangle",
        "已復原 範圍編輯 3x2" in screen.status()
        and every(screen, (1, 2, 3), "AB", lambda v: v == ""),
        screen,
    )

    # --- Ctrl-C cancels, keeps Visual and writes nothing ---------------------
    s.keys("g", "g", "0")
    s.keys("v", "j", "l")
    s.keys("a")
    s.type("y" * 20)
    time.sleep(0.3)
    screen = s.screen()
    check(
        "long append preview shows y but keeps every column width",
        screen.columns() == columns and every(screen, (1, 2), "AB", lambda v: "y" in v),
        screen,
    )

    s.keys("C-c")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "Ctrl-C returns to Visual with the selection kept",
        "[V]" in screen.status() and "Sheet1!A1:B2" in screen.status(),
        screen,
    )
    check(
        "Ctrl-C writes no cell",
        every(screen, (1, 2), "AB", lambda v: v == ""),
        screen,
    )
    check("Ctrl-C clears the stale range status", "範圍編輯" not in screen.status(), screen)

    # --- replay: the same 3x2 command at another origin ----------------------
    s.keys("q")
    s.keys("g", "g", "0")
    s.keys("v", "j", "j", "l")
    s.keys("i")
    s.type("x")
    s.keys("Escape")
    time.sleep(0.3)
    s.keys("g", "g", "0")
    s.keys("3", "l")
    screen = s.screen()
    check("cursor moved to D1", "Sheet1!D1" in screen.status(), screen)

    s.keys(".")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "dot replays the 3x2 range edit at D1",
        "已套用 6 格" in screen.status()
        and every(screen, (1, 2, 3), "DE", lambda v: v.startswith("x")),
        screen,
    )

    # --- multiline segment preview ------------------------------------------
    s.keys("g", "g", "0")
    s.keys("v", "j", "l")
    s.keys("i")
    s.type("p")
    s.keys("C-j")
    s.type("q")
    time.sleep(0.3)
    screen = s.screen()
    check("multiline prefix preview shows p⏎q", "p⏎q" in (screen.row(1) or ""), screen)
    s.keys("C-c")

    # --- clean exit ----------------------------------------------------------
    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
