"""Rendered-screen acceptance for the source save disclosure (#165).

The app seam tests pin the state machine; this pins what a real terminal draws
for a styled, merged workbook: the first `:w` shows the source-capability
disclosure (the rebuild variant) on the status line and leaves the file
untouched, the second `:w` saves, and the rebuilt file keeps the merge, its
anchor text, the value, the formula, the fill and the font colour (#169,
#200, #201). A `:w <path>` copy repeats the same two-step disclosure and the
copy on disk carries the same content. The fixture is generated in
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

# fixture 明設的樣式，不是 `:fg`／`:bg` 的預設色盤：字色 #FF0000、填色 #FFFF00。
FONT_RGB = (255, 0, 0)
FILL_RGB = (255, 255, 0)


def _argb(rgb):
    """(r, g, b) → 8-digit ARGB，xlsx 的顏色表示。"""
    red, green, blue = rgb
    return f"FF{red:02X}{green:02X}{blue:02X}"


def _sgr(prefix, rgb):
    """(r, g, b) → SGR 參數，例如 38;2;255;0;0。"""
    red, green, blue = rgb
    return f"{prefix};2;{red};{green};{blue}"


FONT_FG = _sgr(38, FONT_RGB)
FILL_BG = _sgr(48, FILL_RGB)

_STYLES = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<fonts count="2"><font><b/><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><color rgb="{_argb(FONT_RGB)}"/><name val="Calibri"/></font></fonts>
<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="solid"><fgColor rgb="{_argb(FILL_RGB)}"/></patternFill></fill></fills>
<borders count="1"><border/></borders>
<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
<cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="1" borderId="0" xfId="0" applyFill="1" applyFont="1"/></cellXfs>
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


def _part(path, name):
    with zipfile.ZipFile(path) as archive:
        return archive.read(name).decode("utf-8")


def _all_xml(path):
    with zipfile.ZipFile(path) as archive:
        return "\n".join(
            archive.read(name).decode("utf-8", "replace")
            for name in archive.namelist()
            if name.endswith(".xml")
        )


def _bytes(path):
    with open(path, "rb") as fixture:
        return fixture.read()


def _w_path(session, path):
    """Run one `:w <path>` command; the save-as target is typed literally."""
    session.keys(":", "w", " ")
    session.type(path)
    session.keys("Enter")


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
        "mergeCell" in _part(BOOK, "xl/worksheets/sheet1.xml"),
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
    saved = _part(BOOK, "xl/worksheets/sheet1.xml")
    check("the rebuilt file keeps the merged range", MERGE in saved, screen)
    check("the saved file keeps the title", "合併標題" in _all_xml(BOOK), screen)
    check("the saved file keeps the formula", "<f>B2*2</f>" in _all_xml(BOOK), screen)
    check("the saved file keeps the value", "<v>42</v>" in saved, screen)
    styles = _part(BOOK, "xl/styles.xml")
    check("the saved file keeps the fill", _argb(FILL_RGB) in styles, screen)
    check("the saved file keeps the font colour", _argb(FONT_RGB) in styles, screen)

    s.keys(":q", "Enter")
    check(":q leaves after the save", s.wait_gone(), s.screen())

    screen = s.start()
    check("the rebuilt file reopens", "已開啟" in screen.status(), screen)
    check("the reopened merge survives", MERGE in _part(BOOK, "xl/worksheets/sheet1.xml"), screen)
    check("the reopened title survives", screen.cell("A", 1) == "合併標題", screen)
    check("the reopened number survives", screen.cell("B", 2) == "42", screen)
    check("the reopened formula survives", screen.cell("C", 2) == "84", screen)
    styled = s.styled_screen()
    style = styled.cell_style("A", 1)
    check("the reopened fill paints", style.bg == FILL_BG, styled)
    check("the reopened font colour paints", style.fg == FONT_FG, styled)
    check("the reopened file does not disclose until :w", DISCLOSURE not in screen.status(), screen)

    copy = support.new_file("excel-rs-pty-copy-", ".xlsx")
    copy_before = _bytes(copy)
    _w_path(s, copy)
    screen = s.screen()
    check("the first :w as a copy shows the disclosure", DISCLOSURE in screen.status(), screen)
    check("the copy disclosure does not write", _bytes(copy) == copy_before, screen)

    _w_path(s, copy)
    screen = s.screen()
    check("the second :w writes the copy", os.path.exists(copy), screen)
    check("the saved copy is a readable xlsx", support.is_readable_xlsx(copy), screen)
    copy_sheet = _part(copy, "xl/worksheets/sheet1.xml")
    check("the saved copy keeps the merged range", MERGE in copy_sheet, screen)
    check("the saved copy keeps the title", "合併標題" in _all_xml(copy), screen)
    copy_styles = _part(copy, "xl/styles.xml")
    check("the saved copy keeps the fill", _argb(FILL_RGB) in copy_styles, screen)
    check("the saved copy keeps the font colour", _argb(FONT_RGB) in copy_styles, screen)

    s.keys(":q", "Enter")
    check(":q leaves after the copy", s.wait_gone(), s.screen())
