//! CSV 檔案編碼（#138、ADR-0032、ADR-0037）：支援的編碼、canonical 名稱、
//! 別名解析與 `encoding_rs` 對照，以及 CSV 寫回的[`WriteConvention`]。
//!
//! 編碼是**一次開啟的讀取參數**；CSV 文件會記住這次開啟的編碼（連同 BOM 與
//! 換行）當作寫出慣例，`:w` 沿用、`:w ++enc=` 可覆寫。不寫進檔案內容、
//! 不影響 .xlsx 的存檔。[`EncodingChoice`] 表示這次開啟是未指定（`Auto`）或
//! 由 `:e ++enc=` 明確指定；[`FileEncoding`] 是實際用來把位元組讀成文字的
//! 編碼。[`WriteConvention`] 把編碼、BOM 與換行綁在一起給 writer 用。
//!
//! 本模組是純函式：不碰磁碟、不依賴 `csv`／`io`／`load`。編碼偵測（#141、[`detect`]）
//! 也只存在這裡，CSV 剖析器不評分（ADR-0032）。
//!
//! #138 開放 UTF-8 與 Big5（別名 `cp950`／`ms950`）；#139 擴到 GBK、GB18030、
//! Shift_JIS、EUC-KR 與 Windows-1252。#141 接上未指定時、UTF-8 解不開後的
//! 偵測：六個候選嚴格解碼、淘汰不像話的解碼結果，再用常用字命中率取最高分；
//! 選錯由狀態列揭露與 `++enc=` 覆寫兜底，不做信心門檻拒絕（ADR-0032）。

use std::sync::OnceLock;

/// 使用者可指定、實際用來解碼 CSV 的檔案編碼。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileEncoding {
    /// UTF-8（canonical `utf-8`）。
    Utf8,
    /// Big5／CP950（canonical `big5`；別名 `cp950`、`ms950`）。
    Big5,
    /// GBK／CP936（canonical `gbk`；別名 `gb2312`、`cp936`）。
    Gbk,
    /// GB18030（canonical `gb18030`；含 GBK 涵蓋不到的 4-byte 序列）。
    Gb18030,
    /// Shift_JIS／CP932（canonical `shift_jis`；別名 `sjis`、`cp932`、
    /// `windows-31j`、`ms932`）。
    ShiftJis,
    /// EUC-KR／CP949（canonical `euc-kr`；別名 `cp949`、`ksc5601`）。
    EucKr,
    /// Windows-1252（canonical `windows-1252`；別名 `cp1252`、`latin1`、
    /// `iso-8859-1`；`latin1` 依 WHATWG 對應 windows-1252）。
    Windows1252,
}

impl FileEncoding {
    /// 全部 canonical 編碼；測試用它釘住 HELP／`-h` 的清單（新增 variant 時
    /// 補這裡），production 不讀。
    #[cfg(test)]
    pub(crate) const ALL: [Self; 7] = [
        Self::Utf8,
        Self::Big5,
        Self::Gbk,
        Self::Gb18030,
        Self::ShiftJis,
        Self::EucKr,
        Self::Windows1252,
    ];

    /// 使用者可見的 canonical 名稱（狀態列與說明文字）。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Big5 => "big5",
            Self::Gbk => "gbk",
            Self::Gb18030 => "gb18030",
            Self::ShiftJis => "shift_jis",
            Self::EucKr => "euc-kr",
            Self::Windows1252 => "windows-1252",
        }
    }

    /// `不是 {label} 文字` 的標籤：UTF-8 沿用既有的大寫寫法，其餘 canonical。
    pub(crate) fn error_label(self) -> &'static str {
        if self == Self::Utf8 {
            "UTF-8"
        } else {
            self.label()
        }
    }

    /// 解析名稱：大小寫無關，`-` 與 `_` 互通；只認 canonical 名稱與
    /// ADR-0032 列出的別名。
    pub(crate) fn parse(name: &str) -> Option<Self> {
        let normalized = name.to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "utf_8" => Some(Self::Utf8),
            "big5" | "cp950" | "ms950" => Some(Self::Big5),
            "gbk" | "gb2312" | "cp936" => Some(Self::Gbk),
            "gb18030" => Some(Self::Gb18030),
            "shift_jis" | "sjis" | "cp932" | "windows_31j" | "ms932" => Some(Self::ShiftJis),
            "euc_kr" | "cp949" | "ksc5601" => Some(Self::EucKr),
            "windows_1252" | "cp1252" | "latin1" | "iso_8859_1" => Some(Self::Windows1252),
            _ => None,
        }
    }

    /// 對應的 `encoding_rs` 編碼（逐欄解碼用）。
    pub(crate) fn encoding(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 => encoding_rs::UTF_8,
            Self::Big5 => encoding_rs::BIG5,
            Self::Gbk => encoding_rs::GBK,
            Self::Gb18030 => encoding_rs::GB18030,
            Self::ShiftJis => encoding_rs::SHIFT_JIS,
            Self::EucKr => encoding_rs::EUC_KR,
            Self::Windows1252 => encoding_rs::WINDOWS_1252,
        }
    }
}

