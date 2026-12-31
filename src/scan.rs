// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

//! Single pass over a delimited file, accumulating a fixed profile.
//!
//! The input is read into memory first, because the delimiter sniff and the
//! buried-header look-ahead re-read its front. The pass itself keeps
//! per-column accumulators plus distinct and frequency sets bounded by a
//! cardinality cap. Nothing here mutates or filters — it observes.

use std::collections::{HashMap, HashSet};
use std::io::Read;

/// Distinct values tracked exactly up to this many per column; beyond it the
/// count is reported as `CAP+`.
pub const CARDINALITY_CAP: usize = 10_000;

/// How a single non-blank cell classifies. Stringly-typed throughout: a value
/// is text until it unambiguously isn't, and a leading zero keeps it text.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Int,
    LeadingZero,
    LongId,
    Decimal,
    /// E-notation, `1.23E+15`: how Excel writes a long number on export, with
    /// the trailing digits gone.
    Scientific,
    Currency,
    Bool,
    Date,
    Text,
}

/// The shape of a date cell: ISO, another layout that reads one way, or
/// day/month-or-month/day with a trailing year, which reads two ways whenever
/// both leading parts are 12 or less.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DateForm {
    /// `2026-10-23`, optionally followed by a time.
    Iso,
    /// `23 Oct 2026`, `23-Oct-26`, `Oct 23, 2026`, `2026/10/23`: one reading,
    /// given as the xled format that converts it.
    Fixed { format: String, timed: bool },
    /// `23/10/2026`, `1-2-2026`, `5.3.2026`, `23/10/26`, `10/23/2026 2:30 PM`:
    /// two leading parts in either order, the separator, the year's digit
    /// count, and whether a time follows.
    Numeric {
        first: u8,
        second: u8,
        sep: u8,
        year_digits: u8,
        timed: bool,
    },
}

fn small_number(part: &str) -> Option<u8> {
    if (1..=2).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()) {
        part.parse().ok()
    } else {
        None
    }
}

/// Whether `t` starts like a clock time: an hour of one or two digits, a colon.
fn is_time(t: &str) -> bool {
    t.split_once(':')
        .is_some_and(|(hour, _)| small_number(hour).is_some())
}

/// Whether `day` exists in `month` of `year`: February has 29 days only in a
/// leap year, and April, June, September and November have 30.
fn is_real_date(day: u8, month: u8, year: u32) -> bool {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// The month `name` spells, in full or as three letters, in any case.
fn month_number(name: &str) -> Option<u8> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let name = name.to_ascii_lowercase();
    let at = MONTHS
        .iter()
        .position(|m| name == *m || (name.len() == 3 && m.starts_with(&name)))?;
    Some(at as u8 + 1)
}

/// The xled format of a date that spells its month or puts the year first.
/// A two-digit year counts only between dashes, as Excel writes `23-Oct-26`.
fn fixed_format(s: &str) -> Option<String> {
    // Nearly every text cell leaves here: a date ends in a digit, and the
    // longest one is `September 23, 2026`.
    if s.len() > 18 || !s.ends_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let sep = *s
        .as_bytes()
        .iter()
        .find(|c| matches!(c, b'/' | b'-' | b' '))? as char;
    let mut parts = s.split(sep);
    let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let year = |y: &str| -> Option<u32> {
        let digits = y.bytes().all(|b| b.is_ascii_digit());
        match y.len() {
            4 if digits => y.parse().ok(),
            2 if digits && sep == '-' => y.parse::<u32>().ok().map(|y| 2000 + y),
            _ => None,
        }
    };
    let (day, month, y, format) = if sep == '/' && a.len() == 4 {
        (
            small_number(c)?,
            small_number(b)?,
            year(a)?,
            "YYYY/M/D".to_string(),
        )
    } else if let Some(month) = month_number(b) {
        let width = if c.len() == 4 { "YYYY" } else { "YY" };
        (
            small_number(a)?,
            month,
            year(c)?,
            format!("D{sep}MMM{sep}{width}"),
        )
    } else if sep == ' ' {
        let (day, comma) = match b.strip_suffix(',') {
            Some(day) => (day, ","),
            None => (b, ""),
        };
        (
            small_number(day)?,
            month_number(a)?,
            year(c)?,
            format!("MMM D{comma} YYYY"),
        )
    } else {
        return None;
    };
    is_real_date(day, month, y).then_some(format)
}

/// Read `s` (already trimmed) as a date, if it has one of the `DateForm`s.
pub fn date_form(s: &str) -> Option<DateForm> {
    let b = s.as_bytes();
    if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' {
        let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
        let rest = &b[10..];
        let time_follows = rest.is_empty() || (matches!(rest[0], b'T' | b' ') && is_time(&s[11..]));
        if digits(0..4) && digits(5..7) && digits(8..10) && time_follows {
            let year: u32 = s[0..4].parse().ok()?;
            let month: u8 = s[5..7].parse().ok()?;
            let day: u8 = s[8..10].parse().ok()?;
            return is_real_date(day, month, year).then_some(DateForm::Iso);
        }
        return None;
    }
    let time_at = s.find(':').and_then(|_| {
        s.match_indices(' ')
            .map(|(at, _)| at)
            .find(|at| is_time(s[at + 1..].trim_start()))
    });
    let (s, timed) = match time_at {
        Some(at) => (&s[..at], true),
        None => (s, false),
    };
    if let Some(format) = fixed_format(s) {
        return Some(DateForm::Fixed { format, timed });
    }
    let sep = *s
        .as_bytes()
        .iter()
        .find(|c| matches!(c, b'/' | b'-' | b'.'))?;
    let parts: Vec<&str> = s.split(sep as char).collect();
    let [first, second, year] = parts[..] else {
        return None;
    };
    let (first, second) = (small_number(first)?, small_number(second)?);
    let year_digits = year.len() as u8;
    // A two-digit year only after a slash: `1.2.10` is a version number and
    // `12-05-99` a part code far more often than either is a date.
    let year_ok = year.bytes().all(|c| c.is_ascii_digit())
        && (year_digits == 4 || (year_digits == 2 && sep == b'/'));
    if !year_ok {
        return None;
    }
    // A two-digit year is taken as 20xx, which only matters for 29 February
    // in `00`, and 2000 was a leap year.
    let year: u32 = year.parse().ok()?;
    let year = if year_digits == 2 { 2000 + year } else { year };
    // The cell is a date if either reading of it is: day/month or month/day.
    // When both parts are 12 or less every reading is real, so this only
    // bites a cell that can be read one way, like 31/02 or 02/31.
    let parts_ok = is_real_date(first, second, year) || is_real_date(second, first, year);
    parts_ok.then_some(DateForm::Numeric {
        first,
        second,
        sep,
        year_digits,
        timed,
    })
}

