"""Rendered-screen acceptance for the edit pane (ADR-0058).

The behaviour tests pin the pane's geometry in a `TestBackend`; this drives the
real TUI and checks what a terminal actually paints: with wrap off the buffer
runs over a blocking neighbour to the visible right edge, with wrap on it wraps
at the column width and still covers the rows below, a hard newline grows the
row it sits in, and a frozen column is a hard edge the pane never crosses.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/edit_pane.py
"""

import time

# 30 characters against a 12-column grid: three display chunks.
TEXT = "0123456789" * 3
CHUNKS = (TEXT[0:12], TEXT[12:24], TEXT[24:])


def _line_with(screen, text):
    """Physical line index of the first line containing `text`, or None."""
    for index, line in enumerate(screen.lines):
        if text in line:
            return index
    return None


def _x(line, text):
    """Character index of `text` in a captured line; ASCII cells only."""
    return line.index(text)


def case(s, check):
    s.wait_ready()
    # B1 is a blocking neighbour: with wrap off the pane must paint over it.
    s.keys("l")
    s.keys("i")
    s.type("BBB")
    s.keys("Escape")
    time.sleep(0.3)
    s.keys("g", "g")
    s.keys("0")

    # --- wrap off: the buffer runs over the neighbour to the visible edge ----
    s.keys("i")
    s.type(TEXT)
    time.sleep(0.4)
    screen = s.screen()
    row = screen.row(1) or ""
    check("the buffer paints over the blocking neighbour", "BBB" not in row, screen)
    check(
        "the pane paints the whole buffer across the neighbour",
        all(chunk in row for chunk in CHUNKS),
        screen,
    )
    s.keys("Escape")
    time.sleep(0.3)
    s.keys("u")
    time.sleep(0.3)

    # --- wrap on: the pane wraps at the column width, covering rows below ----
    s.keys("W")
    time.sleep(0.2)
    s.keys("i")
    s.type(TEXT)
    time.sleep(0.4)
    screen = s.screen()
    first = screen.row(1) or ""
    check("wrap-on keeps the neighbour visible", "BBB" in first, screen)
    check("wrap-on paints the column's first slice", CHUNKS[0] in first, screen)
    index = _line_with(screen, CHUNKS[1])
    second = screen.lines[index] if index is not None else ""
    check(
        "the continuation restarts at the edit column",
        index is not None and _x(second, CHUNKS[1]) == _x(first, CHUNKS[0]),
        screen,
    )
    check(
        "the continuation takes a display line of the same row",
        second.startswith("│ "),
        screen,
    )
    s.keys("Escape")
    time.sleep(0.3)
    s.keys("u")
    time.sleep(0.3)
    s.keys("W")
    time.sleep(0.2)

    # --- a hard newline grows the row it sits in -----------------------------
    s.keys("g", "g")
    s.keys("0")
    s.keys("i")
    s.type("aa")
    s.keys("C-j")
    s.type("bb")
    time.sleep(0.4)
    screen = s.screen()
    first = screen.row(1) or ""
    index = _line_with(screen, "bb")
    second = screen.lines[index] if index is not None else ""
    check("the first line stays in row 1", "aa" in first, screen)
    check(
        "the hard newline opens a second display line of the same row",
        index is not None and second.startswith("│ "),
        screen,
    )
    check("the next row follows the grown one", (screen.row(2) or "").startswith("│2"), screen)
    s.keys("Escape")
    time.sleep(0.3)
    check(
        "confirming keeps both lines",
        "aa" in (s.screen().row(1) or "") and _line_with(s.screen(), "bb") is not None,
        s.screen(),
    )
    s.keys("u")
    time.sleep(0.3)

    # --- a frozen column is a hard edge --------------------------------------
    s.keys("g", "g")
    s.keys("0")
    s.keys("l")
    s.type(":freeze")
    s.keys("Enter")
    time.sleep(0.3)
    s.keys("g", "g")
    s.keys("0")
    s.keys("i")
    s.type(TEXT)
    time.sleep(0.4)
    screen = s.screen()
    header = screen.lines[1] if len(screen.lines) > 1 else ""
    border = header.find("│")
    divider = header.find("│", border + 1) if border >= 0 else -1
    placed = [(_line_with(screen, chunk), chunk) for chunk in CHUNKS]
    check("the frozen pane shows every slice", all(i is not None for i, _ in placed), screen)
    check(
        "the pane never crosses the frozen divider",
        divider > 0
        and all(screen.lines[i].index(chunk) < divider for i, chunk in placed if i is not None),
        screen,
    )
    check(
        "the pane covers the rows below without losing their numbers",
        (screen.row(2) or "").startswith("│2")
        and (screen.row(3) or "").startswith("│3")
        and CHUNKS[1] in (screen.row(2) or "")
        and CHUNKS[2] in (screen.row(3) or ""),
        screen,
    )
    s.keys("Escape")
    time.sleep(0.3)
    s.type(":freeze off")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("freeze off restores the plain pane edge", "已取消凍結" in screen.status(), screen)
    s.type(":q!")
    s.keys("Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running(), screen)
