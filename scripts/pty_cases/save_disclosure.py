"""Rendered-screen acceptance for the source save disclosure (#165).

The app seam tests pin the state machine; this pins what a real terminal draws
for a styled, merged workbook: the first `:w` shows the source-capability
disclosure (the rebuild variant) on the status line and leaves the file
untouched, the second `:w` saves, and the rebuilt file keeps the merge, its
anchor text, the value and the formula (#169). The fixture is generated in
`startup_arguments()` so no binary file is committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/save_disclosure.py --size 100x24
"""

import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""
DISCLOSURE = "存檔保留值、公式、合併、填色、字色與對齊；其餘樣式不留。再 :w 確認"
MERGE = '<mergeCell ref="A1:D1"/>'

_STYLES = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<fonts count="1"><font><b/><sz val="11"/><name val="Calibri"/></font></fonts>
<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/></patternFill></fill></fills>
<borders count="1"><border/></borders>
<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
<cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="0" fillId="1" borderId="0" xfId="0" applyFill="1"/></cellXfs>
<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles>
</styleSheet>
"""

_SHEET = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData>
<row r="1"><c r="A1" s="1" t="inlineStr"><is><t>合併標題</t></is></c></row>
<row r="2"><c r="B2"><v>42</v></c><c r="C2"><f>B2*2</f><v>84</v></c></row>
</sheetData>
<mergeCells count="1"><mergeCell ref="A1:D1"/></mergeCells>
</worksheet>
"""


def startup_arguments():
    """Write a styled, merged xlsx before launch and return the binary's argv."""
    global BOOK
    BOOK = support.new_file("excel-rs-pty-rebuild-", ".xlsx")
    support.write_xlsx_with_sheet(BOOK, _SHEET, _STYLES)
    return [BOOK]


def _sheet_part(path):
    with zipfile.ZipFile(path) as archive:
        return archive.read("xl/worksheets/sheet1.xml").decode("utf-8")


def _bytes(path):
    with open(path, "rb") as fixture:
        return fixture.read()


def case(s, check):
    screen = s.wait_ready()
    check("starts in Normal mode", "[N]" in screen.status(), screen)
    check("the styled fixture opens", "已開啟" in screen.status(), screen)
    check("opening does not disclose yet", DISCLOSURE not in screen.status(), screen)
    check("the merged title is visible", screen.cell("A", 1) == "合併標題", screen)
    check("the number is visible", screen.cell("B", 2) == "42", screen)
    check("the formula is evaluated", screen.cell("C", 2) == "84", screen)
    check(
        "the fixture really has a merged range",
        "mergeCell" in _sheet_part(BOOK),
        screen,
    )

    before = _bytes(BOOK)
    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the first :w shows the disclosure", DISCLOSURE in screen.status(), screen)
    check("the disclosure does not save", _bytes(BOOK) == before, screen)
    check("the screen still shows the document", "合併標題" in str(screen), screen)

    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the second :w saves", "已存檔" in screen.status(), screen)
    check("the saved file is a readable xlsx", support.is_readable_xlsx(BOOK), screen)
    saved = _sheet_part(BOOK)
    check("the rebuilt file keeps the merged range", MERGE in saved, screen)
    with zipfile.ZipFile(BOOK) as archive:
        shared = "\n".join(
            archive.read(name).decode("utf-8", "replace")
            for name in archive.namelist()
            if name.endswith(".xml")
        )
    check("the saved file keeps the title", "合併標題" in shared, screen)
    check("the saved file keeps the formula", "<f>B2*2</f>" in shared, screen)
    check("the saved file keeps the value", "<v>42</v>" in saved, screen)

    s.keys(":", "q", "Enter")
    check(":q leaves after the save", s.wait_gone(), s.screen())

    screen = s.start()
    check("the rebuilt file reopens", "已開啟" in screen.status(), screen)
    check("the reopened merge survives", MERGE in _sheet_part(BOOK), screen)
    check("the reopened title survives", screen.cell("A", 1) == "合併標題", screen)
    check("the reopened number survives", screen.cell("B", 2) == "42", screen)
    check("the reopened formula survives", screen.cell("C", 2) == "84", screen)
    check("the reopened file does not disclose until :w", DISCLOSURE not in screen.status(), screen)

    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the first :w of the reopened file discloses", DISCLOSURE in screen.status(), screen)

    s.keys(":", "q", "!", "Enter")
    check(":q! leaves the process", s.wait_gone(), s.screen())
