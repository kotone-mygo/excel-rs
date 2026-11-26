//! 填滿：以選取沿軸前端的格為種子，把延伸結果寫進其餘格（#194、ADR-0043）。
//!
//! 本模組只做規劃：給定工作表與已擴張的選取矩形，回傳每個目標格要寫的
//! [`Cell`]、改寫格數與無法解析的公式數。提交留在 `app`，文案由 `status` 組
//! （ADR-0040 §4、ADR-0052）。
//! 依賴方向：`fill` → `model`／`formula`／`std`；不碰 `app`／`io`／`ui`／
//! `vim`／`document`／`load`／`save`／`structural`，由
//! `fill_has_no_forbidden_sibling_dependency` 釘住。

use crate::formula;
use crate::model::{Cell, CellStyle, MergeRect, Value, Worksheet, date_add_days, date_diff_days};

/// 填滿的軸向：由選取形狀決定（單欄向下、單列向右）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    /// 單欄，往下填。
    Down,
    /// 單列，往右填。
    Right,
}

/// 一次填滿的規劃結果；種子格不在 `cells` 裡。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FillPlan {
    /// 目標格 `(row, col, 要寫入的格)`，沿軸依序。
    pub(crate) cells: Vec<(usize, usize, Cell)>,
    /// 填入前已有內容（有公式或值非 `Empty`）的目標格數。
    pub(crate) rewritten: usize,
    /// 無法解析、保留原文的公式格數。
    pub(crate) skipped: usize,
}

/// 填滿的拒絕原因；使用者可見文案由 `status` 擁有（ADR-0052）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FillRefusal {
    /// 選取不是單欄或單列。
    NotSingleAxis,
    /// 沒有目標格（1x1，或選取只有種子）。
    NoTarget,
    /// 沿軸第一格是空的。
    NoSeed,
    /// 第二格非空但型別與第一格不同。
    MixedSeeds,
    /// 第一格是文字、布林或非公式錯誤值。
    UnsupportedSeed,
    /// 選取碰到合併區域（含覆蓋格）。
    MergedRange,
    /// 日期算到 0000-01-01..=9999-12-31 之外。
    DateOutOfRange,
    /// 數字算出非有限值（inf／NaN）。
    NumberOutOfRange,
}