/// 一次開啟的編碼選擇。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum EncodingChoice {
    /// 未指定：先試 UTF-8（#141 起在 UTF-8 解不開後偵測）。
    #[default]
    Auto,
    /// `:e ++enc=<名稱>` 明確指定。
    Explicit(FileEncoding),
}

impl EncodingChoice {
    /// 這次的編碼選擇對應的來源（狀態列與 [`EncodingOutcome`] 用）。
    pub(crate) fn origin(self) -> EncodingOrigin {
        match self {
            Self::Auto => EncodingOrigin::Detected,
            Self::Explicit(_) => EncodingOrigin::Explicit,
        }
    }
}

/// 這次開啟的編碼是怎麼決定的（狀態列要分辨明確指定與自動偵測）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EncodingOrigin {
    /// `--encoding` 或 `:e ++enc=` 明確指定。
    Explicit,
    /// 未指定，由程式判定（UTF-8 前置判斷或偵測）。
    Detected,
}

/// CSV 檔的換行慣例（#166）：寫回時沿用來源檔那一種；新檔用 LF。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LineEnding {
    /// `\n`（新檔與非 CSV 來源的預設）。
    #[default]
    Lf,
    /// `\r\n`。
    CrLf,
}

impl LineEnding {
    /// 寫出時的位元組。
    pub(crate) fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::Lf => b"\n",
            Self::CrLf => b"\r\n",
        }
    }
}

/// CSV 的寫出慣例（#166、ADR-0037）：檔案編碼、有無 BOM、換行。
///
/// 開啟 CSV 時由 reader 判定並交給文件記住；新檔或非 CSV 來源用
/// [`Default`]（UTF-8、無 BOM、LF）。`:w ++enc=` 只換 `encoding`，BOM 與
/// 換行沿用來源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WriteConvention {
    /// 把文字寫成位元組用的編碼。
    pub(crate) encoding: FileEncoding,
    /// 檔首是否帶 UTF-8 BOM（`EF BB BF`）。
    pub(crate) bom: bool,
    /// 列與列的換行。
    pub(crate) eol: LineEnding,
}

impl Default for WriteConvention {
    fn default() -> Self {
        Self {
            encoding: FileEncoding::Utf8,
            bom: false,
            eol: LineEnding::Lf,
        }
    }
}

impl WriteConvention {
    /// 換成另一個編碼，BOM 與換行不動（`:w ++enc=`）。
    pub(crate) fn with_encoding(self, encoding: FileEncoding) -> Self {
        Self { encoding, ..self }
    }
}

/// 一次開啟實際使用的編碼與它的來源。
///
/// `Loaded` 只帶這個結果給狀態列；同一次開啟的寫出慣例另由
/// [`WriteConvention`] 帶給文件（#166）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EncodingOutcome {
    /// 這次把位元組讀成文字用的編碼。
    pub(crate) encoding: FileEncoding,
    /// 編碼是使用者指定或程式判定；只有非 UTF-8 才會出現在狀態列。
    pub(crate) origin: EncodingOrigin,
}

// ---- 編碼偵測（#141、ADR-0032） ----

/// PUA 比例上限：超過即淘汰（正常文字不該 >10%；校準自 Big5／GBK 混淆樣本）。
const PUA_MAX_RATIO: f64 = 0.10;
/// PUA 比例的扣分權重：5% PUA 扣 0.10，足以壓下邊緣錯誤候選。
const PUA_WEIGHT: f64 = 2.0;
/// windows-1252 的符號比例扣分權重（法文重音字母不扣、解碼垃圾要扣）。
const SYMBOL_WEIGHT: f64 = 0.50;
/// windows-1252 的「ASCII 為主」上限：非 ASCII 位元組佔比超過即淘汰。
const CP1252_MAX_HIGH_RATIO: f64 = 0.20;
/// 合理性下限：低於此分數的候選淘汰；全部淘汰才回「無法辨識」。
const SCORE_FLOOR: f64 = 0.20;
/// 樣本尾端最多可能少幾個 bytes 才是一個完整的字元（GB18030 4-byte 最長）。
const MAX_TRAILING_TRIM: usize = 3;

