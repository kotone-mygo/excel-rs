"""Bookmark list navigation through a real terminal (ADR-0045 / #196).

The behaviour tests pin the semantics; this pins what the terminal shows: the
list cursor (title, preview of the selected mark), moving it with `j`, and
`Enter` closing the list so the cross-sheet status line is readable.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/marks_list.py
"""

import time


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check("cursor starts on A1", "Sheet1!A1" in screen.status(), screen)

    # --- A1 = 10, A2 = 20, B2 = beta so previews differ per mark -------------
    s.keys("i")
    s.type("10")
    s.keys("Escape")
    s.keys("j")
    s.keys("i")
    s.type("20")
    s.keys("Escape")
    s.keys("g", "g")
    s.keys("l")
    s.keys("j")
    s.keys("i")
    s.type("beta")
    s.keys("Escape")

    # --- b on B2, then a on A1 (`gg` keeps the column, so `0` first) --------
    s.keys("m", "b")
    time.sleep(0.3)
    screen = s.screen()
    check("mark b lands on B2", "記下 b：Sheet1!B2" in screen.status(), screen)

    s.keys("g", "g")
    s.keys("0")
    s.keys("m", "a")
    time.sleep(0.3)
    screen = s.screen()
    check("mark a lands on A1", "記下 a：Sheet1!A1" in screen.status(), screen)

    # --- open from another sheet: the list still lists both ------------------
    s.keys(":", "s", "h", "e", "e", "t", "n", "e", "w", " ", "D", "a", "t", "a", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("new sheet becomes active", "工作表 Data" in screen.status(), screen)

    s.keys(":", "m", "a", "r", "k", "s", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    text = str(screen)
    check(
        "list title advertises movement and Enter",
        "書籤 (j/k 移動，Enter 跳轉)" in text,
        screen,
    )
    check("list holds a  Sheet1!A1", "a  Sheet1!A1" in text, screen)
    check("list holds b  Sheet1!B2", "b  Sheet1!B2" in text, screen)
    check("the first mark is previewed", "預覽：10" in text, screen)
    check("the open list covers the status line", screen.status() == "", screen)

    # --- j moves the cursor and the preview swaps ----------------------------
    s.keys("j")
    time.sleep(0.4)
    screen = s.screen()
    text = str(screen)
    check("j moves the preview to the second mark", "預覽：beta" in text, screen)
    check("the first preview is gone", "預覽：10" not in text, screen)
    check("the footer is still the last inner row", "滾輪捲動" in text, screen)

    # --- Enter closes first, then jumps so the sheet status is visible -------
    s.keys("Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("Enter closes the list", "書籤 (j/k" not in str(screen), screen)
    check("Enter reports the cross-sheet jump", "工作表 Sheet1" in screen.status(), screen)
    check("Enter lands on the marked cell", "Sheet1!B2◆b" in screen.status(), screen)

    # --- mouse: click moves the list cursor, clicking the cursor row jumps --
    s.keys("k")  # leave the marked cell so the click-jump is observable
    time.sleep(0.3)
    s.keys(":", "m", "a", "r", "k", "s", "Enter")
    time.sleep(0.4)
    screen = s.screen()
    check("the reopened list starts on the first mark", "預覽：10" in str(screen), screen)

    s.click(10, 2)  # screen row 2 is the second list row (mark b)
    time.sleep(0.4)
    screen = s.screen()
    text = str(screen)
    check("a click moves the list cursor", "預覽：beta" in text, screen)
    check("the click keeps the list open", "書籤 (j/k" in text, screen)

    s.click(10, 2)
    time.sleep(0.4)
    screen = s.screen()
    check(
        "clicking the cursor row closes the list",
        "書籤 (j/k" not in str(screen),
        screen,
    )
    check(
        "clicking the cursor row jumps to the mark",
        "Sheet1!B2◆b" in screen.status(),
        screen,
    )

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