/// Classify one raw cell value (already known non-blank).
pub fn classify(raw: &str) -> Kind {
    let s = raw.trim();
    if s.is_empty() {
        return Kind::Text;
    }

    // Currency: a leading $ or thousands-separated digits like 1,200.00.
    if looks_like_currency(s) {
        return Kind::Currency;
    }

    // Boolean literals, case-insensitive.
    match s.to_ascii_lowercase().as_str() {
        "y" | "n" | "yes" | "no" | "true" | "false" | "t" | "f" => return Kind::Bool,
        _ => {}
    }

    if date_form(s).is_some() {
        return Kind::Date;
    }

    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
        // All digits. A leading zero on a multi-digit run is an ID, not a number.
        if body.len() > 1 && body.starts_with('0') {
            return Kind::LeadingZero;
        }
        // More digits than f64/i64 can hold exactly (~15–19) — an identifier, not
        // a quantity. Keep as text so stats don't round it and nobody casts it.
        if body.len() > 15 {
            return Kind::LongId;
        }
        return Kind::Int;
    }
    if is_plain_decimal(body) {
        return Kind::Decimal;
    }
    if is_scientific(body) {
        return Kind::Scientific;
    }
    Kind::Text
}

/// `1.23E+15`, `2.5e3`, `1e-7`: a plain decimal mantissa, an `e`, an optionally
/// signed all-digit exponent.
fn is_scientific(body: &str) -> bool {
    let Some((mantissa, exponent)) = body.split_once(['e', 'E']) else {
        return false;
    };
    let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    is_plain_decimal(mantissa)
        && !exponent.is_empty()
        && exponent.bytes().all(|b| b.is_ascii_digit())
}

fn looks_like_currency(s: &str) -> bool {
    let t = s.strip_prefix('$').map(|r| r.trim()).unwrap_or(s);
    let had_symbol = s.starts_with('$');
    let stripped: String = t.chars().filter(|&c| c != ',').collect();
    let has_comma_grouping = t.contains(',') && t.bytes().any(|b| b.is_ascii_digit());
    if !had_symbol && !has_comma_grouping {
        return false;
    }
    let body = stripped.strip_prefix(['+', '-']).unwrap_or(&stripped);
    !body.is_empty() && is_plain_decimal(body)
}

/// Whether every comma in a currency cell groups digits: `1,200.00`,
/// `12,34,567`. Any other comma may be a decimal mark (`99,50`, `1.234,56`,
/// `0,125`), and removing it would change the value.
fn commas_group_digits(s: &str) -> bool {
    let digits = s.trim_start_matches(|c: char| !c.is_ascii_digit());
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let groups: Vec<&str> = whole.split(',').collect();
    let (first, last) = (groups[0], groups[groups.len() - 1]);
    !fraction.contains(',')
        && first.len() <= 3
        && !first.starts_with('0')
        && groups[1..].iter().all(|g| (2..=3).contains(&g.len()))
        && last.len() == 3
}

/// What a number says about the decimal mark of the column it is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommaReading {
    /// Only a decimal comma explains it: `1.234,50`, `99,50 €`.
    Clear,
    /// A decimal comma where commas do not separate the cells: `99,50`. In a
    /// comma-separated file it could be a pair of values.
    Likely,
    /// `1.234`: thousands if the file writes decimal commas.
    DotGrouped,
    /// Reads the same either way, or could be read both ways: `12`, `1,234`.
    Neutral,
    /// Written with a decimal point: `12.5`, `1,234.50`.
    Point,
}

/// Read `s` (already trimmed) as a number that may have a decimal comma, dots
/// or spaces between thousands, and a currency sign or code at either end.
fn comma_reading(s: &str) -> Option<CommaReading> {
    if s.len() > 40 {
        return None;
    }
    const MARKS: [&str; 6] = ["€", "£", "$", "kr", "zł", "Kč"];
    let is_mark =
        |m: &str| MARKS.contains(&m) || (m.len() == 3 && m.bytes().all(|b| b.is_ascii_uppercase()));
    let unsigned = |t: &'_ str| t.trim_start_matches(['+', '-']).len();
    let bare = &s[s.len() - unsigned(s)..];
    let start = bare.find(|c: char| c.is_ascii_digit())?;
    let end = bare.rfind(|c: char| c.is_ascii_digit())? + 1;
    let before = bare[..start].trim_end_matches(['+', '-']).trim();
    let after = bare[end..].trim();
    if !(before.is_empty() || is_mark(before)) || !(after.is_empty() || is_mark(after)) {
        return None;
    }
    let marked = [before, after].iter().any(|m| !m.is_empty() && *m != "$");
    let number = &bare[start..end];

    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let (whole, fraction) = match number.split_once(',') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (number, None),
    };
    let separator = whole.chars().find(|c| !c.is_ascii_digit());
    let grouped = separator
        .filter(|c| matches!(c, '.' | ' ' | '\u{a0}' | '\u{202f}'))
        .is_some_and(|sep| {
            let mut groups = whole.split(sep);
            let first = groups.next().unwrap_or_default();
            digits(first)
                && first.len() <= 3
                && !first.starts_with('0')
                && groups.all(|g| g.len() == 3 && digits(g))
        });
    if (grouped || digits(whole)) && fraction.is_none_or(digits) {
        return Some(match fraction {
            Some(_) if grouped => CommaReading::Clear,
            Some(f) if f.len() == 3 && whole.len() <= 3 && !whole.starts_with('0') => {
                CommaReading::Neutral
            }
            Some(_) if marked => CommaReading::Clear,
            Some(_) => CommaReading::Likely,
            None if separator == Some('.') => CommaReading::DotGrouped,
            None => CommaReading::Neutral,
        });
    }
    let without_commas: String = number.chars().filter(|&c| c != ',').collect();
    is_plain_decimal(&without_commas).then_some(CommaReading::Point)
}

