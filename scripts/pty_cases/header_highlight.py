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

import re
import time

# ratatui's DarkGray header bar with White text (ADR-0061 §2 revision).
HEADER_BG = "48;5;8"
HEADER_FG = "38;5;15"
BOLD = "\x1b[1m"

SGR_TEXT = re.compile(r"\x1b\[[0-9;]*m")


def plain(raw: str) -> str:
    """The text a terminal paints, with the SGR sequences stripped."""
    return SGR_TEXT.sub("", raw)


def sgr_run_before(raw: str, text: str) -> str:
    """The contiguous run of SGR sequences immediately before `text`."""
    for match in re.finditer(re.escape(text), raw):
        run = re.search(r"((?:\x1b\[[0-9;]*m)+)$", raw[: match.start()])
        if run is not None:
            return run.group(1)
    return ""


def header_line(s) -> str:
    """The raw header row: the line after the table's top border."""
    return s.screen_ansi().splitlines()[1]


def row_header_run(s, number: int) -> str:
    """The SGR run between the left border and this row's number."""
    match = re.search(
        r"│((?:\x1b\[[0-9;]*m)*)" + re.escape(str(number)), s.raw_row(number)
    )
    return match.group(1) if match else ""


def startup_sizes():
    """The wide layout and a narrow one where the cursor scrolls the viewport."""
    return [(80, 24), (64, 24)]


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # --- A1 -> C3: the cursor's column and row headers are gray and bold -----
    s.keys("l", "l", "j", "j")
    time.sleep(0.3)
    screen = s.screen()
    check("the cursor moved to C3", "Sheet1!C3" in screen.status(), screen)

    header = header_line(s)
    c_run = sgr_run_before(header, "C")
    check("the C header paints the gray header bar", HEADER_BG in c_run, screen)
    check("the C header uses white text", HEADER_FG in c_run, screen)
    check("the C header is bold", BOLD in c_run, screen)
    check("the B header is on screen", "B" in plain(header), screen)
    b_run = sgr_run_before(header, "B")
    check(
        "the B header stays plain",
        HEADER_BG not in b_run and HEADER_FG not in b_run,
        screen,
    )

    row3_run = row_header_run(s, 3)
    check("the row 3 header paints the gray header bar", HEADER_BG in row3_run, screen)
    check("the row 3 header uses white text", HEADER_FG in row3_run, screen)
    check("the row 3 header is bold", BOLD in row3_run, screen)
    check("the row 2 header is on screen", s.raw_row(2) != "", screen)
    row2_run = row_header_run(s, 2)
    check(
        "the row 2 header stays plain",
        HEADER_BG not in row2_run and HEADER_FG not in row2_run,
        screen,
    )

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
    screen = s.screen()
    check("Visual selects E5:G7", "Sheet1!E5:G7" in screen.status(), screen)

    header = header_line(s)
    e_run = sgr_run_before(header, "E")
    check("the E header paints the gray header bar", HEADER_BG in e_run, screen)
    check("the E header uses white text", HEADER_FG in e_run, screen)
    check("the E header is not bold", BOLD not in e_run, screen)
    g_run = sgr_run_before(header, "G")
    check("the G header paints the gray header bar", HEADER_BG in g_run, screen)
    check("the G header is bold", BOLD in g_run, screen)

    row5_run = row_header_run(s, 5)
    check("the row 5 header paints the gray header bar", HEADER_BG in row5_run, screen)
    check("the row 5 header is not bold", BOLD not in row5_run, screen)
    row7_run = row_header_run(s, 7)
    check("the row 7 header paints the gray header bar", HEADER_BG in row7_run, screen)
    check("the row 7 header is bold", BOLD in row7_run, screen)
    check("the row 4 header is on screen", s.raw_row(4) != "", screen)
    row4_run = row_header_run(s, 4)
    check(
        "the row 4 header stays plain",
        HEADER_BG not in row4_run and HEADER_FG not in row4_run,
        screen,
    )

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
