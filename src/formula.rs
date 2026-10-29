//! 公式引擎（#15）：`=` 起頭 chumsky 解析、Excel 優先序、
//! 10 函數、petgraph `toposort` 依賴圖 + dirty 閉包增量重算。
//!
//! - 解析：`=` 起頭，A1 / `$` / 範圍 / 跨表（`Sheet!` / `'My Sheet'!`），
//!   運算子優先序照 Excel（`%` > 一元 `-/+` > `^` > `*` `/` > `+` `-` > `&` > 比較），
//!   10 函數 `SUM/AVERAGE/MIN/MAX/COUNT/COUNTA/IF/AND/OR/NOT`（大小寫無關）。
//! - 求值：除零 `#DIV/0!`、循環圈 `#CIRC!`（自引用與互指整圈），
//!   解析失敗 `#NAME?`（未知函數/裸名）或 `#VALUE!`（語法/型別），無效參照 `#REF!`。
//! - 增量：`recalc` 以 petgraph `toposort` 排序依賴圖（單格節點、範圍展邊），
//!   只重算 dirty 閉包，回傳 `evaluated` 計數供可觀測斷言。
//! - formualizer 僅作語義 oracle，不進依賴（ADR-0001）。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use chumsky::pratt::{infix, left, postfix, prefix, right};
use chumsky::prelude::*;
use petgraph::algo::{tarjan_scc, toposort};
use petgraph::graph::{DiGraph, NodeIndex};
use thiserror::Error;

use crate::model::{Address, CellError, Formula, MAX_COLS, MAX_ROWS, Value, Workbook, col_name};

// ── 錯誤 ──────────────────────────────────────────────

/// 公式錯誤（解析層；求值層以 [`Value::Error`] 回傳，不以 `Err` 中斷）。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FormulaError {
    /// 語法錯誤。
    #[error("公式語法錯誤：{0}")]
    Parse(String),
}

/// 是否為公式（以 `=` 起頭；單一真相源於 `model::Formula`）。
pub fn is_formula(input: &str) -> bool {
    Formula::is_formula_str(input)
}

// ── AST ───────────────────────────────────────────────

/// 二元運算子。
#[derive(Debug, Clone, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// 單一儲存格參照（`$` 只在解析期接受，求值/依賴忽略；`sheet` 為正規化表名）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellRef {
    pub sheet: Option<String>,
    pub col: usize,
    pub row: usize,
}

/// 矩形範圍參照（`sheet` 為正規化表名；`None` 表與公式同表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeRef {
    pub sheet: Option<String>,
    pub sc: usize,
    pub sr: usize,
    pub ec: usize,
    pub er: usize,
}

// ── 參照站點（ADR-0012） ──────────────────────────────

/// 參照的表前綴：原文 span 與正規化表名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetPrefix {
    /// 前綴在公式原文中的 byte span（含結尾 `!`）。
    pub span: Range<usize>,
    /// 正規化表名（引號已去除、`''` 已還原，大小寫照原文）。
    pub name: String,
}

/// 參照的一端：座標、`$` 旗標與該端 A1 文字的 span。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefEndpoint {
    /// A1 文字（含 `$`、不含表前綴）在公式原文中的 byte span。
    pub span: Range<usize>,
    /// 欄（0-based）。
    pub col: usize,
    /// 列（0-based）。
    pub row: usize,
    /// 欄前的 `$`。
    pub col_abs: bool,
    /// 列前的 `$`。
    pub row_abs: bool,
}

/// 公式中的一個參照站點（單格或範圍）；span 皆為原文 byte 位移。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceSite {
    /// 整段參照的 span（含表前綴；範圍含冒號與其間空白）。
    pub span: Range<usize>,
    /// 表前綴；無前綴（同表）為 `None`。範圍取兩端中實際出現的前綴。
    pub sheet: Option<SheetPrefix>,
    /// 範圍第二端自己的表前綴；單格或第二端無前綴為 `None`。
    ///
    /// 範圍兩端可各帶一次前綴（`Data!A1:Data!B2`），改名時兩段都要替換，
    /// 否則改寫後的範圍會被語法判成跨表而歸 `#REF!`。只有第二端帶前綴時，
    /// 此值與 [`Self::sheet`] 是同一個 span。
    pub sheet_end: Option<SheetPrefix>,
    /// 書寫順序的第一端（範圍不保證是左上角）。
    pub start: RefEndpoint,
    /// 範圍的第二端；單格為 `None`。
    pub end: Option<RefEndpoint>,
}

/// 依 `sites` 把 `formula` 拼接成新字串：`rewrite` 回 `Some` 取代該站點、
/// `None` 原樣保留；站點以外的位元組（`$`、空白、大小寫、引號、括號）原樣搬移。
///
/// `sites` 須依 `span.start` 遞增且不重疊；[`reference_sites`] 的輸出即是。
pub fn splice_refs(
    formula: &str,
    sites: &[ReferenceSite],
    mut rewrite: impl FnMut(&ReferenceSite) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(formula.len());
    let mut cursor = 0usize;
    for site in sites {
        if site.span.start < cursor || site.span.end > formula.len() {
            continue;
        }
        out.push_str(&formula[cursor..site.span.start]);
        match rewrite(site) {
            Some(text) => out.push_str(&text),
            None => out.push_str(&formula[site.span.clone()]),
        }
        cursor = site.span.end;
    }
    out.push_str(&formula[cursor..]);
    out
}

/// 貼上位移：相對分量跟 `drow`／`dcol` 走，`$` 分量不動。
///
/// 站點內只置換兩端文字，表前綴、冒號與空白原樣保留；任一端越界時整段
/// 參照換成裸 `#REF!`（不保留表前綴，與結構調整一致）。回 `None` 表示文法
/// 無法解析，呼叫端保留原文並計數。
pub fn shift_refs(formula: &str, drow: isize, dcol: isize) -> Option<String> {
    let sites = reference_sites(formula)?;
    if drow == 0 && dcol == 0 {
        return Some(formula.to_string());
    }
    Some(splice_refs(formula, &sites, |site| {
        Some(shift_site_text(formula, site, drow, dcol))
    }))
}

/// 站點內替換兩端 A1 文字；其餘 byte 原樣保留。
fn shift_site_text(formula: &str, site: &ReferenceSite, drow: isize, dcol: isize) -> String {
    let mut replacements = vec![(
        site.start.span.clone(),
        shifted_endpoint_text(&site.start, drow, dcol),
    )];
    if let Some(end) = &site.end {
        replacements.push((end.span.clone(), shifted_endpoint_text(end, drow, dcol)));
    }
    if replacements.iter().any(|(_, text)| text.is_none()) {
        return "#REF!".to_string();
    }
    let raw = &formula[site.span.clone()];
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0usize;
    for (span, text) in replacements {
        let start = span.start - site.span.start;
        let end = span.end - site.span.start;
        out.push_str(&raw[cursor..start]);
        out.push_str(&text.expect("已檢查非 None"));
        cursor = end;
    }
    out.push_str(&raw[cursor..]);
    out
}

/// 端點的 A1 文字：保留原 `$` 旗標位置，座標由呼叫端指定（0-based）。
pub fn endpoint_text(endpoint: &RefEndpoint, col: usize, row: usize) -> String {
    let mut out = String::new();
    if endpoint.col_abs {
        out.push('$');
    }
    out.push_str(&col_name(col));
    if endpoint.row_abs {
        out.push('$');
    }
    out.push_str(&(row + 1).to_string());
    out
}

/// 相對分量位移後的 A1 文字；越界回 `None`。
fn shifted_endpoint_text(endpoint: &RefEndpoint, drow: isize, dcol: isize) -> Option<String> {
    let col = if endpoint.col_abs {
        endpoint.col as isize
    } else {
        endpoint.col as isize + dcol
    };
    let row = if endpoint.row_abs {
        endpoint.row as isize
    } else {
        endpoint.row as isize + drow
    };
    if col < 0 || row < 0 || col >= MAX_COLS as isize || row >= MAX_ROWS as isize {
        return None;
    }
    Some(endpoint_text(endpoint, col as usize, row as usize))
}

/// 公式 AST（擁有制，無生命期）。
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    Text(String),
    Bool(bool),
    Error(CellError),
    Cell(CellRef),
    Range(RangeRef),
    Func(String, Vec<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Pos(Box<Expr>),
    Percent(Box<Expr>),
}

// ── 小工具：欄名/表名 ─────────────────────────────────

/// 欄字母（大小寫無關）→ 索引。
fn col_letters_to_index(letters: &str) -> Option<usize> {
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let upper = letters.to_ascii_uppercase();
    crate::model::col_index(&upper)
}

/// 正規化表名：去引號 + `''` → `'`。
fn normalize_sheet_name(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2 && t.starts_with('\'') && t.ends_with('\'') {
        t[1..t.len() - 1].replace("''", "'")
    } else {
        t.to_string()
    }
}

/// 表名格式化為公式前綴（含 `!`；含空格/特殊字時加單引號，`'` 跳脫為 `''`）。
pub fn format_sheet_prefix(name: &str) -> String {
    let simple = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    if simple {
        format!("{name}!")
    } else {
        format!("'{}'!", name.replace('\'', "''"))
    }
}

/// 活頁簿表名 → 索引（大小寫無關）。
fn resolve_sheet(workbook: &Workbook, name: &str) -> Option<usize> {
    workbook
        .sheets
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(name))
}

// ── 解析（chumsky + Pratt） ────────────────────────────

/// 解析公式字串（含 `=` 頭）為 AST。
pub fn parse(input: &str) -> Result<Expr, FormulaError> {
    parse_with_sink(input, None)
}

