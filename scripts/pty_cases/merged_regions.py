"""Rendered-screen acceptance for merged regions (#167, ADR-0038).

The Harness and screen tests pin the display and navigation contracts; this
drives the real terminal with a workbook that has both a multi-column merge
(`A1:C1`) and a multi-row merge (`A3:A6`): the anchor text is drawn once and
clipped, the covered cells stay blank, the cursor snaps to anchors and skips
whole regions, the status line names the full range, and `:w` -> reopen keeps
the merges and anchor values on disk. `:e` then opens a second generated
workbook whose wrapped `A1:B3` merge pins per-row band allocation (the first
lines land on the upper rows) and whose taller `A7:B11` merge pins the rows
that stay blank when the lines run out; `:w` and reopen keep that layout. Both
fixtures are generated in `startup_arguments()` so no binary file is committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py --size 100x24 scripts/pty_cases/merged_regions.py
"""

import os
import sys
import time
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""
SECOND_BOOK = ""
WARNING = "存檔保留值、公式、合併、填色、字色與對齊；其餘樣式不留。再 :w 確認"
COLUMN_MERGE = '<mergeCell ref="A1:C1"/>'
ROW_MERGE = '<mergeCell ref="A3:A6"/>'
WRAPPED_MERGE = '<mergeCell ref="A1:B3"/>'
SHORT_MERGE = '<mergeCell ref="A7:B11"/>'

# 98 ASCII glyphs over a 24-column merge: five band lines of 24, 24, 24, 24
# and 2 columns; three rows get 2, 2 and 1 display lines. ASCII keeps
# `Screen.cell`'s display-x slicing aligned with its Python string slicing.
WRAPPED_TEXT = (
    "cross-row-display-puts-anchor-text-on-the-first-upper-rows-and-leaves-"
    "the-lower-covered-rows-blank"
)
WRAPPED_LINES = [
    WRAPPED_TEXT[start : start + 24] for start in range(0, len(WRAPPED_TEXT), 24)
]

# 32 ASCII glyphs over the same width: two band lines, so the five-row merge
# runs out of text after row 8 and rows 9-11 stay blank.
SHORT_TEXT = "short-anchor-lines-run-out-early"
SHORT_LINES = [
    SHORT_TEXT[start : start + 24] for start in range(0, len(SHORT_TEXT), 24)
]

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

# A separate workbook for the wrapped cross-row case: extending `_SHEET` next
# to the existing merges would change the `g=` column count and the
# "drawn once" assertions.
_WRAPPED_SHEET = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>{WRAPPED_TEXT}</t></is></c></row>
<row r="7"><c r="A7" t="inlineStr"><is><t>{SHORT_TEXT}</t></is></c></row>
</sheetData>
<mergeCells count="2"><mergeCell ref="A1:B3"/><mergeCell ref="A7:B11"/></mergeCells>
</worksheet>
"""


def startup_arguments():
    """Write both workbooks, returning argv for the single-line fixture."""
    global BOOK, SECOND_BOOK
    BOOK = support.new_file("excel-rs-pty-merges-", ".xlsx")
    support.write_xlsx_with_sheet(BOOK, _SHEET)
    SECOND_BOOK = support.new_file("excel-rs-pty-wrapped-merges-", ".xlsx")
    support.write_xlsx_with_sheet(SECOND_BOOK, _WRAPPED_SHEET)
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


def _wait_status(session, marker, timeout=5.0):
    """Capture screens until the status line names `marker`, then return it."""
    deadline = time.time() + timeout
    screen = session.screen()
    while marker not in screen.status() and time.time() < deadline:
        time.sleep(0.05)
        screen = session.screen()
    return screen


def _row_lines(screen, number):
    """Every rendered physical line of the data row with this 1-based number.

    `Screen.row` returns only the numbered first line; a row whose band holds
    several display lines has unnumbered continuation lines after it.
    """
    prefix = f"│{number}"
    start = None
    for index, line in enumerate(screen.lines):
        if not line.startswith(prefix):
            continue
        if not line[len(prefix) : len(prefix) + 1].isdigit():
            start = index
            break
    if start is None:
        return []
    found = [screen.lines[start]]
    for line in screen.lines[start + 1 :]:
        if line.startswith("│") and line[1:2].isdigit():
            break
        found.append(line)
    return found


def _line_cell(screen, line, column):
    """`Screen.cell` for an arbitrary physical line, continuations included."""
    columns = screen.columns()
    start = columns[column]
    later = sorted(x for x in columns.values() if x > start)
    return line[start : later[0] if later else start + 12].strip()


def _check_band_row(screen, check, when, number, band_lines):
    """Assert one data row's numbered first line and its continuation lines."""
    first = band_lines[0]
    check(
        f"{when}: A{number} carries the first band line",
        screen.cell("A", number) == first[:12],
        screen,
    )
    check(
        f"{when}: B{number} carries the first band line",
        screen.cell("B", number) == first[12:],
        screen,
    )
    physical = _row_lines(screen, number)
    check(
        f"{when}: row {number} takes {len(band_lines)} display line(s)",
        len(physical) == len(band_lines),
        screen,
    )
    for offset, expected in enumerate(band_lines[1:], start=1):
        if offset >= len(physical):
            check(f"{when}: row {number} has band line {offset + 1}", False, screen)
            continue
        line = physical[offset]
        check(
            f"{when}: A{number} carries band line {offset + 1}",
            _line_cell(screen, line, "A") == expected[:12],
            screen,
        )
        check(
            f"{when}: B{number} carries band line {offset + 1}",
            _line_cell(screen, line, "B") == expected[12:],
            screen,
        )


