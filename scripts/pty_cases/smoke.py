"""Boot, edit and quit through a real terminal.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/smoke.py

Copy this file to start a spec's own case.
"""

import time


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check("cursor starts on A1", "Sheet1!A1" in screen.status(), screen)
    check("grid header lists column A", "A" in screen.columns(), screen)

    s.keys("i")
    screen = s.screen()
    check("insert mode shows [I]", "[I]" in screen.status(), screen)

    s.type("hello")
    s.keys("Escape")
    screen = s.screen()
    check("Escape commits the cell", screen.cell("A", 1) == "hello", screen)
    check("Escape returns to Normal", "[N]" in screen.status(), screen)

    s.keys("u")
    screen = s.screen()
    check("undo reports the revert", "已復原" in screen.status(), screen)
    check("undo clears the cell", screen.cell("A", 1) == "", screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
