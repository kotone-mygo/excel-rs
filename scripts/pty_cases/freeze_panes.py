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
import re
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


def _divider_index(screen):
    """Character index of the vertical freeze divider (the header's second `│`).

    The header carries ASCII column names and box glyphs only, so its character
    index is also the display column.
    """
    header = screen.lines[1] if len(screen.lines) > 1 else ""
    border = header.find("│")
    return header.find("│", border + 1) if border >= 0 else -1


def _line_with(screen, text):
    """Physical line index of the first line containing `text`, or None."""
    for index, line in enumerate(screen.lines):
        if text in line:
            return index
    return None


def _frozen_segment(screen):
    """(first data line, the line closing the frozen rows) or None.

    The title bar is line 0 and the column header line 1, so the frozen rows
    start at 2 and end where the horizontal divider closes them.
    """
    for index in range(2, len(screen.lines)):
        if "─" in screen.lines[index]:
            return 2, index
    return None


def _assert_frame(screen, check):
    """The two invariants a frozen layout keeps while rows grow or scroll.

    ADR-0046 §4: a frozen row's extra display lines belong to that row, so the
    gutter stays consecutive (the clipped tail may be absent, a middle gap may
    not), and the vertical divider runs down every line of the frozen segment.
    Both freeze bugs of 2026-11-26 were one of these missing, and this fixture
    shows each: a wrapped row 2 and a hard newline in row 4.
    """
    divider = _divider_index(screen)
    if divider < 0:
        check("frame: the header draws the vertical divider", False, screen)
        return
    segment = _frozen_segment(screen)
    if segment is None:
        check("frame: the frozen rows are closed by the horizontal divider", False, screen)
        return
    first, closing = segment
    expected = 1
    gutter_ok = True
    divider_ok = True
    for index in range(first, closing):
        line = screen.lines[index]
        if line[divider : divider + 1] != "│":
            divider_ok = False
        match = re.match(r"│(\d+) ", line)
        if match is None:
            continue
        number = int(match.group(1))
        if number != expected:
            gutter_ok = False
        expected = number + 1
    check("frame: the frozen gutter runs without a gap", gutter_ok, screen)
    check(
        "frame: the divider column is unbroken down to the crossing",
        divider_ok and screen.lines[closing][divider : divider + 1] == "┼",
        screen,
    )


def case(s, check):
    s.wait_ready()
    # Cursor to C4: three rows and two columns become frozen. The frozen pane
    # owns three rows, not three display lines: row 2's wrap adds display lines
    # and pushes row 3 down instead of consuming its slot.
    s.keys("j", "j", "j", "l", "l")
    s.type(":freeze")
    s.keys("Enter")
    screen = s.screen()
    check("status reports both frozen axes", "凍結 3 列、2 欄" in screen.status(), screen)
    _assert_frame(screen, check)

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

    # 續行的分割線（ADR-0046 §4 修訂）：Ctrl-J 硬換行把游標列（C4，可捲動
    # 段）撐成兩條畫面列，第二條仍要有垂直分割線。
    s.keys("i")
    s.type("hello")
    s.keys("C-j")
    s.type("world")
    screen = s.screen()
    divider = _divider_index(screen)
    first = _line_with(screen, "hello")
    first_line = screen.lines[first] if first is not None else ""
    second_line = (
        screen.lines[first + 1]
        if first is not None and first + 1 < len(screen.lines)
        else ""
    )
    third_line = (
        screen.lines[first + 2]
        if first is not None and first + 2 < len(screen.lines)
        else ""
    )
    # 續行留在同一列：列號 gutter 只在該列的第一條畫面列出現。若 Ctrl-J
    # 退化成確認下移，「world」會是 row 5（gutter 有數字）的第一行。
    check(
        "hard newline stays in row 4",
        first_line.startswith("│4")
        and second_line.startswith("│ ")
        and third_line.startswith("│5"),
        screen,
    )
    check(
        "the divider runs down the continuation line",
        len(second_line) > divider >= 0 and second_line[divider] == "│",
        screen,
    )
    _assert_frame(screen, check)
    s.keys("Escape")

    # Keyboard scrolling: Ctrl-D moves the cursor and follows down. Frozen rows
    # 1-2 must stay, and the first scrollable rows must leave the screen.
    s.keys("C-d", "C-d", "C-d")
    screen = s.screen()
    check("row 1 stays pinned after scrolling", _row_index(screen, 1) is not None, screen)
    check("row 1 keeps its frozen content", screen.cell("A", 1) == "HEADER", screen)
    check("scrolled-away rows leave the screen", _row_index(screen, 4) is None, screen)
    check("divider stays below the frozen rows", "─" in str(screen), screen)
    _assert_frame(screen, check)

    # Horizontal scrolling via `$`: frozen A and B stay, C scrolls away.
    s.type("$")
    screen = s.screen()
    header = screen.lines[1] if len(screen.lines) > 1 else ""
    check("frozen header A stays after horizontal scroll", "A" in header, screen)
    check("frozen header B stays after horizontal scroll", "B" in header, screen)
    check("column C scrolled away", " C " not in header, screen)
    check("frozen cell A1 still reads HEADER", screen.cell("A", 1) == "HEADER", screen)
    _assert_frame(screen, check)

    # W turns wrapping on: the frozen row 2 text wraps into three display lines;
    # row 3 and the divider follow instead of row 3 being clipped by a row-count
    # budget (ADR-0046 修訂).
    s.type("W")
    screen = s.screen()
    index = _row_index(screen, 2)
    first = screen.lines[index] if index is not None else ""
    second = (
        screen.lines[index + 1]
        if index is not None and index + 1 < len(screen.lines)
        else ""
    )
    third = (
        screen.lines[index + 2]
        if index is not None and index + 2 < len(screen.lines)
        else ""
    )
    divider = _divider_index(screen)
    check("wrapped frozen row is present", index is not None, screen)
    check("wrapped frozen row keeps its first slice", "0123456789AB" in first, screen)
    check("wrapped frozen row draws the second slice", "CDEFGHIJKLMN" in second, screen)
    check("wrapped frozen row draws its third slice", "OPQRSTUVWXYZ" in third, screen)
    row_three = _row_index(screen, 3)
    check("the next frozen row stays visible", row_three is not None, screen)
    divider_line = (
        screen.lines[row_three + 1]
        if row_three is not None and row_three + 1 < len(screen.lines)
        else ""
    )
    check("divider follows the wrapped frozen rows", "─" in divider_line, screen)
    check(
        "the divider runs through the wrapped row's second line",
        len(second) > divider >= 0 and second[divider] == "│",
        screen,
    )
    _assert_frame(screen, check)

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
