"""`:q!` after a real autosave tick removes the autosave and leaves (#156).

A dirty document waits for one real 60 s autosave tick, then `:q!` is the
explicit discard: it bypasses the unsaved guard, exits, and clears the stale
safety net. The autosave is checked before the quit and must be gone after it.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/autosave_qbang_cleanup.py
"""

import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""


def startup_arguments():
    """Write an empty xlsx fixture before launch and return the binary's argv."""
    global BOOK
    BOOK = support.new_xlsx("excel-rs-pty-qbang-", {})
    return [BOOK]


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    s.keys("i")
    s.type("discard-me")
    s.keys("Escape")
    screen = s.screen()
    check("the edit is committed", screen.cell("A", 1) == "discard-me", screen)
    check("the document is unsaved", "[+]" in screen.status(), screen)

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
    check("the autosave exists before :q!", os.path.exists(autosave), s.screen())

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.6)
    check(":q! leaves the process", not s.running())
    check(":q! removes the autosave", not os.path.exists(autosave))
    check(":q! leaves the main file alone", os.path.exists(BOOK))