/// How many cells of a column gave each `CommaReading`.
#[derive(Default)]
struct CommaTally {
    clear: usize,
    likely: usize,
    dot_grouped: usize,
    neutral: usize,
    point: usize,
}

impl CommaTally {
    fn add(&mut self, reading: CommaReading) {
        *match reading {
            CommaReading::Clear => &mut self.clear,
            CommaReading::Likely => &mut self.likely,
            CommaReading::DotGrouped => &mut self.dot_grouped,
            CommaReading::Neutral => &mut self.neutral,
            CommaReading::Point => &mut self.point,
        } += 1;
    }

    fn numbers(&self) -> usize {
        self.clear + self.likely + self.dot_grouped + self.neutral
    }
}

fn is_plain_decimal(body: &str) -> bool {
    let mut dots = 0;
    let mut digits = 0;
    for b in body.bytes() {
        match b {
            b'0'..=b'9' => digits += 1,
            b'.' => dots += 1,
            _ => return false,
        }
    }
    dots <= 1 && digits > 0
}

/// Whether a decimal string carries float-precision noise (e.g. 449.29999999999995).
pub fn is_float_noise(s: &str) -> bool {
    if let Some((_, frac)) = s.trim().split_once('.') {
        frac.len() >= 12 && frac.bytes().all(|b| b.is_ascii_digit())
    } else {
        false
    }
}

/// Whether a cell stacks several values on separate lines rather than holding
/// wrapped prose or an address: every line is short and has the same shape, and
/// the shape has a digit in it, or is a word or two repeated three times.
fn is_value_list(cell: &str) -> bool {
    let lines: Vec<&str> = cell
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let Some((first, rest)) = lines.split_first() else {
        return false;
    };
    let shape = line_shape(first);
    !rest.is_empty()
        && lines.iter().all(|l| l.chars().count() <= 40)
        && rest.iter().all(|l| line_shape(l) == shape)
        && (shape.contains('9')
            || (lines.len() >= 3 && lines.iter().all(|l| l.split_whitespace().count() <= 2)))
}

/// A line with each run of letters as `a` and each number as `9`, grouping and
/// decimals included: `MA-4400` is `a-9`, `$1,200.50` is `$9`.
fn line_shape(line: &str) -> String {
    let mut shape = String::new();
    for c in line.chars() {
        let class = match c {
            c if c.is_ascii_digit() => '9',
            ',' | '.' if shape.ends_with('9') => '9',
            c if c.is_alphabetic() => 'a',
            c => c,
        };
        if !(matches!(class, 'a' | '9') && shape.ends_with(class)) {
            shape.push(class);
        }
    }
    shape
}

/// An HTML entity (`&amp;`, `&#x2013;`) or a backslash before a quote or a
/// dollar amount, left behind by a web or script export. In a Windows path the
/// backslash is a separator, and a `\$` with no digit after it is a regular
/// expression's.
fn has_leftover_escapes(cell: &str) -> bool {
    let is_path = cell.starts_with(r"\\") || cell.contains(r":\");
    let escaped = [r"\'", "\\\""].iter().any(|e| cell.contains(e))
        || cell
            .split(r"\$")
            .skip(1)
            .any(|after| after.starts_with(|c: char| c.is_ascii_digit()));
    (escaped && !is_path)
        || cell
            .split('&')
            .skip(1)
            .filter_map(|after| after.split_once(';'))
            .any(|(name, _)| is_entity(name))
}

fn is_entity(name: &str) -> bool {
    match name.strip_prefix('#') {
        Some(code) => {
            let (digits, radix) = match code.strip_prefix(['x', 'X']) {
                Some(hex) => (hex, 16),
                None => (code, 10),
            };
            !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix))
        }
        None => {
            const ACCENTS: [&str; 7] = ["acute", "grave", "circ", "uml", "tilde", "cedil", "ring"];
            const NAMES: [&str; 21] = [
                "amp", "lt", "gt", "quot", "apos", "nbsp", "ndash", "mdash", "lsquo", "rsquo",
                "ldquo", "rdquo", "hellip", "bull", "middot", "copy", "reg", "trade", "deg",
                "euro", "pound",
            ];
            NAMES.contains(&name)
                || ACCENTS
                    .iter()
                    .filter_map(|a| name.strip_suffix(a))
                    .any(|letter| letter.len() == 1 && letter.is_ascii())
        }
    }
}

/// Running accumulator for one column.
pub struct Column {
    pub header: String,
    pub total: usize,
    pub nonblank: usize,
    pub kinds: HashMap<Kind, usize>,
    distinct: HashMap<String, ()>,
    pub distinct_capped: bool,
    pub freq: HashMap<String, usize>,
    freq_capped: bool,
    pub num_min: Option<f64>,
    pub num_max: Option<f64>,
    pub len_min: Option<usize>,
    pub len_max: Option<usize>,
    pub examples: Vec<String>,
    pub bool_reprs: Vec<String>,
    pub float_noise: bool,
    /// What made the currency cells currency: a `$` sign, thousands commas, or
    /// both. The finding names what it saw rather than assuming both.
    pub currency_symbol: bool,
    pub currency_grouping: bool,
    /// The first currency cell whose comma may be a decimal mark.
    pub decimal_comma: Option<String>,
    commas: CommaTally,
    /// The column's numbers have a decimal comma or dots between thousands.
    /// Settled once the file has been read, because one column can prove it
    /// for another.
    pub reads_decimal_comma: bool,
    /// The first cell with dots between thousands and no decimal comma.
    pub dot_grouped: Option<String>,
    /// Cells carrying leading or trailing whitespace, and the first one seen.
    pub padded: usize,
    pub pad_example: Option<String>,
    pub dates: DateTally,
    /// Cells packing a list of values onto separate lines.
    pub multi_value: Tally,
    /// Cells still holding HTML entities or backslash escapes.
    pub escaped: Tally,
}