/// [`parse`] 的共用入口：可同時把參照站點推進 `sink`（語法與接受度不變）。
fn parse_with_sink(
    input: &str,
    sink: Option<&RefCell<Vec<ReferenceSite>>>,
) -> Result<Expr, FormulaError> {
    if !is_formula(input) {
        return Err(FormulaError::Parse("公式須以 = 起頭".to_string()));
    }
    let body = &input[1..];
    if body.trim().is_empty() {
        return Err(FormulaError::Parse("公式為空".to_string()));
    }
    expr_parser_with(sink)
        .parse(body)
        .into_result()
        .map_err(|_| FormulaError::Parse("公式語法錯誤".to_string()))
}

/// 回報公式中的每個參照站點；文法無法解析時回 `None`（`Some(vec![])` 才是
/// 「可解析但沒有參照」）。
///
/// 站點 span 皆為 `formula` 的 byte 位移（含開頭 `=`），供 [`splice_refs`] 拼接。
pub fn reference_sites(formula: &str) -> Option<Vec<ReferenceSite>> {
    let sink = RefCell::new(Vec::new());
    parse_with_sink(formula, Some(&sink)).ok()?;
    let mut sites = sink.into_inner();
    for site in &mut sites {
        offset_into_formula(site);
    }
    sites.sort_by_key(|site| site.span.start);
    sites.dedup();
    Some(sites)
}

/// 站點 span 由 body 位移換算為整條公式位移（`=` 佔 1 byte）。
fn offset_into_formula(site: &mut ReferenceSite) {
    fn offset(span: &mut Range<usize>) {
        span.start += 1;
        span.end += 1;
    }
    offset(&mut site.span);
    offset(&mut site.start.span);
    if let Some(end) = &mut site.end {
        offset(&mut end.span);
    }
    if let Some(sheet) = &mut site.sheet {
        offset(&mut sheet.span);
    }
    if let Some(sheet) = &mut site.sheet_end {
        offset(&mut sheet.span);
    }
}

/// 語法內部的原文細胞：尚無 Expr，供站點與範圍組合。
#[derive(Clone)]
struct RawSheetPrefix {
    name: String,
    span: SimpleSpan<usize>,
}

/// 裸細胞解析器的中繼輸出：表前綴、欄／列 `$`、欄字母、列數字。
type RawCellParts<'src> = (
    (
        ((Option<RawSheetPrefix>, Option<char>), &'src str),
        Option<char>,
    ),
    &'src str,
);

#[derive(Clone)]
struct RawCell {
    sheet: Option<RawSheetPrefix>,
    col: usize,
    col_abs: bool,
    row: usize,
    row_abs: bool,
    /// A1 文字（含 `$`、不含表前綴）的 span。
    span: SimpleSpan<usize>,
}

/// 把語法解析到的細胞記為公開站點（僅在收到 sink 時）。
fn record_site(sink: Option<&RefCell<Vec<ReferenceSite>>>, site: ReferenceSite) {
    if let Some(sink) = sink {
        sink.borrow_mut().push(site);
    }
}

impl RawCell {
    fn endpoint(&self) -> RefEndpoint {
        RefEndpoint {
            span: self.span.into_range(),
            col: self.col,
            row: self.row,
            col_abs: self.col_abs,
            row_abs: self.row_abs,
        }
    }

    fn site_sheet(&self) -> Option<SheetPrefix> {
        self.sheet.as_ref().map(|sheet| SheetPrefix {
            span: sheet.span.into_range(),
            name: sheet.name.clone(),
        })
    }
}

/// 整段參照的 span：起於首端（含其表前綴），迄於末端 A1 文字結尾。
fn raw_site_span(a: &RawCell, b: Option<&RawCell>) -> Range<usize> {
    let start = a
        .sheet
        .as_ref()
        .map_or(a.span.start, |prefix| prefix.span.start);
    let end = b.map_or(a.span.end, |end| end.span.end);
    start..end
}

/// 頂層 chumsky 解析器（`&str → Expr`，Pratt 處理優先序），可把參照站點推進 `sink`。
fn expr_parser_with<'src>(
    sink: Option<&'src RefCell<Vec<ReferenceSite>>>,
) -> impl Parser<'src, &'src str, Expr> + 'src {
    recursive(move |expr| {
        // — 數字：`digits[.digits][e[+-]digits]` / `.digits[e...]` —
        let num = {
            let digits = chumsky::text::digits(10);
            let int_part = chumsky::text::int(10);
            // `1` / `1.5` / `1e3` / `1.5e-2`
            let with_int = int_part
                .then(just('.').then(digits.clone()).or_not())
                .then(
                    just('e')
                        .or(just('E'))
                        .then(just('+').or(just('-')).or_not())
                        .then(digits.clone())
                        .or_not(),
                )
                .to_slice();
            // `.5` / `.5e2`
            let lead_dot = just('.')
                .then(digits.clone())
                .then(
                    just('e')
                        .or(just('E'))
                        .then(just('+').or(just('-')).or_not())
                        .then(digits.clone())
                        .or_not(),
                )
                .to_slice();
            with_int
                .or(lead_dot)
                .map(|s: &str| Expr::Number(s.parse::<f64>().unwrap_or(0.0)))
        };

        // — 字串：`"..."`（`""` 跳脫）—
        let string_lit = just('"')
            .ignore_then(
                choice((just("\"\"").to('"'), any().filter(|c: &char| *c != '"')))
                    .repeated()
                    .collect::<String>(),
            )
            .then_ignore(just('"'))
            .map(Expr::Text);

        // — 錯誤字面量：`#DIV/0!` 等（含 `#REF!`，供結構調整後公式求值）—
        let err_lit = choice((
            just("#DIV/0!").to(CellError::Div0),
            just("#CIRC!").to(CellError::Circ),
            just("#NAME?").to(CellError::Name),
            just("#VALUE!").to(CellError::Value),
            just("#REF!").to(CellError::Ref),
        ))
        .map(Expr::Error);

        // — 表前綴：`'My Sheet'!` / `Sheet2!`（回正規化名 + 原文 span）—
        let sheet_prefix = {
            let quoted = just('\'')
                .ignore_then(
                    choice((just("''").to('\''), any().filter(|c: &char| *c != '\'')))
                        .repeated()
                        .collect::<String>(),
                )
                .then_ignore(just('\''))
                .then_ignore(just('!'))
                .map(|s: String| s.replace("''", "'"));
            let unquoted = any()
                .filter(|c: &char| c.is_alphanumeric() || *c == '_' || *c == '.')
                .repeated()
                .at_least(1)
                .to_slice()
                .then_ignore(just('!'))
                .map(|s: &str| s.to_string());
            quoted.or(unquoted).map_with(|name, extra| RawSheetPrefix {
                name,
                span: extra.span(),
            })
        };

        // — 範圍：`cell(:cell)?`（雙前綴相異轉 `#REF!` 語義）—
        let cell_or_range = {
            // 先取不含 Expr 的裸細胞解析器（供範圍組合與站點回報）。
            let bare_cell = sheet_prefix
                .clone()
                .or_not()
                .then(just('$').or_not())
                .then(
                    any()
                        .filter(|c: &char| c.is_ascii_alphabetic())
                        .repeated()
                        .at_least(1)
                        .to_slice(),
                )
                .then(just('$').or_not())
                .then(
                    any()
                        .filter(|c: &char| c.is_ascii_digit())
                        .repeated()
                        .at_least(1)
                        .to_slice(),
                )
                .map_with(|raw: RawCellParts<'_>, extra| (raw, extra.span()))
                .filter_map(|(raw, span): (RawCellParts<'_>, SimpleSpan<usize>)| {
                    let ((((sheet, col_abs), col_s), row_abs), row_s) = raw;
                    let col = col_letters_to_index(col_s)?;
                    let row_num: usize = row_s.parse().ok()?;
                    if row_num == 0 {
                        return None;
                    }
                    // 表前綴在細胞開頭；端點 span 只取 A1 文字（含 `$`）。
                    let prefix_len = sheet
                        .as_ref()
                        .map_or(0, |prefix| prefix.span.end - prefix.span.start);
                    let span = SimpleSpan::from(span.start + prefix_len..span.end);
                    Some(RawCell {
                        sheet,
                        col,
                        col_abs: col_abs.is_some(),
                        row: row_num - 1,
                        row_abs: row_abs.is_some(),
                        span,
                    })
                });
            bare_cell
                .clone()
                .then(just(':').padded().ignore_then(bare_cell).or_not())
                .map(move |(a, b_opt)| {
                    let span = raw_site_span(&a, b_opt.as_ref());
                    match b_opt {
                        None => {
                            let site = ReferenceSite {
                                span,
                                sheet: a.site_sheet(),
                                sheet_end: None,
                                start: a.endpoint(),
                                end: None,
                            };
                            record_site(sink, site);
                            Expr::Cell(CellRef {
                                sheet: a.sheet.map(|prefix| prefix.name),
                                col: a.col,
                                row: a.row,
                            })
                        }
                        Some(b) => {
                            // 雙表前綴相異 → `#REF!`（Excel 無跨表矩形）。
                            let same_sheet = match (&a.sheet, &b.sheet) {
                                (Some(s1), Some(s2)) => s1.name.eq_ignore_ascii_case(&s2.name),
                                _ => true,
                            };
                            if !same_sheet {
                                return Expr::Error(CellError::Ref);
                            }
                            let site = ReferenceSite {
                                span,
                                sheet: a.site_sheet().or_else(|| b.site_sheet()),
                                sheet_end: b.site_sheet(),
                                start: a.endpoint(),
                                end: Some(b.endpoint()),
                            };
                            record_site(sink, site);
                            let sheet = a.sheet.clone().or(b.sheet.clone());
                            Expr::Range(RangeRef {
                                sheet: sheet.map(|prefix| prefix.name),
                                sc: a.col.min(b.col),
                                sr: a.row.min(b.row),
                                ec: a.col.max(b.col),
                                er: a.row.max(b.row),
                            })
                        }
                    }
                })
        };

        // — 函數呼叫：`NAME(args)`（名大小寫無關，`args` 以 `,` 分隔，可空）—
        let func_call = chumsky::text::ascii::ident()
            .then(
                expr.clone()
                    .separated_by(just(',').padded())
                    .collect::<Vec<Expr>>()
                    .delimited_by(just('(').padded(), just(')').padded()),
            )
            .map(|pair: (&str, Vec<Expr>)| Expr::Func(pair.0.to_string(), pair.1));

        // — 布林 / 裸名（未知識別字 → `#NAME?` 語義）—
        let bool_or_name = chumsky::text::ascii::ident().map(|s: &str| {
            if s.eq_ignore_ascii_case("true") {
                Expr::Bool(true)
            } else if s.eq_ignore_ascii_case("false") {
                Expr::Bool(false)
            } else {
                Expr::Error(CellError::Name)
            }
        });

        // — 括號 —
        let paren = expr
            .clone()
            .delimited_by(just('(').padded(), just(')').padded());

        // atom 優先序：錯誤字面 > 範圍/單格 > 函數 > 數字/字串/布林/括號。
        // （`A1` 須先於 `ident` 命中，否則被裸名吞掉。）
        let atom = choice((
            err_lit,
            cell_or_range,
            func_call,
            num,
            string_lit,
            bool_or_name,
            paren,
        ))
        .padded();

        // — Pratt：優先序照 Excel（數字越大越緊）—
        // `%`(90) > 一元`-/+`(80) > `^`右(70) > `* /`(60) > `+ -`(50) > `&`(40) > 比較(30)。
        let cmp_op = choice((
            just("<>").to(BinOp::Ne),
            just("<=").to(BinOp::Le),
            just(">=").to(BinOp::Ge),
            just('=').to(BinOp::Eq),
            just('<').to(BinOp::Lt),
            just('>').to(BinOp::Gt),
        ))
        .padded();

        atom.pratt((
            postfix(90, just('%').padded(), |lhs, _, _| {
                Expr::Percent(Box::new(lhs))
            }),
            prefix(80, just('-').padded(), |_, rhs, _| Expr::Neg(Box::new(rhs))),
            prefix(80, just('+').padded(), |_, rhs, _| Expr::Pos(Box::new(rhs))),
            infix(right(70), just('^').padded(), |l, _, r, _| {
                Expr::Binary(BinOp::Pow, Box::new(l), Box::new(r))
            }),
            infix(
                left(60),
                choice((just('*').to(BinOp::Mul), just('/').to(BinOp::Div))).padded(),
                |l, op, r, _| Expr::Binary(op, Box::new(l), Box::new(r)),
            ),
            infix(
                left(50),
                choice((just('+').to(BinOp::Add), just('-').to(BinOp::Sub))).padded(),
                |l, op, r, _| Expr::Binary(op, Box::new(l), Box::new(r)),
            ),
            infix(left(40), just('&').padded(), |l, _, r, _| {
                Expr::Binary(BinOp::Concat, Box::new(l), Box::new(r))
            }),
            infix(left(30), cmp_op, |l, op, r, _| {
                Expr::Binary(op, Box::new(l), Box::new(r))
            }),
        ))
    })
}