def _check_wrapped_layout(screen, check, when):
    """Assert the rendered cross-row distribution of both wrapped merges."""
    check(
        f"{when}: the cursor is on the wrapped A1:B3 merge",
        "Sheet1!A1:B3" in screen.status(),
        screen,
    )
    check(f"{when}: W reports wrapping on", "自動換行已開啟" in screen.status(), screen)
    check(
        f"{when}: the wrapped anchor is not drawn as one line",
        WRAPPED_TEXT not in str(screen),
        screen,
    )
    _check_band_row(screen, check, when, 1, WRAPPED_LINES[0:2])
    _check_band_row(screen, check, when, 2, WRAPPED_LINES[2:4])
    _check_band_row(screen, check, when, 3, WRAPPED_LINES[4:5])
    # Rows 4-6 sit between the two merges: ordinary blank rows, not covered
    # cells of either region. A1:B3 ends at row 3; A7:B11 starts at row 7.
    for row in (4, 5, 6):
        check(
            f"{when}: the row {row} below the A1:B3 merge stays blank",
            screen.cell("A", row) == "" and screen.cell("B", row) == "",
            screen,
        )
    _check_band_row(screen, check, when, 7, SHORT_LINES[0:1])
    _check_band_row(screen, check, when, 8, SHORT_LINES[1:2])
    for row in (9, 10, 11):
        check(
            f"{when}: the covered row {row} below the short lines stays blank",
            screen.cell("A", row) == "" and screen.cell("B", row) == "",
            screen,
        )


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

    # Width sharing (ADR-0038 revision 2026-11-24): `>` on a merged anchor takes
    # one step in every column of the region, not only in A; `<` takes it back.
    # Column-header offsets carry the proof: B moves by A's step, C by A+B's,
    # D by the whole region's.
    before = screen.columns()
    s.keys(">")
    screen = _wait_status(s, "合併欄寬 39")
    widened = screen.columns()
    check(
        "`>` widens every column of the merge by one",
        (
            widened["B"] - before["B"],
            widened["C"] - before["C"],
            widened["D"] - before["D"],
        )
        == (1, 2, 3),
        screen,
    )
    s.keys("<")
    screen = _wait_status(s, "合併欄寬 36")
    check("`<` takes the same step back", screen.columns() == before, screen)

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

    # Cross-row display (#179, ADR-0039): `:e` a second workbook so the
    # single-line fixtures above keep their column counts and drawn-once
    # assertions. `W` turns both wrapped multi-row anchors into band slices.
    s.type(f":e {SECOND_BOOK}")
    s.keys("Enter")
    screen = _wait_status(s, os.path.basename(SECOND_BOOK))
    check(
        "the wrapped fixture opens with :e",
        "已開啟" in screen.status() and os.path.basename(SECOND_BOOK) in screen.status(),
        screen,
    )
    s.keys("W")
    screen = _wait_status(s, "自動換行已開啟")
    _check_wrapped_layout(screen, check, "wrapped")

    # The same two-step `:w`, then reopen from disk: the layout must survive.
    wrapped_before = _bytes(SECOND_BOOK)
    s.keys(":", "w", "Enter")
    screen = s.screen()
    check(
        "the first :w on the wrapped fixture shows the rebuild warning",
        WARNING in screen.status(),
        screen,
    )
    check(
        "the wrapped fixture warning does not save",
        _bytes(SECOND_BOOK) == wrapped_before,
        screen,
    )

    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the second :w saves the wrapped fixture", "已存檔" in screen.status(), screen)
    check(
        "the wrapped saved file is a readable xlsx",
        support.is_readable_xlsx(SECOND_BOOK),
        screen,
    )
    wrapped_saved = _sheet_part(SECOND_BOOK)
    wrapped_shared = _shared_xml(SECOND_BOOK)
    check(
        "the saved wrapped file keeps the A1:B3 merge",
        WRAPPED_MERGE in wrapped_saved,
        screen,
    )
    check(
        "the saved wrapped file keeps the A7:B11 merge",
        SHORT_MERGE in wrapped_saved,
        screen,
    )
    check(
        "the saved wrapped file keeps the wrapped anchor value",
        WRAPPED_TEXT in wrapped_shared,
        screen,
    )
    check(
        "the saved wrapped file keeps the short anchor value",
        SHORT_TEXT in wrapped_shared,
        screen,
    )
    for ref in ("B1", "A2", "B2", "A3", "B3", "A8", "B8", "A11", "B11"):
        check(
            f"the covered cell {ref} is not written",
            f'<c r="{ref}"' not in wrapped_saved,
            screen,
        )

    s.keys(":", "q", "Enter")
    check(":q leaves the wrapped fixture after the save", s.wait_gone(), s.screen())

    # The process starts on the first fixture again; open the saved wrapped
    # workbook from disk and re-check the distribution after a fresh `W`.
    screen = s.start()
    s.type(f":e {SECOND_BOOK}")
    s.keys("Enter")
    screen = _wait_status(s, os.path.basename(SECOND_BOOK))
    check(
        "the wrapped fixture reopens from disk",
        "已開啟" in screen.status() and os.path.basename(SECOND_BOOK) in screen.status(),
        screen,
    )
    s.keys("W")
    screen = _wait_status(s, "自動換行已開啟")
    _check_wrapped_layout(screen, check, "reopened")
    check(
        "the reopened wrapped merge is still on disk",
        WRAPPED_MERGE in _sheet_part(SECOND_BOOK),
        screen,
    )

    s.keys(":", "q", "!", "Enter")
    check(":q! leaves the process", s.wait_gone(), s.screen())