/// How many cells showed something, and the first that did.
#[derive(Default)]
pub struct Tally {
    pub count: usize,
    pub example: String,
}

impl Tally {
    fn add(&mut self, cell: &str) {
        if self.count == 0 {
            self.example = cell.to_string();
        }
        self.count += 1;
    }
}

/// What the date cells of a column agree on, and the first cell that settles
/// each question.
#[derive(Default)]
pub struct DateTally {
    pub iso: usize,
    pub numeric: usize,
    /// A cell whose first part is over 12, so the day comes first.
    pub day_first: Option<String>,
    /// A cell whose second part is over 12, so the month comes first.
    pub month_first: Option<String>,
    pub separators: Vec<u8>,
    pub year_digits: Vec<u8>,
    /// Cells in each other layout that reads one way, by format, with the
    /// first such cell.
    pub fixed: Vec<(String, String)>,
    /// Some non-ISO cell has a time after the date.
    pub timed: bool,
    pub example: Option<String>,
}

impl Column {
    fn new(header: String) -> Self {
        Column {
            header,
            total: 0,
            nonblank: 0,
            kinds: HashMap::new(),
            distinct: HashMap::new(),
            distinct_capped: false,
            freq: HashMap::new(),
            freq_capped: false,
            num_min: None,
            num_max: None,
            len_min: None,
            len_max: None,
            examples: Vec::new(),
            bool_reprs: Vec::new(),
            float_noise: false,
            currency_symbol: false,
            currency_grouping: false,
            decimal_comma: None,
            commas: CommaTally::default(),
            reads_decimal_comma: false,
            dot_grouped: None,
            padded: 0,
            pad_example: None,
            dates: DateTally::default(),
            multi_value: Tally::default(),
            escaped: Tally::default(),
        }
    }

    /// Cells that are numbers when a comma is the decimal mark.
    pub fn decimal_comma_numbers(&self) -> usize {
        self.commas.numbers()
    }

    /// Whether a decimal comma would read most of the column's cells and none
    /// of them has a decimal point.
    fn fits_decimal_comma(&self) -> bool {
        self.commas.point == 0 && self.commas.numbers() * 2 >= self.nonblank
    }

    /// Distinct count, saturating at the cap. Pair with `distinct_capped`.
    pub fn distinct_count(&self) -> usize {
        self.distinct.len()
    }

    fn observe(&mut self, raw: &str) {
        self.total += 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        self.nonblank += 1;
        if trimmed.len() != raw.len() {
            self.padded += 1;
            self.pad_example.get_or_insert_with(|| raw.to_string());
        }

        // Few cells hold any of these bytes, so most skip both checks.
        if trimmed
            .bytes()
            .any(|b| matches!(b, b'\n' | b'\r' | b'&' | b'\\'))
        {
            if is_value_list(trimmed) {
                self.multi_value.add(trimmed);
            }
            if has_leftover_escapes(trimmed) {
                self.escaped.add(trimmed);
            }
        }

        let kind = classify(raw);
        // One decimal point rules the comma out for the column.
        if self.commas.point == 0 {
            let reading = match kind {
                Kind::Int => Some(CommaReading::Neutral),
                _ => comma_reading(trimmed),
            };
            if let Some(reading) = reading {
                self.commas.add(reading);
                if reading == CommaReading::DotGrouped {
                    self.dot_grouped.get_or_insert_with(|| trimmed.to_string());
                }
            }
        }
        *self.kinds.entry(kind).or_insert(0) += 1;

        if !self.distinct_capped {
            if self.distinct.len() < CARDINALITY_CAP {
                self.distinct.entry(raw.to_string()).or_insert(());
            } else if !self.distinct.contains_key(raw) {
                self.distinct_capped = true;
            }
        }
        if !self.freq_capped {
            if self.freq.len() < CARDINALITY_CAP {
                *self.freq.entry(raw.to_string()).or_insert(0) += 1;
            } else if let Some(c) = self.freq.get_mut(raw) {
                *c += 1;
            } else {
                self.freq_capped = true;
            }
        }

        match kind {
            Kind::Int | Kind::Decimal => {
                if let Ok(v) = trimmed.parse::<f64>() {
                    self.num_min = Some(self.num_min.map_or(v, |m| m.min(v)));
                    self.num_max = Some(self.num_max.map_or(v, |m| m.max(v)));
                }
                if kind == Kind::Decimal && is_float_noise(trimmed) {
                    self.float_noise = true;
                }
            }
            Kind::Bool => {
                let r = trimmed.to_string();
                if !self.bool_reprs.contains(&r) {
                    self.bool_reprs.push(r);
                }
            }
            Kind::Date => {
                let d = &mut self.dates;
                match date_form(trimmed) {
                    Some(DateForm::Numeric {
                        first,
                        second,
                        sep,
                        year_digits,
                        timed,
                    }) => {
                        d.numeric += 1;
                        d.timed |= timed;
                        if first > 12 {
                            d.day_first.get_or_insert_with(|| trimmed.to_string());
                        }
                        if second > 12 {
                            d.month_first.get_or_insert_with(|| trimmed.to_string());
                        }
                        if !d.separators.contains(&sep) {
                            d.separators.push(sep);
                        }
                        if !d.year_digits.contains(&year_digits) {
                            d.year_digits.push(year_digits);
                        }
                        d.example.get_or_insert_with(|| trimmed.to_string());
                    }
                    Some(DateForm::Fixed { format, timed }) => {
                        d.timed |= timed;
                        if !d.fixed.iter().any(|(f, _)| *f == format) {
                            d.fixed.push((format, trimmed.to_string()));
                        }
                    }
                    _ => d.iso += 1,
                }
            }
            Kind::Currency => {
                self.currency_symbol |= trimmed.starts_with('$');
                if trimmed.contains(',') {
                    self.currency_grouping = true;
                    if !commas_group_digits(trimmed) {
                        self.decimal_comma
                            .get_or_insert_with(|| trimmed.to_string());
                    }
                }
                let body: String = trimmed
                    .trim_start_matches('$')
                    .chars()
                    .filter(|&c| c != ',')
                    .collect();
                if is_float_noise(body.trim()) {
                    self.float_noise = true;
                }
            }
            _ => {}
        }

        let len = trimmed.chars().count();
        self.len_min = Some(self.len_min.map_or(len, |m| m.min(len)));
        self.len_max = Some(self.len_max.map_or(len, |m| m.max(len)));

        if self.examples.len() < 3 && !self.examples.iter().any(|e| e == raw) {
            self.examples.push(raw.to_string());
        }
    }
}