/// 內嵌常用字表：繁中（Big5 編得出來的字）。
///
/// 手選資料集（表格／欄名、地址、姓名、高頻功能字）；
/// membership 不看順序。總量約 1–2 KiB，不是從語料產生的頻率模型。
const TRAD_COMMON: &str = "姓名電話地址金額日期備註數量代號產客戶訂單發票付款完成待確認取消總計樓層室街巷弄市區縣鄉鎮村里路段陳怡淑芬玲婷俊宏佩珊宗翰惠傑佳蓉詩涵柏勳雯偉豪君志華建安的一是不了在人有我他這們中來上大為和國到以說時要就出會可也你對生能而子那得於著下自之年過後作裡用道行所然家種事方多經麼去法學如都同現當沒動面起看定";

/// 內嵌常用字表：簡中（GBK 編得出來的字；與繁中表刻意大量重疊）。
const SIMP_COMMON: &str = "姓名电话地址金额日期备注数量代号产客户订单发票付款完成待确认取消总计楼层室街巷弄市区县乡镇村里路段陈怡淑芬玲婷俊宏佩珊宗翰惠杰佳蓉诗涵柏勋雯伟豪君志华建安的一是不了在人有我这个们中来上大为和国到以说时要就出会可也你对生能而子那得于着下自之年过后作用道行所然家种事方多经么去法学如都同现当没动面起看定天";

/// 內嵌常用字表：日文平假名／基本片假名／濁音（不含半角片假名）。
const KANA_COMMON: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをんがぎぐげござじずぜぞだぢづでどばびぶべぼぱぴぷぺぽアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲンガギグゲゴザジズゼゾダデドー";

/// 內嵌常用字表：日文漢字（姓名、地址、商務）。
const KANJI_JA_COMMON: &str = "区市中県田京一都北金済大発太阪府博多屋町福岡央宮広島神条西藤美山川支払確認請求書行返手続完了送待保留部入名番郎東千代丸内駅前木愛知古紙海道札";

/// 內嵌常用字表：韓文音節（不含漢字）。
const HANGUL_COMMON: &str = "이다는의을를에가서로하고수있한지주시정기대사리구나도게니어야여오우자장전조중진차천최타파포해현호회후희금액원번날짜비완료확인결제환불배송보류입부분상품객문발견적세합계단량명칭소화름담당직위은행카드영증매출익손실용예산목표월간연일늘내초년토았었겠네요습까죠며면만와과랑처럼터으된될할같울광충북남강경동길백유창춘순항혜형김박윤임신권황안홍허심노곽성민탁국추석선설마";

/// 內嵌常用字表：西歐重音字母（不含符號／標點；那些是 cp1252 的扣分項）。
const LATIN_ACCENTED: &str = "àâäçéèêëîïôöùûüÿœæñáíóúãõßøåÀÂÄÇÉÈÊËÎÏÔÖÙÛÜŸŒÆÑÁÍÓÚÃÕšžŠŽ";

/// 常用字表：第一次使用時排序、去重，之後二分搜尋。
///
/// 每張表只有 57–180 個字；`OnceLock` 是 process 內唯讀快取，模組仍是純函式。
/// 不用 `str::contains(char)`：1 MiB × 6 候選會退化成 O(sample × table)。
struct CharTable {
    raw: &'static str,
    sorted: OnceLock<Vec<char>>,
}

impl CharTable {
    const fn new(raw: &'static str) -> Self {
        Self {
            raw,
            sorted: OnceLock::new(),
        }
    }

    fn contains(&self, c: char) -> bool {
        let sorted = self.sorted.get_or_init(|| {
            let mut chars: Vec<char> = self.raw.chars().collect();
            chars.sort_unstable();
            chars.dedup();
            chars
        });
        sorted.binary_search(&c).is_ok()
    }
}

static TRAD: CharTable = CharTable::new(TRAD_COMMON);
static SIMP: CharTable = CharTable::new(SIMP_COMMON);
static KANA: CharTable = CharTable::new(KANA_COMMON);
static KANJI_JA: CharTable = CharTable::new(KANJI_JA_COMMON);
static HANGUL: CharTable = CharTable::new(HANGUL_COMMON);
static LATIN: CharTable = CharTable::new(LATIN_ACCENTED);

