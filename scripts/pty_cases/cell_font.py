"""Rendered-screen acceptance for cell font colour (#201 / ADR-0049).

The behaviour tests pin the semantics in a `TestBackend`; this drives the real
TUI and checks what a terminal actually paints: the font colour reaches the
cell as an SGR foreground, the cursor hint keeps the colour instead of
replacing it (reverse is added on top of the same foreground), the selection
underlines the text without dropping the colour, the Insert text cursor
stays a white block while the editing cell keeps its font colour, and the
overflow continuation paints the source's colour in the borrowed cell
(ADR-0059).

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/cell_font.py
"""

import re
import time

# `:fg red` 的預設 RGB（#C00000），SGR 前景色的參數序列。
RED_FG = "38;2;192;0;0"
# `:fg blue` 的預設 RGB（#0070C0）。
BLUE_FG = "38;2;0;112;192"


SGR = re.compile(r"\x1b\[([0-9;]*)m")


def sgr_run_before(raw: str, text: str) -> str:
    """The contiguous run of SGR sequences immediately before `text`."""
    for match in re.finditer(re.escape(text), raw):
        run = re.search(r"((?:\x1b\[[0-9;]*m)+)$", raw[: match.start()])
        if run is not None:
            return run.group(1)
    return ""


def sgr_params(run: str) -> set[str]:
    return {
        param
        for sequence in SGR.findall(run)
        for param in sequence.split(";")
        if param
    }


def is_reversed(run: str) -> bool:
    return "7" in sgr_params(run)


def is_underlined(run: str) -> bool:
    return "4" in sgr_params(run)


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)

    # --- A1 字色：狀態列、文字與畫面前景 ------------------------------------
    s.keys("i")
    s.type("done")
    s.keys("Escape")
    s.keys(":")
    s.type("fg red")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("font reports 已設字色 A1", "已設字色 A1" in screen.status(), screen)
    check("A1 keeps its text", screen.cell("A", 1) == "done", screen)

    # 游標移開：文字用明設前景色，沒有任何反白。
    s.keys("j")
    s.keys("j")
    time.sleep(0.3)
    run = sgr_run_before(s.screen_ansi(), "done")
    check("the coloured cell paints a red foreground", RED_FG in run, s.screen())
    check("a plain coloured cell is not reversed", not is_reversed(run), s.screen())

    # 游標移回：反白提示疊在同一個前景上，不是蓋掉它。
    s.keys("k")
    s.keys("k")
    time.sleep(0.3)
    screen = s.screen()
    check("cursor reports A1", "Sheet1!A1" in screen.status(), screen)
    run = sgr_run_before(s.screen_ansi(), "done")
    check("the cursor keeps the font colour", RED_FG in run, screen)
    check("the cursor adds reverse on top of the colour", is_reversed(run), screen)

    # --- Insert 的文字游標仍看得見 ------------------------------------------
    # 字色格的游標提示是 REVERSED；編輯格只留字色，游標是白底方塊，方塊自
    # 己的前景優先。
    s.keys("i")
    s.type("x")
    time.sleep(0.3)
    screen = s.screen()
    check("Insert shows the typed text", screen.cell("A", 1).startswith("x"), screen)
    row = next(
        (line for line in s.screen_ansi().splitlines() if line.startswith("│1")),
        "",
    )
    check("the text cursor is a white block", "48;5;15" in row, screen)
    check("the editing cell keeps the font colour", RED_FG in row, screen)
    check(
        "the editing cell carries no reverse hint",
        not any("7" in params.split(";") for params in SGR.findall(row)),
        screen,
    )
    s.keys("Escape")
    time.sleep(0.3)

    # --- 選取矩形：下線提示不蓋掉字色 --------------------------------------
    s.keys("g", "g")
    s.keys("j")
    s.keys("i")
    s.type("two")
    s.keys("Escape")
    s.keys("g", "g")
    s.keys("v")
    s.keys("j")
    time.sleep(0.3)
    s.keys(":")
    s.type("fg #0070C0")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("the selection reports 已設字色 A1:A2", "已設字色 A1:A2" in screen.status(), screen)
    check("success leaves Visual", "[N]" in screen.status(), screen)

    # 重新選取、不執行命令：選取以 BOLD + UNDERLINED 提示，字色仍在。
    s.keys("g", "g")
    s.keys("v")
    s.keys("j")
    time.sleep(0.3)
    run = sgr_run_before(s.screen_ansi(), "xdone")
    check("the selected cell keeps the blue font colour", BLUE_FG in run, s.screen())
    check("the selected cell is underlined", is_underlined(run), s.screen())
    check("the selected cell is not reversed", not is_reversed(run), s.screen())

    # --- 溢出的續格沿用來源字色（ADR-0059） --------------------------------
    # A5 放 36 個字母（欄寬 12）：B5 是續格，畫的是 A5 的文字，前景跟著 A5。
    s.keys("Escape")
    s.keys("g", "g")
    s.keys("j", "j", "j", "j")
    s.keys("i")
    s.type("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ")
    s.keys("Escape")
    s.keys(":")
    s.type("fg red")
    s.keys("Enter")
    s.keys("j")
    time.sleep(0.3)
    screen = s.screen()
    check(
        "the spilling source keeps its head",
        screen.cell("A", 5).startswith("0123456789AB"),
        screen,
    )
    check("the continuation reaches B5", screen.cell("B", 5) == "CDEFGHIJKLMN", screen)
    run = sgr_run_before(s.screen_ansi(), "CDEFGHIJKLMN")
    check("the continuation paints the source font colour", RED_FG in run, screen)
    check("the continuation is not reversed", not is_reversed(run), screen)

    # 回到清除段期待的狀態：Visual A1:A2。
    s.keys("g", "g")
    s.keys("v")
    s.keys("j")
    time.sleep(0.3)

    # --- 清除與乾淨離開 ------------------------------------------------------
    s.keys(":")
    s.type("fg none")
    s.keys("Enter")
    time.sleep(0.3)
    screen = s.screen()
    check("clearing reports 已清除字色 A1:A2", "已清除字色 A1:A2" in screen.status(), screen)

    s.keys(":")
    s.keys("q", "!", "Enter")
    time.sleep(0.5)
    check(":q! leaves the process", not s.running())
