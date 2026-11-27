# Excel observations

Excel is the oracle for most of this repo's rendering, editing and file-shape
rules — and only you have Excel. This file records **what has actually been
observed**, how it was verified, and where the decision lives. A session can
look it up instead of inferring it, and a claim we merely believe is visible as
a claim.

## The rule

- When the request names Excel (or any other external product) as the standard,
  the questions about *that product* are **facts, not decisions**. Ask for one
  specific observation — or an attachment — and wait for it before designing on
  it. `grilling`'s "finding facts is your job" covers this repo; another app's
  screen is the one fact you cannot look up.
- An attachment that shows the target wins over house style. A departure from
  it is its own question ("deviate from the reference? cost: …"), never a
  footnote under a blanket "yes to the rest".
- An ADR whose decision rests on another product's behaviour cites a row below
  in its 背景. Behaviour nobody has observed is written `未取樣` in the ADR
  itself, not inferred in prose — a commit body is not a record.
- Add one row per answer, in the same reply the answer arrives. This file is an
  index, not a spec: the ADR stays the single source of truth, and if a row and
  an ADR disagree the row is wrong.

## Observed

| # | Observation | Verified by | Recorded in | excel-rs diverges? |
|---|---|---|---|---|
| 1 | A spill continuation takes the **source cell's text colour**; the borrowed cell's own font colour never shows | Five controlled Excel experiments, 2026-11-26 (new sheet, default width, A1 holds the letters, B1 is formatted but empty) | ADR-0059 §2 | no |
| 2 | The borrowed cell keeps **its own fill** and the text sits on it; the fill does not travel with the text | same run, experiment 3 (B1 filled pale yellow → black-on-yellow) | ADR-0059 §2 | no |
| 3 | Excel does **not** adjust a spill's foreground for a dark neighbour fill — B1 filled black makes the continuation disappear | same run, experiment 4 | ADR-0059 §3 | **yes** — we paint the automatic white so the text stays readable |
| 4 | Excel does **not** derive the font colour from the fill — deep-blue fill, text still black | same run, experiment 5 | ADR-0059 §2 | **yes** — an unset font colour follows the fill's brightness (ADR-0048 §6, ADR-0049 §6) |
| 5 | While editing, the text runs **over** the right neighbour and on to the visible right edge; blocking cells do not clip it | Seven controlled experiments, 2026-11-25 (screenshots E1–E6) | ADR-0058 §2 | no |
| 6 | A wrapped edit line restarts at the **edit column's** left edge, not the viewport's | same run, experiment 2 | ADR-0058 §2 | no |
| 7 | Taller/wider than the viewport: the grid does not scroll and the row numbers stay put; the pane scrolls vertically with the caret | same run, experiment 4 | ADR-0058 §4 | no |
| 8 | Text does not cross a frozen column: it wraps inside the edit column's width and covers the rows below | same run, experiment 5 | ADR-0058 §2, §6 | no |
| 9 | With wrap on, the wrap width is the **column width**, but the text still covers the rows below and the row height does not grow | same run, experiment 6 | ADR-0058 §2 | no |
| 10 | Alt+Enter turns wrap on for the cell and grows the row height; the two lines sit in the grown row before and after the confirm | same run, experiment 7 | ADR-0009, ADR-0058 §5 | no |
| 11 | A wrapped frozen row keeps its natural height and pushes later rows down; no row number disappears | You ran the same steps in Excel, 2026-11-26 (reported in `644c1ad1`, fixed in `9a3ae68`) | ADR-0046 §4, 修訂（凍結段高度預算） | no |
| 12 | Right-aligned cell + over-wide text **in the edit state**: Excel anchors at the cell's right edge, runs left to that row's visible left edge and wraps there, each line right-aligned | Two comparison screenshots, 2026-11-27 (sent after `a415c019`'s implement phase) | ADR-0060 §10 | no |
| 13 | The column/row headers of the cursor and the selection are a **neutral grey bar**, always on | Two Excel screenshots attached to the request, 2026-11-27 | ADR-0061 §2 修訂 | no |

Each cited ADR's 背景 transcribes the run itself (the 0058 and 0059 tables are
verbatim); this file names it so the next session finds the right ADR first.

## 未取樣

Behaviour this repo acts on without a recorded observation. Each is cheap to
confirm on a real Excel if it comes up; until then, treat it as a premise.

- **Excel's centred edit state.** ADR-0060 §10 says so and lays `Center` out at
  the cell width; not sampled when the right-aligned rule was revised.
- **Excel's `general` alignment** (text left, numbers right) and the fact that
  it is a file value, not a view state — ADR-0060 §背景/§Considered rests on it.
- **A single-number fill has no step; a single date does** — ADR-0043 §3.
- **Freeze panes live in `sheetViews/pane`**, so an Excel-set freeze is invisible
  to us and ours is not saved — ADR-0046 §背景/§Considered. No sample workbook
  in the repo.
- **Spill geometry**: borrowing an empty neighbour, hard clipping at a blocking
  cell or the viewport edge — ADR-0003. The five 0059 experiments cover colour,
  not geometry.

## Adding a row

Take the answer as it arrives: one row, the date, what you asked the user to
do, and the ADR/§ that acts on it. If the observation contradicts the ADR, the
ADR is what changes — and its `Status:` line gains a `修訂` note saying which
observation overturned it.
