"""Rendered-screen acceptance for the selection footprint (#187).

The behaviour test pins the painted cells; this drives the real terminal and
pins what the status line shows: a Visual selection that touches a chained pair
of merges (`B2:C3` and `A3:A4`) reports the whole footprint `A1:C4`, not the
raw `A1:B2` the keys covered, and `y` copies that shape. This is the review #2
case that the frame and the commands used to disagree on.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/selection_footprint.py
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import autosave_support as support

BOOK = ""

# B2:C3 anchors at B2, A3:A4 at A3; the two regions share no cell but are
# edge-adjacent in row 3 (A3 sits beside B3), so the footprint closes over both
# and grows to A1:C4.
_SHEET = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData>
<row r="2"><c r="B2" t="inlineStr"><is><t>chain</t></is></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>tail</t></is></c></row>
</sheetData>
<mergeCells count="2"><mergeCell ref="B2:C3"/><mergeCell ref="A3:A4"/></mergeCells>
</worksheet>
"""


def startup_arguments():
    global BOOK
    BOOK = support.new_file("excel-rs-pty-footprint-", ".xlsx")
    support.write_xlsx_with_sheet(BOOK, _SHEET)
    return [BOOK]


def case(s, check):
    screen = s.wait_ready()
    check("starts on A1 in Normal mode", "[N]" in screen.status(), screen)
    check("Normal still names the single cell", "Sheet1!A1" in screen.status(), screen)

    # A1 -> v -> l -> j: anchor A1, cursor B2 (the B2:C3 anchor).
    s.keys("v", "l", "j")
    screen = s.screen()
    check(
        "the status line names the footprint",
        "Sheet1!A1:C4" in screen.status(),
        screen,
    )
    check(
        "the raw drag rectangle is not what the status says",
        "Sheet1!A1:B2" not in screen.status(),
        screen,
    )

    # `y` copies the same rectangle: 4 rows x 3 columns.
    s.keys("y")
    screen = s.screen()
    check("yank copies the footprint shape", "已複製 4x3" in screen.status(), screen)
