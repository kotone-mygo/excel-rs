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

## ods

## errors

| fixture | source | generation command | version |
|---|---|---|---|
| `errors/password_protected.xlsx` | `tafia/calamine` test corpus (MIT, Copyright 2016 Johann Tuffe), `tests/password_protected.xlsx` at commit `4c11648704d85aae22c7f9cfe8e589596cc91ef3` | `gh api 'repos/tafia/calamine/contents/tests/password_protected.xlsx?ref=4c11648704d85aae22c7f9cfe8e589596cc91ef3' --jq .content \| base64 -d > tests/fixtures/errors/password_protected.xlsx` | fetched 2026-11-06; calamine 0.36.1 opens it as `XlsxError::Password`; sha256 `caae96225a5fbe2f33b0224d638de88ba37700e1af5f14e3b95a7e92aa96453f` |

The file is an OLE/CFB container with an `EncryptedPackage` stream, so its head
is `D0 CF 11 E0…` even though the extension is `.xlsx`. The password tier must
win over the container-mismatch tier (issue #125).
