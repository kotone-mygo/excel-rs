"""Rendered-screen acceptance for merged regions (#167, ADR-0038).

The Harness and screen tests pin the display and navigation contracts; this
drives the real terminal with a workbook that has both a multi-column merge
(`A1:C1`) and a multi-row merge (`A3:A6`): the anchor text is drawn once and
clipped, the covered cells stay blank, the cursor snaps to anchors and skips
whole regions, the status line names the full range, and `:w` -> reopen keeps
the merges and anchor values on disk. The fixture is generated in
`startup_arguments()` so no binary file is committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py --size 100x24 scripts/pty_cases/merged_regions.py
"""

import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""
WARNING = "存檔保留值、公式與合併；樣式、圖表、隱藏工作表不保留。再 :w 確認"
COLUMN_MERGE = '<mergeCell ref="A1:C1"/>'
ROW_MERGE = '<mergeCell ref="A3:A6"/>'

_SHEET = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>跨欄標題</t></is></c></row>
<row r="2"><c r="B2"><v>42</v></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>縱向標題</t></is></c></row>
</sheetData>
<mergeCells count="2"><mergeCell ref="A1:C1"/><mergeCell ref="A3:A6"/></mergeCells>
</worksheet>
"""


def startup_arguments():
    """Write a workbook with one column and one row merge, then return argv."""
    global BOOK
    BOOK = support.new_file("excel-rs-pty-merges-", ".xlsx")
    support.write_xlsx_with_sheet(BOOK, _SHEET)
    return [BOOK]


def _sheet_part(path):
    with zipfile.ZipFile(path) as archive:
        return archive.read("xl/worksheets/sheet1.xml").decode("utf-8")


def _shared_xml(path):
    with zipfile.ZipFile(path) as archive:
        return "\n".join(
            archive.read(name).decode("utf-8", "replace")
            for name in archive.namelist()
            if name.endswith(".xml")
        )


def _bytes(path):
    with open(path, "rb") as fixture:
        return fixture.read()


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check("the merged fixture opens", "已開啟" in screen.status(), screen)
    check("opening does not warn yet", WARNING not in screen.status(), screen)
    check(
        "the cursor starts on the merged anchor and shows the whole range",
        "Sheet1!A1:C1" in screen.status(),
        screen,
    )

    # Display contract: each anchor is drawn exactly once, covered cells blank.
    check("the column anchor is drawn once", str(screen).count("跨欄標題") == 1, screen)
    check("the column merge starts at A1", screen.cell("A", 1) == "跨欄標題", screen)
    check("the covered cell B1 is blank", screen.cell("B", 1) == "", screen)
    check("the covered cell C1 is blank", screen.cell("C", 1) == "", screen)
    check("the row anchor is drawn once", str(screen).count("縱向標題") == 1, screen)
    check("the row merge starts at A3", screen.cell("A", 3) == "縱向標題", screen)
    for row in (4, 5, 6):
        check(f"the covered row A{row} is blank", screen.cell("A", row) == "", screen)
    check("a plain cell beside the merges is unaffected", screen.cell("B", 2) == "42", screen)

    # Navigation: leaving an anchor skips the region, arriving from the far
    # side or on a covered cell snaps back to the anchor.
    s.keys("l")
    screen = s.screen()
    check(
        "moving right from A1:C1 skips the region to D1",
        "Sheet1!D1" in screen.status(),
        screen,
    )

    s.keys("h")
    screen = s.screen()
    check(
        "moving left from the far side snaps to the anchor",
        "Sheet1!A1:C1" in screen.status(),
        screen,
    )

    s.keys("$")
    screen = s.screen()
    check(
        "`$` onto a covered cell snaps to the anchor",
        "Sheet1!A1:C1" in screen.status(),
        screen,
    )

    s.keys("j", "j")
    screen = s.screen()
    check(
        "moving down to the row merge shows the whole range",
        "Sheet1!A3:A6" in screen.status(),
        screen,
    )

    s.keys("j")
    screen = s.screen()
    check(
        "moving down from A3:A6 skips the covered rows to A7",
        "Sheet1!A7" in screen.status(),
        screen,
    )

    s.keys("k")
    screen = s.screen()
    check(
        "moving up from below the row merge snaps to its anchor",
        "Sheet1!A3:A6" in screen.status(),
        screen,
    )

    # Auto-fit now lets a merged anchor size the columns it spans (#176):
    # lengthen the row anchor past the 12-column default, then fit it with `g=`.
    long_title = "縱向標題合併適寬測試"  # 10 CJK glyphs = 20 display columns
    s.keys("a")
    s.type("合併適寬測試")
    s.keys("Escape")
    screen = s.screen()
    check(
        "the lengthened row anchor is clipped before g=",
        long_title not in str(screen),
        screen,
    )
    check(
        "only the first 12 display columns of the row anchor show",
        screen.cell("A", 3) == "縱向標題合併",
        screen,
    )

    # The cursor column also touches the A1:C1 merge, so both merges contribute
    # target columns: A grows to the row anchor (20) and B refits to B2's "42".
    s.keys("g", "=")
    screen = s.screen()
    check(
        "g= reports every changed column as one command",
        "自動適寬 2 欄" in screen.status(),
        screen,
    )
    check(
        "g= shows the whole row anchor",
        str(screen).count(long_title) == 1,
        screen,
    )
    check(
        "the fitted row anchor fills its column",
        screen.cell("A", 3) == long_title,
        screen,
    )
    for row in (4, 5, 6):
        check(
            f"the covered row A{row} stays blank after g=",
            screen.cell("A", row) == "",
            screen,
        )

    # `:w` is two-step for a loaded workbook; the second one writes.
    before = _bytes(BOOK)
    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the first :w shows the rebuild warning", WARNING in screen.status(), screen)
    check("the warning does not save", _bytes(BOOK) == before, screen)

    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the second :w saves", "已存檔" in screen.status(), screen)
    check("the saved file is a readable xlsx", support.is_readable_xlsx(BOOK), screen)
    saved = _sheet_part(BOOK)
    shared = _shared_xml(BOOK)
    check("the saved file keeps the column merge", COLUMN_MERGE in saved, screen)
    check("the saved file keeps the row merge", ROW_MERGE in saved, screen)
    check("the saved file keeps the column anchor", "跨欄標題" in shared, screen)
    check("the saved file keeps the row anchor", long_title in shared, screen)
    check("the covered cell B1 is not written", '<c r="B1"' not in saved, screen)
    check("the covered cell C1 is not written", '<c r="C1"' not in saved, screen)
    for row in (4, 5, 6):
        check(
            f"the covered cell A{row} is not written",
            f'<c r="A{row}"' not in saved,
            screen,
        )

    s.keys(":", "q", "Enter")
    check(":q leaves after the save", s.wait_gone(), s.screen())

    # Reopen the file from disk and compare the merges and values again.
    screen = s.start()
    check("the saved file reopens", "已開啟" in screen.status(), screen)
    check(
        "the reopened cursor still reports the column range",
        "Sheet1!A1:C1" in screen.status(),
        screen,
    )
    check("the reopened column anchor survives", screen.cell("A", 1) == "跨欄標題", screen)
    check("the reopened column merge is still clipped", screen.cell("B", 1) == "", screen)
    check(
        "the reopened row anchor survives and is clipped to the default width",
        screen.cell("A", 3) == "縱向標題合併" and long_title not in str(screen),
        screen,
    )
    check("the reopened covered rows stay blank", screen.cell("A", 4) == "", screen)

    s.keys("j", "j")
    screen = s.screen()
    check(
        "the reopened row merge still shows its whole range",
        "Sheet1!A3:A6" in screen.status(),
        screen,
    )
    check("the reopened merge is still on disk", ROW_MERGE in _sheet_part(BOOK), screen)

    s.keys(":", "q", "!", "Enter")
    check(":q! leaves the process", s.wait_gone(), s.screen())
