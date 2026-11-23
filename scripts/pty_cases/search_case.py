"""Rendered-screen acceptance for search case sensitivity (ADR-0027, #122).

The behaviour tests pin the toggle logic; this pins what the terminal draws:
the `[aa]`/`[Aa]` indicator, the `(aa) 1/3` hit message and the `Alt+C` help row.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/search_case.py
"""

import time


def startup_size():
    """The documented acceptance width for this case."""
    return (120, 90)


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # A1=Apple, A2=apple, A3=APPLE，游標回 A1（Insert 的 Enter 確認後回 Normal）。
    s.keys("i")
    s.type("Apple")
    s.keys("Enter")
    s.keys("i")
    s.type("apple")
    s.keys("Enter")
    s.keys("i")
    s.type("APPLE")
    s.keys("Escape")
    s.keys("g", "g")
    screen = s.screen()
    check("fixture renders Apple", screen.cell("A", 1) == "Apple", screen)
    check("fixture renders APPLE", screen.cell("A", 3) == "APPLE", screen)

    # 預設不敏感：輸入列右端 `[aa]`，Enter 後三格皆命中。
    s.type("/apple")
    screen = s.screen()
    check("search input shows [aa] by default", "[aa]" in str(screen), screen)
    s.keys("Enter")
    screen = s.screen()
    check("Enter jumps to the first insensitive hit", "Sheet1!A1" in screen.status(), screen)
    check(
        "hit message marks (aa) and 1/3",
        "(aa)" in screen.status() and "1/3" in screen.status(),
        screen,
    )

    # Normal Alt+C：以已提交查詢立即重算，敏感模式只剩 A2。
    s.keys("M-c")
    screen = s.screen()
    check("Normal Alt+C refinds to A2", "Sheet1!A2" in screen.status(), screen)
    check(
        "Normal Alt+C reports (Aa) 1/1",
        "(Aa)" in screen.status() and "1/1" in screen.status(),
        screen,
    )

    # 輸入內 Alt+C 只翻指示；Esc 後模式保留，`n` 立刻用新模式。
    s.type("/APP")
    screen = s.screen()
    check("search input shows [Aa] while sensitive", "[Aa]" in str(screen), screen)
    s.keys("M-c")
    screen = s.screen()
    check("Alt+C in input flips indicator to [aa]", "[aa]" in str(screen), screen)
    s.keys("Escape")
    screen = s.screen()
    check("Esc cancels search input", "[N]" in screen.status(), screen)
    s.keys("n")
    screen = s.screen()
    check(
        "n uses the new insensitive mode",
        "Sheet1!A3" in screen.status() and "(aa) 3/3" in screen.status(),
        screen,
    )

    # `:set case on` 只設定不重跳。
    s.type(":set case on")
    s.keys("Enter")
    screen = s.screen()
    check(":set case on reports 大小寫敏感：開", "大小寫敏感：開" in screen.status(), screen)
    check(":set case on leaves the cursor alone", "Sheet1!A3" in screen.status(), screen)

    # 120×90 一覽：全量 95 行超出可見 87 行；多按幾次讓夾取停到底，
    # 才看到最後的命令區條目（不把捲動上限寫死，之後目錄再加條目也不怕）。
    s.keys("?")
    for _ in range(40):
        s.keys("j")
    time.sleep(0.3)
    screen = s.screen()
    check("help overlay lists Alt+C", "Alt+C" in str(screen), screen)
    check("help overlay describes the toggle", "大小寫切換" in str(screen), screen)
    s.keys("Escape")

    s.keys(":", "q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
