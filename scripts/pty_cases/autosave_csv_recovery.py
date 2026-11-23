"""CSV recovery: startup `--encoding` on discard and the read-only hint on recover (#156).

The first document is a Big5 CSV with only one CJK character, so automatic
detection does not run (1-2 invalid UTF-8 sequences are a hard UTF-8 error).
The startup `--encoding big5` therefore has to travel through the recovery
pending for `d` to decode the grid. The second document exercises `r` on a CSV
target: the recovered xlsx content is shown with the read-only save hint.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/autosave_csv_recovery.py
"""

import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

CSV = ""
RECOVER_CSV = ""


def startup_size():
    """The documented acceptance width for this case."""
    return (160, 24)


def startup_arguments():
    """Write both CSV fixtures and their autosaves, then return the binary's argv."""
    global CSV, RECOVER_CSV
    CSV = support.new_csv("excel-rs-pty-csv-", "name\n明\n".encode("big5"))
    support.write_xlsx(support.autosave_path(CSV), {"A1": "discarded"})
    support.set_pair_times(CSV, support.autosave_path(CSV))

    RECOVER_CSV = support.new_csv("excel-rs-pty-csv-recover-", b"name\nvalue\n")
    support.write_xlsx(support.autosave_path(RECOVER_CSV), {"A1": "recovered"})
    support.set_pair_times(RECOVER_CSV, support.autosave_path(RECOVER_CSV))
    return ["--encoding", "big5", CSV]


def case(s, check):
    first_autosave = support.autosave_path(CSV)
    second_autosave = support.autosave_path(RECOVER_CSV)

    screen = s.start()
    check("the startup encoding case does not exit", s.running(), screen)
    check("the first captured pane is the recovery modal", "當機還原" in str(screen), screen)
    check("the modal names the startup CSV", CSV in str(screen), screen)
    check("the startup CSV autosave is named", first_autosave in str(screen), screen)

    s.keys("d")
    time.sleep(0.5)
    screen = s.screen()
    check("discard closes the modal", "當機還原" not in str(screen), screen)
    check(
        "discard decodes the Big5 CSV with the startup encoding",
        screen.cell("A", 2) == "明",
        screen,
    )
    check(
        "discard reports the explicit encoding without a read-only hint",
        f"已開啟 {CSV}（big5）" in screen.status(),
        screen,
    )
    check("discard removes the startup CSV autosave", not os.path.exists(first_autosave))

    s.type(f":e ++enc=big5 {RECOVER_CSV}")
    s.keys("Enter")
    time.sleep(0.5)
    screen = s.screen()
    check("the second CSV opens the recovery modal", "當機還原" in str(screen), screen)

    s.keys("r")
    time.sleep(0.5)
    screen = s.screen()
    check("recover closes the CSV modal", "當機還原" not in str(screen), screen)
    check("recover shows the xlsx autosave content", screen.cell("A", 1) == "recovered", screen)
    check(
        "recover shows the CSV save target without a read-only hint",
        f"已取回（未存檔） {RECOVER_CSV}" in screen.status()
        and "來源唯讀" not in screen.status(),
        screen,
    )
    check("the recovered CSV document is unsaved", "[+]" in screen.status(), screen)
    check("recover keeps the CSV autosave until :w", os.path.exists(second_autosave))

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the recovered CSV document", not s.running())
