"""Real crash recovery: edit, wait one 60 s autosave tick, SIGKILL, relaunch (#156).

The Harness pins the recovery state machine with injected time; this case waits
for a real tick in the debug binary, kills the pane process with SIGKILL (no
cleanup can run), relaunches the same document, and compares every edited cell
after `r`. `:w` must then remove the autosave. The fixture is generated in
`startup_arguments()` so no binary file is committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/autosave_crash_recovery.py
"""

import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""
EDITS = {("A", 1): "crash-one", ("B", 2): "crash-two", ("C", 3): "crash-three"}


def startup_arguments():
    """Write an empty xlsx fixture before launch and return the binary's argv."""
    global BOOK
    BOOK = support.new_xlsx("excel-rs-pty-crash-", {})
    return [BOOK]


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check("the xlsx fixture opens clean", "已開啟" in screen.status(), screen)
    check("the fixture starts empty", screen.cell("A", 1) == "", screen)

    # Three committed edits in different cells; each is compared after recovery.
    s.keys("i")
    s.type("crash-one")
    s.keys("Escape", "j", "l")
    s.keys("i")
    s.type("crash-two")
    s.keys("Escape", "j", "l")
    s.keys("i")
    s.type("crash-three")
    s.keys("Escape")
    screen = s.screen()
    for (column, row), text in EDITS.items():
        check(f"pre-kill {column}{row} is {text}", screen.cell(column, row) == text, screen)

    autosave = support.autosave_path(BOOK)
    check(
        "one real 60 s tick writes the autosave",
        support.wait_for_autosave(autosave),
        s.screen(),
    )
    check(
        "the autosave is a readable xlsx",
        support.is_readable_xlsx(autosave),
        s.screen(),
    )

    s.kill()
    check("SIGKILL takes the process down", s.wait_gone(), s.screen())

    screen = s.start()
    check("relaunch does not exit", s.running(), screen)
    first = str(screen)
    check("the first captured pane is the recovery modal", "當機還原" in first, screen)
    check("the modal names the main file", BOOK in first, screen)
    check("the modal names the autosave", autosave in first, screen)
    check("the main file reads as older", "較舊" in first, screen)
    choices = ("[r] 取回", "[d] 丟棄", "[s] 另存")
    check(
        "the modal offers all three choices",
        all(choice in first for choice in choices),
        screen,
    )

    s.keys("r")
    time.sleep(0.5)
    screen = s.screen()
    check("recover closes the modal", "當機還原" not in str(screen), screen)
    for (column, row), text in EDITS.items():
        check(
            f"recovered {column}{row} matches the pre-kill edit",
            screen.cell(column, row) == text,
            screen,
        )
    check(
        "recover reports the unsaved document and its target",
        f"已取回（未存檔） {BOOK}" in screen.status(),
        screen,
    )
    check("recovered content is unsaved", "[+]" in screen.status(), screen)
    check("recover keeps the autosave until :w", os.path.exists(autosave), screen)

    s.type(":w")
    s.keys("Enter")
    time.sleep(0.8)
    screen = s.screen()
    check(
        "the first :w after recovery warns about the rebuild",
        "存檔保留值、公式、合併、填色、字色與對齊" in screen.status(),
        screen,
    )
    check("the warning keeps the autosave", os.path.exists(autosave), screen)
    check("the warning keeps the document unsaved", "[+]" in screen.status(), screen)

    s.type(":w")
    s.keys("Enter")
    time.sleep(0.8)
    screen = s.screen()
    check(":w reports the save", "已存檔" in screen.status(), screen)
    check(":w removes the autosave", not os.path.exists(autosave), screen)
    check("the document is clean after :w", "[+]" not in screen.status(), screen)

    s.keys(":", "q", "Enter")
    time.sleep(0.5)
    check(":q leaves the recovered document", not s.running())
