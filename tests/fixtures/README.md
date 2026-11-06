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

Fixtures live in `ods/`. Nothing here is generated in CI.

### `issues.ods`, `date.ods`, `password_protected.ods`

- **Source** — borrowed verbatim from calamine's MIT-licensed test corpus
  (<https://github.com/tafia/calamine>), copyright 2016-2026 Johann Tuffe.
  `password_protected.ods` is `tests/pass_protected.ods` at this tag; the
  file was renamed on calamine master after v0.36.1 and the bytes are
  identical.
- **Generation command** — none. Copied byte-for-byte from
  `https://raw.githubusercontent.com/tafia/calamine/v0.36.1/tests/<name>`.
- **Version** — calamine `v0.36.1`, the reader version in `Cargo.toml`.
- **SHA-256** —
  `issues.ods` `35b60d34e30e80b9931b5001ae9d8ff6ce0ac719983af8197a00ee59e01f07df`,
  `date.ods` `d65f3198bc73f2fad356e1b097215fc2f9a833fb802638217e5adc27fbba0466`,
  `password_protected.ods`
  `15314658f5fb4222ee693eb36095125dace5ab1faf5d636936ff5064603386e1`.

What the tests pin: `issues.ods` — six sheets in file order, numbers,
strings, a boolean, an ISO date, LibreOffice formulas
(`of:=CONCATENATE("a";"b")`, `of:=[.A1]>[.A2]`, `of:=[.B1]+$$OneRange`;
the named-range formula is unparseable and is dropped).
`date.ods` — ISO date/time and duration cells (the time part is dropped,
durations stay text). `password_protected.ods` — the password-protected
tier (message owned by #125).

### `formulas.ods`

- **Source** — generated with SheetJS (`npm xlsx`), then whitespace-compacted
  (`>\s+<` → `><`) because calamine 0.36.1 rejects text nodes between cells.
- **Generation command** — run once outside CI; the compacted binary is what
  is committed:
  `node gen_formulas.js && python3 compact_ods.py formulas.ods formulas.compact.ods`
  (the script below writes `formulas.ods`; `compact_ods.py` rewrites the zip
  with the XML text nodes collapsed). Rename the compacted output to
  `formulas.ods` when replacing the fixture.
- **Version** — `xlsx@0.18.5` on Node.js v26.13.0.
- **SHA-256** —
  `16e8f7194adec8f97a703060b943d504e11d2fe77d9de041484444c33bae86ff`.

What the tests pin: two sheets (`Sheet1`, `Other`) and the SheetJS ODS
formula dialect — `of:=SUM([.A1:.B2])`, `of:=[.A1]+[.B1]`,
`of:=SUM([.A1]|[.B1])`, `of:=IF([.A1]>0|[.A2]|[.B2])`,
`of:=[.$A$1]+[.$B$2]`, and the non-standard cross-sheet form
`of:=Other![.A1]+1`.

```js
// gen_formulas.js — SheetJS xlsx@0.18.5
const XLSX = require('xlsx');
const wb = XLSX.utils.book_new();
const ws = {
  A1: { t: 'n', v: 1 },
  A2: { t: 'n', v: 2 },
  B1: { t: 'n', v: 3 },
  B2: { t: 'n', v: 4 },
  C1: { t: 'n', f: 'SUM(A1:B2)', v: 10 },
  C2: { t: 'n', f: 'A1+B1', v: 4 },
  C3: { t: 'n', f: 'Other!A1+1', v: 8 },
  C4: { t: 'n', f: 'SUM(A1;B1)', v: 4 },
  C5: { t: 'n', f: 'IF(A1>0;A2;B2)', v: 2 },
  C6: { t: 'n', f: '$A$1+$B$2', v: 5 },
};
ws['!ref'] = 'A1:C6';
XLSX.utils.book_append_sheet(wb, ws, 'Sheet1');
XLSX.utils.book_append_sheet(wb, XLSX.utils.aoa_to_sheet([['second', 7]]), 'Other');
XLSX.writeFile(wb, 'formulas.ods', { bookType: 'ods' });
```

## errors

| fixture | source | generation command | version |
|---|---|---|---|
| `errors/password_protected.xlsx` | `tafia/calamine` test corpus (MIT, Copyright 2016 Johann Tuffe), `tests/password_protected.xlsx` at commit `4c11648704d85aae22c7f9cfe8e589596cc91ef3` | `gh api 'repos/tafia/calamine/contents/tests/password_protected.xlsx?ref=4c11648704d85aae22c7f9cfe8e589596cc91ef3' --jq .content \| base64 -d > tests/fixtures/errors/password_protected.xlsx` | fetched 2026-11-06; calamine 0.36.1 opens it as `XlsxError::Password`; sha256 `caae96225a5fbe2f33b0224d638de88ba37700e1af5f14e3b95a7e92aa96453f` |

The file is an OLE/CFB container with an `EncryptedPackage` stream, so its head
is `D0 CF 11 E0…` even though the extension is `.xlsx`. The password tier must
win over the container-mismatch tier (issue #125).
