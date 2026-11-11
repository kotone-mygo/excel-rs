"""A corrupt main file with a newer autosave must not exit 1 (#156).

Before #152 a corrupt xlsx was a startup error from `apply_initial_document`.
The recovery check now runs before the main load, so the process stays alive
and the first captured pane is the modal. `r` recovers the autosave content
(the unreadable main becomes the blank baseline), and `:q!` clears the
autosave. The autosave is generated here; the corrupt main is plain bytes.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/autosave_corrupt_main.py
"""

import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""


def startup_arguments():
    """Write a corrupt xlsx and a newer xlsx autosave; return the binary's argv."""
    global BOOK
    BOOK = support.new_file("excel-rs-pty-corrupt-", ".xlsx")
    with open(BOOK, "wb") as main:
        main.write(b"this is not an xlsx package")
    support.write_xlsx(support.autosave_path(BOOK), {"A1": "recovered"})
    support.set_pair_times(BOOK, support.autosave_path(BOOK))
    return [BOOK]


def case(s, check):
    autosave = support.autosave_path(BOOK)

    screen = s.start()
    check("a corrupt main with an autosave does not exit 1", s.running(), screen)
    check("the first captured pane is the recovery modal", "當機還原" in str(screen), screen)
    check("the modal names the corrupt main", BOOK in str(screen), screen)
    check("the modal names the autosave", autosave in str(screen), screen)
    check("the corrupt main reads as older", "較舊" in str(screen), screen)

    s.keys("r")
    time.sleep(0.5)
    screen = s.screen()
    check("recover closes the modal", "當機還原" not in str(screen), screen)
    check("recover shows the autosave content", screen.cell("A", 1) == "recovered", screen)
    check(
        "the unreachable main becomes the blank baseline",
        f"已取回（未存檔） {BOOK}" in screen.status() and "[+]" in screen.status(),
        screen,
    )
    check("recover keeps the autosave until :w", os.path.exists(autosave), screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
    check(":q! clears the autosave", not os.path.exists(autosave))
