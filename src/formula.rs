//! 公式引擎（#15）：`=` 起頭 chumsky 解析、Excel 優先序、
//! 16 函數、petgraph `toposort` 依賴圖 + 陳舊閉包增量重算。
//!
//! - 解析：`=` 起頭，A1 / `$` / 範圍 / 跨表（`Sheet!` / `'My Sheet'!`），
//!   運算子優先序照 Excel（`%` > 一元 `-/+` > `^` > `*` `/` > `+` `-` > `&` > 比較），
//!   16 函數 `SUM/AVERAGE/MIN/MAX/COUNT/COUNTA/IF/AND/OR/NOT`
//!   ＋`ABS/ROUND/LEN/CONCATENATE/ISERROR/IFERROR`（大小寫無關；檔內的
//!   `_xlfn.` Future Function 前綴先剝掉）。
//! - 求值：除零 `#DIV/0!`、循環圈 `#CIRC!`（自引用與互指整圈），
//!   解析失敗 `#NAME?`（未知函數/裸名）或 `#VALUE!`（語法/型別），無效參照 `#REF!`。
//! - 增量：`recalc` 以 petgraph `toposort` 排序依賴圖（單格節點、範圍只連矩形內
//!   已用格與本輪清空的種子），只重算提交接縫給的陳舊閉包，回傳 `evaluated`
//!   計數供可觀測斷言。
//! - formualizer 僅作語義 oracle，不進依賴（ADR-0001）。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use chumsky::pratt::{infix, left, postfix, prefix, right};
use chumsky::prelude::*;
use petgraph::algo::{tarjan_scc, toposort};
use petgraph::graph::{DiGraph, NodeIndex};
use thiserror::Error;

use crate::model::{
    Address, Cell, CellError, Formula, MAX_COLS, MAX_ROWS, Value, Workbook, col_name,
};
use crate::text::display_width;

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

/// 一次參照改寫的結果（[`rewrite_refs`]）：要落格的文字，以及它是不是因為
/// 文法無法解析而原樣照回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    /// 要落格的文字：改寫結果，或無法解析時照回的原文。
    pub text: String,
    /// 文法無法解析；`text` 是原文，呼叫端保留它並計數。
    pub unparsable: bool,
}

/// 依 `rewrite` 改寫公式的參照站點；文法無法解析時原文照回並標
/// [`Rewrite::unparsable`]，不呼叫 `rewrite`。
///
/// 「保留原文」的政策只有這一個入口：貼上、填滿、結構調整與重播都由它拿到
/// 要落格的文字，不再各自處理 `None`（ADR-0067）。
pub fn rewrite_refs(formula: &str, rewrite: impl Fn(&str, &[ReferenceSite]) -> String) -> Rewrite {
    match reference_sites(formula) {
        Some(sites) => Rewrite {
            text: rewrite(formula, &sites),
            unparsable: false,
        },
        None => Rewrite {
            text: formula.to_string(),
            unparsable: true,
        },
    }
}