// ── 求值 ──────────────────────────────────────────────

/// 求值上下文（唯讀借用 + 預設表）。
struct Ctx<'a> {
    workbook: &'a Workbook,
    default_sheet: usize,
}

/// 取儲存格快取值（缺省空）。
fn cell_value(ctx: &Ctx, addr: Address) -> Value {
    if addr.sheet >= ctx.workbook.sheets.len() {
        return Value::Error(CellError::Ref);
    }
    ctx.workbook.sheets[addr.sheet]
        .get(addr.row, addr.col)
        .value
        .clone()
}

/// 解析單格參照 → 位址（表名大小寫無關；失配/超界回 `None` 表 `#REF!`）。
fn resolve_cell(ctx: &Ctx, r: &CellRef) -> Option<Address> {
    let sheet = match &r.sheet {
        None => ctx.default_sheet,
        Some(name) => {
            let norm = normalize_sheet_name(name);
            resolve_sheet(ctx.workbook, &norm)?
        }
    };
    if sheet >= ctx.workbook.sheets.len() {
        return None;
    }
    if r.col >= MAX_COLS || r.row >= MAX_ROWS {
        return None;
    }
    Some(Address::new(sheet, r.row, r.col))
}

/// 解析範圍 → 正規化 `(sheet, sc, sr, ec, er)`（失配回 `None`）。
fn resolve_range(ctx: &Ctx, r: &RangeRef) -> Option<(usize, usize, usize, usize, usize)> {
    let sheet = match &r.sheet {
        None => ctx.default_sheet,
        Some(name) => {
            let norm = normalize_sheet_name(name);
            resolve_sheet(ctx.workbook, &norm)?
        }
    };
    if sheet >= ctx.workbook.sheets.len() {
        return None;
    }
    if r.sc >= MAX_COLS || r.ec >= MAX_COLS || r.sr >= MAX_ROWS || r.er >= MAX_ROWS {
        return None;
    }
    Some((sheet, r.sc, r.sr, r.ec, r.er))
}

/// 值 → 數字（Excel 寬容：空 0、布林 1/0、數字字串轉換；錯誤透傳，餘 `#VALUE!`）。
fn to_number(v: &Value) -> Result<f64, CellError> {
    match v {
        Value::Empty => Ok(0.0),
        Value::Number(n) => Ok(*n),
        Value::Bool(true) => Ok(1.0),
        Value::Bool(false) => Ok(0.0),
        Value::Text(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(CellError::Value);
            }
            t.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or(CellError::Value)
        }
        Value::Date(_) => Err(CellError::Value),
        Value::Error(e) => Err(e.clone()),
    }
}

/// 值 → 布林（`0` 假、`非0` 真、`"TRUE"/"FALSE"` 大小寫無關；空假；錯誤透傳）。
fn to_bool(v: &Value) -> Result<bool, CellError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(*n != 0.0),
        Value::Empty => Ok(false),
        Value::Text(s) => {
            if s.eq_ignore_ascii_case("true") {
                Ok(true)
            } else if s.eq_ignore_ascii_case("false") {
                Ok(false)
            } else if let Ok(n) = s.trim().parse::<f64>() {
                Ok(n != 0.0)
            } else {
                Err(CellError::Value)
            }
        }
        Value::Date(_) => Err(CellError::Value),
        Value::Error(e) => Err(e.clone()),
    }
}

/// 值 → 串接字串（空 `""`、數字顯示、布林 `TRUE/FALSE`；錯誤透傳）。
fn to_concat_string(v: &Value) -> Result<String, CellError> {
    match v {
        Value::Empty => Ok(String::new()),
        Value::Number(n) => Ok(value_number_to_string(*n)),
        Value::Bool(b) => Ok(if *b {
            "TRUE".to_string()
        } else {
            "FALSE".to_string()
        }),
        Value::Text(s) | Value::Date(s) => Ok(s.clone()),
        Value::Error(e) => Err(e.clone()),
    }
}

/// 數字顯示（整數去尾零，與 `model::Value::Display` 一致用 `{n}` 語義但去 `42.0` 尾）。
fn value_number_to_string(n: f64) -> String {
    // 與 `Value::Display`（`{n}`）保持一致：直接 format。
    format!("{n}")
}

/// 型別秩（混合比較用）：數字 0 < 文字 1 < 布林 2（空視數字）。
fn type_rank(v: &Value) -> u8 {
    match v {
        Value::Empty | Value::Number(_) => 0,
        Value::Text(_) | Value::Date(_) => 1,
        Value::Bool(_) => 2,
        Value::Error(_) => 3,
    }
}

/// 比較兩值（錯誤透傳；同類數值/字串比較，異類按秩；字串大小寫無關）。
fn compare_values(a: &Value, b: &Value) -> Result<std::cmp::Ordering, CellError> {
    if let Value::Error(e) = a {
        return Err(e.clone());
    }
    if let Value::Error(e) = b {
        return Err(e.clone());
    }
    // 數字類（空/數字/布林）互比轉 f64。
    let a_num = matches!(a, Value::Empty | Value::Number(_) | Value::Bool(_));
    let b_num = matches!(b, Value::Empty | Value::Number(_) | Value::Bool(_));
    if a_num && b_num {
        let x = to_number(a)?;
        let y = to_number(b)?;
        return Ok(x.total_cmp(&y));
    }
    // 文字類互比（大小寫無關）。
    let a_str = matches!(a, Value::Text(_) | Value::Date(_));
    let b_str = matches!(b, Value::Text(_) | Value::Date(_));
    if a_str && b_str {
        let xs = match a {
            Value::Text(s) | Value::Date(s) => s.to_lowercase(),
            _ => unreachable!(),
        };
        let ys = match b {
            Value::Text(s) | Value::Date(s) => s.to_lowercase(),
            _ => unreachable!(),
        };
        return Ok(xs.cmp(&ys));
    }
    // 混合按秩。
    Ok(type_rank(a).cmp(&type_rank(b)))
}

