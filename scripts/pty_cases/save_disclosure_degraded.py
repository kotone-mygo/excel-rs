"""Rendered-screen acceptance for the degraded source save disclosure (#190).

A workbook whose `<mergeCells>` block is malformed still loads its values; the
first `:w` must show the partial source disclosure — part of the source merges
could not be read, so the rebuild cannot promise all of them — and the second
`:w` writes. The rebuilt file has no merged range and the values survive. The
fixture is generated in `startup_arguments()` so no binary file is committed.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py --size 100x24 scripts/pty_cases/save_disclosure_degraded.py
"""

import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""
DISCLOSURE = "存檔保留值、填色、字色與對齊，部分合併與其他樣式不保留。再 :w 確認"
READ_FAILURE = "合併讀取失敗 1 張表"

# 尾端 `</mergeCells>` 缺漏：cells 先串流完成，合併整表讀取失敗但值仍在
# （與 `src/xlsx.rs` 的 malformed_merge_xml… 同一個損壞形狀）。
_SHEET = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>合併標題</t></is></c></row>
<row r="2"><c r="B2"><v>42</v></c><c r="C2"><f>B2*2</f><v>84</v></c></row>
</sheetData>
<mergeCells count="1"><mergeCell ref="A1:D1"/>
</worksheet>
"""


def startup_arguments():
    """Write a workbook with a broken merge block before launch."""
    global BOOK
    BOOK = support.new_file("excel-rs-pty-degraded-", ".xlsx")
    support.write_xlsx_with_sheet(BOOK, _SHEET)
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
    check("the degraded fixture opens", "已開啟" in screen.status(), screen)
    check(
        "opening discloses the merge read failure",
        READ_FAILURE in screen.status(),
        screen,
    )
    check(
        "opening does not disclose the save loss yet",
        DISCLOSURE not in screen.status(),
        screen,
    )
    check("the title value still loads", screen.cell("A", 1) == "合併標題", screen)
    check("the number still loads", screen.cell("B", 2) == "42", screen)
    check("the formula is evaluated", screen.cell("C", 2) == "84", screen)

    before = _bytes(BOOK)
    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the first :w shows the partial disclosure", DISCLOSURE in screen.status(), screen)
    check("the disclosure does not save", _bytes(BOOK) == before, screen)

    s.keys(":", "w", "Enter")
    screen = s.screen()
    check("the second :w saves", "已存檔" in screen.status(), screen)
    check("the saved file is a readable xlsx", support.is_readable_xlsx(BOOK), screen)
    saved = _sheet_part(BOOK)
    check("the rebuilt file has no merged range", "mergeCell" not in saved, screen)
    check("the saved file keeps the value", "<v>42</v>" in saved, screen)
    check("the saved file keeps the formula", "<f>B2*2</f>" in saved, screen)
    with zipfile.ZipFile(BOOK) as archive:
        shared = "\n".join(
            archive.read(name).decode("utf-8", "replace")
            for name in archive.namelist()
            if name.endswith(".xml")
        )
    check("the saved file keeps the title", "合併標題" in shared, screen)

    s.keys(":", "q", "Enter")
    check(":q leaves after the save", s.wait_gone(), s.screen())

    screen = s.start()
    check("the rebuilt file reopens", "已開啟" in screen.status(), screen)
    check("the reopened file has no merged range", "mergeCell" not in _sheet_part(BOOK), screen)
    check("the reopened title survives", screen.cell("A", 1) == "合併標題", screen)
    check("the reopened number survives", screen.cell("B", 2) == "42", screen)
    check("the reopened formula survives", screen.cell("C", 2) == "84", screen)

    s.keys(":", "q", "!", "Enter")
    check(":q! leaves the process", s.wait_gone(), s.screen())