/// How the records end, counted over every record rather than sampled from
/// the front. Only record terminators count: a newline inside a quoted cell is
/// data, and an Excel export routinely ends its rows CRLF while the cells it
/// wraps hold bare LF.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineEndings {
    Lf,
    Crlf,
    Mixed { crlf: usize, lf: usize },
}

impl LineEndings {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEndings::Lf => "LF",
            LineEndings::Crlf => "CRLF",
            LineEndings::Mixed { .. } => "mixed",
        }
    }
}

/// Tally of record terminators, fed the byte offset where each record starts;
/// the bytes just before that offset are how the previous record ended.
struct Terminators {
    crlf: usize,
    lf: usize,
}

impl Terminators {
    fn before(&mut self, bytes: &[u8], start: usize) {
        if start >= 2 && &bytes[start - 2..start] == b"\r\n" {
            self.crlf += 1;
        } else if start >= 1 && bytes[start - 1] == b'\n' {
            self.lf += 1;
        }
    }
    fn resolve(self) -> LineEndings {
        match (self.crlf, self.lf) {
            (0, _) => LineEndings::Lf,
            (_, 0) => LineEndings::Crlf,
            (crlf, lf) => LineEndings::Mixed { crlf, lf },
        }
    }
}

/// 1-based row numbers as xled counts them: a blank line is a row, though the
/// CSV reader skips it without a record.
struct RowCounter {
    row: usize,
}

impl RowCounter {
    /// The number of the record the reader began looking for at byte `start`,
    /// which is ahead of any blank lines it skipped.
    fn next(&mut self, text: &[u8], start: usize) -> usize {
        let mut rest = &text[start..];
        if text[..start].ends_with(b"\r") {
            rest = rest.strip_prefix(b"\n").unwrap_or(rest);
        }
        while let Some(after) = rest
            .strip_prefix(b"\r\n")
            .or_else(|| rest.strip_prefix(b"\n"))
            .or_else(|| rest.strip_prefix(b"\r"))
        {
            self.row += 1;
            rest = after;
        }
        self.row += 1;
        self.row
    }
}

/// Watches for a repeated header or a new header over a row of data.
struct StackWatch {
    /// The filled cells of the first header.
    header: Vec<String>,
    width: usize,
    last_row: usize,
    seen_data: bool,
    after_gap: bool,
    /// Row number, possible header, and whether a gap preceded it.
    candidate: Option<(usize, csv::StringRecord, bool)>,
    found: Vec<StackedHeader>,
}

/// The header row of a further table below the first.
pub struct StackedHeader {
    pub row: usize,
    /// It is the first header again, as pasted-together exports leave it.
    pub repeat: bool,
}

impl StackWatch {
    fn new(header: &[String], header_row: usize) -> Self {
        StackWatch {
            header: names(header.iter().map(String::as_str)),
            width: header.len(),
            last_row: header_row,
            seen_data: false,
            after_gap: false,
            candidate: None,
            found: Vec::new(),
        }
    }

    fn observe(&mut self, row: usize, rec: &csv::StringRecord) {
        let blank = rec.iter().all(|c| c.trim().is_empty());
        if blank || row > self.last_row + 1 {
            self.after_gap = true;
            self.candidate = None;
        }
        self.last_row = row;
        if blank {
            return;
        }
        let repeat = self.seen_data && self.header.len() >= 2 && self.repeats_header(rec);
        if let Some((at, header, after_gap)) = self.candidate.take() {
            if !repeat && self.heads(&header, rec, after_gap) {
                self.found.push(StackedHeader {
                    row: at,
                    repeat: false,
                });
            }
        }
        if repeat {
            self.found.push(StackedHeader { row, repeat: true });
        } else if self.seen_data
            && could_be_header(rec)
            && (self.after_gap || self.shares_a_name(rec))
        {
            self.candidate = Some((row, rec.clone(), self.after_gap));
        }
        // A lone cell after the gap may be the next table's title.
        self.after_gap = self.after_gap && filled(rec) == 1;
        self.seen_data = true;
    }

    fn repeats_header(&self, rec: &csv::StringRecord) -> bool {
        let mut cells = rec.iter().map(str::trim).filter(|c| !c.is_empty());
        self.header
            .iter()
            .all(|h| cells.next().is_some_and(|c| c.to_lowercase() == *h))
            && cells.next().is_none()
    }

    /// Without a gap, a row of statuses (`Bob,pending,waived`) has the same
    /// shape as a header, so only a column name in common tells them apart.
    fn shares_a_name(&self, rec: &csv::StringRecord) -> bool {
        names(rec.iter()).iter().any(|n| self.header.contains(n))
    }

