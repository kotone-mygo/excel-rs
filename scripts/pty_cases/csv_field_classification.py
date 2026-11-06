"""Rendered-screen acceptance for CSV field classification (ADR-0026).

The behaviour tests pin the model types; this pins what the terminal draws:
`6.00` is a number, so the grid shows `6`, while `00123` keeps its leading zero.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/csv_field_classification.py
"""

import os
import tempfile
import time


def case(s, check):
    fd, path = tempfile.mkstemp(prefix="excel-rs-csv-", suffix=".csv")
    with os.fdopen(fd, "w") as fixture:
        fixture.write("6.00,00123\n")
    try:
        screen = s.wait_ready()
        check("starts in Normal mode", "[N]" in screen.status(), screen)

        s.type(f":e {path}")
        s.keys("Enter")
        time.sleep(0.4)
        screen = s.screen()
        check("opens the CSV", f"已開啟 {path}" in screen.status(), screen)
        check("6.00 renders as 6", screen.cell("A", 1) == "6", screen)
        check(
            "00123 keeps its leading zero",
            screen.cell("B", 1) == "00123",
            screen,
        )

        s.keys(":", "q", "!", "Enter")
        time.sleep(0.5)
        check(":q! leaves the process", not s.running())
    finally:
        os.unlink(path)
