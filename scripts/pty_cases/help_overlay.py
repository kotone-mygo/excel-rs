"""The ? / :help key directory through a real terminal.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/help_overlay.py

An 80x24 or 70x24 directory clamps its description column, which is the layout
this case pins: the badge falls back to the frame's right edge, the description
truncates with `…`, and `h`/`l` scroll only that column. `startup_sizes()`
declares both sizes, so a bare run (and `--all`) covers them; a wider terminal
lays the badge out after the description instead and its own checks would not
hold, hence no 100x24 run here.

Checks the frame title, the fixed legend, group headers, the badge column,
`gg`/`G`, and the narrow-window `h`/`l` behaviour. `TestBackend` cannot see
truncation, folding or the fixed badge column; this case reads the pane.
"""

import time


def row_with(screen, *needles):
    """First captured line containing every needle, or None."""
    for line in screen.lines:
        if all(needle in line for needle in needles):
            return line
    return None


def entry_row(screen, key):
    """The directory row whose frozen key column is `key`, or None."""
    for line in screen.lines:
        if line.startswith(f"│  {key} "):
            return line
    return None


def g_equals_row(screen):
    """The `g=` directory row (its frozen key column survives h/l)."""
    for line in screen.lines:
        if line.startswith("│  g="):
            return line
    return None


def badge_tail(line):
    """From a row's `V` badge to the right border, or None without a badge."""
    if "V" not in line:
        return None
    return line[line.rindex("V"):]


# Rows whose description has no `V`, so `rindex("V")` is the badge, not `Vim`.
BADGE_KEYS = ("hjkl", "gg", "G", "0", "$", "b")


def startup_sizes():
    """Both narrow sizes: the clamped layout is what this case pins."""
    return [(80, 24), (70, 24)]


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    s.keys("?")
    screen = s.screen()
    text = str(screen)
    check("? opens the key directory", "按鍵綁定一覽" in text, screen)
    check(
        "frame title documents the scroll keys",
        "gg/G 首尾" in (row_with(screen, "按鍵綁定一覽") or ""),
        screen,
    )
    legend = row_with(screen, "只有 .xlsx 與 .csv 能存", "自動暫存每 60 秒")
    check("fixed legend carries the save rule and autosave", legend is not None, screen)
    check(
        "fixed legend explains the V badge",
        row_with(screen, "V＝需 Vim，空白＝開關無關") is not None,
        screen,
    )
    check("group headers use the section marker", row_with(screen, "▍ Normal 導覽") is not None, screen)
    check("first group lists hjkl", row_with(screen, "hjkl", "移動") is not None, screen)
    check(
        "old four-column header is gone",
        row_with(screen, "按鍵 | 動作") is None,
        screen,
    )

    hjkl = entry_row(screen, "hjkl")
    arrows = entry_row(screen, "方向鍵")
    hjkl_tail = badge_tail(hjkl) if hjkl is not None else None
    tails = [
        badge_tail(row)
        for row in (entry_row(screen, key) for key in BADGE_KEYS)
        if row is not None
    ]
    check(
        "hjkl carries a V badge",
        hjkl_tail is not None and hjkl_tail.strip(" │") == "V",
        screen,
    )
    check(
        "switch-independent keys have a blank badge",
        arrows is not None and not arrows.rstrip("│ ").endswith("V"),
        screen,
    )
    check(
        "every Vim-only row in the group shares one badge column",
        len(tails) == len(BADGE_KEYS)
        and all(tail is not None for tail in tails)
        and len(set(tails)) == 1,
        screen,
    )
    check("footer renders", "滾輪捲動" in text, screen)

    # g= is the widest description (Visual group, 14 entries down): j 12
    # brings it into the 20 visible content rows. 80×24 hides 8 columns of it,
    # 70×24 hides 18; scrolling 18 columns covers both (the offset clamps).
    for _ in range(12):
        s.keys("j")
    screen = s.screen()
    g_row = g_equals_row(screen)
    check("narrow window shows the g= row", g_row is not None, screen)
    check("narrow window marks truncation", g_row is not None and "…" in g_row, screen)
    check(
        "truncated tail is hidden before l",
        g_row is not None and "Vim" not in g_row,
        screen,
    )
    check(
        "the key column stays frozen on the left",
        g_row is not None and g_row.lstrip().startswith("│  g="),
        screen,
    )
    check(
        "the g= action stays visible while the description is truncated",
        g_row is not None and "自動適寬" in g_row,
        screen,
    )
    badge_before = badge_tail(g_row) if g_row is not None else None
    for _ in range(18):
        s.keys("l")
    screen = s.screen()
    g_row = g_equals_row(screen)
    check("l reveals the truncated tail", g_row is not None and "不須 Vim" in g_row, screen)
    check(
        "the description starts right after the frozen action column",
        g_row is not None and "自動適寬" in g_row,
        screen,
    )
    check(
        "badge does not move with l",
        badge_before is not None
        and g_row is not None
        and badge_tail(g_row) == badge_before,
        screen,
    )
    for _ in range(20):
        s.keys("h")
    screen = s.screen()
    g_row = g_equals_row(screen)
    check("h returns to the left edge", g_row is not None and "Vim" not in g_row, screen)

    s.keys("g", "g")
    screen = s.screen()
    check("gg returns to the top", row_with(screen, "▍ Normal 導覽") is not None, screen)

    s.keys("G")
    screen = s.screen()
    check(
        "G reaches the recovery group",
        row_with(screen, "當機還原（提示時）") is not None,
        screen,
    )
    check(
        "G reaches the last entry",
        row_with(screen, "recovered.xlsx") is not None,
        screen,
    )

    s.keys("q")
    time.sleep(0.3)
    screen = s.screen()
    check("q closes the overlay", "按鍵綁定一覽" not in str(screen), screen)
    check("closing restores the status line", "[N]" in screen.status(), screen)

    s.keys(":", "h", "e", "l", "p", "Enter")
    screen = s.screen()
    check(":help opens the same directory", "按鍵綁定一覽" in str(screen), screen)
    s.keys("Escape")
    screen = s.screen()
    check("Esc closes the directory", "按鍵綁定一覽" not in str(screen), screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! still leaves the process", not s.running())