    /// Without a gap, require two labels over typed values. A single change
    /// could be a stray value, even in a partially filled row.
    fn heads(
        &self,
        header: &csv::StringRecord,
        below: &csv::StringRecord,
        after_gap: bool,
    ) -> bool {
        let over_values = header
            .iter()
            .zip(below.iter())
            .filter(|(h, b)| {
                let (h, b) = (h.trim(), b.trim());
                let under = classify(b);
                if h.is_empty() || under == Kind::Text {
                    return false;
                }
                // A year label and the count below it can both be integers.
                if is_year(h) {
                    return !is_year(b);
                }
                let over = classify(h);
                under != over && (after_gap || over == Kind::Text)
            })
            .count();
        let first_width = if self.header.is_empty() {
            self.width
        } else {
            self.header.len()
        };
        over_values >= 2 || (after_gap && over_values == 1 && filled(header) != first_width)
    }
}

fn names<'a>(cells: impl Iterator<Item = &'a str>) -> Vec<String> {
    cells
        .map(|c| c.trim().to_lowercase())
        .filter(|c| !c.is_empty())
        .collect()
}

/// Two or more adjacent, distinct labels, at least one of them text and none a
/// placeholder.
fn could_be_header(rec: &csv::StringRecord) -> bool {
    const PLACEHOLDERS: [&str; 8] = ["tbd", "tbn", "tba", "n/a", "none", "null", "unknown", "-"];
    let mut cells = rec.iter().map(str::trim).skip_while(|c| c.is_empty());
    let mut has_text = false;
    for cell in cells.by_ref().take_while(|c| !c.is_empty()) {
        match classify(cell) {
            Kind::Text => has_text = true,
            Kind::Bool => {}
            Kind::Int if is_year(cell) => {}
            _ => return false,
        }
    }
    let names = names(rec.iter());
    has_text
        && names.len() >= 2
        && cells.all(str::is_empty)
        && !names.iter().any(|n| PLACEHOLDERS.contains(&n.as_str()))
        && names.iter().collect::<HashSet<_>>().len() == names.len()
}

fn is_year(cell: &str) -> bool {
    cell.len() == 4 && matches!(cell.parse::<u16>(), Ok(1900..=2099))
}

/// The whole-file reading produced by one streaming pass.
pub struct Scan {
    pub columns: Vec<Column>,
    pub data_rows: usize,
    pub ragged: Vec<(usize, usize)>, // (1-based file row, field count) where count != header width
    pub total_rows: Vec<(usize, String)>, // (1-based file row, a filled value) for summary/total lines
    /// Rows holding the header of a further table stacked below the first.
    pub stacked_headers: Vec<StackedHeader>,
    pub header_row: usize, // 1-based file row of the header; 0 = no header
    pub preamble: usize,   // junk rows above a buried header (0 for a clean row-1 header)
    pub delimiter: u8,
    pub line_endings: LineEndings,
    pub bom: bool,
    pub utf8: bool,
    pub bytes: u64,
}

/// Where the header sits: None = auto-detect, Some(0) = the file has no header
/// row, Some(n) = force the header to 1-based file row n.
pub type HeaderChoice = Option<usize>;

/// Sniff the delimiter by actually parsing the sample with each candidate
/// (quote-aware, via the csv reader) and keeping the one that yields the most
/// consistent field count > 1. Character-counting would be fooled by commas
/// inside quoted fields — the common `"1,200.00"` case — and pick a stray
/// delimiter that happens to recur evenly.
fn sniff_delimiter(sample: &[u8]) -> u8 {
    const CANDIDATES: [u8; 4] = *b",\t;|";
    let mut best = (b',', 0usize, 0usize); // (delim, modal_fields, rows_agreeing)
    for &d in &CANDIDATES {
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(d)
            .flexible(true)
            .has_headers(false)
            .from_reader(sample);
        let mut counts: HashMap<usize, usize> = HashMap::new();
        for rec in rdr.byte_records().take(50).flatten() {
            if rec.len() > 1 {
                *counts.entry(rec.len()).or_insert(0) += 1;
            }
        }
        // Deterministic tie-break: on equal agreement, prefer the larger modal
        // field count, and the (fields, n) key makes iteration order irrelevant.
        if let Some((&modal, &agree)) = counts.iter().max_by_key(|(&fields, &n)| (n, fields)) {
            if agree > best.2 || (agree == best.2 && modal > best.1) {
                best = (d, modal, agree);
            }
        }
    }
    best.0
}

/// Count of non-blank fields in a record.
fn filled(rec: &csv::StringRecord) -> usize {
    rec.iter().filter(|c| !c.trim().is_empty()).count()
}

/// The modal record shape across a sample: the (fill-count, field-count) pair
/// that recurs most, weighted toward rows that look like a real table body.
fn modal_shape(sample: &[csv::StringRecord]) -> (usize, usize) {
    let mut fill_freq: HashMap<usize, usize> = HashMap::new();
    let mut width_freq: HashMap<usize, usize> = HashMap::new();
    for rec in sample {
        let f = filled(rec);
        if f >= 2 {
            *fill_freq.entry(f).or_insert(0) += 1;
        }
        if rec.len() >= 2 {
            *width_freq.entry(rec.len()).or_insert(0) += 1;
        }
    }
    // (n, w) key: deterministic across runs, and ties break toward the wider shape.
    let modal_fill = fill_freq
        .iter()
        .max_by_key(|(&w, &n)| (n, w))
        .map(|(&w, _)| w);
    let modal_width = width_freq
        .iter()
        .max_by_key(|(&w, &n)| (n, w))
        .map(|(&w, _)| w);
    (modal_fill.unwrap_or(0), modal_width.unwrap_or(0))
}

