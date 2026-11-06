# Test fixtures

Committed binary fixtures for the format readers. xlsx fixtures are still
generated at test time by `io::save_workbook`; the formats below are committed
because nothing in the tree writes them.

Every file added here records three facts in its format section:

- **Source** — who produced the bytes (tool and author, or the upstream corpus
  they were copied from).
- **Generation command** — the exact command that produced the file, so a
  maintainer can reproduce it.
- **Version** — the generator version (and the upstream commit when the file is
  borrowed from a corpus).

Fixtures are test inputs, never edited by hand. CI installs no generator: the
committed binaries are what the tests read.

## xls

BIFF8 workbooks. Committed binaries (CI runs no generator).

**Source — SheetJS `xlsx@0.18.5` (npm), generated for #126.** `types.xls` has
known number/text/bool/error cells plus three sheets (one empty); `sheets33.xls`
has 33 sheets for the `MAX_SHEETS` rejection. Exact generation command:

```sh
mkdir -p /tmp/xls-fixtures && cd /tmp/xls-fixtures
npm init -y >/dev/null && npm i xlsx@0.18.5
node - <<'JS'
const XLSX = require('xlsx');
const wb = XLSX.utils.book_new();
XLSX.utils.book_append_sheet(wb, XLSX.utils.aoa_to_sheet([
  ['num', 42], ['str', 'hello'], ['bool', true], ['err', { t: 'e', v: 0x07 }],
]), 'Sheet1');
XLSX.utils.book_append_sheet(wb, XLSX.utils.aoa_to_sheet([['second', 7]]), 'Other');
XLSX.utils.book_append_sheet(wb, XLSX.utils.aoa_to_sheet([]), 'Empty');
XLSX.writeFile(wb, 'types.xls', { bookType: 'xls' });
const many = XLSX.utils.book_new();
for (let i = 1; i <= 33; i++) {
  XLSX.utils.book_append_sheet(many, XLSX.utils.aoa_to_sheet([[`S${i}`, i]]), `S${i}`);
}
XLSX.writeFile(many, 'sheets33.xls', { bookType: 'xls' });
JS
```

**Source — calamine MIT test corpus**, commit
`57011cf6b1430785d0c47e5ad6eb76081d7c0e22` (master, 2026-11-05;
Copyright 2016–2026 Johann Tuffe, MIT). `date_1904.xls` and
`password_protected.xls` keep their upstream names; `formulas.xls` is upstream
`xls_formula.xls` renamed. Exact generation command:

```sh
base=https://raw.githubusercontent.com/tafia/calamine/57011cf6b1430785d0c47e5ad6eb76081d7c0e22/tests
curl -fsSLO "$base/date_1904.xls"
curl -fsSLO "$base/xls_formula.xls" && mv xls_formula.xls formulas.xls
curl -fsSLO "$base/password_protected.xls"
```

SheetJS 0.18.5 cannot write BIFF formulas, date number formats, the 1904 flag
or password protection (its xls writer drops all four), so the formula, 1904
date and password fixtures must come from the calamine corpus. Tests derive the
unparseable-formula case and the corrupt-sheet case by copying these bytes and
patching one BIFF token/record length in a temp file; no extra binary is
committed for those.

## xlsb

## ods