/// 規劃一次填滿。
///
/// `bounds` 是 `AppState::selection_footprint()` 的 `(top, left, bottom, right)`：
/// 合併區域已擴張，因此與矩形相交的區域都代表選取碰到覆蓋格。所有目標格在
/// 回傳前算好；任何一格算不出來就整區拒絕，不做部分規劃。
pub(crate) fn plan(
    sheet: &Worksheet,
    bounds: (usize, usize, usize, usize),
) -> Result<FillPlan, FillRefusal> {
    let (top, left, bottom, right) = bounds;
    // 合併先於形狀：足跡已把區域併進選取，垂直於軸的區域會讓單欄選取變成
    // 二維；此時「先取消合併」才是可行動的提示（US13）。
    let rect = MergeRect::new(top, left, bottom, right);
    if sheet.merges().iter().any(|merge| merge.intersects(&rect)) {
        return Err(FillRefusal::MergedRange);
    }
    let axis = axis(top, left, bottom, right)?;
    let len = match axis {
        Axis::Down => bottom - top + 1,
        Axis::Right => right - left + 1,
    };
    let cell_at = |index: usize| {
        let (row, col) = axis.cell(top, left, index);
        sheet.get(row, col)
    };
    let first = cell_at(0);
    if is_empty(&first) {
        return Err(FillRefusal::NoSeed);
    }
    let kind = SeedKind::of(&first).ok_or(FillRefusal::UnsupportedSeed)?;
    let second = cell_at(1);
    let seed_count = if is_empty(&second) {
        1
    } else {
        let second_kind = SeedKind::of(&second).ok_or(FillRefusal::MixedSeeds)?;
        if second_kind != kind {
            return Err(FillRefusal::MixedSeeds);
        }
        2
    };
    if len <= seed_count {
        return Err(FillRefusal::NoTarget);
    }
    let seeds: Vec<Cell> = (0..seed_count).map(cell_at).collect();
    // #200／#201：延伸出來的格繼承種子的填色與字色，整條連續帶樣式。
    let seed_fill = seeds[0].style.fill;
    let seed_font_colour = seeds[0].style.font_colour;
    let series = match kind {
        SeedKind::Number => {
            let first = number_of(&seeds[0]).ok_or(FillRefusal::UnsupportedSeed)?;
            let step = if seed_count == 2 {
                number_of(&seeds[1]).ok_or(FillRefusal::MixedSeeds)? - first
            } else {
                0.0
            };
            Series::Number { first, step }
        }
        SeedKind::Date => {
            let first = date_of(&seeds[0])
                .ok_or(FillRefusal::UnsupportedSeed)?
                .to_string();
            let step = if seed_count == 2 {
                let second = date_of(&seeds[1]).ok_or(FillRefusal::MixedSeeds)?;
                date_diff_days(&first, second).ok_or(FillRefusal::DateOutOfRange)?
            } else {
                1
            };
            Series::Date { first, step }
        }
        SeedKind::Formula => Series::Formula { seeds },
    };

    let mut cells = Vec::with_capacity(len - seed_count);
    let mut rewritten = 0usize;
    let mut skipped = 0usize;
    for index in seed_count..len {
        let (row, col) = axis.cell(top, left, index);
        let old = cell_at(index);
        if old.formula.is_some() || old.value != Value::Empty {
            rewritten += 1;
        }
        let cell = match &series {
            Series::Number { first, step } => {
                // 一次乘加，不逐格累加：0.1 步長只留一次浮點誤差。
                let value = first + index as f64 * step;
                if !value.is_finite() {
                    return Err(FillRefusal::NumberOutOfRange);
                }
                Cell {
                    formula: None,
                    value: Value::Number(value),
                    style: CellStyle {
                        fill: seed_fill,
                        font_colour: seed_font_colour,
                        alignment: None,
                    },
                }
            }
            Series::Date { first, step } => {
                let offset = (index as i64)
                    .checked_mul(*step)
                    .ok_or(FillRefusal::DateOutOfRange)?;
                let date = date_add_days(first, offset).ok_or(FillRefusal::DateOutOfRange)?;
                Cell {
                    formula: None,
                    value: Value::Date(date),
                    style: CellStyle {
                        fill: seed_fill,
                        font_colour: seed_font_colour,
                        alignment: None,
                    },
                }
            }
            Series::Formula { seeds } => {
                // 第 i 格由第 `i % seed_count` 格延伸：兩條公式照順序輪流。
                let source = &seeds[index % seed_count];
                let text = source
                    .formula
                    .as_ref()
                    .map(|formula| formula.as_str())
                    .unwrap_or_default();
                let shift = (index - index % seed_count) as isize;
                let (drow, dcol) = axis.delta(shift);
                match formula::shift_refs(text, drow, dcol) {
                    Some(shifted) => Cell {
                        style: CellStyle {
                            fill: seed_fill,
                            font_colour: seed_font_colour,
                            alignment: None,
                        },
                        ..Cell::from_input(&shifted)
                    },
                    // 文法無法解析：原文保留、計數，與貼上同一套退路。
                    None => {
                        skipped += 1;
                        Cell {
                            style: CellStyle {
                                fill: seed_fill,
                                font_colour: seed_font_colour,
                                alignment: None,
                            },
                            ..Cell::from_input(text)
                        }
                    }
                }
            }
        };
        cells.push((row, col, cell));
    }
    Ok(FillPlan {
        cells,
        rewritten,
        skipped,
    })
}

impl Axis {
    /// 沿軸第 `index` 格的座標。
    fn cell(self, top: usize, left: usize, index: usize) -> (usize, usize) {
        match self {
            Self::Down => (top + index, left),
            Self::Right => (top, left + index),
        }
    }

    /// 沿軸移動 `shift` 格的 `(drow, dcol)`。
    fn delta(self, shift: isize) -> (isize, isize) {
        match self {
            Self::Down => (shift, 0),
            Self::Right => (0, shift),
        }
    }
}