/// Locate the header row: the first row whose fill count reaches the table's
/// modal width, per the corpus heuristic. Preamble rows are narrower and sit
/// above it. Returns the 0-based index within the sample (0 = clean row-1
/// header). Advisory — the `--header` override always wins.
fn detect_header(sample: &[csv::StringRecord]) -> usize {
    let (modal_fill, _) = modal_shape(sample);
    if modal_fill < 2 {
        return 0;
    }
    // The header is the first row reaching (within one of) the modal width; the
    // -1 tolerance keeps a header with one unnamed trailing column from being
    // demoted to preamble.
    let threshold = if modal_fill <= 4 {
        modal_fill
    } else {
        modal_fill - 1
    };
    let candidate = sample
        .iter()
        .position(|r| filled(r) >= threshold)
        .unwrap_or(0);
    if candidate == 0 {
        return 0;
    }
    // Only call it *buried* if every row above the candidate is clearly sparse
    // preamble (title/blank), not a near-full row. This rejects the false
    // positive where a real row-1 header has a couple of blank trailing cells
    // and full data rows below: that header is not sparse, so we keep row 1.
    // Preamble is a short title/label line (a few cells), in ABSOLUTE terms —
    // not "less than half the modal". A relative cap scales up with wide data
    // and wrongly demotes a real header when the data rows are ragged-wider than
    // it (a common export shape), so cap preamble fill at a small constant.
    let sparse_cap = if modal_fill <= 4 { 1 } else { 4 };
    let preamble_is_sparse = sample[..candidate].iter().all(|r| filled(r) <= sparse_cap);
    if preamble_is_sparse {
        candidate
    } else {
        0
    }
}

/// The words that name a summary line when a cell holds nothing else.
const TOTAL_LABELS: [&str; 9] = [
    "total",
    "totals",
    "grand total",
    "subtotal",
    "sub-total",
    "summe",
    "gesamt",
    "gesamtsumme",
    "zwischensumme",
];

fn is_total_label(cell: &str) -> bool {
    let label = cell.trim_end_matches(':').trim_end().to_lowercase();
    TOTAL_LABELS.contains(&label.as_str())
}

/// The last number on a summary line that stands among the data, or None for a
/// record. Either the first filled cell is a label such as "Total" and only
/// numbers follow it, or the first cell is blank, all but two are, and one holds
/// a number. An unlabeled row needs its first cell blank because a sparse record
/// has its key filled (Alice,,,42.50).
fn total_row_value(rec: &csv::StringRecord, width: usize) -> Option<String> {
    let filled: Vec<&str> = rec
        .iter()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect();
    let is_number = |c: &&str| matches!(classify(c), Kind::Int | Kind::Decimal | Kind::Currency);
    let labeled = filled
        .split_first()
        .is_some_and(|(label, rest)| is_total_label(label) && rest.iter().all(is_number));
    let first_blank = rec.get(0).is_none_or(|c| c.trim().is_empty());
    let unlabeled = width >= 4 && first_blank && filled.len() <= 2;
    if !labeled && !unlabeled {
        return None;
    }
    filled.iter().rfind(|c| is_number(c)).map(|c| c.to_string())
}

/// Observe one data row: fold its cells into the column accumulators and flag
/// raggedness and total-row signatures. `file_row` is 1-based.
fn process_row(
    rec: &csv::StringRecord,
    width: usize,
    file_row: usize,
    columns: &mut [Column],
    data_rows: &mut usize,
    ragged: &mut Vec<(usize, usize)>,
    total_rows: &mut Vec<(usize, String)>,
) {
    *data_rows += 1;
    if rec.len() != width {
        ragged.push((file_row, rec.len()));
    }

    if total_rows.len() < 64 {
        if let Some(value) = total_row_value(rec, width) {
            total_rows.push((file_row, value));
        }
    }

    for (c, field) in rec.iter().enumerate() {
        if c < columns.len() {
            columns[c].observe(field);
        }
    }
    // Fields beyond the header width still count toward raggedness above.
    for col in columns.iter_mut().skip(rec.len()) {
        col.total += 1; // short row: missing cells count as blank
    }
}

/// Run the streaming pass. Buffers a bounded look-ahead (preamble is always near
/// the top) to locate the header, then streams the remainder as data.
///
/// `delim_override` is the `--delim` value: `None` sniffs. Sniffing is right far
/// more often than not, but when it misses there has to be a way to say so —
/// otherwise the one file xray cannot read is the one you most need it for.
///
/// The input is any reader, so a file and a pipe take the same path. Both are
/// read to the end before parsing — the delimiter sniff and the buried-header
/// look-ahead both need to re-read the front, and a pipe cannot rewind.
pub fn scan<R: Read>(
    mut input: R,
    header_choice: HeaderChoice,
    delim_override: Option<u8>,
) -> std::io::Result<Scan> {
    /// How far to look for a buried header before giving up. Bounds the buffer.
    const LOOKAHEAD: usize = 1000;

    let mut raw = Vec::new();
    input.read_to_end(&mut raw)?;
    let bytes = raw.len() as u64;

    let bom = raw.starts_with(&[0xEF, 0xBB, 0xBF]);
    let body = if bom { &raw[3..] } else { &raw[..] };
    let utf8 = std::str::from_utf8(body).is_ok();

    let sample = &body[..body.len().min(16 * 1024)];
    let delimiter = delim_override.unwrap_or_else(|| sniff_delimiter(sample));

    // Decode lossily so a stray invalid-UTF-8 byte becomes a reported encoding
    // issue (the `utf8` flag above) rather than a fatal parse error. A profiler
    // must survive the damage it exists to report. Zero-copy when already valid.
    let body_text = String::from_utf8_lossy(body);
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .has_headers(false)
        .from_reader(body_text.as_bytes());

    let empty = |header_row, preamble| Scan {
        columns: Vec::new(),
        data_rows: 0,
        ragged: Vec::new(),
        total_rows: Vec::new(),
        stacked_headers: Vec::new(),
        header_row,
        preamble,
        delimiter,
        line_endings: LineEndings::Lf,
        bom,
        utf8,
        bytes,
    };

    // Terminators are read off the record positions the parser reports, so
    // the same offsets serve the buffered window and the streamed remainder.
    let text = body_text.as_bytes();
    let mut endings = Terminators { crlf: 0, lf: 0 };
    let start_of = |rec: &csv::StringRecord| rec.position().map_or(0, |p| p.byte() as usize);

    // Buffer the look-ahead window.
    let mut records = rdr.records();
    let mut buf: Vec<csv::StringRecord> = Vec::new();
    let mut counter = RowCounter { row: 0 };
    let mut rows: Vec<usize> = Vec::new();
    for rec in records.by_ref() {
        let rec = rec?;
        endings.before(text, start_of(&rec));
        rows.push(counter.next(text, start_of(&rec)));
        buf.push(rec);
        if buf.len() >= LOOKAHEAD {
            break;
        }
    }
    if buf.is_empty() {
        return Ok(empty(0, 0));
    }

    // Resolve the header position from the choice.
    let (header_present, header_idx) = match header_choice {
        Some(0) => (false, 0),
        Some(n) => {
            let last = rows[rows.len() - 1];
            let idx = rows.binary_search(&n).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    if n > last {
                        format!(
                            "--header {n} is past the last row (only {last} row{} in view)",
                            if last == 1 { "" } else { "s" }
                        )
                    } else {
                        format!("--header {n} is a blank line")
                    },
                )
            })?;
            (true, idx)
        }
        None => (true, detect_header(&buf)),
    };

    let (header_fields, width): (Vec<String>, usize) = if header_present {
        let h = &buf[header_idx];
        (h.iter().map(|s| s.to_string()).collect(), h.len())
    } else {
        let (_, w) = modal_shape(&buf);
        let w = w.max(buf[0].len());
        (vec![String::new(); w], w)
    };

    let header_row = if header_present { rows[header_idx] } else { 0 };
    let mut stack = StackWatch::new(&header_fields, header_row);
    let mut columns: Vec<Column> = header_fields.into_iter().map(Column::new).collect();
    let preamble = header_row.saturating_sub(1);

    let mut data_rows = 0usize;
    let mut ragged = Vec::new();
    let mut total_rows: Vec<(usize, String)> = Vec::new();

    // Buffered data rows (everything after the header within the window).
    let data_start = if header_present { header_idx + 1 } else { 0 };
    for (pos, rec) in buf.iter().enumerate().skip(data_start) {
        stack.observe(rows[pos], rec);
        process_row(
            rec,
            width,
            rows[pos],
            &mut columns,
            &mut data_rows,
            &mut ragged,
            &mut total_rows,
        );
    }
    // Streamed remainder.
    for rec in records {
        let rec = rec?;
        endings.before(text, start_of(&rec));
        let row = counter.next(text, start_of(&rec));
        stack.observe(row, &rec);
        process_row(
            &rec,
            width,
            row,
            &mut columns,
            &mut data_rows,
            &mut ragged,
            &mut total_rows,
        );
    }

    // The last record's terminator, if it has one, is the tail of the input.
    endings.before(text, text.len());

    settle_decimal_commas(&mut columns, delimiter);

    Ok(Scan {
        columns,
        data_rows,
        ragged,
        total_rows,
        stacked_headers: stack.found,
        header_row,
        preamble,
        delimiter,
        line_endings: endings.resolve(),
        bom,
        utf8,
        bytes,
    })
}

