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
`xls_formula.xls` renamed. `merge_cells.xls` keeps its upstream name and was
added by #174 for the BIFF merged-region read. Exact generation command:

```sh
base=https://raw.githubusercontent.com/tafia/calamine/57011cf6b1430785d0c47e5ad6eb76081d7c0e22/tests
curl -fsSLO "$base/date_1904.xls"
curl -fsSLO "$base/xls_formula.xls" && mv xls_formula.xls formulas.xls
curl -fsSLO "$base/password_protected.xls"
curl -fsSLO "$base/formula_references.xls"
curl -fsSL "$base/merge_cells.xls" -o tests/fixtures/xls/merge_cells.xls
```

What `merge_cells.xls` pins (#174): one sheet (`Sheet1`) with three BIFF
merged regions — `A1:B1`, `A2:A4` and `B2:D4` — and anchor values `Row Merge`
(A1), `Column Merge` (A2) and `Chunk Merged` (B2); `C1` (`Not Merged`) stays a
normal cell. The expected rectangles are the upstream
`test_xls_merge_cells_by_sheet_name` values, not reader output.

**Source — calamine MIT test corpus**, tag `v0.38.0` (`a4dba3b5`; Copyright
2016–2026 Johann Tuffe, MIT). `formula_columns_beyond_z.xls` and
`ptgexp_truncated_operand.xls` are upstream `xls_formula_columns_beyond_z.xls`
and `ptgexp-truncated-operand.xls` renamed (hyphen → underscore). Exact
generation command:

```sh
base=https://raw.githubusercontent.com/tafia/calamine/v0.38.0/tests
curl -fsSL "$base/xls_formula_columns_beyond_z.xls" -o formula_columns_beyond_z.xls
curl -fsSL "$base/ptgexp-truncated-operand.xls" -o ptgexp_truncated_operand.xls
```

**SHA-256** — `types.xls`
`8ab5ecee53f5241ac85dfbeac1e57054b9bd126ebb454f10fa806bf3fb1636e8`,
`sheets33.xls`
`633825339685440f2c4f9e7d4f4ea9c9ff0121c3f5d1b02c613f18124c784a24`,
`date_1904.xls`
`331aa4058647a509cac802f988becde2c3963e7b6f34397585842e3e1d68fbfd`,
`formulas.xls`
`553f0417bacbb34c7755cbe7334ecc63f850cb099d02af503143a9c679278a87`,
`password_protected.xls`
`e7b4a9beb82f2297fcefa690eafc711d64fd162972ff3d2653e85c69e89bb1a4`,
`formula_references.xls`
`8762418037df8dbbcb4ede729855aa0060c5eb8f0cf87280987d18ef0b4edb76`,
`formula_columns_beyond_z.xls`
`b17a4489da16b39b0e2c329d4448ee9e6d09efb61c385971bc63b0df9b4c3c71`,
`ptgexp_truncated_operand.xls`
`89596abe0c39d0bc4e5b79e9da72e9cd1ac5b55704a82515f50eb608a47fbb86`,
`merge_cells.xls`
`8900c1ed9184c3af774f56cc5d459377219603dd37cbfaa911fb6f759c780597`.

SheetJS 0.18.5 cannot write BIFF formulas, date number formats, the 1904 flag
or password protection (its xls writer drops all four), so the formula, 1904
date and password fixtures must come from the calamine corpus. Tests derive the
unparseable-formula case and the corrupt-sheet case by copying these bytes and
patching one BIFF token/record length in a temp file; no extra binary is
committed for those.

## xlsb

Real xlsb shapes (formulas, date number formats, 1904, password, a corrupt
sheet) cannot be written by SheetJS `xlsx@0.18.5`: its xlsb writer emits no
formulas and no date formats, ignores `date1904`, and drops every cell
immediately right of a non-empty cell (`BrtShort*` records 0x0C–0x12 that
calamine 0.36.1 does not read). Those fixtures therefore come from calamine's
MIT test corpus; SheetJS is used only for the 33-sheet and sparse workbooks,
where sheet names and cell coordinates are all the tests need.

| fixture | source | generation command | version |
|---|---|---|---|
| `xlsb/issues.xlsb` | `tafia/calamine` test corpus (MIT, Copyright 2016–2026 Johann Tuffe), `tests/issues.xlsb` | `curl -sfL https://raw.githubusercontent.com/tafia/calamine/57011cf6b1430785d0c47e5ad6eb76081d7c0e22/tests/issues.xlsb -o tests/fixtures/xlsb/issues.xlsb` | upstream commit `57011cf6b1430785d0c47e5ad6eb76081d7c0e22` (master, 2026-11-05); fetched 2026-11-06; sha256 `06c648de5529e022ef399a2b6ebc227040e9fdf71a0780e19e614f556bdb53d7` |
| `xlsb/formula_values.xlsb` | same corpus, `tests/formula_values.xlsb` | same `curl -sfL …/tests/formula_values.xlsb -o …` | same upstream commit; sha256 `c34351496e7e2874504e272a696f3919da54c33939e78cafc877f1976a25a562` |
| `xlsb/formula_references.xlsb` | same corpus, `tests/formula_references.xlsb` | same `curl -sfL …/tests/formula_references.xlsb -o …` | same upstream commit; 14 relative/absolute/mixed same-sheet and cross-sheet formula shapes; sha256 `d14eaaf1ea21056f2cf4a5ed5440aefeba4440fe7f4293a1270d7ea50708e676` |
| `xlsb/date_1904.xlsb` | same corpus, `tests/date_1904.xlsb` | same `curl -sfL …/tests/date_1904.xlsb -o …` | same upstream commit; 1904 date system; sha256 `afc2478a94822c624c44291c8455c172d6d45cc7828849f0168950b9230cb7d8` |
| `xlsb/any_sheets.xlsb` | same corpus, `tests/any_sheets.xlsb` | same `curl -sfL …/tests/any_sheets.xlsb -o …` | same upstream commit; its `Chart` sheet fails per sheet (`Io(UnexpectedEof)`) while the open succeeds; sha256 `ad645571475f1e30875610fc51ad7726d8b7af296850135bc593e15ead0e28c6` |
| `xlsb/password_protected.xlsb` | same corpus, `tests/password_protected.xlsb` | same `curl -sfL …/tests/password_protected.xlsb -o …` | same upstream commit; OLE container with an `EncryptedPackage` stream, so the password tier must win over the container-mismatch tier; sha256 `f790bbce8ccad2a6f3d58f85b830d625a46924d49e356ac51d862bc18d3a938d` |
| `xlsb/sheets33.xlsb` | generated with SheetJS `xlsx@0.18.5`; snippet below | `node - <<'JS'` snippet below (`sheets33.xlsb`) | `xlsx@0.18.5`; 33 named sheets; sha256 `0bfd3b35733afefa15afcf8c3ba51cfdc2e0d24df34ba3313eb34b5a432220c6` |
| `xlsb/sparse.xlsb` | generated with SheetJS `xlsx@0.18.5`; snippet below | `node - <<'JS'` snippet below (`sparse.xlsb`) | `xlsx@0.18.5`; `!ref A1:ZZ10000` with cells at A1, B2 and ZZ10000; sha256 `bf59f324fcee32f2a7a12b5224a75b950db1dd3da4032427d3462622ead39682` |

The two SheetJS-generated workbooks are reproducible with this self-contained
snippet (there is no other generator dependency; the committed bytes match its
output byte-for-byte):

```sh
mkdir -p /tmp/xlsb-fixtures && cd /tmp/xlsb-fixtures
npm init -y >/dev/null && npm i xlsx@0.18.5
node - <<'JS'
const XLSX = require('xlsx');

const many = XLSX.utils.book_new();
for (let i = 1; i <= 33; i++) {
  XLSX.utils.book_append_sheet(many, XLSX.utils.aoa_to_sheet([[`S${i}`, i]]), `S${i}`);
}
XLSX.writeFile(many, 'sheets33.xlsb', { bookType: 'xlsb' });

const sparse = {
  '!ref': 'A1:ZZ10000',
  A1: { t: 'n', v: 1 },
  B2: { t: 's', v: 'mid' },
  ZZ10000: { t: 'n', v: 2 },
};
const wb = XLSX.utils.book_new();
XLSX.utils.book_append_sheet(wb, sparse, 'Sparse');
XLSX.writeFile(wb, 'sparse.xlsb', { bookType: 'xlsb' });
JS
```

The mismatch test writes an 8-byte OLE header to a temp `.xlsb` (same technique
as the xls/ods sections); no separate binary is committed for it.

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
- **Version** — calamine `v0.36.1`, the tag the bytes were copied from; the
  dependency is now crates.io 0.40.0 (ADR-0034, #161).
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
tier (`檔案有密碼保護，無法開啟`, #125).

### `cached_error_text.ods`

- **Source** — borrowed verbatim from calamine's MIT-licensed test corpus,
  `tests/cached_error_text.ods` at tag `v0.38.0` (Copyright 2016–2026 Johann
  Tuffe).
- **Generation command** — none. Copied byte-for-byte:
  `curl -fsSL https://raw.githubusercontent.com/tafia/calamine/v0.38.0/tests/cached_error_text.ods -o tests/fixtures/ods/cached_error_text.ods`.
- **Version** — calamine `v0.38.0` (`a4dba3b5`).
- **SHA-256** —
  `c3a39fbd323c5df6f71e4eaa9deb030e7477034953875fa78dbdb6874881420a`.
- What the tests pin: four `of:=1/0` cells. A1/A2 keep the displayed
  `#DIV/0!` text, A3 keeps the empty `office:string-value`, and A4 keeps
  `cached` rather than its `<text:p>`. From calamine 0.40 they arrive typed:
  A1/A2 are `Value::Error(Div0)`, A4 is `Value::Error(Value)` because
  `cached` is not a known error literal; the test asserts those values
  (ADR-0034, #161).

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
