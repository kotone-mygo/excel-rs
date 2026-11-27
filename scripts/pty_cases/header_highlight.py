"""Rendered-screen acceptance for the column/row header highlight (ADR-0061).

The behaviour tests pin the painted header cells in a `TestBackend`; this drives
the real TUI and checks what a terminal actually paints: the cursor's column
header and row header are a neutral gray with white text and bold, a Visual
selection paints its covered headers the same gray without bold, and the
headers outside the footprint stay plain. It runs at the default wide layout
and at a narrow width, where moving to `G7` scrolls the viewport.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/header_highlight.py
"""

import time

# ratatui's DarkGray header bar with White text (ADR-0061 §2 revision).
HEADER_BG = "48;5;8"
HEADER_FG = "38;5;15"


def column_header(screen, name):
    """The style terminal paints on one column's header letter."""
    return screen.header_style(name)


def row_header(screen, number):
    """The style terminal paints on one row's number cell (one cell wide)."""
    index = screen.line_of(number)
    return screen.style_at(1, index) if index is not None else None


def untouched(style):
    """No bar and no text colour: the header cell was left alone."""
    return style is not None and style.bg is None and style.fg is None


def startup_sizes():
    """The wide layout and a narrow one where the cursor scrolls the viewport."""
    return [(80, 24), (64, 24)]


def case(s, check):
    screen = s.styled_screen()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # --- A1 -> C3: the cursor's column and row headers are gray and bold -----
    s.keys("l", "l", "j", "j")
    time.sleep(0.3)
    screen = s.styled_screen()
    check("the cursor moved to C3", "Sheet1!C3" in screen.status(), screen)

    cursor_column = column_header(screen, "C")
    check("the C header paints the gray header bar", cursor_column.bg == HEADER_BG, screen)
    check("the C header uses white text", cursor_column.fg == HEADER_FG, screen)
    check("the C header is bold", cursor_column.bold, screen)
    check("the B header is on screen", "B" in screen.lines[1], screen)
    check("the B header stays plain", untouched(column_header(screen, "B")), screen)

    cursor_row = row_header(screen, 3)
    check("the row 3 header paints the gray header bar", cursor_row.bg == HEADER_BG, screen)
    check("the row 3 header uses white text", cursor_row.fg == HEADER_FG, screen)
    check("the row 3 header is bold", cursor_row.bold, screen)
    check("the row 2 header is on screen", screen.line_of(2) is not None, screen)
    check("the row 2 header stays plain", untouched(row_header(screen, 2)), screen)

    # --- A1 -> E5 -> Visual -> G7: selected headers gray, cursor end bold ---
    s.keys("g", "g", "0")
    for _ in range(4):
        s.keys("l")
    for _ in range(4):
        s.keys("j")
    s.keys("v")
    for _ in range(2):
        s.keys("l")
    for _ in range(2):
        s.keys("j")
    time.sleep(0.3)
    screen = s.styled_screen()
    check("Visual selects E5:G7", "Sheet1!E5:G7" in screen.status(), screen)

    e_header = column_header(screen, "E")
    check("the E header paints the gray header bar", e_header.bg == HEADER_BG, screen)
    check("the E header uses white text", e_header.fg == HEADER_FG, screen)
    check("the E header is not bold", not e_header.bold, screen)
    g_header = column_header(screen, "G")
    check("the G header paints the gray header bar", g_header.bg == HEADER_BG, screen)
    check("the G header is bold", g_header.bold, screen)

    row_five = row_header(screen, 5)
    check("the row 5 header paints the gray header bar", row_five.bg == HEADER_BG, screen)
    check("the row 5 header is not bold", not row_five.bold, screen)
    row_seven = row_header(screen, 7)
    check("the row 7 header paints the gray header bar", row_seven.bg == HEADER_BG, screen)
    check("the row 7 header is bold", row_seven.bold, screen)
    check("the row 4 header is on screen", screen.line_of(4) is not None, screen)
    check("the row 4 header stays plain", untouched(row_header(screen, 4)), screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running(), screen)