/// A file is written in one locale, so a column that proves the decimal comma
/// settles what `1.234` means in the others.
fn settle_decimal_commas(columns: &mut [Column], delimiter: u8) {
    let proven = columns.iter().any(|c| {
        c.fits_decimal_comma() && (c.commas.clear > 0 || (c.commas.likely > 0 && delimiter != b','))
    });
    if !proven {
        return;
    }
    for c in columns.iter_mut().filter(|c| c.fits_decimal_comma()) {
        if c.commas.clear + c.commas.likely + c.commas.dot_grouped > 0 {
            c.reads_decimal_comma = true;
            // Taken by reading `1.234` as a little over one.
            (c.num_min, c.num_max, c.float_noise) = (None, None, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_forms() {
        assert_eq!(date_form("2026-10-23"), Some(DateForm::Iso));
        assert_eq!(date_form("2026-10-23T09:30:00Z"), Some(DateForm::Iso));
        assert_eq!(date_form("2026-10-23 09:30"), Some(DateForm::Iso));
        assert_eq!(date_form("2026-13-01"), None);
        assert_eq!(date_form("2026-10-23x"), None);
        assert_eq!(
            date_form("23/10/26"),
            Some(DateForm::Numeric {
                first: 23,
                second: 10,
                sep: b'/',
                year_digits: 2,
                timed: false
            })
        );
        assert!(date_form("5.3.2026").is_some());
        assert!(date_form("2026-10-23 9:30").is_some());
        assert!(matches!(
            date_form("10/23/2026 2:30 PM"),
            Some(DateForm::Numeric { timed: true, .. })
        ));
        assert_eq!(date_form("10/23/2026 later"), None);
        assert!(date_form("1-2-2026").is_some());
        // Neither part can be a month.
        assert_eq!(date_form("23/24/2026"), None);
        // A day must exist in its month, and 29 February only in a leap year.
        assert_eq!(date_form("2026-02-31"), None);
        assert_eq!(date_form("2026-04-31"), None);
        assert_eq!(date_form("2026-02-31T09:30"), None);
        assert_eq!(date_form("2025-02-29"), None);
        assert_eq!(date_form("2024-02-29"), Some(DateForm::Iso));
        assert_eq!(date_form("2000-02-29"), Some(DateForm::Iso));
        assert_eq!(date_form("1900-02-29"), None);
        assert_eq!(date_form("2026-00-10"), None);
        assert_eq!(date_form("2026-10-00"), None);
        assert_eq!(date_form("31/02/2026"), None);
        assert_eq!(date_form("30/02/2025"), None);
        assert_eq!(date_form("31/04/2026"), None);
        assert_eq!(date_form("02/31/2026"), None);
        assert_eq!(date_form("29/02/2025"), None);
        assert!(date_form("29/02/2024").is_some());
        assert!(date_form("02/29/2024 2:30 PM").is_some());
        assert!(date_form("29/02/24").is_some());
        assert_eq!(date_form("29/02/25"), None);
        assert!(date_form("31/12/2026").is_some());
        assert!(date_form("0/5/2026").is_none());
        // Version numbers, part codes, fractions, phone numbers, month-year.
        for not_a_date in ["1.2.10", "12-05-99", "1/2/3", "555-1234", "12/2026", "-1.5"] {
            assert_eq!(date_form(not_a_date), None, "{not_a_date}");
        }
    }
}
