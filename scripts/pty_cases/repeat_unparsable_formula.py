"""`.` repeats an edit whose formula the grammar cannot parse (ADR-0067).

The cell keeps its text and lands `#VALUE!`; the replay's status line says both
what the landed value is and that the formula's references were not shifted.
Insert stays quiet about the skip — only the replay discloses it.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/repeat_unparsable_formula.py
"""

import time


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    s.keys("i")
    s.type("=SUMIF(A:A,A1,B:B)")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("A1 lands the unparsable formula as #VALUE!", screen.cell("A", 1) == "#VALUE!", screen)
    check(
        "Insert reports the landed error without the skip note",
        "公式錯誤 #VALUE!" in screen.status() and "無法解析" not in screen.status(),
        screen,
    )

    s.keys(".")
    time.sleep(0.3)
    screen = s.screen()
    check("A2 lands the same #VALUE!", screen.cell("A", 2) == "#VALUE!", screen)
    check(
        "the replay appends the skipped note to the landed error",
        "公式錯誤 #VALUE!（1 條公式無法解析，未改寫）" in screen.status(),
        screen,
    )