/// 種子型別：只有這三種有延伸規則。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeedKind {
    /// 數字（等差）。
    Number,
    /// 日期（按天）。
    Date,
    /// 公式（複製並相對位移）。
    Formula,
}

impl SeedKind {
    /// 分類種子；文字、布林與非公式錯誤值回 `None`。
    fn of(cell: &Cell) -> Option<Self> {
        if cell.is_formula() {
            return Some(Self::Formula);
        }
        match cell.value {
            Value::Number(_) => Some(Self::Number),
            Value::Date(_) => Some(Self::Date),
            _ => None,
        }
    }
}

/// 沿軸推出的延伸規則；種子格先算好，目標格只讀它。
enum Series {
    /// 等差：第 i 格 `first + i × step`。
    Number { first: f64, step: f64 },
    /// 按天：第 i 格 `first + i × step` 天。
    Date { first: String, step: i64 },
    /// 公式輪流：第 i 格來源 `i % seeds.len()`。
    Formula { seeds: Vec<Cell> },
}

/// 選取形狀 → 軸向；1x1 沒有目標，二維不是單欄／單列。
fn axis(top: usize, left: usize, bottom: usize, right: usize) -> Result<Axis, FillRefusal> {
    if top > bottom || left > right {
        return Err(FillRefusal::NotSingleAxis);
    }
    match (top < bottom, left < right) {
        (true, false) => Ok(Axis::Down),
        (false, true) => Ok(Axis::Right),
        (false, false) => Err(FillRefusal::NoTarget),
        (true, true) => Err(FillRefusal::NotSingleAxis),
    }
}

/// 空格：沒有公式、值為 `Empty`（模型預設格）。
fn is_empty(cell: &Cell) -> bool {
    cell.formula.is_none() && cell.value == Value::Empty
}

/// 數字種子的值（型別已由 [`SeedKind`] 判定，這裡只是取值）。
fn number_of(cell: &Cell) -> Option<f64> {
    match cell.value {
        Value::Number(number) => Some(number),
        _ => None,
    }
}

