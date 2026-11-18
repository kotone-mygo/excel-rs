"""Named marks through a real terminal (ADR-0044 / #195).

The behaviour tests pin the semantics; this pins what the terminal shows: the
`記下 a` status line, the `◆a` tag after the address, the `:marks` overlay with
the letter-sorted target, the jump back, and `:delmark` emptying the list.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/marks.py
"""

import time


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check("cursor starts on A1", "Sheet1!A1" in screen.status(), screen)

    # --- A1..C5 content so the grid and the marked address are visible -------
    for row in range(1, 6):
        s.keys("i")
        s.type(f"r{row}")
        s.keys("Escape")
        if row < 5:
            s.keys("j")
    s.keys("g", "g")
    s.keys("l", "l")
    for _ in range(4):
        s.keys("j")
    time.sleep(0.3)
    screen = s.screen()
    check("cursor sits on C5", "Sheet1!C5" in screen.status(), screen)

    # --- m{a-z}: record and show the tag on the status line ------------------
    s.keys("m", "a")
    time.sleep(0.3)
    screen = s.screen()
    check("mark reports its target", "記下 a：Sheet1!C5" in screen.status(), screen)
    check("status tags the marked cell", "Sheet1!C5◆a" in screen.status(), screen)

    # --- moving away hides the tag; the mark survives -----------------------
    s.keys("g", "g")
    time.sleep(0.3)
    screen = s.screen()
    check("tag clears off the marked cell", "◆" not in screen.status(), screen)

    # --- :marks overlay ------------------------------------------------------
    s.keys(":", "m", "a", "r", "k", "s", "Enter")
    time.sleep(0.3)
    screen = s.screen()
    check(":marks opens its overlay", "書籤" in str(screen), screen)
    check("list holds a  Sheet1!C5", "a  Sheet1!C5" in str(screen), screen)
    check("overlay covers the status line", screen.status() == "", screen)

    s.keys("Escape")
    time.sleep(0.3)
    screen = s.screen()
    check("Escape returns to the grid", "[N]" in screen.status(), screen)

    # --- '{a-z}: jump back ---------------------------------------------------
    s.keys("'", "a")
    time.sleep(0.3)
    screen = s.screen()
    check("quote jumps to the mark", "Sheet1!C5" in screen.status(), screen)
    check("jump shows the mark tag again", "◆a" in screen.status(), screen)

    # --- :delmark removes it; an empty list says so -------------------------
    s.keys(":", "d", "e", "l", "m", "a", "r", "k", " ", "a", "Enter")
    time.sleep(0.3)
    screen = s.screen()
    check(":delmark reports the removal", "已刪除書籤 a" in screen.status(), screen)
    check("tag is gone after the removal", "◆" not in screen.status(), screen)

    s.keys(":", "m", "a", "r", "k", "s", "Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("empty list says 沒有書籤", "沒有書籤" in str(screen), screen)
    s.keys("q")
    time.sleep(0.2)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
