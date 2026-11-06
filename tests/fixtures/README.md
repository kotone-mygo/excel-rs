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
| `xlsb/issues.xlsb` | `tafia/calamine` test corpus (MIT, Copyright 2016 Johann Tuffe), `tests/issues.xlsb` | `curl -sfL https://raw.githubusercontent.com/tafia/calamine/4c11648704d85aae22c7f9cfe8e589596cc91ef3/tests/issues.xlsb -o tests/fixtures/xlsb/issues.xlsb` | upstream commit `4c11648704d85aae22c7f9cfe8e589596cc91ef3`; fetched 2026-11-06; calamine 0.36.1 opens it; sha256 `06c648de5529e022ef399a2b6ebc227040e9fdf71a0780e19e614f556bdb53d7` |
| `xlsb/formula_values.xlsb` | same corpus, `tests/formula_values.xlsb` | same `curl -sfL …/tests/formula_values.xlsb -o …` | same upstream commit; sha256 `c34351496e7e2874504e272a696f3919da54c33939e78cafc877f1976a25a562` |
| `xlsb/date_1904.xlsb` | same corpus, `tests/date_1904.xlsb` | same `curl -sfL …/tests/date_1904.xlsb -o …` | same upstream commit; 1904 date system; sha256 `afc2478a94822c624c44291c8455c172d6d45cc7828849f0168950b9230cb7d8` |
| `xlsb/any_sheets.xlsb` | same corpus, `tests/any_sheets.xlsb` | same `curl -sfL …/tests/any_sheets.xlsb -o …` | same upstream commit; its `Chart` sheet fails per sheet (`Io(UnexpectedEof)`) while the open succeeds; sha256 `ad645571475f1e30875610fc51ad7726d8b7af296850135bc593e15ead0e28c6` |
| `xlsb/sheets33.xlsb` | generated with SheetJS `xlsx@0.18.5` from `.scratch/123-multi-format/fixture-gen/gen.js` (`sheets33` branch) | `cd .scratch/123-multi-format/fixture-gen && npm_config_cache=../npm-cache npm i xlsx@0.18.5 && node gen.js sheets33` | `xlsx@0.18.5`; 33 named sheets; sha256 `0bfd3b35733afefa15afcf8c3ba51cfdc2e0d24df34ba3313eb34b5a432220c6` |
| `xlsb/sparse.xlsb` | generated with SheetJS `xlsx@0.18.5` from `.scratch/123-multi-format/fixture-gen/sparse.js` | `cd .scratch/123-multi-format/fixture-gen && node sparse.js` | `xlsx@0.18.5`; `!ref A1:ZZ10000` with cells at A1, B2 and ZZ10000; sha256 `bf59f324fcee32f2a7a12b5224a75b950db1dd3da4032427d3462622ead39682` |

These files exercise the streaming reader only; do not use their values to
assert formulas at or past column Z. calamine 0.36.1 mis-renders those
references (`AA1` → `UTM1`); that is an upstream bug fixed in 0.37.0, not a
contract of this reader.

## ods