/// 貼上位移：相對分量跟 `drow`／`dcol` 走，`$` 分量不動。
///
/// 站點內只置換兩端文字，表前綴、冒號與空白原樣保留；任一端越界時整段
/// 參照換成裸 `#REF!`（不保留表前綴，與結構調整一致）。文法無法解析時
/// [`Rewrite::unparsable`] 為真、`text` 是原文（ADR-0067）。
pub fn shift_refs(formula: &str, drow: isize, dcol: isize) -> Rewrite {
    rewrite_refs(formula, |formula, sites| {
        if drow == 0 && dcol == 0 {
            return formula.to_string();
        }
        splice_refs(formula, sites, |site| {
            Some(shift_site_text(formula, site, drow, dcol))
        })
    })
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
    /// 裸識別字（非 `TRUE`/`FALSE` 的表外或表內名）：求值 `#NAME?`，保留原文
    /// 供錯誤原因指名。
    Name(String),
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
                .then(just('.').then(digits).or_not())
                .then(
                    just('e')
                        .or(just('E'))
                        .then(just('+').or(just('-')).or_not())
                        .then(digits)
                        .or_not(),
                )
                .to_slice();
            // `.5` / `.5e2`
            let lead_dot = just('.')
                .then(digits)
                .then(
                    just('e')
                        .or(just('E'))
                        .then(just('+').or(just('-')).or_not())
                        .then(digits)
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
        // 名字可帶 Excel 檔的 Future Function 前綴（`_xlfn.`／`_xlws.`）與
        // 版本後綴（`STDEV.S`）；查找時由 `function` 剝掉前綴。
        let name_token = any()
            .filter(|c: &char| c.is_ascii_alphabetic() || *c == '_')
            .then(
                any()
                    .filter(|c: &char| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
                    .repeated(),
            )
            .to_slice();
        let func_call = name_token
            .then(
                expr.clone()
                    .separated_by(just(',').padded())
                    .collect::<Vec<Expr>>()
                    .delimited_by(just('(').padded(), just(')').padded()),
            )
            .map(|pair: (&str, Vec<Expr>)| Expr::Func(pair.0.to_string(), pair.1));

        // — 布林 / 裸名（識別字保留原文；求值時才判定是否為表內函數）—
        let bool_or_name = name_token.map(|s: &str| {
            if s.eq_ignore_ascii_case("true") {
                Expr::Bool(true)
            } else if s.eq_ignore_ascii_case("false") {
                Expr::Bool(false)
            } else {
                Expr::Name(s.to_string())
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

/// 該位址目前在簿上是否為空白（無公式、值空）。
fn is_blank_cell(workbook: &Workbook, addr: Address) -> bool {
    addr.sheet < workbook.sheets.len()
        && workbook.sheets[addr.sheet].get(addr.row, addr.col) == Cell::default()
}

/// 解析表前綴 → 表索引（無前綴用預設表；引號與大小寫正規化）。
fn resolve_sheet_ref(ctx: &Ctx, name: Option<&str>) -> Option<usize> {
    match name {
        None => Some(ctx.default_sheet),
        Some(name) => {
            let norm = normalize_sheet_name(name);
            resolve_sheet(ctx.workbook, &norm)
        }
    }
}

/// 解析單格參照 → 位址（表名大小寫無關；失配/超界回 `None` 表 `#REF!`）。
fn resolve_cell(ctx: &Ctx, r: &CellRef) -> Option<Address> {
    let sheet = resolve_sheet_ref(ctx, r.sheet.as_deref())?;
    if sheet >= ctx.workbook.sheets.len() {
        return None;
    }
    if r.col >= MAX_COLS || r.row >= MAX_ROWS {
        return None;
    }
    Some(Address::new(sheet, r.row, r.col))
}

/// 解析後的範圍矩形（界線含兩端；表以索引表示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    sheet: usize,
    sc: usize,
    sr: usize,
    ec: usize,
    er: usize,
}

impl Rect {
    /// 位址是否落在矩形內。
    fn contains(&self, addr: Address) -> bool {
        addr.sheet == self.sheet && self.contains_pos(addr.row, addr.col)
    }

    /// `(列, 欄)` 是否落在矩形內（過濾稀疏格時不必建 [`Address`]）。
    fn contains_pos(&self, row: usize, col: usize) -> bool {
        (self.sr..=self.er).contains(&row) && (self.sc..=self.ec).contains(&col)
    }

    /// 矩形格數。
    fn area(&self) -> usize {
        (self.er - self.sr + 1) * (self.ec - self.sc + 1)
    }

    /// 列優先的下一格；最後一格之後回超出矩形的位址。
    fn successor(&self, row: usize, col: usize) -> (usize, usize) {
        if col < self.ec {
            (row, col + 1)
        } else {
            (row + 1, self.sc)
        }
    }
}

/// 解析範圍 → 矩形（失配/超界回 `None`）。
fn resolve_range(ctx: &Ctx, r: &RangeRef) -> Option<Rect> {
    let sheet = resolve_sheet_ref(ctx, r.sheet.as_deref())?;
    if sheet >= ctx.workbook.sheets.len() {
        return None;
    }
    if r.sc >= MAX_COLS || r.ec >= MAX_COLS || r.sr >= MAX_ROWS || r.er >= MAX_ROWS {
        return None;
    }
    Some(Rect {
        sheet,
        sc: r.sc,
        sr: r.sr,
        ec: r.ec,
        er: r.er,
    })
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

/// 值 → 串接字串（空 `""`、Excel General 數字文字、布林 `TRUE/FALSE`；錯誤透傳）。
fn to_concat_string(v: &Value) -> Result<String, CellError> {
    match v {
        Value::Empty => Ok(String::new()),
        Value::Number(n) => Ok(excel_number_text(*n)),
        Value::Bool(b) => Ok(if *b {
            "TRUE".to_string()
        } else {
            "FALSE".to_string()
        }),
        Value::Text(s) | Value::Date(s) => Ok(s.clone()),
        Value::Error(e) => Err(e.clone()),
    }
}

// ── Excel 十進位捨入（#159） ─────────────────────────

/// Excel 的 15 位有效數字分解：`digits` 恰 15 個 `0..=9`，`exp10` 是首位
/// 數字的十進位指數。
struct SignificantDigits {
    digits: Vec<u8>,
    exp10: i32,
}

/// 把值拆成 Excel 的 15 位有效數字。
///
/// Excel 的數值格只有 15 位有效數字；`ROUND(2.675,2)` 的 2.675 在二進位是
/// 2.674999…，但 Excel 先用十進位格看它再進位。`format!("{:.14e}")` 產生的
/// 正是同一個 15 位十進位表示（含必要的進位）。
fn excel_significant_digits(value: f64) -> SignificantDigits {
    let sci = format!("{:.14e}", value);
    let (mantissa, exp) = sci.split_once('e').expect("LowerExp 一定有 e");
    SignificantDigits {
        digits: mantissa
            .bytes()
            .filter(|b| b.is_ascii_digit())
            .map(|b| b - b'0')
            .collect(),
        exp10: exp.parse::<i32>().expect("LowerExp 的指數是整數"),
    }
}

/// 由有效數字與十進位位移組成 f64：`digits × 10^shift`。
///
/// 以十進位字串 `parse` 回到 f64，回傳值是該十進位的最鄰近 double（與
/// 直接輸入同一個十進位相同），而不是先乘 `10^shift` 再引入二次誤差。
/// 溢位／非有限值回 `#VALUE!`（引擎沒有 `#NUM!`）。
fn decimal_from_parts(digits: &str, shift: i64) -> Result<f64, CellError> {
    let mut text = String::with_capacity(digits.len() + shift.unsigned_abs() as usize + 2);
    if shift >= 0 {
        text.push_str(digits);
        for _ in 0..shift {
            text.push('0');
        }
    } else {
        let point = digits.len() as i64 + shift;
        if point > 0 {
            let point = point as usize;
            text.push_str(&digits[..point]);
            text.push('.');
            text.push_str(&digits[point..]);
        } else {
            text.push_str("0.");
            for _ in 0..(-point) {
                text.push('0');
            }
            text.push_str(digits);
        }
    }
    text.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or(CellError::Value)
}

/// Excel `ROUND` 的十進位 half away from zero（不是二進位、不是 banker's）。
///
/// `num_digits` 先截成整數；超過 ±400 對 f64 已是「不動」或「歸零」。
/// `ROUND(2.675,2)`＝2.68、`ROUND(2.15,1)`＝2.2：先把值取 15 位有效數字，
/// 再看要保留的十進位位置進位。Excel 對少數結果會存成與直接輸入差 1 ULP
/// 的 double；本函數回傳四捨五入後十進位的最鄰近 double，顯示值一致。
fn round_excel(number: f64, num_digits: f64) -> Result<f64, CellError> {
    if number == 0.0 {
        return Ok(0.0);
    }
    if !number.is_finite() || !num_digits.is_finite() {
        return Err(CellError::Value);
    }
    let places = num_digits.trunc().clamp(-400.0, 400.0) as i64;
    let negative = number < 0.0;
    let parts = excel_significant_digits(number.abs());
    let digits = parts.digits;
    let exp10 = parts.exp10 as i64;
    // 要保留的有效位數：首位指數 + 1 位 + 小數位數。
    let keep = exp10 + 1 + places;
    if keep >= digits.len() as i64 {
        // 精度已達 15 位有效數字的格上限：Excel 的數值格只有 15 位，回傳
        // 該十進位值（本模型可能保留更多位的原始 double，不能直接回原值）。
        let text: String = digits
            .iter()
            .map(|digit| char::from(b'0' + digit))
            .collect();
        let value = decimal_from_parts(&text, exp10 - (digits.len() as i64 - 1))?;
        return Ok(if negative && value != 0.0 {
            -value
        } else {
            value
        });
    }
    if keep < 0 {
        return Ok(0.0);
    }
    let rounded = if keep == 0 {
        // 連一位有效數字都不保留：結果只可能是 0 或一個進位單位。
        if digits[0] < 5 {
            0.0
        } else {
            let unit = 10f64.powi((-places) as i32);
            if !unit.is_finite() {
                return Err(CellError::Value);
            }
            unit
        }
    } else {
        let mut kept = digits[..keep as usize].to_vec();
        if digits[keep as usize] >= 5 {
            // half away from zero：只看絕對值，進位往上。
            let mut i = kept.len();
            loop {
                if i == 0 {
                    kept.insert(0, 1);
                    break;
                }
                i -= 1;
                if kept[i] == 9 {
                    kept[i] = 0;
                } else {
                    kept[i] += 1;
                    break;
                }
            }
        }
        let text: String = kept.iter().map(|digit| char::from(b'0' + digit)).collect();
        // 小數點位置由原本保留的位數決定（進位多一位時指數自然加一）。
        decimal_from_parts(&text, exp10 - (keep - 1))?
    };
    Ok(if negative && rounded != 0.0 {
        -rounded
    } else {
        rounded
    })
}

/// Excel General 格式的數字轉文字（`&` 與 `CONCATENATE`／`LEN` 共用）。
///
/// 規則：最多 15 位有效數字、去尾零、不用千分位；小於 1 且一般寫法超過
/// 20 欄、或首位指數大於 19 時改科學記號（`E+`／`E-`，指數至少兩位）。
/// 這是 Excel 數字轉文字的單一入口；`model::Value::Display` 的 `{n}` 是
/// 格子顯示用的最短表示，兩者刻意不同（Excel 的 grid 與文字轉換也不同）。
fn excel_number_text(number: f64) -> String {
    if number == 0.0 {
        return "0".to_string();
    }
    if !number.is_finite() {
        return format!("{number}");
    }
    // Excel（與 POI 的 NumberToTextConverter）把非正規化 double 印成 "0"。
    if number.abs() < f64::MIN_POSITIVE {
        return "0".to_string();
    }
    let negative = number < 0.0;
    let parts = excel_significant_digits(number.abs());
    let digits = parts.digits;
    let exp10 = parts.exp10;
    let mut last = digits.len();
    while last > 1 && digits[last - 1] == 0 {
        last -= 1;
    }
    let digits = &digits[..last];
    let count = digits.len();
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    let push_digits = |out: &mut String, digits: &[u8]| {
        out.extend(digits.iter().map(|digit| char::from(b'0' + digit)));
    };
    if exp10 < 0 {
        let leading = (-exp10 - 1) as usize;
        if 2 + leading + count > 20 {
            out.push(char::from(b'0' + digits[0]));
            if count > 1 {
                out.push('.');
                push_digits(&mut out, &digits[1..]);
            }
            out.push_str("E-");
            out.push_str(&format!("{:02}", -exp10));
        } else {
            out.push_str("0.");
            for _ in 0..leading {
                out.push('0');
            }
            push_digits(&mut out, digits);
        }
    } else if exp10 > 19 {
        out.push(char::from(b'0' + digits[0]));
        if count > 1 {
            out.push('.');
            push_digits(&mut out, &digits[1..]);
        }
        out.push_str("E+");
        out.push_str(&format!("{exp10:02}"));
    } else {
        let before = exp10 as usize + 1;
        if before >= count {
            push_digits(&mut out, digits);
            for _ in 0..(before - count) {
                out.push('0');
            }
        } else {
            push_digits(&mut out, &digits[..before]);
            out.push('.');
            push_digits(&mut out, &digits[before..]);
        }
    }
    out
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

/// 展平函數引數（純量求值 + 範圍稀疏求值；`IF` 外皆先展平）。
fn flatten_args(exprs: &[Expr], ctx: &Ctx) -> Result<Vec<Value>, CellError> {
    let mut out = Vec::new();
    for e in exprs {
        match e {
            Expr::Range(r) => {
                let rect = resolve_range(ctx, r).ok_or(CellError::Ref)?;
                flatten_range(ctx, rect, &mut out);
            }
            _ => out.push(eval_expr(e, ctx)?),
        }
    }
    Ok(out)
}

/// 把矩形內的已用格依列優先順序展平；成本與已用格數成正比，不隨面積成長。
///
/// 空白格不逐座標展開：矩形有空白時，只在「列優先順序的第一個空白位置」放
/// 一個 [`Value::Empty`]。SUM／AVERAGE／MIN／MAX／COUNT／COUNTA 對空值不感
/// 興趣，結果不變；COUNTA 不計空值，也不變；AND／OR 的既有語義（空值視
/// false、`AND` 在空值短路）同樣保留——直接略過空白會讓 `AND(A1:A3)` 從
/// FALSE 變成 TRUE，並讓原本被空白遮住的錯誤透出來。
fn flatten_range(ctx: &Ctx, rect: Rect, out: &mut Vec<Value>) {
    if rect.sr > rect.er || rect.sc > rect.ec {
        return;
    }
    let mut used: Vec<((usize, usize), &Cell)> = ctx.workbook.sheets[rect.sheet]
        .cells_in(rect.sr, rect.sc, rect.er, rect.ec)
        .collect();
    used.sort_unstable_by_key(|((row, col), _)| (*row, *col));
    if used.is_empty() {
        // 矩形至少一格（上面已排除反向界線），第一個座標就是空白。
        out.push(Value::Empty);
        return;
    }
    let used_count = used.len();
    let mut cursor = (rect.sr, rect.sc);
    let mut blank_pushed = false;
    for ((row, col), cell) in used {
        if (row, col) > cursor && !blank_pushed {
            out.push(Value::Empty);
            blank_pushed = true;
        }
        out.push(cell.value.clone());
        cursor = rect.successor(row, col);
    }
    if !blank_pushed && used_count < rect.area() {
        out.push(Value::Empty);
    }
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

// ── 函數表（#82 單一真相源） ──────────────────────────

/// 一項支援的函數：名稱、簽名、一句說明與參數個數各只寫一次。
///
/// 求值分派（[`eval_func`]）以 [`function`] 查找為閘門；#84 的公式提示列與
/// #85 的公式速查都讀這張表，不得另抄一份清單。
pub struct FunctionSpec {
    /// 函數名（大寫；查找大小寫無關）。
    pub name: &'static str,
    /// 語法簽名，例如 `SUM(數值…)`。
    pub signature: &'static str,
    /// 一句使用者導向的白話說明。
    pub summary: &'static str,
    /// 最少參數個數。
    pub min_args: usize,
    /// 最多參數個數；`None` 表不限（可 0 個）。
    pub max_args: Option<usize>,
}

/// 支援的 16 項函數（固定順序：SUM、AVERAGE、MIN、MAX、COUNT、COUNTA、
/// IF、AND、OR、NOT、ABS、ROUND、LEN、CONCATENATE、ISERROR、IFERROR）。
pub fn functions() -> &'static [FunctionSpec] {
    static FUNCTIONS: [FunctionSpec; 16] = [
        FunctionSpec {
            name: "SUM",
            signature: "SUM(數值…)",
            summary: "把參數裡的數值全部加總。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "AVERAGE",
            signature: "AVERAGE(數值…)",
            summary: "求參數裡所有數值的平均。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "MIN",
            signature: "MIN(數值…)",
            summary: "取參數裡所有數值的最小值。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "MAX",
            signature: "MAX(數值…)",
            summary: "取參數裡所有數值的最大值。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "COUNT",
            signature: "COUNT(值…)",
            summary: "數出參數裡數值格的個數。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "COUNTA",
            signature: "COUNTA(值…)",
            summary: "數出參數裡非空格的個數。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "IF",
            signature: "IF(條件, 成立值, [不成立值])",
            summary: "條件成立取第二個參數，否則取第三個。",
            min_args: 2,
            max_args: Some(3),
        },
        FunctionSpec {
            name: "AND",
            signature: "AND(條件…)",
            summary: "所有條件都成立時回傳 TRUE。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "OR",
            signature: "OR(條件…)",
            summary: "任一條件成立時回傳 TRUE。",
            min_args: 0,
            max_args: None,
        },
        FunctionSpec {
            name: "NOT",
            signature: "NOT(條件)",
            summary: "反轉條件成立與否。",
            min_args: 1,
            max_args: Some(1),
        },
        FunctionSpec {
            name: "ABS",
            signature: "ABS(數值)",
            summary: "取數值的絕對值。",
            min_args: 1,
            max_args: Some(1),
        },
        FunctionSpec {
            name: "ROUND",
            signature: "ROUND(數值, 位數)",
            summary: "把數值四捨五入到指定位數。",
            min_args: 2,
            max_args: Some(2),
        },
        FunctionSpec {
            name: "LEN",
            signature: "LEN(文字)",
            summary: "數出文字的字元數，空白也算。",
            min_args: 1,
            max_args: Some(1),
        },
        FunctionSpec {
            name: "CONCATENATE",
            signature: "CONCATENATE(文字…)",
            summary: "把多個文字串接成一段。",
            min_args: 1,
            max_args: Some(255),
        },
        FunctionSpec {
            name: "ISERROR",
            signature: "ISERROR(值)",
            summary: "值是錯誤時回傳 TRUE。",
            min_args: 1,
            max_args: Some(1),
        },
        FunctionSpec {
            name: "IFERROR",
            signature: "IFERROR(值, 錯誤值)",
            summary: "值為錯誤時改回第二個；未支援名稱的 #NAME? 不吸收。",
            min_args: 2,
            max_args: Some(2),
        },
    ];
    &FUNCTIONS
}

/// 剝掉 Excel 檔內的 Future Function 前綴（`_xlfn.`／`_xlws.`，可疊加）。
///
/// OOXML 把檔案規格之後新增的函數存成 `_xlfn.IFERROR`、`_xlfn._xlws.FILTERXML`
/// 這類名字；Excel 的公式列不顯示前綴。查找與指名都先剝掉它，否則真實
/// 檔案裡的 `IFERROR` 會被當成未支援。前綴是 ASCII，切片長度不變。
fn normalize_function_name(name: &str) -> &str {
    let mut name = name;
    loop {
        let lower = name.to_ascii_lowercase();
        let stripped = lower
            .strip_prefix("_xlfn.")
            .or_else(|| lower.strip_prefix("_xlws."));
        match stripped {
            Some(rest) => name = &name[name.len() - rest.len()..],
            None => return name,
        }
    }
}

/// 函數名 → 表項（大小寫無關；檔內的 `_xlfn.` 前綴先剝掉）；不支援回 `None`。
pub fn function(name: &str) -> Option<&'static FunctionSpec> {
    let name = normalize_function_name(name);
    functions()
        .iter()
        .find(|spec| spec.name.eq_ignore_ascii_case(name))
}

/// 支援的函數清單（取自函數表；`#NAME?` 原因、#84 提示列與 #85 速查共用）。
fn supported_function_list() -> String {
    functions()
        .iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>()
        .join("、")
}

/// 提示列與 `#NAME?` 原因共用的單行預算（80 欄終端）。
const FUNCTION_LIST_BUDGET: usize = 80;

/// 完整列舉放進提示列的那一行。
fn function_list_line(list: &str) -> String {
    format!("支援的函數：{list}　F1 速查")
}

/// 完整列舉放進提示列是否還容得下（以顯示寬量，CJK 佔 2 欄）。
fn function_list_fits(list: &str) -> bool {
    display_width(&function_list_line(list)) <= FUNCTION_LIST_BUDGET
}

/// 壓縮版列舉：只給個數與 `F1` 指路（放不下時替代整份清單）。
fn compact_function_list() -> String {
    format!("共 {} 個，F1 看清單", functions().len())
}

/// 公式提示列文字（#84）：Insert 中依文字游標前的內容回傳三段之一。
///
/// 閘門是整段緩衝 trim 後以 `=` 起頭；三段判定只看 `before_cursor`，游標後
/// 的文字不參與（ADR-0016）。`None` 代表狀態區第 3 列空白。
///
/// - 還沒進函數（游標在 `=` 前、`=` 後為空，或只是函數名前綴）→ 函數清單。
/// - 最內層未閉合 `(` 的識別字是表內函數 → 該函數簽名與一句說明。
/// - 其餘（有 `=` 但不在函數內）→ 參照語法摘要。
pub fn hint(buffer: &str, before_cursor: &str) -> Option<String> {
    if !is_formula(buffer.trim()) {
        return None;
    }
    let before = before_cursor.trim_start();
    let Some(body) = before.strip_prefix('=') else {
        // 游標在 `=` 之前：使用者還沒開始寫函數。
        return Some(function_list_hint());
    };
    let typed = body.trim();
    if typed.is_empty() || is_function_prefix(typed) {
        return Some(function_list_hint());
    }
    if let Some(spec) = open_call_spec(body) {
        return Some(format!("{}　{}", spec.signature, spec.summary));
    }
    Some(reference_syntax_hint())
}

/// 函數清單段（取自函數表，附公式速查的 `F1` 指路）。
///
/// 完整列舉超出 80 欄預算時改成「共 N 個，F1 看清單」：單行不換行，速查
/// 仍是唯一的完整清單（`FunctionSpec` 自動產生）。
fn function_list_hint() -> String {
    function_list_hint_for(&supported_function_list())
}

/// [`function_list_hint`] 的格式化本體（以 `list` 參數供容量邊界測試）。
fn function_list_hint_for(list: &str) -> String {
    if function_list_fits(list) {
        function_list_line(list)
    } else {
        format!("支援的函數：{}", compact_function_list())
    }
}

/// `#NAME?` 原因的函數清單句（與提示列共用 80 欄容量線）。
fn function_list_sentence(list: &str) -> String {
    if function_list_fits(list) {
        format!("支援的函數只有 {list}。")
    } else {
        format!("支援的函數{}。", compact_function_list())
    }
}

/// `typed` 只含字母且是某個表內函數名的前綴（大小寫無關）。
fn is_function_prefix(typed: &str) -> bool {
    !typed.is_empty()
        && typed.chars().all(|ch| ch.is_ascii_alphabetic())
        && functions()
            .iter()
            .any(|spec| spec.name.starts_with(&typed.to_ascii_uppercase()))
}

/// 最內層未閉合 `(` 的識別字若解析為表內函數，回傳該表項。
///
/// 識別字與 `(` 之間允許空白；同名但不在表內的名字回 `None`（走參照摘要）。
fn open_call_spec(body: &str) -> Option<&'static FunctionSpec> {
    let chars: Vec<char> = body.chars().collect();
    let mut unclosed: Vec<usize> = Vec::new();
    for (idx, &ch) in chars.iter().enumerate() {
        match ch {
            '(' => unclosed.push(idx),
            ')' => {
                unclosed.pop();
            }
            _ => {}
        }
    }
    let open = *unclosed.last()?;
    let mut name_end = open;
    while name_end > 0 && chars[name_end - 1].is_whitespace() {
        name_end -= 1;
    }
    let mut name_start = name_end;
    while name_start > 0 && is_identifier_char(chars[name_start - 1]) {
        name_start -= 1;
    }
    if name_start == name_end {
        return None;
    }
    let name: String = chars[name_start..name_end].iter().collect();
    function(&name)
}

/// 識別字字元（函數名由字母組成；數字與底線容錯，交給表查找否決）。
fn is_identifier_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

/// 參照語法事實表（提示列與公式速查的唯一真相源）：
/// `(form, short_label, long_label)`。
///
/// 提示列併短標籤成一句；速查逐列印 `form` + 長標籤。兩處不得各寫一份。
const REFERENCE_FORMS: [(&str, &str, &str); 5] = [
    ("A1", "A1 單格", "單格"),
    ("A1:B2", "範圍 A1:B2", "範圍（左上:右下）"),
    ("$A$1", "$ 鎖定欄列（$A$1）", "絕對欄列，複製公式時不位移"),
    ("Sheet1!A1", "跨表 Sheet1!A1", "跨表參照"),
    (
        "'My Sheet'!A1",
        "表名含空白用 'My Sheet'!A1",
        "表名含空白或特殊字元時用單引號",
    ),
];

/// 參照語法摘要段：事實表的短標籤併成一句。
fn reference_syntax_hint() -> String {
    let forms: Vec<&str> = REFERENCE_FORMS.iter().map(|(_, short, _)| *short).collect();
    format!("參照寫法：{}。", forms.join("、"))
}

/// 一句白話錯誤原因（#82；#85 公式速查的 5 個錯誤代碼對照讀同一份）。
///
/// 不含錯誤代碼前綴，也不含指向 `F1` 的下一步：速查自己也印這一句，而
/// 速查開著時按 `F1` 會關掉它。公式列才由 [`error_reason`] 補上 `F1` 指路。
pub fn error_explanation(code: &CellError) -> &'static str {
    match code {
        CellError::Div0 => "除數為 0，不能相除。",
        CellError::Circ => "公式循環參照到自己，請改寫公式。",
        CellError::Name => "公式裡有不支援的名稱。",
        CellError::Value => "公式語法或型別錯誤。",
        CellError::Ref => "參照的儲存格或工作表已不存在。",
    }
}

/// 錯誤值的白話原因（公式列用）；不是錯誤值回 `None`。
///
/// 錯誤代碼維持 5 個無酬載 unit variant，原因在渲染時由公式原文推導。
/// `#NAME?` 會依原文補上表外名字（去重、保留書寫順序；函數呼叫與裸名
/// 分開指名，#158）與支援清單；找不到名字時（例如錯誤值由參照透傳）仍給
/// 支援清單。`#VALUE!` 只在此處（公式列）補上 `按 F1 開公式速查看語法。`
/// 的下一步。
pub fn error_reason(formula: &str, value: &Value) -> Option<String> {
    let Value::Error(code) = value else {
        return None;
    };
    let reason = match code {
        CellError::Name => name_reason(formula),
        CellError::Value => {
            format!("{}按 F1 開公式速查看語法。", error_explanation(code))
        }
        _ => error_explanation(code).to_string(),
    };
    Some(format!("{code}：{reason}"))
}

/// 公式原文裡的未支援名字（書寫順序、大小寫無關去重）。
///
/// [`error_reason`] 的 `#NAME?` 原因、提交接縫的重算揭露（#157）與範圍
/// 編輯的統計（#158）共用這一份判準；對外只回名字，不暴露 AST。語法
/// 解析不了時回空集合：錯誤值可能來自參照透傳，原文本身沒有名字可報。
pub fn unsupported_names(formula: &str) -> Vec<String> {
    written_names(formula)
        .unsupported
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// 落格 `#NAME?` 的指名子句（#158）：函數呼叫與裸名分開指名，各組依
/// 書寫順序、大小寫無關去重。
///
/// `limit` 為 `Some(n)` 時只取前 n 個名字，還有更多就以「等」收尾；
/// 原文沒有未支援名字（例如錯誤值由參照透傳）回 `None`。提交狀態列與
/// 公式列共用同一組詞（ADR-0033 decision 5）。
pub fn unsupported_cause(formula: &str, limit: Option<usize>) -> Option<String> {
    let written = written_names(formula);
    if written.unsupported.is_empty() {
        return None;
    }
    Some(unsupported_clause(&written.unsupported, limit))
}

/// `#NAME?` 的細節：未支援名字 + 支援的函數清單。
///
/// 函數清單與提示列共用同一條 80 欄容量線：完整列舉放得下才列舉，否則
/// 只給「共 N 個，F1 看清單」（與提示列同一組詞）。
fn name_reason(formula: &str) -> String {
    let supported = supported_function_list();
    let written = written_names(formula);
    let cause = if !written.unsupported.is_empty() {
        // 表外函數呼叫或裸名：指名並列清單。
        format!("{}。", unsupported_clause(&written.unsupported, None))
    } else if let Some(name) = written.missing_parens.first() {
        // 表內函數少了括號：不是「不支援」，而是教它怎麼接。
        let signature = function(name)
            .map(|spec| spec.signature)
            .unwrap_or_default();
        format!("{name} 是函數，後面要接括號，例如 {signature}。")
    } else {
        // 原文沒有名字可報（例如錯誤值由參照透傳）：沿用通用說明。
        error_explanation(&CellError::Name).to_string()
    };
    format!("{cause}{}", function_list_sentence(&supported))
}

/// 表外名字在原文裡的寫法（#158）：指名時用的分類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WrittenAs {
    /// 函數呼叫（`Expr::Func`），例如 `VLOOKUP(...)`。
    Function,
    /// 裸名（`Expr::Name`），例如 `=FOO`。
    Name,
}

/// 子樹是否含表外名字（IFERROR 的 `#NAME?` 誠實條款用）。
///
/// 未支援名字造成的 `#NAME?` 若被 IFERROR 換成 fallback，等於把「本機算
/// 不出來」偽裝成一個看起來成功的值；這條判斷讓它透傳，照 ADR-0033 揭露。
fn expr_has_unsupported_names(expr: &Expr) -> bool {
    let mut written = WrittenNames {
        unsupported: Vec::new(),
        missing_parens: Vec::new(),
    };
    collect_unsupported(expr, &mut written);
    !written.unsupported.is_empty()
}

/// [`written_names`] 的結果。
struct WrittenNames {
    /// 表外名字與寫法（書寫順序、大小寫無關去重）。
    unsupported: Vec<(String, WrittenAs)>,
    /// 表內函數少了括號的裸名（書寫順序、去重）。
    missing_parens: Vec<String>,
}

/// 把一段表外名字併成指名子句（不含句號）：呼叫列「不支援的函數」，
/// 裸名列「不支援的名稱」；`limit` 見 [`unsupported_cause`]。
fn unsupported_clause(names: &[(String, WrittenAs)], limit: Option<usize>) -> String {
    let shown = match limit {
        Some(limit) => &names[..names.len().min(limit)],
        None => names,
    };
    let mut functions = Vec::new();
    let mut bare = Vec::new();
    for (name, written_as) in shown {
        match written_as {
            WrittenAs::Function => functions.push(name.as_str()),
            WrittenAs::Name => bare.push(name.as_str()),
        }
    }
    let mut clauses = Vec::new();
    if !functions.is_empty() {
        clauses.push(format!("不支援的函數 {}", functions.join("、")));
    }
    if !bare.is_empty() {
        clauses.push(format!("不支援的名稱 {}", bare.join("、")));
    }
    let mut clause = clauses.join("；");
    if !clause.is_empty() && limit.is_some_and(|limit| names.len() > limit) {
        clause.push_str(" 等");
    }
    clause
}

/// 解析原文並收集兩類名字（皆書寫順序、大小寫無關去重）。
///
/// - 表外名字（函數呼叫或裸名）：`#NAME?` 要指名的對象。
/// - 表內函數但少了括號的裸名：`=SUM` 這類輸入的專屬說明。
///
/// 語法無法解析時回空的結果：`#NAME?` 可能是參照透傳，原文本身沒有名字
/// 可報。
fn written_names(formula: &str) -> WrittenNames {
    let mut written = WrittenNames {
        unsupported: Vec::new(),
        missing_parens: Vec::new(),
    };
    let Ok(expr) = parse(formula) else {
        return written;
    };
    collect_unsupported(&expr, &mut written);
    written
}

/// 走訪 AST 收集表外名字（`Func` 呼叫與 `Name` 裸名），並另收表內裸名。
fn collect_unsupported(expr: &Expr, written: &mut WrittenNames) {
    match expr {
        Expr::Func(name, args) => {
            if function(name).is_none() {
                push_name_once(
                    &mut written.unsupported,
                    normalize_function_name(name),
                    WrittenAs::Function,
                );
            }
            for arg in args {
                collect_unsupported(arg, written);
            }
        }
        Expr::Name(name) => {
            let name = normalize_function_name(name);
            if function(name).is_none() {
                push_name_once(&mut written.unsupported, name, WrittenAs::Name);
            } else {
                push_bare_once(&mut written.missing_parens, name);
            }
        }
        Expr::Binary(_, left, right) => {
            collect_unsupported(left, written);
            collect_unsupported(right, written);
        }
        Expr::Neg(inner) | Expr::Pos(inner) | Expr::Percent(inner) => {
            collect_unsupported(inner, written);
        }
        Expr::Number(_)
        | Expr::Text(_)
        | Expr::Bool(_)
        | Expr::Error(_)
        | Expr::Cell(_)
        | Expr::Range(_) => {}
    }
}

/// 依書寫順序收集名字（附寫法），大小寫無關去重。
fn push_name_once(out: &mut Vec<(String, WrittenAs)>, name: &str, written_as: WrittenAs) {
    if !out.iter().any(|(seen, _)| seen.eq_ignore_ascii_case(name)) {
        out.push((name.to_string(), written_as));
    }
}

/// 依書寫順序收集表內裸名，大小寫無關去重。
fn push_bare_once(out: &mut Vec<String>, name: &str) {
    if !out.iter().any(|seen| seen.eq_ignore_ascii_case(name)) {
        out.push(name.to_string());
    }
}

// ── 公式速查內容（#85） ──────────────────────────────

/// 公式速查列出的 5 個錯誤代碼（與 [`error_explanation`] 一對一）。
const CHEAT_SHEET_ERRORS: [CellError; 5] = [
    CellError::Div0,
    CellError::Circ,
    CellError::Name,
    CellError::Value,
    CellError::Ref,
];

/// 公式速查（`F1`）的內容行。
///
/// 新手入口、[`functions`] 的簽名與說明、參照語法、運算子優先序，以及
/// [`CHEAT_SHEET_ERRORS`] 的白話原因（來自 [`error_explanation`]）；函數
/// 清單與錯誤原因都取自單一真相源，不是第二份手寫清單。渲染層只排版與
/// 捲動（#85）。
pub fn cheat_sheet_lines() -> Vec<String> {
    let mut lines = vec![
        "新手入口：i 進編輯、= 起頭即公式、Enter 確認。".to_string(),
        String::new(),
        format!("函數（{} 個，名稱大小寫無關）：", functions().len()),
    ];
    for spec in functions() {
        lines.push(format!("  {}　{}", spec.signature, spec.summary));
    }
    lines.extend(["", "參照語法："].map(str::to_string));
    lines.extend(
        REFERENCE_FORMS
            .iter()
            .map(|(form, _, long)| format!("  {form}　{long}")),
    );
    lines.extend(
        [
            "",
            "運算子優先序（高到低）：",
            "  :　範圍",
            "  %　百分比",
            "  一元 - +　正負號",
            "  ^　次方（右結合）",
            "  * /　乘除",
            "  + -　加減",
            "  &　文字串接",
            "  = <> < > <= >=　比較",
            "",
        ]
        .map(str::to_string),
    );
    lines.push(format!("錯誤代碼（{} 個）：", CHEAT_SHEET_ERRORS.len()));
    for code in CHEAT_SHEET_ERRORS {
        lines.push(format!("  {code}　{}", error_explanation(&code)));
    }
    lines
}

/// 直接範圍引數 → `#VALUE!`（MVP 無 spill）。
///
/// Excel 365 對範圍會溢出、舊版靠隱含交集；本機沒有動態陣列，一律型別錯誤。
/// `ISERROR`／`IFERROR` 的第一個引數要先過這一關，否則範圍的錯誤會被當成
/// 可吸收的錯誤值。
fn reject_range_arg(expr: &Expr) -> Result<(), CellError> {
    if matches!(expr, Expr::Range(_)) {
        Err(CellError::Value)
    } else {
        Ok(())
    }
}

/// 求純量引數（範圍 → `#VALUE!`；MVP 無 spill）。
fn eval_scalar_arg(expr: &Expr, ctx: &Ctx) -> Result<Value, CellError> {
    reject_range_arg(expr)?;
    eval_expr(expr, ctx)
}

/// 求函數（`IF`／`IFERROR` 惰性，其餘 eager；名大小寫無關；未知 `#NAME?`）。
///
/// 分派先以 [`function`] 查找為閘門（#82），參數個數只由表項決定；未知名字
/// 與表外名字一律 `#NAME?`。
fn eval_func(name: &str, args: &[Expr], ctx: &Ctx) -> Result<Value, CellError> {
    let spec = function(name).ok_or(CellError::Name)?;
    if args.len() < spec.min_args || spec.max_args.is_some_and(|max| args.len() > max) {
        // 與既有語義一致：個數不符是型別錯誤（IF 1 或 4 個、NOT 0 或 2 個）。
        return Err(CellError::Value);
    }
    match spec.name {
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
            // 條件若為範圍 → `#VALUE!`（MVP 無 spill；由 `eval_scalar_arg` 擋）。
            let cond_v = eval_scalar_arg(&args[0], ctx)?;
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
            let v = eval_scalar_arg(&args[0], ctx)?;
            Ok(Value::Bool(!to_bool(&v)?))
        }
        "ABS" => {
            let v = eval_scalar_arg(&args[0], ctx)?;
            Ok(Value::Number(to_number(&v)?.abs()))
        }
        "ROUND" => {
            let number = to_number(&eval_scalar_arg(&args[0], ctx)?)?;
            let digits = to_number(&eval_scalar_arg(&args[1], ctx)?)?;
            Ok(Value::Number(round_excel(number, digits)?))
        }
        "LEN" => {
            let text = to_concat_string(&eval_scalar_arg(&args[0], ctx)?)?;
            Ok(Value::Number(text.chars().count() as f64))
        }
        "ISERROR" => {
            // 範圍不是 TRUE：先擋範圍，再吸收其他錯誤值。求值器的錯誤有兩種
            // 形狀：函數／運算以 `Err` 回報，儲存格參照以 `Ok(Value::Error)`
            // 回報（錯誤值是值的一種），兩者都算「是錯誤」。
            reject_range_arg(&args[0])?;
            let is_error = match eval_expr(&args[0], ctx) {
                Err(_) | Ok(Value::Error(_)) => true,
                Ok(_) => false,
            };
            Ok(Value::Bool(is_error))
        }
        "IFERROR" => {
            // 第一個引數是範圍：沒有 spill，型別錯誤（不是 fallback）。
            reject_range_arg(&args[0])?;
            match eval_expr(&args[0], ctx) {
                // 正常的值（含 Empty）直接回傳：第二個引數不需求值。
                Ok(value) if !matches!(value, Value::Error(_)) => Ok(value),
                // 未支援名字的 #NAME?：不透傳成 fallback（見 ADR-0033）。
                Err(CellError::Name) if expr_has_unsupported_names(&args[0]) => {
                    Err(CellError::Name)
                }
                // 其他錯誤（函數的 `Err` 或參照讀到的 `Ok(Error)`）：吸收並
                // 求第二個引數；第二個引數自己的錯誤照常透傳。
                _ => eval_scalar_arg(&args[1], ctx),
            }
        }
        "CONCATENATE" => {
            // 純量串接：範圍不展平（Excel 的 CONCATENATE 不吃範圍），
            // 錯誤透傳。Excel 上限：255 個引數、結果 32,767 字元。
            let mut out = String::new();
            let mut chars = 0usize;
            for arg in args {
                let text = to_concat_string(&eval_scalar_arg(arg, ctx)?)?;
                chars += text.chars().count();
                if chars > 32_767 {
                    return Err(CellError::Value);
                }
                out.push_str(&text);
            }
            Ok(Value::Text(out))
        }
        // 表項沒有分派行為時回 `#NAME?`；由「每個表項以最小合法參數求值不得
        // 回 `#NAME?`」的測試抓到（表內不得有孤兒）。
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
        Expr::Name(_) => Err(CellError::Name),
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

/// 收集 AST 依賴。單格照舊；範圍只列矩形內的已用格（含公式格），成本與已用
/// 格數成正比，不為空白格逐座標展邊。
///
/// `ranges` 收集每個範圍矩形：矩形是範圍依賴的真正邊界，重算時用它判斷本輪
/// 清空的種子（現在已空白、不在已用格內）涵蓋在哪個公式的範圍裡。依賴本身
/// 仍只具體化已用格，空白格不建邊。
fn collect_deps(expr: &Expr, ctx: &Ctx, out: &mut Vec<Address>, ranges: &mut Vec<Rect>) {
    match expr {
        Expr::Cell(r) => {
            if let Some(addr) = resolve_cell(ctx, r) {
                out.push(addr);
            }
        }
        Expr::Range(r) => {
            let Some(rect) = resolve_range(ctx, r) else {
                return;
            };
            out.extend(
                ctx.workbook.sheets[rect.sheet]
                    .cells_in(rect.sr, rect.sc, rect.er, rect.ec)
                    .map(|((row, col), _)| Address::new(rect.sheet, row, col)),
            );
            ranges.push(rect);
        }
        Expr::Func(_, args) => {
            for a in args {
                collect_deps(a, ctx, out, ranges);
            }
        }
        Expr::Binary(_, l, r) => {
            collect_deps(l, ctx, out, ranges);
            collect_deps(r, ctx, out, ranges);
        }
        Expr::Neg(e) | Expr::Pos(e) | Expr::Percent(e) => {
            collect_deps(e, ctx, out, ranges);
        }
        Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Name(_) => {}
    }
}

/// 整簿重算（陳舊閉包增量：只算初陳舊 + 其傳遞依賴者）。
///
/// - 初陳舊 = 呼叫端交給引擎的 `seed` 位址集（提交接縫的差分種子；#66 起
///   不再讀任何格旗標）。
/// - 依賴圖節點為單格、範圍只連矩形內已用格（本輪清空的種子另以範圍矩形補
///   反向邊）、跨表邊帶表 id；petgraph `toposort` 定序，`tarjan_scc` 找圈
///   （自引用 + 互指整圈 `#CIRC!`）。
/// - 求值後清 `seed` 集，回傳實算數（增量可觀測）。
pub fn recalc(workbook: &mut Workbook, seed: &mut HashSet<Address>) -> RecalcStats {
    // 1. 收集公式格（位址 → 原文 + 預設表）。
    let mut formulas: Vec<(Address, String, usize)> = Vec::new();
    // 初陳舊：只來自呼叫端交給引擎的位址集。
    let initial: HashSet<Address> = seed.iter().cloned().collect();
    for (si, ws) in workbook.sheets.iter().enumerate() {
        for ((row, col), cell) in ws.iter_cells() {
            let addr = Address::new(si, row, col);
            if cell.is_formula()
                && let Some(f) = &cell.formula
            {
                formulas.push((addr, f.as_str().to_string(), si));
            }
        }
    }
    if formulas.is_empty() {
        seed.clear();
        return RecalcStats {
            evaluated: 0,
            circ: 0,
        };
    }

    // 1b. 本輪已清空的種子：已用格掃描看不到它們，但範圍公式必須因它們重算
    //     （清掉來源格→SUM 更新）。
    let blank_seeds: Vec<Address> = initial
        .iter()
        .copied()
        .filter(|addr| is_blank_cell(workbook, *addr))
        .collect();

    // 2. 解析 + 依賴（解析失敗記 Name/Value，待直接標錯）。
    let mut asts: HashMap<Address, Expr> = HashMap::new();
    let mut parse_err: HashMap<Address, CellError> = HashMap::new();
    let mut deps: HashMap<Address, Vec<Address>> = HashMap::new();
    // 每個公式的範圍矩形（範圍依賴的真正邊界；見步驟 3b）。
    let mut formula_ranges: Vec<(Address, Rect)> = Vec::new();
    for (addr, raw, def_sheet) in &formulas {
        let ctx = Ctx {
            workbook: &*workbook,
            default_sheet: *def_sheet,
        };
        match parse(raw) {
            Ok(ast) => {
                let mut d = Vec::new();
                let mut ranges = Vec::new();
                collect_deps(&ast, &ctx, &mut d, &mut ranges);
                // 去重（範圍自交、重複參照）。
                d.sort_unstable_by_key(|a| (a.sheet, a.row, a.col));
                d.dedup();
                deps.insert(*addr, d);
                formula_ranges.extend(ranges.into_iter().map(|rect| (*addr, rect)));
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

    // 3b. 本輪清空的種子（現在已空白）不在依賴圖裡，但範圍矩形涵蓋它們。用
    //     矩形判斷補上反向邊，讓「清掉來源格 → 範圍公式重算」與逐一展開時
    //     一致；依賴本身仍只含已用格。
    for seed in &blank_seeds {
        for (formula, rect) in &formula_ranges {
            if rect.contains(*seed) {
                rdeps.entry(*seed).or_default().push(*formula);
            }
        }
    }

    // 4. 陳舊閉包：初陳舊 + 傳遞依賴者（僅公式格需算）。
    let formula_set: HashSet<Address> = formulas.iter().map(|(a, _, _)| *a).collect();
    let mut closure: HashSet<Address> = HashSet::new();
    let mut queue: VecDeque<Address> = VecDeque::new();
    for a in &initial {
        // 初陳舊本身若為公式格，入閉包。
        if formula_set.contains(a) && closure.insert(*a) {
            queue.push_back(*a);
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
    // 解析失敗但初陳舊者亦入閉包（直接標錯）。
    for a in parse_err.keys() {
        if initial.contains(a) {
            closure.insert(*a);
        }
    }
    if closure.is_empty() {
        // 無公式需算：只清掉種子集。
        seed.clear();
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

    // 7. 先標圈（值 `#CIRC!`），計數。
    let mut evaluated = 0usize;
    let circ_n = circ_set.len();
    for a in &circ_set {
        if a.sheet < workbook.sheets.len() {
            let mut cell = workbook.sheets[a.sheet].get(a.row, a.col);
            cell.value = Value::Error(CellError::Circ);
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
            let _ = workbook.sheets[addr.sheet].set(addr.row, addr.col, cell);
            evaluated += 1;
        }
    }

    // 9. 清種子集。
    seed.clear();

    RecalcStats {
        evaluated,
        circ: circ_n,
    }
}

/// 測試用全公式種子：每張表每個公式格的位址（整簿陳舊語義）。
///
/// 生產路徑只由提交接縫的差分提供種子；測試要重現「全量」重算時共用這支，
/// 避免各測試模組重抄一遍走訪。
#[cfg(test)]
pub(crate) fn all_formula_seed(workbook: &Workbook) -> HashSet<Address> {
    workbook
        .sheets
        .iter()
        .enumerate()
        .flat_map(|(sheet, worksheet)| {
            worksheet
                .iter_cells()
                .filter(|(_, cell)| cell.is_formula())
                .map(move |((row, col), _)| Address::new(sheet, row, col))
        })
        .collect()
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
        // 全公式種子（全量語義，供單測）：模擬提交接縫的整簿陳舊種子。
        let mut seed = all_formula_seed(wb);
        recalc(wb, &mut seed)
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

    // ── 函數擴充第一批（#159） ─────────────────────────

    #[test]
    fn abs_returns_the_magnitude_with_excel_coercion() {
        // Excel：ABS 是數值函數，會做型別強制（文字數字、布林、空白＝0），
        // 錯誤透傳；範圍沒有 spill，直接引數一律 #VALUE!。
        let wb = wb_with(&[("A1", "5")]);
        assert_eq!(evaluate("=ABS(-2)", &wb, 0), Value::Number(2.0));
        assert_eq!(evaluate("=ABS(-0.5)", &wb, 0), Value::Number(0.5));
        assert_eq!(evaluate("=ABS(\"-2\")", &wb, 0), Value::Number(2.0));
        assert_eq!(evaluate("=ABS(TRUE)", &wb, 0), Value::Number(1.0));
        assert_eq!(evaluate("=ABS(B9)", &wb, 0), Value::Number(0.0), "空白＝0");
        assert_eq!(
            evaluate("=ABS(\"abc\")", &wb, 0),
            Value::Error(CellError::Value)
        );
        assert_eq!(evaluate("=ABS(1/0)", &wb, 0), Value::Error(CellError::Div0));
        assert_eq!(
            evaluate("=ABS(A1:A2)", &wb, 0),
            Value::Error(CellError::Value),
            "沒有 spill，範圍引數是 #VALUE!"
        );
        assert_eq!(evaluate("=ABS()", &wb, 0), Value::Error(CellError::Value));
        assert_eq!(
            evaluate("=ABS(1,2)", &wb, 0),
            Value::Error(CellError::Value)
        );
        // 超大值仍有限，不得變成 inf。
        assert_eq!(evaluate("=ABS(-1E308)", &wb, 0), Value::Number(1e308));
    }

    #[test]
    fn round_uses_excel_decimal_half_away_from_zero() {
        // #159 陷阱：Excel 在十進位格（最多 15 位有效數字）上 half away from
        // zero，不是二進位、也不是 banker's rounding。naive
        // `(x*100).round()/100` 會把 2.675 給成 2.67、2.15 給成 2.1。
        let wb = Workbook::new();
        let cases = [
            ("=ROUND(2.675,2)", 2.68),
            ("=ROUND(1.005,2)", 1.01),
            ("=ROUND(2.15,1)", 2.2),
            ("=ROUND(2.149,1)", 2.1),
            ("=ROUND(-1.475,2)", -1.48),
            ("=ROUND(23.7825,2)", 23.78),
            ("=ROUND(0.1+0.2,2)", 0.3),
            ("=ROUND(2.5,0)", 3.0),
            ("=ROUND(-2.5,0)", -3.0),
            ("=ROUND(0.5,0)", 1.0),
            ("=ROUND(21.5,-1)", 20.0),
            ("=ROUND(626.3,-3)", 1000.0),
            ("=ROUND(1.98,-1)", 0.0),
            ("=ROUND(950,-2)", 1000.0),
            ("=ROUND(-0.4,0)", 0.0),
            ("=ROUND(1.234567890123456,20)", 1.23456789012346),
            ("=ROUND(1.234567890123456,14)", 1.23456789012346),
            ("=ROUND(0.1+0.2,20)", 0.3),
            ("=ROUND(\"2.5\",0)", 3.0),
        ];
        for (formula, want) in cases {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Number(want),
                "{formula} 必須符合 Excel 的十進位捨入"
            );
        }
        // 參數邊界與錯誤透傳。
        for formula in [
            "=ROUND(1)",
            "=ROUND(1,2,3)",
            "=ROUND(A1:A2,0)",
            "=ROUND(1,\"x\")",
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Error(CellError::Value),
                "{formula} 是型別錯誤"
            );
        }
        assert_eq!(
            evaluate("=ROUND(1/0,2)", &wb, 0),
            Value::Error(CellError::Div0)
        );
    }

    #[test]
    fn concat_operator_uses_excel_general_number_text() {
        // #159：Excel 的 `&` 與 CONCATENATE 都把數字轉成 General 文字——最多
        // 15 位有效數字、不用最短 round-trip 表示、必要時才用科學記號（指數
        // 至少兩位、正號也寫）。`{n}` 的 0.30000000000000004 不是 Excel。
        let wb = Workbook::new();
        for (formula, want) in [
            ("=1/3&\"\"", "0.333333333333333"),
            ("=0.1+0.2&\"\"", "0.3"),
            ("=1E20&\"\"", "1E+20"),
            ("=1E-8&\"\"", "0.00000001"),
            ("=1E-19&\"\"", "1E-19"),
            ("=1E-320&\"\"", "0"),
            ("=1.2345678901234568E15&\"\"", "1234567890123460"),
            ("=-1.5&\"\"", "-1.5"),
            ("=TRUE&\"\"", "TRUE"),
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Text(want.to_string()),
                "{formula} 必須用 Excel 的 General 數字文字"
            );
        }
    }

    #[test]
    fn len_counts_excel_version_two_characters() {
        // #159 陷阱：Excel 365 Compatibility Version 2（2026-04 起新檔預設）
        // 把代理對 emoji 算 1 個字元；舊檔（Version 1）算 2。組合字元仍分開
        // 算。本機採 Version 2，即 Unicode scalar 數。
        let wb = Workbook::new();
        for (formula, want) in [
            ("=LEN(\"abc\")", 3.0),
            ("=LEN(\"\")", 0.0),
            ("=LEN(\"你\")", 1.0),
            ("=LEN(\"😀\")", 1.0),
            ("=LEN(\"e\u{301}\")", 2.0),
            ("=LEN(1/3)", 17.0),
            ("=LEN(123)", 3.0),
            ("=LEN(-1.5)", 4.0),
            ("=LEN(TRUE)", 4.0),
            ("=LEN(1E20)", 5.0),
            ("=LEN(B9)", 0.0),
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Number(want),
                "{formula} 必須符合 Excel 的字元數"
            );
        }
        for formula in ["=LEN()", "=LEN(1,2)", "=LEN(A1:A2)"] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Error(CellError::Value),
                "{formula} 是型別錯誤"
            );
        }
        assert_eq!(evaluate("=LEN(1/0)", &wb, 0), Value::Error(CellError::Div0));
    }

    #[test]
    fn concatenate_joins_scalars_with_excel_text_rules() {
        // #159：CONCATENATE 只吃純量，不吃範圍（CONCAT 才吃）；數字用
        // General 文字、布林 TRUE/FALSE、空白是空字串、錯誤透傳不吸收。
        let wb = Workbook::new();
        for (formula, want) in [
            ("=CONCATENATE(\"a\",\"b\",\"c\")", "abc"),
            ("=CONCATENATE(1,2)", "12"),
            ("=CONCATENATE(1/3,\"\")", "0.333333333333333"),
            ("=CONCATENATE(0.1+0.2)", "0.3"),
            ("=CONCATENATE(TRUE,FALSE)", "TRUEFALSE"),
            ("=CONCATENATE(1E20)", "1E+20"),
            ("=CONCATENATE(1E-320)", "0"),
            ("=CONCATENATE(B9,\"x\")", "x"),
            ("=CONCATENATE(\"\")", ""),
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Text(want.to_string()),
                "{formula} 必須符合 Excel 的文字串接"
            );
        }
        // 範圍／陣列：Excel 的 CONCATENATE 回 #VALUE!（這是與 SUM 展平不同
        // 的語義，不能沿用 flatten_args）。
        for formula in ["=CONCATENATE(A1:A2)", "=CONCATENATE(A1:A1)"] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Error(CellError::Value),
                "{formula} 不得展平範圍"
            );
        }
        assert_eq!(
            evaluate("=CONCATENATE(\"a\",1/0)", &wb, 0),
            Value::Error(CellError::Div0)
        );
        assert_eq!(
            evaluate("=CONCATENATE()", &wb, 0),
            Value::Error(CellError::Value)
        );
        // Excel：1–255 個引數。
        let ok = vec!["1"; 255].join(",");
        assert_eq!(
            evaluate(&format!("=CONCATENATE({ok})"), &wb, 0),
            Value::Text("1".repeat(255))
        );
        let too_many = vec!["1"; 256].join(",");
        assert_eq!(
            evaluate(&format!("=CONCATENATE({too_many})"), &wb, 0),
            Value::Error(CellError::Value)
        );
        // Excel：結果超過 32,767 字元＝#VALUE!；剛好 32,767 可以。
        let full = "a".repeat(32767);
        assert_eq!(
            evaluate(&format!("=CONCATENATE(\"{full}\")"), &wb, 0),
            Value::Text(full)
        );
        assert_eq!(
            evaluate(
                &format!("=CONCATENATE(\"{}\",\"b\")", "a".repeat(32767)),
                &wb,
                0
            ),
            Value::Error(CellError::Value)
        );
    }

    #[test]
    fn iserror_absorbs_errors_but_not_ranges() {
        // #159：ISERROR 把任何錯誤值轉成 TRUE，錯誤不往外傳；範圍沒有
        // spill，直接範圍引數是 #VALUE!（不是 TRUE）。未支援函數的
        // `#NAME?` 也是錯誤值 → TRUE，這是誠實的「本機有錯」布林。
        let mut wb = wb_with(&[("A1", "=1/0"), ("A2", "=#NAME?")]);
        recalc_all(&mut wb);
        assert_eq!(
            value_at(&wb, "A1"),
            Value::Error(CellError::Div0),
            "fixture A1"
        );
        assert_eq!(
            value_at(&wb, "A2"),
            Value::Error(CellError::Name),
            "fixture A2"
        );
        for (formula, want) in [
            ("=ISERROR(1/0)", true),
            ("=ISERROR(\"x\")", false),
            ("=ISERROR(1)", false),
            ("=ISERROR(B9)", false),
            ("=ISERROR(#NAME?)", true),
            ("=ISERROR(A1)", true),
            ("=ISERROR(A2)", true),
            ("=ISERROR(VLOOKUP(1,A1:A2,2,FALSE))", true),
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Bool(want),
                "{formula} 必須回布林、不把錯誤往外傳"
            );
        }
        for formula in ["=ISERROR()", "=ISERROR(1,2)", "=ISERROR(A1:A2)"] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Error(CellError::Value),
                "{formula} 是型別錯誤（範圍不是 TRUE）"
            );
        }
    }

    #[test]
    fn iferror_absorbs_errors_lazily_but_not_unsupported_name_errors() {
        // #159：IFERROR 只吸收第一個引數的錯誤；第二個引數只在需要時求值、
        // 它的錯誤要透傳（Excel 同）。誠實條款：未支援名字造成的 `#NAME?`
        // 不吸收——否則 `IFERROR(VLOOKUP(...), "找不到")` 會把每一列都變成
        // 「找不到」，偽裝成成功的資料值（ADR-0033「值不假裝」）。
        let mut wb = wb_with(&[("A1", "=1/0"), ("A2", "=#NAME?")]);
        recalc_all(&mut wb);
        for (formula, want) in [
            ("=IFERROR(1/0,\"x\")", Value::Text("x".to_string())),
            ("=IFERROR(A1,\"x\")", Value::Text("x".to_string())),
            ("=IFERROR(1,\"x\")", Value::Number(1.0)),
            ("=IFERROR(\"ok\",1/0)", Value::Text("ok".to_string())),
            ("=IFERROR(TRUE,\"x\")", Value::Bool(true)),
            ("=IFERROR(B9,\"x\")", Value::Empty),
            ("=IFERROR(#NAME?,\"x\")", Value::Text("x".to_string())),
            ("=IFERROR(A2,\"x\")", Value::Text("x".to_string())),
            ("=IFERROR(SUM,\"x\")", Value::Text("x".to_string())),
            ("=IFERROR(1,VLOOKUP(1,A1:A2,2,FALSE))", Value::Number(1.0)),
            (
                "=IFERROR(IF(FALSE,VLOOKUP(1,A1:A2,2,FALSE),0),\"x\")",
                Value::Number(0.0),
            ),
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                want,
                "{formula} 的 IFERROR 語義不符"
            );
        }
        // 第二個引數的錯誤不被 IFERROR 吸收（Excel 同）。
        for (formula, want) in [
            ("=IFERROR(1/0,1/0)", CellError::Div0),
            ("=IFERROR(1/0,VLOOKUP(1,A1:A2,2,FALSE))", CellError::Name),
            ("=IFERROR(1/0,A1:A2)", CellError::Value),
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Error(want.clone()),
                "{formula} 的第二個引數錯誤必須透傳"
            );
        }
        // 誠實條款：未支援名字的 #NAME? 不透傳成 fallback。
        for formula in [
            "=IFERROR(VLOOKUP(1,A1:A2,2,FALSE),\"x\")",
            "=IFERROR(IF(TRUE,VLOOKUP(1,A1:A2,2,FALSE),0),\"x\")",
            "=IFERROR(FOO,\"x\")",
            "=IFERROR(SUM(FOO),\"x\")",
        ] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Error(CellError::Name),
                "{formula} 不得把未支援名字的 #NAME? 換成 fallback"
            );
        }
        // xlsx 檔把「檔案規格之後」的函數存成 `_xlfn.IFERROR`；查找要剝掉
        // 前綴，否則真實檔案裡的 IFERROR 會被當成未支援。指名時也回不帶前綴
        // 的名字（Excel 的 UI 不顯示它）。
        assert_eq!(
            evaluate("=_xlfn.IFERROR(1/0,\"x\")", &wb, 0),
            Value::Text("x".to_string())
        );
        assert_eq!(
            function("_xlfn.IFERROR").map(|spec| spec.name),
            Some("IFERROR")
        );
        assert_eq!(unsupported_names("=_xlfn.TEXTJOIN(A1)"), vec!["TEXTJOIN"]);
        // 第一個引數是直接範圍：Excel 沒有 spill，這是型別錯誤，不是 fallback。
        assert_eq!(
            evaluate("=IFERROR(A1:A2,\"x\")", &wb, 0),
            Value::Error(CellError::Value)
        );
        for formula in ["=IFERROR(1)", "=IFERROR(1,2,3)"] {
            assert_eq!(
                evaluate(formula, &wb, 0),
                Value::Error(CellError::Value),
                "{formula} 的參數個數錯誤"
            );
        }
    }

    #[test]
    fn formula_accepts_the_full_excel_grid_and_rejects_beyond_it() {
        // #117：grid 內每個位址都有效（含 XFD1048576）；0-based 第 1,048,576
        // 列／第 16,384 欄起仍回 `#REF!`。
        let mut wb = wb_with(&[
            ("A1", "1"),
            ("A1048576", "2"),
            ("XFD1", "3"),
            ("B1", "=A1048576"),
            ("B2", "=XFD1"),
            ("B3", "=SUM(A1:A1048576)"),
            ("B4", "=A1048577"),
            ("B5", "=XFE1"),
            ("B6", "=SUM(A1:A1048577)"),
            ("B7", "=XFD1048576"),
        ]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Number(2.0));
        assert_eq!(value_at(&wb, "B2"), Value::Number(3.0));
        assert_eq!(
            value_at(&wb, "B3"),
            Value::Number(3.0),
            "SUM over the whole column must see the used cells"
        );
        assert_eq!(value_at(&wb, "B4"), Value::Error(CellError::Ref));
        assert_eq!(value_at(&wb, "B5"), Value::Error(CellError::Ref));
        assert_eq!(value_at(&wb, "B6"), Value::Error(CellError::Ref));
        assert_eq!(
            value_at(&wb, "B7"),
            Value::Empty,
            "the last grid cell is a valid empty reference"
        );
    }

    // ── 範圍稀疏求值（#115） ─────────────────────────────

    #[test]
    fn range_functions_over_blank_heavy_rectangle_stay_correct() {
        // A1:A1048576 只有三個已用格；範圍函數結果與逐座標展開相同。
        let mut wb = wb_with(&[
            ("A1", "1"),
            ("A524288", "2"),
            ("A1048576", "3"),
            ("B1", "=SUM(A1:A1048576)"),
            ("B2", "=AVERAGE(A1:A1048576)"),
            ("B3", "=COUNT(A1:A1048576)"),
            ("B4", "=COUNTA(A1:A1048576)"),
            ("B5", "=MIN(A1:A1048576)"),
            ("B6", "=MAX(A1:A1048576)"),
        ]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Number(6.0));
        assert_eq!(value_at(&wb, "B2"), Value::Number(2.0));
        assert_eq!(value_at(&wb, "B3"), Value::Number(3.0));
        assert_eq!(value_at(&wb, "B4"), Value::Number(3.0));
        assert_eq!(value_at(&wb, "B5"), Value::Number(1.0));
        assert_eq!(value_at(&wb, "B6"), Value::Number(3.0));
    }

    #[test]
    fn range_error_values_propagate_over_blank_heavy_rectangle() {
        // 矩形內大量空白不影響錯誤值透傳與 COUNT/COUNTA 的既有語義。
        let mut wb = wb_with(&[
            ("A1", "5"),
            ("A2", "=1/0"),
            ("B1", "=SUM(A1:A1048576)"),
            ("B2", "=COUNT(A1:A1048576)"),
            ("B3", "=COUNTA(A1:A1048576)"),
        ]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Error(CellError::Div0));
        assert_eq!(value_at(&wb, "B2"), Value::Number(1.0));
        assert_eq!(value_at(&wb, "B3"), Value::Number(2.0));
    }

    #[test]
    fn and_over_range_counts_blank_cells_as_false() {
        // 既有語義：範圍中的空白格是 false，不是略過；`AND` 因此為 FALSE。
        let mut wb = wb_with(&[
            ("A1", "TRUE"),
            ("B1", "=AND(A1:A3)"),
            ("B2", "=AND(A1:A1)"),
            ("B3", "=OR(A1:A3)"),
        ]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Bool(false));
        assert_eq!(value_at(&wb, "B2"), Value::Bool(true));
        assert_eq!(value_at(&wb, "B3"), Value::Bool(true));
    }

    #[test]
    fn range_evaluation_materializes_only_used_cells() {
        // 結構性檢查（#115）：不得逐座標展開矩形；只列已用格（外加一個空白哨兵）。
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("1")).unwrap();
        wb.sheets[0].set(4999, 0, Cell::from_input("2")).unwrap();
        let Expr::Func(_, args) = parse("=SUM(A1:A1048576)").expect("SUM parses") else {
            panic!("SUM must parse as a function");
        };
        let ctx = Ctx {
            workbook: &wb,
            default_sheet: 0,
        };
        let flat = flatten_args(&args, &ctx).expect("SUM args flatten");
        assert!(
            flat.len() <= 3,
            "範圍求值必須只走已用格（2 格 + 1 空白哨兵），不得展開 1048576 個位址：got {}",
            flat.len()
        );
        assert_eq!(numeric_list(&flat).unwrap(), vec![1.0, 2.0]);
    }

    #[test]
    fn range_dependencies_cover_used_cells_only() {
        // 結構性檢查（#115）：依賴只涵蓋矩形內已用格（含公式格），不為空白格展邊。
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("1")).unwrap();
        wb.sheets[0].set(9, 0, Cell::from_input("=2")).unwrap();
        let ast = parse("=SUM(A1:A10)").expect("SUM parses");
        let ctx = Ctx {
            workbook: &wb,
            default_sheet: 0,
        };
        let mut deps = Vec::new();
        let mut ranges = Vec::new();
        collect_deps(&ast, &ctx, &mut deps, &mut ranges);
        deps.sort_unstable_by_key(|a| (a.sheet, a.row, a.col));
        assert_eq!(
            deps,
            vec![Address::new(0, 0, 0), Address::new(0, 9, 0)],
            "依賴必須是矩形內的兩個已用格，不得包含其餘 8 個空白位址"
        );
    }

    #[test]
    fn clearing_a_cell_inside_a_range_recalculates_its_dependent() {
        // 行為保持（#115）：種子中的空白格（剛被清掉）仍要觸發涵蓋它的範圍公式。
        let mut wb = wb_with(&[("A1", "1"), ("A2", "2"), ("A3", "3"), ("B1", "=SUM(A1:A3)")]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Number(6.0));
        wb.sheets[0].set(1, 0, Cell::default()).unwrap();
        let mut seed = HashSet::from([Address::new(0, 1, 0)]);
        let stats = recalc(&mut wb, &mut seed);
        assert_eq!(stats.evaluated, 1);
        assert_eq!(value_at(&wb, "B1"), Value::Number(4.0));
    }

    #[test]
    fn range_over_formula_cells_recalculates_in_dependency_order() {
        // 矩形內含公式格：依賴涵蓋已用公式格，範圍公式在它們之後求值。
        let mut wb = wb_with(&[
            ("A1", "1"),
            ("A2", "=A1+1"),
            ("A3", "=A2+1"),
            ("B1", "=SUM(A1:A3)"),
        ]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Number(6.0));
        wb.sheets[0].set(0, 0, Cell::from_input("10")).unwrap();
        let mut seed = HashSet::from([Address::new(0, 0, 0)]);
        recalc(&mut wb, &mut seed);
        assert_eq!(value_at(&wb, "B1"), Value::Number(33.0));
    }

    // ── 函數表與錯誤說明（#82） ─────────────────────────

    #[test]
    fn function_table_has_sixteen_entries_in_fixed_order() {
        // 函數表是唯一真相源：既有 10 項順序不變，#159 的 6 項接在後面；
        // 查找大小寫無關。
        let names: Vec<&str> = functions().iter().map(|spec| spec.name).collect();
        assert_eq!(
            names,
            [
                "SUM",
                "AVERAGE",
                "MIN",
                "MAX",
                "COUNT",
                "COUNTA",
                "IF",
                "AND",
                "OR",
                "NOT",
                "ABS",
                "ROUND",
                "LEN",
                "CONCATENATE",
                "ISERROR",
                "IFERROR"
            ],
            "函數表必須恰好是這 16 項且順序固定"
        );
        for spec in functions() {
            assert_eq!(
                function(spec.name).map(|found| found.name),
                Some(spec.name),
                "{} must be found by its own name",
                spec.name
            );
            assert_eq!(
                function(&spec.name.to_ascii_lowercase()).map(|found| found.name),
                Some(spec.name),
                "{} lookup must ignore case",
                spec.name
            );
            assert!(
                !spec.signature.is_empty(),
                "{} needs a signature",
                spec.name
            );
            assert!(!spec.summary.is_empty(), "{} needs a summary", spec.name);
        }
        assert!(
            function("SUMIF").is_none(),
            "unknown names must not resolve"
        );
    }

    #[test]
    fn future_function_prefixes_normalize_for_lookup_and_naming() {
        // xlsx／xlsb 檔把檔案規格之後的函數存成 `_xlfn.IFERROR`；查找與
        // 指名都剝掉前綴（Excel 的 UI 不顯示它），但公式原文不動。
        for (written, want) in [
            ("_xlfn.IFERROR", "IFERROR"),
            ("_XLFN.IFERROR", "IFERROR"),
            ("_xlws.WEBSERVICE", "WEBSERVICE"),
            ("_xlfn._xlws.FILTERXML", "FILTERXML"),
            ("IFERROR", "IFERROR"),
        ] {
            assert_eq!(normalize_function_name(written), want, "{written}");
        }
        assert_eq!(function("_xlfn.ROUND").map(|spec| spec.name), Some("ROUND"));
        assert!(function("_xlfn.NOT_A_FUNCTION").is_none());
    }

    // ── 公式提示列（#84） ────────────────────────────────

    #[test]
    fn hint_counts_the_table_functions_before_any_call() {
        // 還沒進函數：清單取自函數表（不得手寫第二份）。#159 起 16 個函數
        // 的完整列舉放不下 80 欄，所以是「共 16 個，F1 看清單」；判定只看
        // 游標前文字：空白、大小寫與函數名前綴都算「還沒進函數」。
        let list = hint("=", "=").expect("formula input needs a hint");
        assert_eq!(
            list, COMPACT_HINT,
            "the hint must use the count form when the enumeration exceeds 80 columns"
        );
        assert!(
            list.contains("F1"),
            "the function list must point at F1 公式速查:\n{list}"
        );
        for (buffer, before_cursor) in [
            ("=", "="),
            ("=  ", "=  "),
            ("=S", "=S"),
            ("=sum", "=sum"),
            ("=COUN", "=COUN"),
            ("=SUM(", ""),
            ("=SUM(A1)", "  "),
        ] {
            assert_eq!(
                hint(buffer, before_cursor).as_deref(),
                Some(list.as_str()),
                "cursor before the call ({before_cursor:?}) must show the function list"
            );
        }
        // 非公式文字（trim 後不以 `=` 起頭）沒有提示。
        for plain in ["", "hello", "SUM(", "1+1"] {
            assert_eq!(
                hint(plain, plain),
                None,
                "{plain:?} is not a formula and must have no hint"
            );
        }
    }

    #[test]
    fn function_list_capacity_is_eighty_display_columns() {
        // #159：容量線是實際顯示寬（CJK 2 欄）的 80 欄，不是函數個數。
        // 提示列：12（標籤）＋列舉＋9（F1 指路），所以 55 欄放得下、60 欄不行。
        assert!(function_list_fits(&"A".repeat(55)));
        assert!(!function_list_fits(&"A".repeat(60)));
        assert_eq!(
            function_list_hint_for("SUM、ABS"),
            "支援的函數：SUM、ABS　F1 速查",
            "放得下時仍列舉全部名字"
        );
        assert_eq!(
            function_list_hint_for(&"A".repeat(60)),
            COMPACT_HINT,
            "放不下時只給個數與 F1 指路"
        );
        // 原因句用同一條容量線與同一組詞。
        assert_eq!(
            function_list_sentence("SUM、ABS"),
            "支援的函數只有 SUM、ABS。"
        );
        assert_eq!(
            function_list_sentence(&"A".repeat(60)),
            format!("{SUPPORTED_SUMMARY}。")
        );
        // 目前 16 個函數的完整列舉寬 124 欄：兩個表面都必須壓縮且 ≤ 80 欄。
        let full = supported_function_list();
        assert!(!function_list_fits(&full));
        let hint = hint("=", "=").expect("formula input needs a hint");
        assert_eq!(hint, COMPACT_HINT);
        assert!(display_width(&hint) <= 80, "{hint}");
        for formula in ["=SUMIF(A1:A2)", "=A1"] {
            let reason = error_reason(formula, &Value::Error(CellError::Name))
                .expect("an error value has a reason");
            assert!(reason.contains(SUPPORTED_SUMMARY), "{reason}");
            assert!(display_width(&reason) <= 80, "{formula}: {reason}");
        }
    }

    #[test]
    fn hint_shows_the_open_functions_signature_and_summary() {
        // 最內層未閉合 `(` 的識別字是表內函數（名稱與括號間允許空白）。
        for (buffer, before_cursor, name) in [
            ("=SUM(A1)", "=SUM(", "SUM"),
            ("=sum(A1)", "=sum(", "SUM"),
            ("=SUM (A1)", "=SUM (", "SUM"),
            ("=SUM(A1, B1)", "=SUM(A1,", "SUM"),
            ("=IF(1,SUM(A1)", "=IF(1,SUM(", "SUM"),
            ("=IF(SUM(1),2)", "=IF(SUM(1),", "IF"),
            // 檔內前綴不影響簽名提示（不改原文）。
            ("=_xlfn.IFERROR(1,", "=_xlfn.IFERROR(1,", "IFERROR"),
        ] {
            let text = hint(buffer, before_cursor).expect("inside a call needs a hint");
            let spec = function(name).expect("table lookup");
            assert!(
                text.contains(spec.signature),
                "{before_cursor:?} must show {name}'s signature:\n{text}"
            );
            assert!(
                text.contains(spec.summary),
                "{before_cursor:?} must show {name}'s summary:\n{text}"
            );
        }
        // 表外函數名不是簽名段：退到參照語法摘要。
        let unknown = hint("=SUMIF(A1)", "=SUMIF(").expect("a formula needs a hint");
        assert!(
            !unknown.contains(function("SUM").unwrap().signature),
            "an unknown function must not borrow SUM's signature:\n{unknown}"
        );
    }

    #[test]
    fn hint_falls_back_to_reference_syntax_outside_a_call() {
        // 有 `=` 但不在函數內：範圍、`$` 與跨表寫法。
        let reference = hint("=A1+", "=A1+").expect("a formula needs a hint");
        for fact in [":", "$", "Sheet1!", "'My Sheet'!"] {
            assert!(
                reference.contains(fact),
                "the reference summary must mention {fact:?}:\n{reference}"
            );
        }
        for before_cursor in ["=SUM(A1)", "=SUM(A1) ", "=A1+1", "=(", "=Sheet1!A1"] {
            assert_eq!(
                hint(before_cursor, before_cursor).as_deref(),
                Some(reference.as_str()),
                "{before_cursor:?} must fall back to the reference syntax summary"
            );
        }
        assert!(
            !reference.contains(function("SUM").unwrap().signature),
            "the reference summary must not smuggle in a signature:\n{reference}"
        );
    }

    #[test]
    fn hint_and_cheat_sheet_render_the_same_reference_forms() {
        // 單一真相源：提示列併短標籤，速查印 `form` + 長標籤；兩邊不得各寫一份。
        let hint_text = hint("=A1+", "=A1+").expect("a formula needs a hint");
        let lines = cheat_sheet_lines();
        for (form, short, long) in REFERENCE_FORMS {
            assert!(
                hint_text.contains(short),
                "the hint must use the {form} short label {short:?}:\n{hint_text}"
            );
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains(form) && line.contains(long)),
                "the cheat sheet must print {form} with its long label {long:?}:\n{}",
                lines.join("\n")
            );
        }
    }

    #[test]
    fn hint_texts_avoid_status_fragments() {
        // 狀態列反面斷言會掃末 3 列的子串；提示文字不得撞上。
        for before_cursor in ["=", "=SUM(", "=A1+"] {
            let text = hint(before_cursor, before_cursor).expect("formula hint");
            for forbidden in ["29", "30", "[+]", " 3 "] {
                assert!(
                    !text.contains(forbidden),
                    "hint {before_cursor:?} must not contain {forbidden:?}:\n{text}"
                );
            }
        }
    }

    #[test]
    fn every_table_entry_has_a_dispatch_arm() {
        // 表內不得有孤兒：每個表項以最小合法參數求值都要走到自己的分派，
        // 不得回 `#NAME?`。期望值人工算好，與分派實作無關。
        let wb = Workbook::new();
        for spec in functions() {
            let (args, want) = match spec.name {
                "SUM" => ("", Value::Number(0.0)),
                "AVERAGE" => ("", Value::Error(CellError::Div0)),
                "MIN" => ("", Value::Number(0.0)),
                "MAX" => ("", Value::Number(0.0)),
                "COUNT" => ("", Value::Number(0.0)),
                "COUNTA" => ("", Value::Number(0.0)),
                "IF" => ("TRUE,1", Value::Number(1.0)),
                "AND" => ("", Value::Bool(true)),
                "OR" => ("", Value::Bool(false)),
                "NOT" => ("TRUE", Value::Bool(false)),
                "ABS" => ("-1", Value::Number(1.0)),
                "ROUND" => ("1.5,0", Value::Number(2.0)),
                "LEN" => ("\"x\"", Value::Number(1.0)),
                "CONCATENATE" => ("\"x\"", Value::Text("x".to_string())),
                "ISERROR" => ("1/0", Value::Bool(true)),
                "IFERROR" => ("1/0,\"x\"", Value::Text("x".to_string())),
                other => panic!("表項 {other} 沒有分派期望；補上分派與此清單"),
            };
            let formula = format!("={}({args})", spec.name);
            let got = evaluate(&formula, &wb, 0);
            assert_ne!(
                got,
                Value::Error(CellError::Name),
                "{formula} 不得回 #NAME?（表項沒有分派行為）"
            );
            assert_eq!(got, want, "{formula} 必須走到自己的分派");
        }
    }

    #[test]
    fn unlisted_function_name_is_name_error() {
        // 分派以表查找為閘門：表外名字（即使語法可解析）一律 `#NAME?`。
        let wb = Workbook::new();
        assert_eq!(
            evaluate("=SUMIF(A1:A2)", &wb, 0),
            Value::Error(CellError::Name)
        );
        assert_eq!(evaluate("=sumif()", &wb, 0), Value::Error(CellError::Name));
    }

    #[test]
    fn function_table_argument_counts_match_dispatch_boundaries() {
        // 參數個數：IF 2–3、NOT／ABS／LEN／ISERROR 恰好 1、ROUND／IFERROR
        // 恰好 2、CONCATENATE 1–255、其餘依既有語義接受 0 個以上。
        let wb = Workbook::new();
        let expected = [
            ("SUM", 0, None),
            ("AVERAGE", 0, None),
            ("MIN", 0, None),
            ("MAX", 0, None),
            ("COUNT", 0, None),
            ("COUNTA", 0, None),
            ("IF", 2, Some(3)),
            ("AND", 0, None),
            ("OR", 0, None),
            ("NOT", 1, Some(1)),
            ("ABS", 1, Some(1)),
            ("ROUND", 2, Some(2)),
            ("LEN", 1, Some(1)),
            ("CONCATENATE", 1, Some(255)),
            ("ISERROR", 1, Some(1)),
            ("IFERROR", 2, Some(2)),
        ];
        for (name, min, max) in expected {
            let spec = function(name).unwrap_or_else(|| panic!("{name} must be in the table"));
            assert_eq!(spec.min_args, min, "{name} min_args");
            assert_eq!(spec.max_args, max, "{name} max_args");
        }
        // IF 邊界：2–3 個合法，1 或 4 個是型別錯誤。
        assert_eq!(
            evaluate("=IF(TRUE)", &wb, 0),
            Value::Error(CellError::Value)
        );
        assert_eq!(evaluate("=IF(TRUE,1)", &wb, 0), Value::Number(1.0));
        assert_eq!(evaluate("=IF(TRUE,1,2)", &wb, 0), Value::Number(1.0));
        assert_eq!(
            evaluate("=IF(TRUE,1,2,3)", &wb, 0),
            Value::Error(CellError::Value)
        );
        // NOT 邊界：恰好 1 個。
        assert_eq!(evaluate("=NOT()", &wb, 0), Value::Error(CellError::Value));
        assert_eq!(evaluate("=NOT(TRUE)", &wb, 0), Value::Bool(false));
        assert_eq!(
            evaluate("=NOT(TRUE,FALSE)", &wb, 0),
            Value::Error(CellError::Value)
        );
        // 其餘 0 個以上：AVERAGE 空參數是 `#DIV/0!`，不是 `#NAME?`。
        assert_eq!(
            evaluate("=AVERAGE()", &wb, 0),
            Value::Error(CellError::Div0)
        );
        assert_eq!(evaluate("=SUM()", &wb, 0), Value::Number(0.0));
        assert_eq!(evaluate("=SUM(1,2,3)", &wb, 0), Value::Number(6.0));
    }

    /// 16 個函數的壓縮列舉（獨立於實作，釘住 80 欄容量線的文案）。
    const SUPPORTED_SUMMARY: &str = "支援的函數共 16 個，F1 看清單";
    /// 壓縮版提示列（`function_list_hint` 的輸出口徑）。
    const COMPACT_HINT: &str = "支援的函數：共 16 個，F1 看清單";

    #[test]
    fn error_reason_is_none_for_non_error_values() {
        for value in [
            Value::Empty,
            Value::Number(1.0),
            Value::Text("x".to_string()),
            Value::Bool(true),
            Value::Date("2024-01-02".to_string()),
        ] {
            assert_eq!(
                error_reason("=1+1", &value),
                None,
                "{value:?} is not an error value"
            );
        }
    }

    #[test]
    fn five_error_codes_have_distinct_reasons_naming_the_code() {
        // 五種錯誤各一句白話原因，彼此不同；公式列看得見錯誤代碼。
        let mut seen: Vec<String> = Vec::new();
        for (code, formula) in [
            (CellError::Div0, "=1/0"),
            (CellError::Circ, "=A1"),
            (CellError::Name, "=SUMIF(A1:A2)"),
            (CellError::Value, "=1+"),
            (CellError::Ref, "=Missing!A1"),
        ] {
            let reason = error_reason(formula, &Value::Error(code.clone()))
                .unwrap_or_else(|| panic!("{code} needs a reason"));
            assert!(
                reason.contains(&code.to_string()),
                "reason must name {code}: {reason}"
            );
            assert!(
                !seen.contains(&reason),
                "each code needs its own reason, got duplicate: {reason}"
            );
            seen.push(reason);
        }
    }

    #[test]
    fn error_explanation_covers_all_five_codes() {
        let mut seen: Vec<&str> = Vec::new();
        for code in [
            CellError::Div0,
            CellError::Circ,
            CellError::Name,
            CellError::Value,
            CellError::Ref,
        ] {
            let text = error_explanation(&code);
            assert!(!text.is_empty(), "{code} needs a plain-language reason");
            assert!(
                !seen.contains(&text),
                "{code} reason must be distinct: {text}"
            );
            seen.push(text);
        }
        let value = error_explanation(&CellError::Value);
        assert!(
            value.contains("語法") && value.contains("型別"),
            "#VALUE! must say syntax/type error: {value}"
        );
    }

    #[test]
    fn value_error_pointer_lives_only_in_the_formula_line_reason() {
        // 速查內的 `#VALUE!` 是中性說明：在那裡按 F1 會關掉速查，不能指向 F1。
        let explanation = error_explanation(&CellError::Value);
        assert!(
            !explanation.contains("按 F1"),
            "the cheat sheet copy must not point at F1: {explanation}"
        );
        let reason = error_reason("=1+", &Value::Error(CellError::Value))
            .expect("an error value has a reason");
        assert!(
            reason.contains("按 F1 開公式速查看語法"),
            "the formula line keeps the F1 pointer: {reason}"
        );
    }

    #[test]
    fn name_error_reason_names_an_unsupported_call_as_a_function() {
        let reason = error_reason("=SUMIF(A1:A2)", &Value::Error(CellError::Name))
            .expect("an error value has a reason");
        assert!(
            reason.contains("不支援的函數 SUMIF"),
            "a call is a 函數: {reason}"
        );
        assert!(
            !reason.contains("不支援的名稱"),
            "a call is a 函數, not a 名稱: {reason}"
        );
        assert!(
            reason.contains(SUPPORTED_SUMMARY),
            "must give the supported-function count from the table: {reason}"
        );
    }

    #[test]
    fn name_error_reason_names_a_bare_identifier_as_a_name() {
        // `=FOO` 與 `=SUM(FOO)` 的 `FOO` 是裸名（AST 的 `Expr::Name`），不是
        // 函數呼叫；原因要指名為「名稱」並列支援清單（#158）。
        for formula in ["=FOO", "=SUM(FOO)"] {
            let reason = error_reason(formula, &Value::Error(CellError::Name))
                .expect("an error value has a reason");
            assert!(
                reason.contains("不支援的名稱 FOO"),
                "bare identifier must be named as a 名稱: {reason}"
            );
            assert!(
                !reason.contains("不支援的函數"),
                "an unidentified name is a 名稱, not a 函數: {reason}"
            );
            assert!(
                reason.contains(SUPPORTED_SUMMARY),
                "must give the supported-function count: {reason}"
            );
        }
    }

    #[test]
    fn name_error_reason_separates_calls_from_bare_names() {
        // 同一條原文同時有表外呼叫與裸名：兩句都要出現（函數句在前）。
        let reason = error_reason("=SUMIF(A1)+FOO", &Value::Error(CellError::Name))
            .expect("an error value has a reason");
        let call = reason
            .find("不支援的函數 SUMIF")
            .unwrap_or_else(|| panic!("must name the call: {reason}"));
        let bare = reason
            .find("不支援的名稱 FOO")
            .unwrap_or_else(|| panic!("must name the bare identifier: {reason}"));
        assert!(
            call < bare,
            "functions must be named before names: {reason}"
        );
        assert!(
            reason.contains(SUPPORTED_SUMMARY),
            "must still give the supported-function count: {reason}"
        );
    }

    #[test]
    fn name_error_reason_explains_a_supported_function_without_parens() {
        // `=SUM` 是表內函數但少了括號：不列為「不支援」，改說要接括號並給簽名。
        let sum = function("SUM").expect("SUM is supported");
        let reason = error_reason("=SUM", &Value::Error(CellError::Name))
            .expect("an error value has a reason");
        assert!(
            reason.contains("SUM 是函數") && reason.contains("後面要接括號"),
            "must explain the missing parens: {reason}"
        );
        assert!(
            reason.contains(sum.signature),
            "must show the signature as an example: {reason}"
        );
        assert!(
            !reason.contains("不支援的名稱"),
            "a supported function is not an unsupported name: {reason}"
        );
        assert!(
            reason.contains(SUPPORTED_SUMMARY),
            "must still give the supported-function count: {reason}"
        );
    }

    #[test]
    fn bare_identifier_parses_as_name_and_error_literal_stays_error() {
        // 裸識別字保留原文（供 `#NAME?` 指名），錯誤字面量仍是 `Expr::Error`。
        assert_eq!(
            parse("=FOO").expect("bare name parses"),
            Expr::Name("FOO".into())
        );
        assert_eq!(
            parse("=#NAME?").expect("error literal parses"),
            Expr::Error(CellError::Name)
        );
        assert_eq!(parse("=true").expect("bool parses"), Expr::Bool(true));
        // 裸名求值為 `#NAME?`。
        let mut wb = wb_with(&[("A1", "1"), ("B1", "=FOO"), ("B2", "=SUM")]);
        recalc_all(&mut wb);
        assert_eq!(value_at(&wb, "B1"), Value::Error(CellError::Name));
        assert_eq!(value_at(&wb, "B2"), Value::Error(CellError::Name));
    }

    #[test]
    fn name_error_reason_dedupes_and_keeps_written_order() {
        // 多個未支援名字：去重（大小寫無關）、保留書寫順序。
        let formula = "=SUMIF(A1:A2)+FOO(1)+sumif(3)";
        let reason = error_reason(formula, &Value::Error(CellError::Name))
            .expect("an error value has a reason");
        let first = reason.find("SUMIF").expect("first written name");
        let second = reason.find("FOO").expect("second written name");
        assert_eq!(
            reason.matches("SUMIF").count(),
            1,
            "duplicate name must be collapsed: {reason}"
        );
        assert!(first < second, "written order must be kept: {reason}");
        assert!(
            reason.contains(SUPPORTED_SUMMARY),
            "must still give the supported-function count: {reason}"
        );
    }

    #[test]
    fn unsupported_names_query_returns_only_names_outside_the_table() {
        // 與公式列的 `#NAME?` 原因共用判準：書寫順序、大小寫無關去重；只回
        // 名字，不暴露 AST。呼叫端（提交接縫的重算揭露）不得自行再判一次。
        assert_eq!(
            unsupported_names("=SUMIF(A1:A2)+FOO(1)+sumif(3)"),
            vec!["SUMIF", "FOO"]
        );
        assert_eq!(unsupported_names("=TEXTJOIN(A1,B1)"), vec!["TEXTJOIN"]);
        // 表內函數與參照不是未支援名字；裸名是，錯誤字面量沒有名字可報。
        assert!(unsupported_names("=SUM(A1)").is_empty());
        assert_eq!(unsupported_names("=FOO"), vec!["FOO"], "裸名是未支援名字");
        assert!(unsupported_names("=A1").is_empty());
        assert!(unsupported_names("=#NAME?").is_empty());
        // 解析失敗：錯誤值可能由參照透傳，原文沒有名字可報。
        assert!(unsupported_names("=1+").is_empty());
    }

    #[test]
    fn unsupported_cause_names_calls_and_bare_names_with_a_cap() {
        // #158：提交狀態列與公式列共用同一組詞——呼叫是「函數」、裸名是
        // 「名稱」；`Some(limit)` 只取前幾個名字，剩下以「等」收尾。
        assert_eq!(
            unsupported_cause("=SUMIF(A1:A2)", None).as_deref(),
            Some("不支援的函數 SUMIF")
        );
        assert_eq!(
            unsupported_cause("=FOO", None).as_deref(),
            Some("不支援的名稱 FOO")
        );
        assert_eq!(
            unsupported_cause("=FOO+SUMIF(A1)", None).as_deref(),
            Some("不支援的函數 SUMIF；不支援的名稱 FOO")
        );
        assert_eq!(
            unsupported_cause("=FOO+BAR+BAZ+QUX", Some(3)).as_deref(),
            Some("不支援的名稱 FOO、BAR、BAZ 等"),
            "最多列 3 個名字"
        );
        // 沒有未支援名字：表內函數、參照透傳、解析失敗都不指名。
        assert_eq!(unsupported_cause("=SUM(A1)", None), None);
        assert_eq!(unsupported_cause("=A1", None), None);
        assert_eq!(unsupported_cause("=1+", None), None);
    }

    #[test]
    fn name_error_reason_without_a_written_name_still_gives_the_supported_count() {
        // 錯誤值透傳（例如參照到錯誤格）找不到未支援名字，仍給支援清單。
        let reason = error_reason("=A1", &Value::Error(CellError::Name))
            .expect("an error value has a reason");
        assert!(
            reason.contains(SUPPORTED_SUMMARY),
            "generic #NAME? reason must give the supported count: {reason}"
        );
        assert!(
            !reason.contains("SUMIF"),
            "there is no written unsupported name to report: {reason}"
        );
    }

    #[test]
    fn error_reasons_avoid_status_negative_assertion_fragments() {
        // 狀態列三列會被 status_text 子串反面斷言；原因字串不得含這些片段。
        for (code, formula) in [
            (CellError::Div0, "=1/0"),
            (CellError::Circ, "=A1"),
            (CellError::Name, "=SUMIF(A1:A2)"),
            (CellError::Value, "=1+"),
            (CellError::Ref, "=Missing!A1"),
        ] {
            let reason = error_reason(formula, &Value::Error(code.clone()))
                .expect("an error value has a reason");
            for bad in ["29", "30", "[+]", " 3 "] {
                assert!(!reason.contains(bad), "{reason} must not contain {bad:?}");
            }
        }
        for code in [
            CellError::Div0,
            CellError::Circ,
            CellError::Name,
            CellError::Value,
            CellError::Ref,
        ] {
            let text = error_explanation(&code);
            for bad in ["29", "30", "[+]", " 3 "] {
                assert!(
                    !text.contains(bad),
                    "#85 will show this explanation: {text} must not contain {bad:?}"
                );
            }
        }
    }

    // ── 公式速查內容（#85） ──────────────────────────────

    #[test]
    fn cheat_sheet_has_entry_line_function_table_references_operators_and_errors() {
        // 內容全部由函數表與錯誤說明產生，不得手寫第二份函數清單。
        let lines = cheat_sheet_lines();
        let joined = lines.join("\n");
        // 新手入口一行：`i` 進編輯、`=` 起頭即公式、`Enter` 確認。
        for want in ["i 進編輯", "= 起頭即公式", "Enter 確認"] {
            assert!(
                joined.contains(want),
                "cheat sheet must start beginners at {want}:\n{joined}"
            );
        }
        // 16 個函數：簽名與說明出自同一表項、同一行。
        for spec in functions() {
            let line = lines
                .iter()
                .find(|line| line.contains(spec.signature))
                .unwrap_or_else(|| panic!("{} signature must appear:\n{joined}", spec.name));
            assert!(
                line.contains(spec.summary),
                "{} signature and summary must share a line: {line}",
                spec.name
            );
        }
        // 參照語法：單格、範圍、`$` 絕對、跨表、引號表名（五式來自事實表）。
        for want in ["A1", "A1:B2", "$A$1", "Sheet1!A1", "'My Sheet'!A1"] {
            assert!(
                joined.contains(want),
                "cheat sheet must show reference form {want}:\n{joined}"
            );
        }
        // 運算子優先序（高到低）：百分比、一元正負、次方、乘除、加減、
        // 串接、比較。
        let op_start = lines
            .iter()
            .position(|line| line.contains("運算子優先序"))
            .expect("cheat sheet must have an operator precedence section");
        let ops = lines[op_start..]
            .iter()
            .take_while(|line| !line.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        let mut last = 0;
        for want in ["%", "一元", "^", "* /", "+ -", "&", "比較"] {
            let at = ops
                .find(want)
                .unwrap_or_else(|| panic!("operator {want} must appear in precedence:\n{ops}"));
            assert!(
                at >= last,
                "operator precedence must read high-to-low at {want}:\n{ops}"
            );
            last = at;
        }
        // 5 個錯誤代碼與白話原因（來自 `error_explanation`）。
        for code in [
            CellError::Div0,
            CellError::Circ,
            CellError::Name,
            CellError::Value,
            CellError::Ref,
        ] {
            let code_text = code.to_string();
            let line = lines
                .iter()
                .find(|line| line.trim_start().starts_with(&code_text))
                .unwrap_or_else(|| panic!("{code_text} must have a line:\n{joined}"));
            assert!(
                line.contains(error_explanation(&code)),
                "{code_text} must carry its plain-language reason: {line}"
            );
            assert!(
                !line.contains("按 F1"),
                "the cheat sheet's own F1 key closes it, so {code_text} must not point there: {line}"
            );
        }
    }

    #[test]
    fn cheat_sheet_avoids_status_text_reserved_fragments() {
        // 速查蓋住狀態區時 `status_text` 也會讀到內容；不得含既有反面斷言
        // 使用的片段（`29`／`30`／`[+]`）。
        let joined = cheat_sheet_lines().join("\n");
        for bad in ["29", "30", "[+]"] {
            assert!(
                !joined.contains(bad),
                "cheat sheet must not contain {bad:?}:\n{joined}"
            );
        }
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
    fn incremental_only_recalcs_stale_closure() {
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
        let mut seed = HashSet::from([Address::new(0, 0, 0)]);
        let st = recalc(&mut wb, &mut seed);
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
    fn recalc_seeds_only_from_the_handed_address_set() {
        // #66：引擎不讀格旗標；空種子不重算任何公式格，快取值保持原樣。
        let mut wb = wb_with(&[("A1", "2"), ("B1", "=A1+1")]);
        let mut empty: HashSet<Address> = HashSet::new();
        let stats = recalc(&mut wb, &mut empty);
        assert_eq!(stats.evaluated, 0, "empty seed must not evaluate");
        assert!(empty.is_empty(), "recalc clears the handed set");
        assert_eq!(
            value_at(&wb, "B1"),
            Value::Empty,
            "formula cache must stay untouched without a seed"
        );

        let mut seed = HashSet::from([Address::new(0, 0, 1)]);
        let stats = recalc(&mut wb, &mut seed);
        assert_eq!(stats.evaluated, 1);
        assert!(seed.is_empty(), "recalc clears the handed set");
        assert_eq!(value_at(&wb, "B1"), Value::Number(3.0));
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
        let rewritten = shift_refs(formula, drow, dcol);
        assert!(!rewritten.unparsable, "formula parses");
        rewritten.text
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
    fn shift_refs_keeps_the_text_when_the_grammar_cannot_parse() {
        let kept = shift_refs("=A1B+A1", 1, 0);
        assert!(kept.unparsable);
        assert_eq!(kept.text, "=A1B+A1", "原文照回，不局部改寫");
        let kept = shift_refs("=SUMIF(A:A,A1,B:B)", 1, 0);
        assert!(kept.unparsable);
        assert_eq!(kept.text, "=SUMIF(A:A,A1,B:B)");
        assert!(
            shift_refs("=SUMIF(A:A,A1,B:B)", 0, 0).unparsable,
            "零位移也要先判定可解析，語法外公式由呼叫端計數"
        );
    }

    #[test]
    fn rewrite_refs_does_not_rewrite_an_unparsable_formula() {
        // gate 只在可解析時呼叫 closure：呼叫端因此不可能改寫看不懂的原文。
        let called = std::cell::Cell::new(false);
        let kept = rewrite_refs("=A1B", |text, sites| {
            called.set(true);
            assert_eq!(text, "=A1B");
            assert!(sites.is_empty());
            String::new()
        });
        assert!(kept.unparsable);
        assert_eq!(kept.text, "=A1B");
        assert!(!called.get(), "不可解析時不得呼叫 closure");

        // 可解析但沒有參照：closure 照跑，原文可原樣回。
        let rewritten = rewrite_refs("=1+1", |text, sites| {
            assert!(sites.is_empty());
            text.to_string()
        });
        assert!(!rewritten.unparsable);
        assert_eq!(rewritten.text, "=1+1");
    }

    #[test]
    fn shift_refs_emits_bare_ref_at_grid_edges() {
        assert_eq!(shifted("=A1", 0, -1), "=#REF!");
        assert_eq!(shifted("=S!A1", 0, -1), "=#REF!");
        assert_eq!(shifted("=A1", -1, 0), "=#REF!");
        assert_eq!(shifted("=SUM(A1:B2)", 0, -1), "=SUM(#REF!)");
        // #117：最後一格仍在 grid 內，再往外才 `#REF!`。
        assert_eq!(shifted("=XFC1", 0, 1), "=XFD1");
        assert_eq!(shifted("=A1048575", 1, 0), "=A1048576");
        assert_eq!(shifted("=XFD1", 0, 1), "=#REF!");
        assert_eq!(shifted("=A1048576", 1, 0), "=#REF!");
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
            Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Name(_) => {}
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
        let shifted_here = shift_refs(formula, 1, 1);
        assert!(!shifted_here.unparsable);
        assert_eq!(shifted_here.text, rewritten);
        // Oracle：改寫後重新解析，座標等於手算的位移結果。
        let mut coords = Vec::new();
        reference_coords(&parse(&rewritten).expect("改寫後仍可解析"), &mut coords);
        assert_eq!(
            coords,
            vec![(1, 1, 2, 2), (2, 2, 2, 2), (4, 4, 4, 4), (5, 5, 6, 6)]
        );
    }
}