/// 日期種子的原文。
fn date_of(cell: &Cell) -> Option<&str> {
    match &cell.value {
        Value::Date(date) => Some(date),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CellError, CellStyle, MergeRect, Worksheet};

    fn sheet_with(cells: &[(usize, usize, &str)]) -> Worksheet {
        let mut sheet = Worksheet::new("Sheet1");
        for (row, col, input) in cells {
            sheet.set(*row, *col, Cell::from_input(input)).unwrap();
        }
        sheet
    }

    fn planned(sheet: &Worksheet, bounds: (usize, usize, usize, usize)) -> FillPlan {
        plan(sheet, bounds).expect("fill plan must succeed")
    }

    fn values(plan: &FillPlan) -> Vec<String> {
        plan.cells
            .iter()
            .map(|(_, _, cell)| cell.value.to_string())
            .collect()
    }

    fn formulas(plan: &FillPlan) -> Vec<String> {
        plan.cells
            .iter()
            .map(|(_, _, cell)| {
                cell.formula
                    .as_ref()
                    .map(|formula| formula.as_str().to_string())
                    .unwrap_or_default()
            })
            .collect()
    }

    #[test]
    fn single_column_fills_down_and_single_row_fills_right() {
        let sheet = sheet_with(&[(0, 0, "1")]);
        let plan = planned(&sheet, (0, 0, 2, 0));
        assert_eq!(plan.cells, {
            let mut expected = Vec::new();
            for row in 1..=2 {
                expected.push((
                    row,
                    0,
                    Cell {
                        formula: None,
                        value: Value::Number(1.0),
                        style: CellStyle {
                            fill: None,
                            font_colour: None,
                            alignment: None,
                        },
                    },
                ));
            }
            expected
        });

        let mut sheet = Worksheet::new("Sheet1");
        sheet.set(0, 0, Cell::from_input("1")).unwrap();
        sheet.set(0, 1, Cell::from_input("2")).unwrap();
        let plan = planned(&sheet, (0, 0, 0, 4));
        assert_eq!(values(&plan), ["3", "4", "5"]);
        assert_eq!(
            plan.cells
                .iter()
                .map(|(row, col, _)| (*row, *col))
                .collect::<Vec<_>>(),
            [(0, 2), (0, 3), (0, 4)]
        );
    }

    #[test]
    fn two_dimensional_selection_is_refused() {
        let sheet = sheet_with(&[(0, 0, "1"), (0, 1, "2")]);
        assert_eq!(
            plan(&sheet, (0, 0, 1, 1)),
            Err(FillRefusal::NotSingleAxis),
            "both axes larger than one must be refused"
        );
    }

    #[test]
    fn single_cell_has_no_target() {
        let sheet = sheet_with(&[(0, 0, "1")]);
        assert_eq!(plan(&sheet, (0, 0, 0, 0)), Err(FillRefusal::NoTarget));
    }

    #[test]
    fn merged_range_is_refused() {
        let mut sheet = Worksheet::new("Sheet1");
        sheet.set(0, 0, Cell::from_input("1")).unwrap();
        sheet.apply_load_merges([MergeRect::new(0, 0, 1, 0)]);
        assert_eq!(
            plan(&sheet, (0, 0, 3, 0)),
            Err(FillRefusal::MergedRange),
            "a selection touching a merge must be refused"
        );

        // 垂直於軸的合併會把單欄選取擴張成二維：訊息仍必須是合併，而不是
        // 叫使用者把選取改回一欄（US13）。
        let mut across = Worksheet::new("Sheet1");
        across.set(0, 0, Cell::from_input("1")).unwrap();
        across.apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
        assert_eq!(plan(&across, (0, 0, 4, 0)), Err(FillRefusal::MergedRange));

        let mut sheet = sheet_with(&[(0, 0, "1"), (0, 1, "2")]);
        sheet.apply_load_merges([MergeRect::new(4, 0, 5, 0)]);
        assert!(
            plan(&sheet, (0, 0, 2, 0)).is_ok(),
            "a merge outside the selection must not block"
        );
    }

    #[test]
    fn the_first_seed_must_be_fillable() {
        let sheet = Worksheet::new("Sheet1");
        assert_eq!(plan(&sheet, (0, 0, 2, 0)), Err(FillRefusal::NoSeed));

        let text = sheet_with(&[(0, 0, "abc")]);
        assert_eq!(plan(&text, (0, 0, 2, 0)), Err(FillRefusal::UnsupportedSeed));

        let boolean = sheet_with(&[(0, 0, "TRUE")]);
        assert_eq!(
            plan(&boolean, (0, 0, 2, 0)),
            Err(FillRefusal::UnsupportedSeed)
        );

        let mut error = Worksheet::new("Sheet1");
        error
            .set(
                0,
                0,
                Cell {
                    formula: None,
                    value: Value::Error(CellError::Div0),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .unwrap();
        assert_eq!(
            plan(&error, (0, 0, 2, 0)),
            Err(FillRefusal::UnsupportedSeed),
            "a non-formula error value is not a seed"
        );
    }

    #[test]
    fn the_second_seed_decides_single_or_double() {
        let single = sheet_with(&[(0, 0, "1")]);
        assert_eq!(
            values(&planned(&single, (0, 0, 2, 0))),
            ["1", "1"],
            "an empty second cell means one seed, and a single number copies"
        );

        let double = sheet_with(&[(0, 0, "1"), (1, 0, "2")]);
        assert_eq!(values(&planned(&double, (0, 0, 3, 0))), ["3", "4"]);

        let mixed = sheet_with(&[(0, 0, "1"), (1, 0, "2026-11-18")]);
        assert_eq!(
            plan(&mixed, (0, 0, 3, 0)),
            Err(FillRefusal::MixedSeeds),
            "number followed by date must not be guessed"
        );

        let number_then_text = sheet_with(&[(0, 0, "1"), (1, 0, "abc")]);
        assert_eq!(
            plan(&number_then_text, (0, 0, 3, 0)),
            Err(FillRefusal::MixedSeeds)
        );
    }

    #[test]
    fn a_selection_holding_only_seeds_has_no_target() {
        let sheet = sheet_with(&[(0, 0, "1"), (1, 0, "2")]);
        assert_eq!(plan(&sheet, (0, 0, 1, 0)), Err(FillRefusal::NoTarget));
        let single = sheet_with(&[(0, 0, "1")]);
        assert_eq!(
            values(&planned(&single, (0, 0, 1, 0))),
            ["1"],
            "one seed leaves one target; only a full seed pair leaves none"
        );
    }

    #[test]
    fn numbers_extend_by_the_step_without_accumulating() {
        let sheet = sheet_with(&[(0, 0, "1"), (1, 0, "2")]);
        assert_eq!(values(&planned(&sheet, (0, 0, 5, 0))), ["3", "4", "5", "6"]);

        let backwards = sheet_with(&[(0, 0, "3"), (1, 0, "2")]);
        assert_eq!(values(&planned(&backwards, (0, 0, 3, 0))), ["1", "0"]);

        let flat = sheet_with(&[(0, 0, "5"), (1, 0, "5")]);
        assert_eq!(values(&planned(&flat, (0, 0, 3, 0))), ["5", "5"]);

        let single = sheet_with(&[(0, 0, "7")]);
        assert_eq!(values(&planned(&single, (0, 0, 2, 0))), ["7", "7"]);

        // 0.1 步長照實顯示浮點尾數，不偷偷取整（ADR-0018 的誠實路線）。
        let decimals = sheet_with(&[(0, 0, "0.1"), (1, 0, "0.2")]);
        assert_eq!(
            planned(&decimals, (0, 0, 2, 0)).cells[0].2,
            Cell {
                formula: None,
                value: Value::Number(0.30000000000000004),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                },
            }
        );
    }

    #[test]
    fn non_finite_number_results_are_refused() {
        let mut infinite = Worksheet::new("Sheet1");
        infinite
            .set(
                0,
                0,
                Cell {
                    formula: None,
                    value: Value::Number(f64::INFINITY),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .unwrap();
        assert_eq!(
            plan(&infinite, (0, 0, 2, 0)),
            Err(FillRefusal::NumberOutOfRange)
        );

        let mut overflowing = Worksheet::new("Sheet1");
        overflowing
            .set(
                0,
                0,
                Cell {
                    formula: None,
                    value: Value::Number(-f64::MAX),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .unwrap();
        overflowing
            .set(
                1,
                0,
                Cell {
                    formula: None,
                    value: Value::Number(f64::MAX),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .unwrap();
        assert_eq!(
            plan(&overflowing, (0, 0, 3, 0)),
            Err(FillRefusal::NumberOutOfRange),
            "an infinite step must refuse the whole operation"
        );
    }

    #[test]
    fn dates_extend_by_days() {
        let single = sheet_with(&[(0, 0, "2026-11-18")]);
        assert_eq!(
            values(&planned(&single, (0, 0, 2, 0))),
            ["2026-11-19", "2026-11-20"]
        );

        let every_two = sheet_with(&[(0, 0, "2026-11-18"), (1, 0, "2026-11-20")]);
        assert_eq!(
            values(&planned(&every_two, (0, 0, 4, 0))),
            ["2026-11-22", "2026-11-24", "2026-11-26"]
        );

        let backwards = sheet_with(&[(0, 0, "2026-11-20"), (1, 0, "2026-11-18")]);
        assert_eq!(
            values(&planned(&backwards, (0, 0, 3, 0))),
            ["2026-11-16", "2026-11-14"]
        );

        let leap = sheet_with(&[(0, 0, "2024-02-28"), (1, 0, "2024-02-29")]);
        assert_eq!(
            values(&planned(&leap, (0, 0, 3, 0))),
            ["2024-03-01", "2024-03-02"]
        );

        let year_end = sheet_with(&[(0, 0, "2026-12-30"), (1, 0, "2026-12-31")]);
        assert_eq!(
            values(&planned(&year_end, (0, 0, 3, 0))),
            ["2027-01-01", "2027-01-02"]
        );
    }

    #[test]
    fn dates_outside_the_representable_range_refuse_the_whole_fill() {
        let end = sheet_with(&[(0, 0, "9999-12-31")]);
        assert_eq!(
            plan(&end, (0, 0, 2, 0)),
            Err(FillRefusal::DateOutOfRange),
            "9999-12-31 + 1 day is not representable"
        );

        let near_end = sheet_with(&[(0, 0, "9999-12-30"), (1, 0, "9999-12-31")]);
        assert_eq!(
            plan(&near_end, (0, 0, 3, 0)),
            Err(FillRefusal::DateOutOfRange),
            "the third target would leave the range; no partial plan"
        );

        let start = sheet_with(&[(0, 0, "0000-01-02"), (1, 0, "0000-01-01")]);
        assert_eq!(
            plan(&start, (0, 0, 2, 0)),
            Err(FillRefusal::DateOutOfRange),
            "0000-01-01 minus a day is not representable"
        );
    }

    #[test]
    fn formulas_rotate_and_shift() {
        let single = sheet_with(&[(0, 0, "=B1")]);
        assert_eq!(
            formulas(&planned(&single, (0, 0, 2, 0))),
            ["=B2", "=B3"],
            "a single formula seed copies and shifts"
        );

        let two = sheet_with(&[(0, 0, "=B1"), (1, 0, "=B2")]);
        assert_eq!(
            formulas(&planned(&two, (0, 0, 4, 0))),
            ["=B3", "=B4", "=B5"]
        );

        let pattern = sheet_with(&[(0, 0, "=B1"), (1, 0, "=C1")]);
        assert_eq!(
            formulas(&planned(&pattern, (0, 0, 4, 0))),
            ["=B3", "=C3", "=B5"],
            "two different formulas alternate by seed index"
        );

        let absolute = sheet_with(&[(0, 0, "=B$1+$C1")]);
        assert_eq!(
            formulas(&planned(&absolute, (0, 0, 1, 0))),
            ["=B$1+$C2"],
            "dollar components stay put"
        );

        let right = sheet_with(&[(0, 0, "=B1")]);
        assert_eq!(
            formulas(&planned(&right, (0, 0, 0, 2))),
            ["=C1", "=D1"],
            "right fill shifts columns"
        );
    }

    #[test]
    fn formulas_hitting_the_grid_edge_become_ref() {
        let edge = sheet_with(&[(0, 0, "=A1048576")]);
        assert_eq!(
            formulas(&planned(&edge, (0, 0, 1, 0))),
            ["=#REF!"],
            "shifting past the last row becomes #REF!"
        );
    }

    #[test]
    fn unparsable_formulas_keep_their_text_and_are_counted() {
        let broken = sheet_with(&[(0, 0, "=SUMIF(A:A,A1,B:B)")]);
        let plan = planned(&broken, (0, 0, 2, 0));
        assert_eq!(plan.skipped, 2);
        assert_eq!(
            formulas(&plan),
            ["=SUMIF(A:A,A1,B:B)", "=SUMIF(A:A,A1,B:B)"],
            "an unparsable formula is written as-is"
        );
    }

    #[test]
    fn rewritten_counts_targets_that_had_content() {
        let mut sheet = Worksheet::new("Sheet1");
        sheet.set(0, 0, Cell::from_input("1")).unwrap();
        sheet.set(1, 0, Cell::from_input("2")).unwrap();
        sheet.set(2, 0, Cell::from_input("old")).unwrap();
        sheet.set(3, 0, Cell::from_input("=C9")).unwrap();
        // A5 stays empty.
        let plan = planned(&sheet, (0, 0, 4, 0));
        assert_eq!(values(&plan), ["3", "4", "5"]);
        assert_eq!(
            plan.rewritten, 2,
            "only the text and formula targets count, never the seeds or empty cells"
        );
    }

    #[test]
    fn fill_has_no_forbidden_sibling_dependency() {
        let src = include_str!("fill.rs");
        for sibling in [
            "app",
            "io",
            "ui",
            "vim",
            "document",
            "load",
            "save",
            "structural",
            "selection",
        ] {
            assert!(
                !src.contains(&format!("crate::{sibling}")),
                "fill.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("super::{sibling}")),
                "fill.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "fill.rs must not declare sibling `{sibling}`"
            );
        }
    }
}
