"""Shared fixtures and checks for the autosave/recovery PTY cases (#156).

The cases need real files on both sides of a crash: a main document and a
readable xlsx autosave beside it. A one-sheet xlsx is generated with
`zipfile` here (inline strings, optionally styled) so no binary fixture is
committed; CSV inputs are generated with Python's codecs. Each fixture is
tracked and removed with its autosave when the case exits.

    ./scripts/cargo.sh build
    ./scripts/pty_accept.py scripts/pty_cases/autosave_crash_recovery.py
"""

import atexit
import os
import tempfile
import time
import zipfile
from xml.sax.saxutils import escape

_FIXTURES: list[str] = []

_CONTENT_TYPES = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>
"""

_ROOT_RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>
"""

_WORKBOOK = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>
"""

_WORKBOOK_RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>
"""

_STYLES_CONTENT_TYPE = '<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>'

_STYLES_RELATIONSHIP = '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'


def autosave_path(main):
    """The binary's autosave name for `main`: `.<stem>.autosave.xlsx` beside it."""
    stem = os.path.splitext(os.path.basename(main))[0]
    return os.path.join(os.path.dirname(main), f".{stem}.autosave.xlsx")


def new_file(prefix, suffix):
    """Create an empty tracked temp file (caller fills it); return its path."""
    fd, path = tempfile.mkstemp(prefix=prefix, suffix=suffix)
    os.close(fd)
    _track(path)
    return path


def new_csv(prefix, content):
    """Write `content` (bytes) to a tracked temp `.csv`; return its path."""
    path = new_file(prefix, ".csv")
    with open(path, "wb") as fixture:
        fixture.write(content)
    return path


def new_xlsx(prefix, cells):
    """Write a tracked one-sheet xlsx with `cells` (`{"A1": "text"}`)."""
    path = new_file(prefix, ".xlsx")
    write_xlsx(path, cells)
    return path


def write_xlsx(path, cells):
    """Write a minimal readable one-sheet xlsx with inline-string `cells`."""
    write_xlsx_with_sheet(path, _sheet_xml(cells))


def write_xlsx_with_sheet(path, sheet_xml, styles_xml=None):
    """Write a one-sheet xlsx around caller-supplied `sheet_xml`.

    `styles_xml` adds the style part (and its content type and workbook
    relationship) so a case can ship styled cells or a merged range; without
    it the package is the minimal one [`write_xlsx`] uses.
    """
    content_types = _CONTENT_TYPES
    workbook_rels = _WORKBOOK_RELS
    if styles_xml is not None:
        content_types = _CONTENT_TYPES.replace(
            "</Types>", f"{_STYLES_CONTENT_TYPE}\n</Types>"
        )
        workbook_rels = _WORKBOOK_RELS.replace(
            "</Relationships>", f"{_STYLES_RELATIONSHIP}\n</Relationships>"
        )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("[Content_Types].xml", content_types)
        archive.writestr("_rels/.rels", _ROOT_RELS)
        archive.writestr("xl/workbook.xml", _WORKBOOK)
        archive.writestr("xl/_rels/workbook.xml.rels", workbook_rels)
        if styles_xml is not None:
            archive.writestr("xl/styles.xml", styles_xml)
        archive.writestr("xl/worksheets/sheet1.xml", sheet_xml)


def _column_number(ref):
    letters = "".join(char for char in ref if char.isalpha()).upper()
    number = 0
    for char in letters:
        number = number * 26 + ord(char) - ord("A") + 1
    return number


def _sheet_xml(cells):
    rows: dict[int, list[tuple[str, str]]] = {}
    for ref, text in cells.items():
        rows.setdefault(int("".join(char for char in ref if char.isdigit())), []).append(
            (ref, text)
        )
    body = []
    for number in sorted(rows):
        values = "".join(
            f'<c r="{ref}" t="inlineStr"><is><t>{escape(text)}</t></is></c>'
            for ref, text in sorted(rows[number], key=lambda item: _column_number(item[0]))
        )
        body.append(f'<row r="{number}">{values}</row>')
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        f'<sheetData>{"".join(body)}</sheetData></worksheet>'
    )


def set_pair_times(main, autosave):
    """Make the autosave newer than the main file (recovery-eligible)."""
    now = time.time()
    os.utime(main, (now - 120, now - 120))
    os.utime(autosave, (now, now))


def is_readable_xlsx(path):
    """True when `path` is a complete xlsx zip with a workbook and one sheet."""
    if not os.path.exists(path) or not zipfile.is_zipfile(path):
        return False
    try:
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
            archive.read("xl/workbook.xml")
            archive.read("xl/worksheets/sheet1.xml")
    except (OSError, KeyError, zipfile.BadZipFile):
        return False
    return "xl/workbook.xml" in names and "xl/worksheets/sheet1.xml" in names


def wait_for_autosave(path, timeout=75.0):
    """Wait for a real 60 s tick to leave a readable xlsx; return whether it did."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        if is_readable_xlsx(path):
            return True
        time.sleep(1.0)
    return is_readable_xlsx(path)


def _track(path):
    _FIXTURES.append(path)
    atexit.register(cleanup)


def cleanup():
    """Remove tracked fixtures, their autosaves and any leftover autosave `.tmp`."""
    for path in _FIXTURES:
        autosave = autosave_path(path)
        for candidate in (path, autosave, autosave + ".tmp"):
            try:
                os.unlink(candidate)
            except FileNotFoundError:
                pass
            except OSError:
                pass
