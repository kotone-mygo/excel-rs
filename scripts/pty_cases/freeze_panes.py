"""Rendered-screen acceptance for frozen panes (#198, ADR-0046).

The Harness pins the command and the 2×2 layout; this drives a real terminal to
check what a terminal actually draws: the two divider lines (`─`/`│`/`┼`), the
frozen row and column staying in place after keyboard scrolling, overflow being
clipped at the vertical divider, and wrapped frozen rows growing inside their
pane. The fixture is generated in `startup_arguments()` so no binary file is
committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/freeze_panes.py
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""
LONG = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"


def startup_arguments():
    """Write one workbook with frozen-pane-sized content, returning argv."""
    global BOOK
    cells = {
        "A1": "HEADER",
        "B1": "ID",
        "C1": "DATA",
        # Frozen row 2 carries overflow across the frozen columns; C2 stays
        # empty so a leak would be visible in the scrollable pane.
        "A2": LONG,
        "Z1": "FAR",
    }
    for row in range(3, 30):
        cells[f"A{row}"] = f"r-{row:02d}"
        cells[f"B{row}"] = f"b-{row:02d}"
    BOOK = support.new_xlsx("excel-rs-pty-freeze-", cells)
    return [BOOK]


def _row_index(screen, number):
    """Physical line index of the data row with this 1-based number, or None."""
    prefix = f"│{number}"
    for index, line in enumerate(screen.lines):
        if not line.startswith(prefix):
            continue
        rest = line[len(prefix) : len(prefix) + 1]
        if rest and not rest.isdigit():
            return index
    return None


def case(s, check):
    s.wait_ready()
    # Cursor to C4: three rows and two columns become frozen. The frozen pane
    # therefore owns three display lines (row 1 is one line; row 2 may wrap).
    s.keys("j", "j", "j", "l", "l")
    s.type(":freeze")
    s.keys("Enter")
    screen = s.screen()
    check("status reports both frozen axes", "凍結 3 列、2 欄" in screen.status(), screen)

    text = str(screen)
    check("horizontal divider is drawn", "─" in text, screen)
    check("vertical divider is drawn", "│" in text, screen)
    check("crossing cell is drawn", "┼" in text, screen)

    header = screen.lines[1] if len(screen.lines) > 1 else ""
    check("header order is frozen columns then divider", "A" in header and "B" in header, screen)
    check("the wrap-up row shows the frozen header cell", screen.cell("A", 1) == "HEADER", screen)
    check(
        "the frozen ID column stays on row 1",
        screen.cell("B", 1).startswith("ID"),
        screen,
    )

    row_one = screen.row(1) or ""
    check("data rows keep the vertical divider", row_one.count("│") >= 3, screen)
    row_two = screen.row(2) or ""
    check(
        "overflow flows between frozen columns",
        "CDEFGHIJKLMN" in row_two,
        screen,
    )
    check(
        "overflow stops at the vertical divider",
        "OPQRSTUVWXYZ" not in text,
        screen,
    )

    # Keyboard scrolling: Ctrl-D moves the cursor and follows down. Frozen rows
    # 1-2 must stay, and the first scrollable rows must leave the screen.
    s.keys("C-d", "C-d", "C-d")
    screen = s.screen()
    check("row 1 stays pinned after scrolling", _row_index(screen, 1) is not None, screen)
    check("row 1 keeps its frozen content", screen.cell("A", 1) == "HEADER", screen)
    check("scrolled-away rows leave the screen", _row_index(screen, 4) is None, screen)
    check("divider stays below the frozen rows", "─" in str(screen), screen)

    # Horizontal scrolling via `$`: frozen A and B stay, C scrolls away.
    s.type("$")
    screen = s.screen()
    header = screen.lines[1] if len(screen.lines) > 1 else ""
    check("frozen header A stays after horizontal scroll", "A" in header, screen)
    check("frozen header B stays after horizontal scroll", "B" in header, screen)
    check("column C scrolled away", " C " not in header, screen)
    check("frozen cell A1 still reads HEADER", screen.cell("A", 1) == "HEADER", screen)

    # W turns wrapping on: the frozen row 2 text gets the two lines left in the
    # frozen pane (row 1 used one) and the divider remains directly below it.
    s.type("W")
    screen = s.screen()
    index = _row_index(screen, 2)
    check("wrapped frozen row is present", index is not None, screen)
    if index is not None:
        first = screen.lines[index]
        second = screen.lines[index + 1] if index + 1 < len(screen.lines) else ""
        third = screen.lines[index + 2] if index + 2 < len(screen.lines) else ""
        check("wrapped frozen row keeps its first slice", "0123456789AB" in first, screen)
        check("wrapped frozen row draws the second slice", "CDEFGHIJKLMN" in second, screen)
        check("divider follows the wrapped frozen rows", "─" in third, screen)

    # `:freeze off` restores the plain view.
    s.type(":freeze off")
    s.keys("Enter")
    screen = s.screen()
    check("status reports the cleared freeze", "已取消凍結" in screen.status(), screen)
    check("no crossing cell after clearing", "┼" not in str(screen), screen)

    # The `?` key table documents both commands (the command zone is last, so
    # scroll to the bottom in a 24-row terminal).
    s.type("?")
    for _ in range(120):
        s.keys("j")
    screen = s.screen()
    overlay = str(screen)
    check("help overlay lists :freeze", ":freeze" in overlay, screen)
    check("help overlay lists :freeze off", ":freeze off" in overlay, screen)
    check("help overlay names the action", "凍結窗格" in overlay, screen)
    s.keys("q")