/// 偵測候選：一個編碼、它評分用的常用字表，與 windows-1252 的額外條件。
struct Candidate {
    encoding: FileEncoding,
    tables: &'static [&'static CharTable],
    is_cp1252: bool,
}

/// 候選順序（ADR-0032）：同時是同分順序——以 strict `>` 更新，先出現者贏。
/// `gbk` 在 `gb18030` 之前：兩者 decoder 相同、永遠精確同分，inline 4-byte
/// 序列在 Auto 下顯示 `gbk`（文字仍正確；`++enc=gb18030` 才是 gb18030 標籤）。
const CANDIDATES: [Candidate; 6] = [
    Candidate {
        encoding: FileEncoding::Big5,
        tables: &[&TRAD],
        is_cp1252: false,
    },
    Candidate {
        encoding: FileEncoding::Gbk,
        tables: &[&SIMP],
        is_cp1252: false,
    },
    Candidate {
        encoding: FileEncoding::Gb18030,
        tables: &[&SIMP],
        is_cp1252: false,
    },
    Candidate {
        encoding: FileEncoding::ShiftJis,
        tables: &[&KANA, &KANJI_JA],
        is_cp1252: false,
    },
    Candidate {
        encoding: FileEncoding::EucKr,
        tables: &[&HANGUL],
        is_cp1252: false,
    },
    Candidate {
        encoding: FileEncoding::Windows1252,
        tables: &[&LATIN],
        is_cp1252: true,
    },
];

/// 從 CSV 檔首樣本偵測編碼（#141、ADR-0032）：取最高分的候選，全部淘汰回
/// `None`。
///
/// 純函式，只看 bytes：呼叫端負責「UTF-8 有 ≥3 個錯誤序列才呼叫」與樣本
/// 上限；不重開檔。`truncated` 代表樣本只是檔案的 prefix（剛好停在 1 MiB）：
/// 只有這種取樣切口可以容許尾端不完整序列；樣本是整檔（檔案真的在 EOF
/// 結束）時，尾端殘缺必須讓候選嚴格解碼失敗而淘汰。
///
/// 不做信心門檻拒絕：分數最高者當選並由狀態列揭露；選錯可由使用者以
/// `++enc=` 覆寫。只有全部候選都低於合理性下限才回 `None`。
pub(crate) fn detect(sample: &[u8], truncated: bool) -> Option<FileEncoding> {
    if sample.is_empty() {
        return None;
    }
    let mut best: Option<(f64, FileEncoding)> = None;
    for candidate in &CANDIDATES {
        let Some(score) = candidate.score(sample, truncated) else {
            continue;
        };
        // strict `>`：同分時先出現的候選贏（`gbk` 先於 `gb18030`）。
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, candidate.encoding));
        }
    }
    best.map(|(_, encoding)| encoding)
}

/// 樣本嚴格解 UTF-8 的錯誤序列數量與第一個錯誤的 byte offset（#141）。
///
/// 呼叫端用 0／1–2／≥3 決定 UTF-8、維持 UTF-8 錯誤、或進入偵測（ADR-0032）。
/// `truncated` 為真時，尾端不完整的序列（`error_len() == None`，依定義只會
/// 落在樣本結尾）是 1 MiB 取樣切口，不是檔案的錯誤：忽略它，其餘位元組照常
/// 計數——否則一個真有 2 個錯誤的 UTF-8 檔可能因為尾端被切而變成 3 個、誤觸
/// 發偵測。樣本是整檔時，尾端殘缺就是一個真的錯誤序列，照常計入。
pub(crate) fn utf8_errors(sample: &[u8], truncated: bool) -> (usize, usize) {
    let mut errors = 0;
    let mut first_offset = 0;
    let mut consumed = 0;
    let mut rest = sample;
    loop {
        match std::str::from_utf8(rest) {
            Ok(_) => return (errors, first_offset),
            Err(error) => {
                let at = consumed + error.valid_up_to();
                if errors == 0 {
                    first_offset = at;
                }
                let Some(len) = error.error_len() else {
                    if truncated {
                        // 樣本尾端的不完整序列：取樣切口，不計入。
                        return (errors, first_offset);
                    }
                    // 檔案真的在這裡結束：這個殘缺序列是第 errors + 1 個錯誤。
                    return (errors + 1, first_offset);
                };
                errors += 1;
                consumed += error.valid_up_to() + len;
                rest = &rest[error.valid_up_to() + len..];
            }
        }
    }
}