/// 展平函數引數（純量求值 + 範圍展值；`IF` 外皆先展平）。
fn flatten_args(exprs: &[Expr], ctx: &Ctx) -> Result<Vec<Value>, CellError> {
    let mut out = Vec::new();
    for e in exprs {
        match e {
            Expr::Range(r) => {
                let (sheet, sc, sr, ec, er) = resolve_range(ctx, r).ok_or(CellError::Ref)?;
                for row in sr..=er {
                    for col in sc..=ec {
                        out.push(cell_value(ctx, Address::new(sheet, row, col)));
                    }
                }
            }
            _ => out.push(eval_expr(e, ctx)?),
        }
    }
    Ok(out)
}

/// 數字聚合（`SUM` 語義：數字+布林，忽略空/文字/日期；錯誤透傳）。
fn numeric_list(values: &[Value]) -> Result<Vec<f64>, CellError> {
    let mut out = Vec::new();
    for v in values {
        match v {
            Value::Number(n) => out.push(*n),
            Value::Bool(true) => out.push(1.0),
            Value::Bool(false) => out.push(0.0),
            Value::Empty | Value::Text(_) | Value::Date(_) => {}
            Value::Error(e) => return Err(e.clone()),
        }
    }
    Ok(out)
}

/// 求 10 函數（`IF` 惰性短路，其餘 eager；名大小寫無關；未知 `#NAME?`）。
fn eval_func(name: &str, args: &[Expr], ctx: &Ctx) -> Result<Value, CellError> {
    let upper = name.to_ascii_uppercase();
    match upper.as_str() {
        "SUM" => {
            let flat = flatten_args(args, ctx)?;
            let nums = numeric_list(&flat)?;
            Ok(Value::Number(nums.iter().sum()))
        }
        "AVERAGE" => {
            let flat = flatten_args(args, ctx)?;
            let nums = numeric_list(&flat)?;
            if nums.is_empty() {
                return Err(CellError::Div0);
            }
            Ok(Value::Number(nums.iter().sum::<f64>() / nums.len() as f64))
        }
        "MIN" => {
            let flat = flatten_args(args, ctx)?;
            let nums = numeric_list(&flat)?;
            if nums.is_empty() {
                return Ok(Value::Number(0.0));
            }
            Ok(Value::Number(
                nums.iter().cloned().fold(f64::INFINITY, f64::min),
            ))
        }
        "MAX" => {
            let flat = flatten_args(args, ctx)?;
            let nums = numeric_list(&flat)?;
            if nums.is_empty() {
                return Ok(Value::Number(0.0));
            }
            Ok(Value::Number(
                nums.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
            ))
        }
        "COUNT" => {
            // 數字計數（忽略空/文字/日期/布林/錯誤，不透傳；與 COUNTA 區分）。
            let flat = flatten_args(args, ctx)?;
            let mut n = 0usize;
            for v in &flat {
                if matches!(v, Value::Number(_)) {
                    n += 1;
                }
            }
            Ok(Value::Number(n as f64))
        }
        "COUNTA" => {
            // 非空計數（含錯誤，不透傳）。
            let flat = flatten_args(args, ctx)?;
            let mut n = 0usize;
            for v in &flat {
                if !matches!(v, Value::Empty) {
                    n += 1;
                }
            }
            Ok(Value::Number(n as f64))
        }
        "IF" => {
            if args.len() != 2 && args.len() != 3 {
                return Err(CellError::Value);
            }
            // 條件若為範圍 → `#VALUE!`（MVP 無 spill）。
            if matches!(args[0], Expr::Range(_)) {
                return Err(CellError::Value);
            }
            let cond_v = eval_expr(&args[0], ctx)?;
            let cond = to_bool(&cond_v)?;
            if cond {
                eval_expr(&args[1], ctx)
            } else if args.len() == 3 {
                eval_expr(&args[2], ctx)
            } else {
                Ok(Value::Bool(false))
            }
        }
        "AND" => {
            let flat = flatten_args(args, ctx)?;
            if flat.is_empty() {
                return Ok(Value::Bool(true));
            }
            for v in &flat {
                // 空視假（MVP 可測語義）；文字 `"TRUE"/"FALSE"` 或數字字串寬容。
                let b = to_bool(v)?;
                if !b {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        }
        "OR" => {
            let flat = flatten_args(args, ctx)?;
            if flat.is_empty() {
                return Ok(Value::Bool(false));
            }
            for v in &flat {
                let b = to_bool(v)?;
                if b {
                    return Ok(Value::Bool(true));
                }
            }
            Ok(Value::Bool(false))
        }
        "NOT" => {
            if args.len() != 1 {
                return Err(CellError::Value);
            }
            if matches!(args[0], Expr::Range(_)) {
                return Err(CellError::Value);
            }
            let v = eval_expr(&args[0], ctx)?;
            Ok(Value::Bool(!to_bool(&v)?))
        }
        _ => Err(CellError::Name),
    }
}

/// 求二元運算（錯誤透傳；除零 `#DIV/0!`；型別錯 `#VALUE!`）。
fn eval_binary(op: &BinOp, l: &Value, r: &Value) -> Result<Value, CellError> {
    if let Value::Error(e) = l {
        return Err(e.clone());
    }
    if let Value::Error(e) = r {
        return Err(e.clone());
    }
    match op {
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => {
            let a = to_number(l)?;
            let b = to_number(r)?;
            let res = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => {
                    if b == 0.0 {
                        return Err(CellError::Div0);
                    }
                    a / b
                }
                BinOp::Pow => a.powf(b),
                _ => unreachable!(),
            };
            if !res.is_finite() {
                // `0^-1` 等 inf 視除零；其餘溢位/NaN 視型別錯。
                if matches!(op, BinOp::Div | BinOp::Pow) && res.is_infinite() {
                    // `0/0` 已在除零分支；此處如 `1e308*10` 級溢位 → `#VALUE!`。
                    // 但 `0^-1`（inf）Excel 為 `#DIV/0!`：以底 0 判別。
                    if matches!(op, BinOp::Pow) && a == 0.0 && b < 0.0 {
                        return Err(CellError::Div0);
                    }
                    if matches!(op, BinOp::Div) {
                        return Err(CellError::Div0);
                    }
                }
                return Err(CellError::Value);
            }
            Ok(Value::Number(res))
        }
        BinOp::Concat => {
            let a = to_concat_string(l)?;
            let b = to_concat_string(r)?;
            Ok(Value::Text(format!("{a}{b}")))
        }
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            let ord = compare_values(l, r)?;
            let b = match op {
                BinOp::Eq => ord == std::cmp::Ordering::Equal,
                BinOp::Ne => ord != std::cmp::Ordering::Equal,
                BinOp::Lt => ord == std::cmp::Ordering::Less,
                BinOp::Le => ord != std::cmp::Ordering::Greater,
                BinOp::Gt => ord == std::cmp::Ordering::Greater,
                BinOp::Ge => ord != std::cmp::Ordering::Less,
                _ => unreachable!(),
            };
            Ok(Value::Bool(b))
        }
    }
}

/// 求單一 AST（範圍裸值 → `#VALUE!`；參照失配 → `#REF!`）。
fn eval_expr(expr: &Expr, ctx: &Ctx) -> Result<Value, CellError> {
    match expr {
        Expr::Number(n) => Ok(Value::Number(*n)),
        Expr::Text(s) => Ok(Value::Text(s.clone())),
        Expr::Bool(b) => Ok(Value::Bool(*b)),
        Expr::Error(e) => Err(e.clone()),
        Expr::Cell(r) => match resolve_cell(ctx, r) {
            Some(addr) => Ok(cell_value(ctx, addr)),
            None => Err(CellError::Ref),
        },
        // MVP 無動態陣列 spill：裸範圍作純量 → `#VALUE!`。
        Expr::Range(_) => Err(CellError::Value),
        Expr::Func(name, args) => eval_func(name, args, ctx),
        Expr::Binary(op, l, r) => {
            let lv = eval_expr(l, ctx)?;
            let rv = eval_expr(r, ctx)?;
            eval_binary(op, &lv, &rv)
        }
        Expr::Neg(e) => Ok(Value::Number(-to_number(&eval_expr(e, ctx)?)?)),
        Expr::Pos(e) => Ok(Value::Number(to_number(&eval_expr(e, ctx)?)?)),
        Expr::Percent(e) => Ok(Value::Number(to_number(&eval_expr(e, ctx)?)? / 100.0)),
    }
}

/// 對外單式求值（含 `=` 頭；錯誤轉值，不抛 `FormulaError`）。
/// 供單測 oracle；整簿重算走 [`recalc`]。
#[cfg(test)]
pub fn evaluate(formula: &str, workbook: &Workbook, default_sheet: usize) -> Value {
    match parse(formula) {
        Ok(ast) => {
            let ctx = Ctx {
                workbook,
                default_sheet,
            };
            match eval_expr(&ast, &ctx) {
                Ok(v) => v,
                Err(e) => Value::Error(e),
            }
        }
        Err(_) => Value::Error(CellError::Value),
    }
}

// ── 依賴圖 + 增量重算 ──────────────────────────────────

/// 重算統計（可觀測增量：`evaluated` 為本次實算公式格數）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecalcStats {
    /// 本次求值的公式格數（含循環標圈）。
    pub evaluated: usize,
    /// 本次標 `#CIRC!` 的格數。
    pub circ: usize,
}

