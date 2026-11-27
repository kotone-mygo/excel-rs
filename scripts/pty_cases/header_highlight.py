"""Rendered-screen acceptance for the column/row header highlight (ADR-0061).

The behaviour tests pin the painted header cells in a `TestBackend`; this drives
the real TUI and checks what a terminal actually paints: the cursor's column
header and row header carry the cursor's blue background, a Visual selection
paints the covered headers yellow with the active end still blue, and the
headers outside the footprint stay plain. It runs at the default wide layout
and at a narrow width, where moving to `G7` scrolls the viewport.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/header_highlight.py
"""

import re
import time

# ratatui's named colours reach the terminal as 256-colour palette entries.
BLUE_BG = "48;5;4"
YELLOW_BG = "48;5;3"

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

    # --- A1 -> C3: the cursor's column and row headers are blue --------------
    s.keys("l", "l", "j", "j")
    time.sleep(0.3)
    screen = s.screen()
    check("the cursor moved to C3", "Sheet1!C3" in screen.status(), screen)

    header = header_line(s)
    check(
        "the C header paints the cursor blue",
        BLUE_BG in sgr_run_before(header, "C"),
        screen,
    )
    check("the B header is on screen", "B" in plain(header), screen)
    check(
        "the B header stays plain",
        BLUE_BG not in sgr_run_before(header, "B")
        and YELLOW_BG not in sgr_run_before(header, "B"),
        screen,
    )
    check(
        "the row 3 header paints the cursor blue",
        BLUE_BG in row_header_run(s, 3),
        screen,
    )
    check("the row 2 header is on screen", s.raw_row(2) != "", screen)
    check(
        "the row 2 header stays plain",
        BLUE_BG not in row_header_run(s, 2) and YELLOW_BG not in row_header_run(s, 2),
        screen,
    )

    # --- A1 -> E5 -> Visual -> G7: selected headers yellow, active end blue --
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
    check(
        "the E header paints the selection yellow",
        YELLOW_BG in sgr_run_before(header, "E"),
        screen,
    )
    check(
        "the G header keeps the cursor blue",
        BLUE_BG in sgr_run_before(header, "G"),
        screen,
    )
    check(
        "the row 5 header paints the selection yellow",
        YELLOW_BG in row_header_run(s, 5),
        screen,
    )
    check(
        "the row 7 header keeps the cursor blue",
        BLUE_BG in row_header_run(s, 7),
        screen,
    )
    check("the row 4 header is on screen", s.raw_row(4) != "", screen)
    check(
        "the row 4 header stays plain",
        BLUE_BG not in row_header_run(s, 4) and YELLOW_BG not in row_header_run(s, 4),
        screen,
    )

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
