"""Rendered-screen acceptance for Esc clearing the search-hit highlight (#202).

The behaviour tests pin the state machine in a `TestBackend`; this drives the
real TUI and checks what a terminal actually paints: `/apple` marks the
non-cursor hit with the dark-green background, `Esc` removes that background
and says the query survives, and `n` paints it again.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/search_highlight.py
"""

import time

# #162 hit background (#005F00) as a 24-bit SGR background.
HIT_BG = "48;2;0;95;0"


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # A1=apple, A2=apple, A3=banana；回 A1 再搜尋。
    s.keys("i")
    s.type("apple")
    s.keys("Enter")
    s.keys("i")
    s.type("apple")
    s.keys("Enter")
    s.keys("i")
    s.type("banana")
    s.keys("Escape")
    s.keys("g", "g")
    s.type("/apple")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("search jumps to the first hit", "Sheet1!A1" in screen.status(), screen)
    check(
        "the non-cursor hit paints the dark-green background",
        HIT_BG in s.screen_ansi(),
        screen,
    )

    # Esc：命中底色消失、游標留在原格、查詢保留（狀態列明說）。
    s.keys("Escape")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "Esc clears the hit background",
        HIT_BG not in s.screen_ansi(),
        screen,
    )
    check(
        "Esc explains that the query survives",
        "已清除命中高亮（查詢保留，n/N 可走訪）" in screen.status(),
        screen,
    )
    check("Esc keeps the cursor on the hit", "Sheet1!A1" in screen.status(), screen)

    # n：高亮回來，走訪到下一個命中。
    s.keys("n")
    time.sleep(0.3)
    screen = s.screen()
    check("n restores the hit background", HIT_BG in s.screen_ansi(), screen)
    check("n walks to the next hit", "Sheet1!A2" in screen.status(), screen)

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