/// 收集 AST 依賴（範圍展邊；失配表/超界不展，留待求值 `#REF!`）。
fn collect_deps(expr: &Expr, default_sheet: usize, workbook: &Workbook, out: &mut Vec<Address>) {
    match expr {
        Expr::Cell(r) => {
            let sheet = match &r.sheet {
                None => Some(default_sheet),
                Some(n) => {
                    let norm = normalize_sheet_name(n);
                    resolve_sheet(workbook, &norm)
                }
            };
            if let Some(s) = sheet
                && r.col < MAX_COLS
                && r.row < MAX_ROWS
                && s < workbook.sheets.len()
            {
                out.push(Address::new(s, r.row, r.col));
            }
        }
        Expr::Range(r) => {
            let sheet = match &r.sheet {
                None => Some(default_sheet),
                Some(n) => {
                    let norm = normalize_sheet_name(n);
                    resolve_sheet(workbook, &norm)
                }
            };
            if let Some(s) = sheet
                && s < workbook.sheets.len()
                && r.sc < MAX_COLS
                && r.ec < MAX_COLS
                && r.sr < MAX_ROWS
                && r.er < MAX_ROWS
            {
                for row in r.sr..=r.er {
                    for col in r.sc..=r.ec {
                        out.push(Address::new(s, row, col));
                    }
                }
            }
        }
        Expr::Func(_, args) => {
            for a in args {
                collect_deps(a, default_sheet, workbook, out);
            }
        }
        Expr::Binary(_, l, r) => {
            collect_deps(l, default_sheet, workbook, out);
            collect_deps(r, default_sheet, workbook, out);
        }
        Expr::Neg(e) | Expr::Pos(e) | Expr::Percent(e) => {
            collect_deps(e, default_sheet, workbook, out);
        }
        Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) => {}
    }
}

