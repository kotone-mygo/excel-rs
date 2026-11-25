"""Worksheet list through a real terminal (ADR-0051 修訂 / #206).

The behaviour tests pin the semantics; this pins what the terminal shows: the
rows (number, name, `*` on the active sheet), the list cursor starting on the
active sheet, and `Enter` closing the list before switching so the status line
is readable.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/sheets_list.py
"""

import time


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check("cursor starts on A1", "Sheet1!A1" in screen.status(), screen)

    # --- three sheets; the newest one is active -----------------------------
    s.keys(":", "s", "h", "e", "e", "t", "n", "e", "w", " ", "D", "a", "t", "a", "Enter")
    time.sleep(0.4)
    s.keys(":", "s", "h", "e", "e", "t", "n", "e", "w", " ", "S", "u", "m", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("the newest sheet is active", "工作表 Sum" in screen.status(), screen)

    # Move the grid cursor away from A1 so we can prove the list leaves it be.
    s.keys("j", "l")
    time.sleep(0.3)
    screen = s.screen()
    check("cursor sits on Sum!B2", "Sum!B2" in screen.status(), screen)

    # --- open the list ------------------------------------------------------
    s.keys(":", "s", "h", "e", "e", "t", "s", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    text = str(screen)
    check(
        "list title advertises movement and Enter",
        "工作表 (j/k 移動，Enter 切換)" in text,
        screen,
    )
    check("list numbers and names Sheet1", "  1  Sheet1" in text, screen)
    check("list numbers and names Data", "  2  Data" in text, screen)
    check("active sheet carries the marker", " *3  Sum" in text, screen)
    check("no preview row on the sheet list", "預覽：" not in text, screen)
    check("the open list covers the status line", screen.status() == "", screen)

    # --- Enter on the active sheet closes without switching ------------------
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("Enter closes the list", "工作表 (j/k" not in str(screen), screen)
    check("the active sheet is unchanged", "[3/3]" in screen.status(), screen)
    check("the grid cursor is unchanged", "Sum!B2" in screen.status(), screen)

    # --- k moves the cursor; Enter closes first, then switches --------------
    s.keys(":", "s", "h", "e", "e", "t", "s", "Enter")
    time.sleep(0.4)
    s.keys("k")
    time.sleep(0.3)
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("Enter closes the list", "工作表 (j/k" not in str(screen), screen)
    check("Enter reports the new active sheet", "工作表 Data" in screen.status(), screen)
    check("the axis moved to the second sheet", "[2/3]" in screen.status(), screen)

    # --- Esc closes without switching ---------------------------------------
    s.keys(":", "s", "h", "e", "e", "t", "s", "Enter")
    time.sleep(0.4)
    s.keys("Escape")
    time.sleep(0.4)
    screen = s.screen()
    check("Esc closes the list", "工作表 (j/k" not in str(screen), screen)
    check("Esc leaves the sheet alone", "[2/3]" in screen.status(), screen)

    # --- mouse: click moves the cursor, the second click switches ----------
    s.keys(":", "s", "h", "e", "e", "t", "s", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    check(
        "the reopened list starts on the active sheet",
        " *2  Data" in str(screen),
        screen,
    )

    s.click(10, 1)  # first list row = Sheet1
    time.sleep(0.4)
    screen = s.screen()
    check(
        "a click moves the cursor and keeps the list open",
        "工作表 (j/k" in str(screen),
        screen,
    )

    s.click(10, 1)
    time.sleep(0.4)
    screen = s.screen()
    check("the second click closes the list", "工作表 (j/k" not in str(screen), screen)
    check(
        "the second click switches to the clicked sheet",
        "工作表 Sheet1" in screen.status(),
        screen,
    )
    check("the axis moved to the first sheet", "[1/3]" in screen.status(), screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