impl Candidate {
    /// 嚴格解碼、淘汰與評分；`None` 代表這個候選被淘汰。
    ///
    /// 分數 = 非 ASCII 字元的字表命中率 − PUA 比例加權（windows-1252 另扣
    /// 符號比例）。ASCII 不進分母：CSV 的逗號、數字對所有候選都一樣，不該
    /// 稀釋腳本訊號。
    fn score(&self, sample: &[u8], truncated: bool) -> Option<f64> {
        let text = decode_for_detection(self.encoding.encoding(), sample, truncated)?;
        let high_bytes = sample.iter().filter(|&&byte| byte >= 0x80).count();
        let high_ratio = high_bytes as f64 / sample.len() as f64;

        let mut non_ascii = 0u64;
        let mut hits = 0u64;
        let mut pua = 0u64;
        let mut symbols = 0u64;
        for ch in text.chars() {
            // C0／C1 控制字元（TAB／LF／CR 除外）是解碼垃圾：整組淘汰。
            if is_control(ch) {
                return None;
            }
            if ch.is_ascii() {
                continue;
            }
            non_ascii += 1;
            if is_pua(ch) {
                pua += 1;
            }
            if self.tables.iter().any(|table| table.contains(ch)) {
                hits += 1;
            }
            if self.is_cp1252 && !ch.is_alphanumeric() && !ch.is_whitespace() {
                symbols += 1;
            }
        }
        if non_ascii == 0 {
            return None;
        }
        let pua_ratio = pua as f64 / non_ascii as f64;
        if pua_ratio > PUA_MAX_RATIO {
            return None;
        }
        if self.is_cp1252 && high_ratio > CP1252_MAX_HIGH_RATIO {
            return None;
        }
        let mut score = hits as f64 / non_ascii as f64 - PUA_WEIGHT * pua_ratio;
        if self.is_cp1252 {
            score -= SYMBOL_WEIGHT * (symbols as f64 / non_ascii as f64);
        }
        (score >= SCORE_FLOOR).then_some(score)
    }
}

/// 候選的嚴格解碼；`truncated` 時容許樣本尾端切在多 byte 字元中間（#141）。
///
/// 只有樣本真是檔案的 prefix 才逐一試尾端少 0..=3 bytes；EOF 的殘缺必須讓
/// 候選淘汰，不能修剪後宣稱偵測成功（ADR-0032 的樣本上限只保護取樣切口）。
/// 這只影響樣本結尾的不完整序列，不會把中間的 malformed 藏起來。不要一次
/// 硬切 3 bytes：對 2-byte 編碼可能反而切到前一個完整字元的中間。
fn decode_for_detection(
    encoding: &'static encoding_rs::Encoding,
    sample: &[u8],
    truncated: bool,
) -> Option<String> {
    let max_trim = if truncated { MAX_TRAILING_TRIM } else { 0 };
    for cut in 0..=max_trim {
        if cut > sample.len() {
            break;
        }
        if let Some(text) = encoding
            .decode_without_bom_handling_and_without_replacement(&sample[..sample.len() - cut])
        {
            return Some(text.into_owned());
        }
    }
    None
}

/// C0／C1 控制字元（TAB、LF、CR 允許）；NUL 在呼叫端已先擋，這裡是第二層。
fn is_control(c: char) -> bool {
    matches!(
        c as u32,
        0x00..=0x08 | 0x0B..=0x0C | 0x0E..=0x1F | 0x7F..=0x9F
    )
}

/// Unicode 私人使用區（PUA）：大量出現代表解碼其實錯了。
fn is_pua(c: char) -> bool {
    matches!(
        c as u32,
        0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_write_convention_is_utf8_without_bom_and_lf() {
        // #166：新檔與非 CSV 來源的寫出慣例。
        let convention = WriteConvention::default();
        assert_eq!(convention.encoding, FileEncoding::Utf8);
        assert!(!convention.bom);
        assert_eq!(convention.eol, LineEnding::Lf);
        assert_eq!(LineEnding::Lf.as_bytes(), b"\n");
        assert_eq!(LineEnding::CrLf.as_bytes(), b"\r\n");
    }

    #[test]
    fn encoding_override_keeps_bom_and_eol() {
        // #166：`:w ++enc=` 只改編碼。
        let source = WriteConvention {
            encoding: FileEncoding::Big5,
            bom: true,
            eol: LineEnding::CrLf,
        };
        let overridden = source.with_encoding(FileEncoding::Utf8);
        assert_eq!(overridden.encoding, FileEncoding::Utf8);
        assert!(overridden.bom);
        assert_eq!(overridden.eol, LineEnding::CrLf);
    }
}