/// 整簿重算（dirty 閉包增量：只算初 dirty + 其傳遞依賴者）。
///
/// - 初 dirty = `dirty` 集 ∪ 各格 `dirty` 旗（載入、輸入與刪表等來源；#66 移除旗標）。
/// - 依賴圖節點為單格、範圍展邊、跨表邊帶表 id；petgraph `toposort` 定序，
///   `tarjan_scc` 找圈（自引用 + 互指整圈 `#CIRC!`）。
/// - 求值後清 `dirty` 集與命中格旗，回傳實算數（增量可觀測）。
pub fn recalc(workbook: &mut Workbook, dirty: &mut HashSet<Address>) -> RecalcStats {
    // 1. 收集公式格（位址 → 原文 + 預設表）。
    let mut formulas: Vec<(Address, String, usize)> = Vec::new();
    // 初 dirty（含格旗）。
    let mut initial: HashSet<Address> = dirty.iter().cloned().collect();
    for (si, ws) in workbook.sheets.iter().enumerate() {
        for ((row, col), cell) in ws.iter_cells() {
            let addr = Address::new(si, row, col);
            if cell.is_formula() {
                if let Some(f) = &cell.formula {
                    formulas.push((addr, f.as_str().to_string(), si));
                }
                if cell.dirty {
                    initial.insert(addr);
                }
            } else if cell.dirty {
                initial.insert(addr);
            }
        }
    }
    if formulas.is_empty() {
        dirty.clear();
        return RecalcStats {
            evaluated: 0,
            circ: 0,
        };
    }

    // 2. 解析 + 依賴（解析失敗記 Name/Value，待直接標錯）。
    let mut asts: HashMap<Address, Expr> = HashMap::new();
    let mut parse_err: HashMap<Address, CellError> = HashMap::new();
    let mut deps: HashMap<Address, Vec<Address>> = HashMap::new();
    for (addr, raw, def_sheet) in &formulas {
        match parse(raw) {
            Ok(ast) => {
                let mut d = Vec::new();
                collect_deps(&ast, *def_sheet, workbook, &mut d);
                // 去重（範圍自交、重複參照）。
                d.sort_unstable_by(|a, b| (a.sheet, a.row, a.col).cmp(&(b.sheet, b.row, b.col)));
                d.dedup();
                deps.insert(*addr, d);
                asts.insert(*addr, ast);
            }
            Err(_) => {
                // 無法細分語法 vs 未知函數：含字母`#`? 統一 `#VALUE!`？
                // 為與 `#NAME?` 驗收相容：若原文含疑似裸名（字母）則 Name？簡化一律 Value？
                // 此處選 Value（求值層錯誤）；未知函數在 AST 期已為 Name（非 parse 失敗）。
                parse_err.insert(*addr, CellError::Value);
                deps.insert(*addr, Vec::new());
            }
        }
    }

    // 3. 反向依賴（被依賴 → 依賴者）供閉包 BFS。
    let mut rdeps: HashMap<Address, Vec<Address>> = HashMap::new();
    for (f, ds) in &deps {
        for d in ds {
            rdeps.entry(*d).or_default().push(*f);
        }
    }

    // 4. dirty 閉包：初 dirty + 傳遞依賴者（僅公式格需算）。
    let formula_set: HashSet<Address> = formulas.iter().map(|(a, _, _)| *a).collect();
    let mut closure: HashSet<Address> = HashSet::new();
    let mut queue: VecDeque<Address> = VecDeque::new();
    for a in &initial {
        // 初 dirty 本身若為公式格，入閉包。
        if formula_set.contains(a) {
            if closure.insert(*a) {
                queue.push_back(*a);
            }
        }
        // 其依賴者 BFS。
        let mut bfs: VecDeque<Address> = VecDeque::new();
        bfs.push_back(*a);
        let mut seen: HashSet<Address> = HashSet::from([*a]);
        while let Some(cur) = bfs.pop_front() {
            if let Some(nexts) = rdeps.get(&cur) {
                for n in nexts {
                    if seen.insert(*n) {
                        bfs.push_back(*n);
                        if formula_set.contains(n) && closure.insert(*n) {
                            queue.push_back(*n);
                        }
                    }
                }
            }
        }
    }
    // 解析失敗但 dirty 者亦入閉包（直接標錯）。
    for (a, _) in &parse_err {
        if initial.contains(a) {
            closure.insert(*a);
        }
    }
    if closure.is_empty() {
        // 無公式需算：仍清命中非公式 dirty。
        for a in initial {
            if a.sheet < workbook.sheets.len() {
                let cur = workbook.sheets[a.sheet].get(a.row, a.col);
                if cur.dirty {
                    let mut next = cur.clone();
                    next.dirty = false;
                    let _ = workbook.sheets[a.sheet].set(a.row, a.col, next);
                }
            }
        }
        dirty.clear();
        return RecalcStats {
            evaluated: 0,
            circ: 0,
        };
    }

    // 5. 閉包子圖（petgraph）：依賴 → 被依賴（toposort 先依賴）。
    let mut graph: DiGraph<Address, ()> = DiGraph::new();
    let mut idx_of: HashMap<Address, NodeIndex> = HashMap::new();
    let mut addr_of: HashMap<NodeIndex, Address> = HashMap::new();
    for a in &closure {
        let ix = graph.add_node(*a);
        idx_of.insert(*a, ix);
        addr_of.insert(ix, *a);
    }
    for f in &closure {
        if let Some(ds) = deps.get(f) {
            for d in ds {
                if closure.contains(d)
                    && let (Some(&fi), Some(&di)) = (idx_of.get(f), idx_of.get(d))
                {
                    // 依賴 d → 被依賴 f。
                    graph.add_edge(di, fi, ());
                }
            }
        }
    }

    // 6. 圈偵測（tarjan_scc：多點 SCC 或自環皆圈，整圈 `#CIRC!`）。
    let sccs = tarjan_scc(&graph);
    let mut circ_set: HashSet<Address> = HashSet::new();
    for comp in &sccs {
        if comp.len() > 1 {
            for ix in comp {
                if let Some(a) = addr_of.get(ix) {
                    circ_set.insert(*a);
                }
            }
        } else if comp.len() == 1 {
            let ix = comp[0];
            // 自環？
            if graph.contains_edge(ix, ix)
                && let Some(a) = addr_of.get(&ix)
            {
                circ_set.insert(*a);
            }
        }
    }

    // 7. 先標圈（值 `#CIRC!` + 清旗），計數。
    let mut evaluated = 0usize;
    let circ_n = circ_set.len();
    for a in &circ_set {
        if a.sheet < workbook.sheets.len() {
            let mut cell = workbook.sheets[a.sheet].get(a.row, a.col);
            cell.value = Value::Error(CellError::Circ);
            cell.dirty = false;
            let _ = workbook.sheets[a.sheet].set(a.row, a.col, cell);
            evaluated += 1;
        }
    }

    // 8. 餘下 DAG toposort 定序求值（含解析失敗直標錯；圈依賴透傳 `#CIRC!`）。
    let remaining: HashSet<Address> = closure.difference(&circ_set).cloned().collect();
    let mut order: Vec<Address> = Vec::new();
    if !remaining.is_empty() {
        // 重建餘圖（去圈）再 toposort。
        let mut g2: DiGraph<Address, ()> = DiGraph::new();
        let mut i2: HashMap<Address, NodeIndex> = HashMap::new();
        let mut a2: HashMap<NodeIndex, Address> = HashMap::new();
        for a in &remaining {
            let ix = g2.add_node(*a);
            i2.insert(*a, ix);
            a2.insert(ix, *a);
        }
        for f in &remaining {
            if let Some(ds) = deps.get(f) {
                for d in ds {
                    if remaining.contains(d)
                        && let (Some(&fi), Some(&di)) = (i2.get(f), i2.get(d))
                    {
                        g2.add_edge(di, fi, ());
                    }
                }
            }
        }
        match toposort(&g2, None) {
            Ok(ixs) => {
                for ix in ixs {
                    if let Some(a) = a2.get(&ix) {
                        order.push(*a);
                    }
                }
            }
            Err(_) => {
                // 理論不可達（圈已摘）；兜底全標圈。
                for a in &remaining {
                    if a.sheet < workbook.sheets.len() {
                        let mut cell = workbook.sheets[a.sheet].get(a.row, a.col);
                        cell.value = Value::Error(CellError::Circ);
                        cell.dirty = false;
                        let _ = workbook.sheets[a.sheet].set(a.row, a.col, cell);
                        evaluated += 1;
                    }
                }
                order.clear();
            }
        }
    }

    for addr in order {
        // 解析失敗直標錯。
        if let Some(e) = parse_err.get(&addr) {
            if addr.sheet < workbook.sheets.len() {
                let mut cell = workbook.sheets[addr.sheet].get(addr.row, addr.col);
                cell.value = Value::Error(e.clone());
                cell.dirty = false;
                let _ = workbook.sheets[addr.sheet].set(addr.row, addr.col, cell);
                evaluated += 1;
            }
            continue;
        }
        let ast = match asts.get(&addr) {
            Some(a) => a.clone(),
            None => continue,
        };
        // 以當前簿快照求值（依賴已按序新，圈已 `#CIRC!` 透傳）。
        let v = {
            let ctx = Ctx {
                workbook: &*workbook,
                default_sheet: addr.sheet,
            };
            match eval_expr(&ast, &ctx) {
                Ok(val) => val,
                Err(e) => Value::Error(e),
            }
        };
        if addr.sheet < workbook.sheets.len() {
            let mut cell = workbook.sheets[addr.sheet].get(addr.row, addr.col);
            cell.value = v;
            cell.dirty = false;
            let _ = workbook.sheets[addr.sheet].set(addr.row, addr.col, cell);
            evaluated += 1;
        }
    }

    // 9. 清 dirty（集 + 初 dirty 非公式格旗）。
    dirty.clear();
    for a in initial {
        if circ_set.contains(&a) || remaining.contains(&a) {
            continue;
        }
        if a.sheet < workbook.sheets.len() {
            let cur = workbook.sheets[a.sheet].get(a.row, a.col);
            if cur.dirty {
                let mut next = cur.clone();
                next.dirty = false;
                let _ = workbook.sheets[a.sheet].set(a.row, a.col, next);
            }
        }
    }

    RecalcStats {
        evaluated,
        circ: circ_n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, MAX_COLS};

    fn wb_with(cells: &[(&str, &str)]) -> Workbook {
        // `[("A1", "1"), ("B1", "=A1+1")]`：A1 式位址（單表）。
        let mut wb = Workbook::new();
        for (a1, input) in cells {
            let (row, col) = a1_to_rc(a1);
            wb.sheets[0]
                .set(row, col, Cell::from_input(input))
                .expect("in-bounds");
        }
        wb
    }

    fn a1_to_rc(a1: &str) -> (usize, usize) {
        let mut col_s = String::new();
        let mut row_s = String::new();
        for ch in a1.chars() {
            if ch.is_ascii_alphabetic() && row_s.is_empty() {
                col_s.push(ch);
            } else {
                row_s.push(ch);
            }
        }
        let col = crate::model::col_index(&col_s.to_ascii_uppercase()).unwrap();
        let row: usize = row_s.parse::<usize>().unwrap() - 1;
        (row, col)
    }

    fn recalc_all(wb: &mut Workbook) -> RecalcStats {
        let mut dirty: HashSet<Address> = HashSet::new();
        // 全公式初 dirty（全量語義，供單測）。
        for (si, ws) in wb.sheets.iter().enumerate() {
            for ((row, col), cell) in ws.iter_cells() {
                if cell.is_formula() {
                    dirty.insert(Address::new(si, row, col));
                }
            }
        }
        // 非公式變更亦 dirty（依賴閉包起點）。
        recalc(wb, &mut dirty)
    }

    fn value_at(wb: &Workbook, a1: &str) -> Value {
        let (row, col) = a1_to_rc(a1);
        wb.sheets[0].get(row, col).value.clone()
    }

    #[test]
    fn formula_head_is_equals() {
        assert!(is_formula("=1+1"));
        assert!(!is_formula("hello"));
    }

    #[test]
    fn single_evaluate_oracle_for_pure_expressions() {
        // 單式 oracle（無參照純量）：`evaluate` 直算不經圖。
        let wb = Workbook::new();
        assert_eq!(evaluate("=1+2*3", &wb, 0), Value::Number(7.0));
        assert_eq!(evaluate("=SUM(1,2,3)", &wb, 0), Value::Number(6.0));
        assert_eq!(evaluate("=1/0", &wb, 0), Value::Error(CellError::Div0));
    }

    #[test]
    fn equal_prefix_and_basic_arithmetic_with_precedence() {
        // 優先序照 Excel：`2+3*4=14`，`(2+3)*4=20`，`2^3^2=512`，`50%=0.5`。
        let mut wb = wb_with(&[
            ("A1", "=2+3*4"),
            ("A2", "=(2+3)*4"),
            ("A3", "=2^3^2"),
            ("A4", "=50%"),
            ("A5", "=-2^2"),
            ("A6", "=1+2&3"),
        ]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "A1"), Value::Number(14.0));
        assert_eq!(value_at(&wb, "A2"), Value::Number(20.0));
        assert_eq!(value_at(&wb, "A3"), Value::Number(512.0));
        assert_eq!(value_at(&wb, "A4"), Value::Number(0.5));
        // Excel `-2^2=4`（一元負號先於 `^`）。
        assert_eq!(value_at(&wb, "A5"), Value::Number(4.0));
        // `+` 先於 `&`：`(1+2)&3 = "33"`。
        assert_eq!(value_at(&wb, "A6"), Value::Text("33".to_string()));
    }

    #[test]
    fn ten_functions_each_at_least_one_case() {
        let mut wb = wb_with(&[
            ("A1", "1"),
            ("A2", "2"),
            ("A3", "3"),
            ("B1", "=SUM(A1:A3)"),
            ("B2", "=AVERAGE(A1:A3)"),
            ("B3", "=MIN(A1:A3)"),
            ("B4", "=MAX(A1:A3)"),
            ("B5", "=COUNT(A1:A3)"),
            ("B6", "=COUNTA(A1:A3)"),
            ("B7", "=IF(A1=1,10,20)"),
            ("B8", "=AND(A1=1,A2=2)"),
            ("B9", "=OR(A1=9,A2=2)"),
            ("B10", "=NOT(A1=9)"),
        ]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Number(6.0));
        assert_eq!(value_at(&wb, "B2"), Value::Number(2.0));
        assert_eq!(value_at(&wb, "B3"), Value::Number(1.0));
        assert_eq!(value_at(&wb, "B4"), Value::Number(3.0));
        assert_eq!(value_at(&wb, "B5"), Value::Number(3.0));
        assert_eq!(value_at(&wb, "B6"), Value::Number(3.0));
        assert_eq!(value_at(&wb, "B7"), Value::Number(10.0));
        assert_eq!(value_at(&wb, "B8"), Value::Bool(true));
        assert_eq!(value_at(&wb, "B9"), Value::Bool(true));
        assert_eq!(value_at(&wb, "B10"), Value::Bool(true));
    }

    #[test]
    fn reference_forms_each_one_case() {
        // `A1` / `$A1` / `A$1` / `$A$1` / 範圍 / 跨表。
        let mut wb = Workbook::new();
        wb.sheets.push(crate::model::Worksheet::new("Sheet2"));
        wb.sheets[0].set(0, 0, Cell::from_input("5")).unwrap(); // A1=5
        wb.sheets[1].set(0, 0, Cell::from_input("7")).unwrap(); // Sheet2!A1=7
        wb.sheets[0].set(1, 1, Cell::from_input("=A1")).unwrap(); // B2=A1
        wb.sheets[0].set(2, 1, Cell::from_input("=$A1")).unwrap();
        wb.sheets[0].set(3, 1, Cell::from_input("=A$1")).unwrap();
        wb.sheets[0].set(4, 1, Cell::from_input("=$A$1")).unwrap();
        wb.sheets[0]
            .set(5, 1, Cell::from_input("=SUM(A1:A1)"))
            .unwrap();
        wb.sheets[0]
            .set(6, 1, Cell::from_input("=Sheet2!A1"))
            .unwrap();
        wb.sheets[0]
            .set(7, 1, Cell::from_input("='Sheet2'!A1+1"))
            .unwrap();
        recalc_all(&mut wb);
        for row in [1, 2, 3, 4] {
            assert_eq!(
                wb.sheets[0].get(row, 1).value,
                Value::Number(5.0),
                "row {row} must be 5"
            );
        }
        assert_eq!(wb.sheets[0].get(5, 1).value, Value::Number(5.0));
        assert_eq!(wb.sheets[0].get(6, 1).value, Value::Number(7.0));
        assert_eq!(wb.sheets[0].get(7, 1).value, Value::Number(8.0));
        let _ = MAX_COLS;
    }

    #[test]
    fn div0_and_circ_whole() {
        // 除零 `#DIV/0!`。
        let mut wb = wb_with(&[("A1", "=1/0"), ("A2", "=AVERAGE(B1:B2)")]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "A1"), Value::Error(CellError::Div0));
        // 自引用整圈 `#CIRC!`。
        let mut wb2 = wb_with(&[("A1", "=A1+1")]);
        recalc_all(&mut wb2);
        assert_eq!(value_at(&wb2, "A1"), Value::Error(CellError::Circ));
        // 雙格互指整圈皆 `#CIRC!`。
        let mut wb3 = wb_with(&[("A1", "=B1"), ("B1", "=A1")]);
        recalc_all(&mut wb3);
        assert_eq!(value_at(&wb3, "A1"), Value::Error(CellError::Circ));
        assert_eq!(wb3.sheets[0].get(0, 1).value, Value::Error(CellError::Circ));
    }

    #[test]
    fn incremental_only_recalcs_dirty_closure() {
        // 100 無關公式 + 1 鏈：改一格只重算其閉包（計數可觀測）。
        let mut wb = Workbook::new();
        for i in 0..100 {
            wb.sheets[0]
                .set(i, 5, Cell::from_input(&format!("={}+1", i + 1000)))
                .unwrap();
        }
        wb.sheets[0].set(0, 0, Cell::from_input("1")).unwrap();
        wb.sheets[0].set(1, 0, Cell::from_input("=A1+1")).unwrap();
        wb.sheets[0].set(2, 0, Cell::from_input("=A2+1")).unwrap();
        // 全量初算。
        let st0 = recalc_all(&mut wb);
        assert!(
            st0.evaluated >= 102,
            "full must eval all, got {}",
            st0.evaluated
        );
        assert_eq!(value_at(&wb, "A3"), Value::Number(3.0));
        // 改 A1 只重算 A1 鏈（A2/A3），不碰 F 列 100 格。
        wb.sheets[0].set(0, 0, Cell::from_input("10")).unwrap();
        let mut dirty = HashSet::from([Address::new(0, 0, 0)]);
        // 順帶把改格的格旗視 dirty（from_input 非公式無旗，此處顯式不需）。
        let st = recalc(&mut wb, &mut dirty);
        assert_eq!(value_at(&wb, "A3"), Value::Number(12.0));
        assert!(
            st.evaluated <= 3,
            "incremental must be <=3, got {}",
            st.evaluated
        );
        assert!(
            st.evaluated < 100,
            "must not degrade to full, got {}",
            st.evaluated
        );
    }

    #[test]
    fn if_is_lazy_and_cross_sheet_chain() {
        // `IF(TRUE,1,1/0)=1`（惰性）；跨表鏈求值。
        let mut wb = Workbook::new();
        wb.sheets.push(crate::model::Worksheet::new("S2"));
        wb.sheets[0].set(0, 0, Cell::from_input("2")).unwrap();
        wb.sheets[1]
            .set(0, 0, Cell::from_input("=Sheet1!A1*3"))
            .unwrap();
        wb.sheets[0]
            .set(1, 0, Cell::from_input("=IF(TRUE,1,1/0)"))
            .unwrap();
        wb.sheets[0]
            .set(2, 0, Cell::from_input("=IF(FALSE,1/0,2)"))
            .unwrap();
        wb.sheets[0]
            .set(3, 0, Cell::from_input("=S2!A1+1"))
            .unwrap();
        recalc_all(&mut wb);
        assert_eq!(wb.sheets[0].get(1, 0).value, Value::Number(1.0));
        assert_eq!(wb.sheets[0].get(2, 0).value, Value::Number(2.0));
        assert_eq!(wb.sheets[1].get(0, 0).value, Value::Number(6.0));
        assert_eq!(wb.sheets[0].get(3, 0).value, Value::Number(7.0));
    }

    #[test]
    fn unknown_func_is_name_and_bad_ref_is_ref() {
        let mut wb = wb_with(&[("A1", "=FOO(1)"), ("A2", "=NoSuch!A1"), ("A3", "=\"a\"+1")]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "A1"), Value::Error(CellError::Name));
        assert_eq!(value_at(&wb, "A2"), Value::Error(CellError::Ref));
        assert_eq!(value_at(&wb, "A3"), Value::Error(CellError::Value));
    }

    #[test]
    fn deleted_sheet_ref_becomes_ref_without_panic() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").expect("add");
        wb.sheets[1].set(0, 0, Cell::from_input("5")).unwrap();
        wb.sheets[0]
            .set(0, 1, Cell::from_input("=Data!A1"))
            .unwrap();
        recalc_all(&mut wb);
        assert_eq!(
            wb.sheets[0].get(0, 1).value,
            Value::Number(5.0),
            "cross-sheet must evaluate before delete"
        );
        wb.remove_sheet(1).expect("remove Data");
        // 殘留公式求值轉 `#REF!`，不斷言 panic。
        recalc_all(&mut wb);
        assert_eq!(
            wb.sheets[0].get(0, 1).value,
            Value::Error(CellError::Ref),
            "dangling cross-sheet must be #REF!"
        );
    }

    #[test]
    fn cross_sheet_range_ref_evaluates() {
        // 跨表範圍求值；改名後前綴改寫與重算由 structural 的改名測試覆蓋。
        let mut wb = Workbook::new();
        wb.add_sheet("Data").expect("add");
        wb.sheets[1].set(0, 0, Cell::from_input("1")).unwrap();
        wb.sheets[1].set(1, 0, Cell::from_input("2")).unwrap();
        wb.sheets[1].set(2, 0, Cell::from_input("3")).unwrap();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("=SUM(Data!A1:A3)"))
            .unwrap();
        recalc_all(&mut wb);
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Number(6.0));
    }

    // ── 參照站點（#58） ──────────────────────────────────

    fn site_text<'a>(formula: &'a str, site: &ReferenceSite) -> &'a str {
        &formula[site.span.clone()]
    }

    /// 可解析公式的站點；新介面的 `None` 由專門的測試釘住。
    fn sites(formula: &str) -> Vec<ReferenceSite> {
        reference_sites(formula).expect("formula parses")
    }

    fn shifted(formula: &str, drow: isize, dcol: isize) -> String {
        shift_refs(formula, drow, dcol).expect("formula parses")
    }

    #[test]
    fn reference_sites_report_single_cell_and_range_spans() {
        let formula = "=SUM(A1:B2,$C$3)";
        let sites = sites(formula);
        assert_eq!(sites.len(), 2, "one range and one cell");
        // 範圍：整段含冒號，兩端各自的座標與 `$` 旗標。
        assert_eq!(site_text(formula, &sites[0]), "A1:B2");
        assert!(sites[0].sheet.is_none());
        assert_eq!((sites[0].start.col, sites[0].start.row), (0, 0));
        assert!(!sites[0].start.col_abs);
        assert!(!sites[0].start.row_abs);
        let end = sites[0].end.as_ref().expect("range end");
        assert_eq!((end.col, end.row), (1, 1));
        assert!(!end.col_abs);
        assert!(!end.row_abs);
        // 單格：`$` 旗標，無終端。
        assert_eq!(site_text(formula, &sites[1]), "$C$3");
        assert_eq!((sites[1].start.col, sites[1].start.row), (2, 2));
        assert!(sites[1].start.col_abs);
        assert!(sites[1].start.row_abs);
        assert!(sites[1].end.is_none());
    }

    #[test]
    fn reference_sites_report_single_dollar_on_range_endpoints() {
        // 範圍只在一端帶 `$`：旗標必須跟著該端，另一端與座標不受影響。
        let formula = "=SUM($A1:B2,A$1:B2)";
        let sites = sites(formula);
        assert_eq!(sites.len(), 2);

        assert_eq!(site_text(formula, &sites[0]), "$A1:B2");
        assert_eq!((sites[0].start.col, sites[0].start.row), (0, 0));
        assert!(sites[0].start.col_abs, "`$A1` 的欄是絕對");
        assert!(!sites[0].start.row_abs);
        let end = sites[0].end.as_ref().expect("range end");
        assert_eq!((end.col, end.row), (1, 1));
        assert!(!end.col_abs);
        assert!(!end.row_abs);

        assert_eq!(site_text(formula, &sites[1]), "A$1:B2");
        assert_eq!((sites[1].start.col, sites[1].start.row), (0, 0));
        assert!(!sites[1].start.col_abs);
        assert!(sites[1].start.row_abs, "`A$1` 的列是絕對");
        let end = sites[1].end.as_ref().expect("range end");
        assert_eq!((end.col, end.row), (1, 1));
        assert!(!end.col_abs);
        assert!(!end.row_abs);
    }

    #[test]
    fn reference_sites_report_quoted_sheet_prefix_span_and_name() {
        let formula = "='My Sheet'!A1+'O''Brien'!$B$2";
        let sites = sites(formula);
        assert_eq!(sites.len(), 2);
        assert_eq!(site_text(formula, &sites[0]), "'My Sheet'!A1");
        let sheet = sites[0].sheet.as_ref().expect("quoted prefix");
        assert_eq!(&formula[sheet.span.clone()], "'My Sheet'!");
        assert_eq!(sheet.name, "My Sheet");
        assert_eq!(
            &formula[sites[0].start.span.clone()],
            "A1",
            "endpoint span excludes the prefix"
        );
        let sheet = sites[1].sheet.as_ref().expect("doubled apostrophe prefix");
        assert_eq!(&formula[sheet.span.clone()], "'O''Brien'!");
        assert_eq!(sheet.name, "O'Brien");
        assert!(sites[1].start.col_abs);
        assert!(sites[1].start.row_abs);
    }

    #[test]
    fn reference_sites_report_both_range_endpoint_prefixes() {
        let formula = "=SUM(Data!A1:Data!B2)";
        let found = sites(formula);
        assert_eq!(found.len(), 1);
        let first = found[0].sheet.as_ref().expect("first prefix");
        assert_eq!(&formula[first.span.clone()], "Data!");
        assert_eq!(first.name, "Data");
        let second = found[0].sheet_end.as_ref().expect("second prefix");
        assert_eq!(&formula[second.span.clone()], "Data!");
        assert_eq!(second.name, "Data");
        assert_ne!(first.span, second.span);

        // 只有第二端帶前綴時，`sheet` 是該前綴（沿用既有語意），`sheet_end`
        // 指向同一個 span。
        let formula = "=SUM(A1:Data!B2)";
        let found = sites(formula);
        let end = found[0].sheet_end.as_ref().expect("end prefix");
        assert_eq!(&formula[end.span.clone()], "Data!");
        assert_eq!(
            found[0].sheet.as_ref().map(|prefix| prefix.span.clone()),
            Some(end.span.clone())
        );

        // 單格沒有第二端前綴。
        let single = sites("=A1");
        assert!(single[0].sheet_end.is_none());
    }

    #[test]
    fn reference_sites_skip_string_literals_and_identifier_boundaries() {
        // 字串字面量內的 `A1` 不是參照。
        assert!(sites("=INDIRECT(\"A1\")").is_empty());
        let formula = "=\"A1\"&A1";
        let found = sites(formula);
        assert_eq!(found.len(), 1, "only the bare A1 is a ref");
        assert_eq!(site_text(formula, &found[0]), "A1");
        // 識別字一部分（`A1B`、`LOG10`）整體不成語法，由 `None` 回報。
        assert!(reference_sites("=A1B").is_none());
        assert!(reference_sites("=LOG10(A5)").is_none());
        // 錯誤原子不是參照，但整條公式可解析。
        assert!(sites("=SUM(#REF!)").is_empty());
    }

    #[test]
    fn reference_sites_keep_range_endpoints_in_written_order() {
        let formula = "=SUM(B2:A1)";
        let sites = sites(formula);
        assert_eq!(sites.len(), 1);
        assert_eq!((sites[0].start.col, sites[0].start.row), (1, 1));
        let end = sites[0].end.as_ref().expect("range end");
        assert_eq!((end.col, end.row), (0, 0));
    }

    #[test]
    fn reference_sites_find_function_arguments() {
        let formula = "=VLOOKUP(A1,B2:C3,2,FALSE)";
        let sites = sites(formula);
        assert_eq!(sites.len(), 2);
        assert_eq!(site_text(formula, &sites[0]), "A1");
        assert_eq!(site_text(formula, &sites[1]), "B2:C3");
        assert_eq!((sites[0].start.col, sites[0].start.row), (0, 0));
        assert_eq!((sites[1].start.col, sites[1].start.row), (1, 1));
        assert_eq!(
            sites[1].end.as_ref().map(|end| (end.col, end.row)),
            Some((2, 2))
        );
    }

    #[test]
    fn splice_refs_rewrites_only_site_spans() {
        let formula = "=SUM( 'My Sheet'!A1 , B$2 )";
        let sites = sites(formula);
        assert_eq!(sites.len(), 2);
        let out = splice_refs(formula, &sites, |site| {
            if site.start.col == 0 {
                Some("#REF!".to_string())
            } else {
                None
            }
        });
        // 站點外（引號、空白、`$`、括號）原樣；未改寫的站點原樣。
        assert_eq!(out, "=SUM( #REF! , B$2 )");
    }

    #[test]
    fn shift_refs_moves_relative_and_keeps_absolute_components() {
        assert_eq!(shifted("=A1", 1, 1), "=B2");
        assert_eq!(shifted("=$A$1", 1, 1), "=$A$1");
        assert_eq!(shifted("=$A1", 1, 1), "=$A2");
        assert_eq!(shifted("=A$1", 1, 1), "=B$1");
        assert_eq!(shifted("=A1+B2", 0, 1), "=B1+C2");
        assert_eq!(shifted("=SUM(A1:B2)", 1, 0), "=SUM(A2:B3)");
        assert_eq!(shifted("=SUM($A1:B$2)", 1, 1), "=SUM($A2:C$2)");
    }

    #[test]
    fn shift_refs_preserves_sheets_strings_and_surrounding_bytes() {
        assert_eq!(shifted("=\"A1\"&A1", 1, 0), "=\"A1\"&A2");
        // 多位元組字元之前的站點仍以 byte span 拼接。
        assert_eq!(shifted("=\"中文\"&A1", 1, 0), "=\"中文\"&A2");
        assert_eq!(shifted("=Sheet2!A1", 1, 1), "=Sheet2!B2");
        assert_eq!(shifted("='My Sheet'!A1", 1, 0), "='My Sheet'!A2");
        assert_eq!(
            shifted("=SUM( 'My Sheet'!A1 , B2 )", 1, 0),
            "=SUM( 'My Sheet'!A2 , B3 )"
        );
        // 函數名大小寫與範圍內的空白原樣保留。
        assert_eq!(shifted("=sum(A1 : B2)", 1, 0), "=sum(A2 : B3)");
        assert_eq!(shifted("=$A$1+B$2", 5, 5), "=$A$1+G$2");
        // 零位移原樣。
        assert_eq!(shifted("=A1+$B$2", 0, 0), "=A1+$B$2");
    }

    #[test]
    fn reference_sites_report_none_only_when_the_grammar_cannot_parse() {
        assert_eq!(
            reference_sites("=1+1"),
            Some(Vec::new()),
            "可解析但沒有參照 → 空站點，不是 None"
        );
        assert_eq!(reference_sites("=SUMIF(A:A,A1,B:B)"), None);
        assert_eq!(reference_sites("=A1B"), None);
    }

    #[test]
    fn shift_refs_reports_none_when_the_grammar_cannot_parse() {
        assert_eq!(shift_refs("=A1B+A1", 1, 0), None);
        assert_eq!(shift_refs("=SUMIF(A:A,A1,B:B)", 1, 0), None);
        assert_eq!(
            shift_refs("=SUMIF(A:A,A1,B:B)", 0, 0),
            None,
            "零位移也要先判定可解析，語法外公式由呼叫端計數"
        );
    }

    #[test]
    fn shift_refs_emits_bare_ref_at_grid_edges() {
        assert_eq!(shifted("=A1", 0, -1), "=#REF!");
        assert_eq!(shifted("=S!A1", 0, -1), "=#REF!");
        assert_eq!(shifted("=A1", -1, 0), "=#REF!");
        assert_eq!(shifted("=SUM(A1:B2)", 0, -1), "=SUM(#REF!)");
        // 欄／列上限。
        assert_eq!(shifted("=IV1", 0, 1), "=#REF!");
        assert_eq!(shifted("=A10000", 1, 0), "=#REF!");
    }

    /// 依 AST 順序收集參照座標：單格 `(col,row,col,row)`，範圍 `(sc,sr,ec,er)`。
    fn reference_coords(expr: &Expr, out: &mut Vec<(usize, usize, usize, usize)>) {
        match expr {
            Expr::Cell(cell) => out.push((cell.col, cell.row, cell.col, cell.row)),
            Expr::Range(range) => out.push((range.sc, range.sr, range.ec, range.er)),
            Expr::Func(_, args) => {
                for arg in args {
                    reference_coords(arg, out);
                }
            }
            Expr::Binary(_, left, right) => {
                reference_coords(left, out);
                reference_coords(right, out);
            }
            Expr::Neg(inner) | Expr::Pos(inner) | Expr::Percent(inner) => {
                reference_coords(inner, out);
            }
            Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) => {}
        }
    }

    #[test]
    fn grammar_acceptance_probes_are_unchanged() {
        for accepted in [
            "=VLOOKUP(A1,B2:C3,2,FALSE)",
            "=IF(A1,1,2)",
            "=INDIRECT(\"A1\")",
            "=SUM(A1:B2)",
        ] {
            assert!(parse(accepted).is_ok(), "must accept {accepted}");
        }
        for rejected in [
            "=SUMIF(A:A,A1,B:B)",
            "=SUM(1:1)",
            "=LOG10(A1)",
            "=ATAN2(A1,B1)",
            "={1,2;3,4}",
            "=[Book1]Sheet1!A1",
            "=A1:B2 C3",
        ] {
            assert!(parse(rejected).is_err(), "must reject {rejected}");
        }
    }

    #[test]
    fn splice_rewrite_reparses_to_shifted_coordinates() {
        let formula = "=SUM(A1:B2)+$C$3+VLOOKUP(D4,Sheet2!E5:F6,2,FALSE)";
        let sites = sites(formula);
        // 每個站點的替換文字由人工算好（與 shift_refs 實作無關）。
        let replacements = ["B2:C3", "$C$3", "E5", "Sheet2!F6:G7"];
        assert_eq!(sites.len(), replacements.len());
        let mut next = replacements.iter();
        let rewritten = splice_refs(formula, &sites, |_| {
            Some(next.next().expect("one replacement per site").to_string())
        });
        assert!(next.next().is_none(), "every site consumed");
        assert_eq!(
            rewritten,
            "=SUM(B2:C3)+$C$3+VLOOKUP(E5,Sheet2!F6:G7,2,FALSE)"
        );
        // 同一個位移經 shift_refs 產生同一段文字。
        assert_eq!(
            shift_refs(formula, 1, 1).as_deref(),
            Some(rewritten.as_str())
        );
        // Oracle：改寫後重新解析，座標等於手算的位移結果。
        let mut coords = Vec::new();
        reference_coords(&parse(&rewritten).expect("改寫後仍可解析"), &mut coords);
        assert_eq!(
            coords,
            vec![(1, 1, 2, 2), (2, 2, 2, 2), (4, 4, 4, 4), (5, 5, 6, 6)]
        );
    }
}
