// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

//! One shared read of a column's type, used by both the reading render and the
//! findings register so they never disagree. Stringly-typed: a value is text
//! until it unambiguously isn't, and leading zeros keep it text.

use crate::scan::{Column, Kind};

/// Spreadsheet column letter for a zero-based index: 0→A, 25→Z, 26→AA.
pub fn col_letter(mut idx: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (idx % 26) as u8);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

/// The resolved classification of a column.
#[derive(PartialEq, Eq)]
pub enum Class {
    Empty,
    LeadingZero,
    LongId,
    Scientific,
    Currency,
    DecimalComma,
    Bool,
    Date,
    Int,
    Decimal,
    Categorical,
    Text,
}

/// Which way a date column's cells read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DateLayout {
    Iso,
    /// Every cell in one other layout that reads one way: `23 Oct 2026`.
    Fixed,
    DayFirst,
    MonthFirst,
    /// Every non-ISO cell reads both ways: no part is over 12.
    Ambiguous,
    /// ISO beside another layout, or cells that prove both orders.
    Mixed,
}

impl DateLayout {
    /// The layout as xled's format tokens spell it, for the reading and the
    /// findings: `D/M/Y`, `M/D/Y`, `D MMM YYYY`.
    pub fn label(self, col: &Column) -> &str {
        match self {
            DateLayout::Iso => "ISO",
            DateLayout::Fixed => &col.dates.fixed[0].0,
            DateLayout::DayFirst => "D/M/Y",
            DateLayout::MonthFirst => "M/D/Y",
            DateLayout::Ambiguous => "D/M or M/D",
            DateLayout::Mixed => "mixed layouts",
        }
    }
}

pub fn date_layout(col: &Column) -> DateLayout {
    let d = &col.dates;
    match (d.iso > 0, d.numeric > 0, d.fixed.len()) {
        (_, false, 0) => return DateLayout::Iso,
        (false, false, 1) => return DateLayout::Fixed,
        (_, _, 1..) => return DateLayout::Mixed,
        _ => {}
    }
    match (d.iso > 0, d.day_first.is_some(), d.month_first.is_some()) {
        (true, _, _) | (_, true, true) => DateLayout::Mixed,
        (_, true, false) => DateLayout::DayFirst,
        (_, false, true) => DateLayout::MonthFirst,
        _ => DateLayout::Ambiguous,
    }
}

impl Class {
    /// Stable machine name for the --json view.
    pub fn as_str(&self) -> &'static str {
        match self {
            Class::Empty => "empty",
            Class::LeadingZero => "leading_zero",
            Class::LongId => "long_id",
            Class::Scientific => "scientific",
            Class::Currency => "currency",
            Class::DecimalComma => "decimal_comma",
            Class::Bool => "bool",
            Class::Date => "date",
            Class::Int => "int",
            Class::Decimal => "decimal",
            Class::Categorical => "categorical",
            Class::Text => "text",
        }
    }
}

/// A column's resolved read: its type class and label, a one-line detail, and
/// the diagnostic facts the findings register needs.
pub struct Resolved {
    pub class: Class,
    pub label: String,
    pub detail: String,
    pub flag: Option<String>,
    /// Cells that do not belong to the column's dominant kind — the stray `NA`
    /// in a boolean column, the `$5` or `n/a` in a numeric one. Never hidden:
    /// a minority the profile swallowed is the damage it exists to report.
    pub mixed: usize,
    pub bool_mixed: bool,
    pub float_noise: bool,
}

fn count(col: &Column, k: Kind) -> usize {
    col.kinds.get(&k).copied().unwrap_or(0)
}

/// Fill percentage (non-blank / total), rounded; 0 when the column has no rows.
pub fn fill_pct(nonblank: usize, total: usize) -> usize {
    (nonblank * 100 + total / 2).checked_div(total).unwrap_or(0)
}

/// Which boolean spelling-family a value belongs to. A column that stays inside
/// one family (all Y/N, or all true/false) is consistent; two families is the
/// "mixed forms" hazard.
fn bool_family(v: &str) -> u8 {
    match v.trim().to_ascii_lowercase().as_str() {
        "y" | "n" => 0,
        "yes" | "no" => 1,
        "true" | "false" => 2,
        "t" | "f" => 3,
        _ => 4,
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

fn trim_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// One example value as the human render shows it. A newline inside the value
/// becomes ⏎, so the reading stays one line per column; a value holding a comma
/// is quoted, so `Acme, Inc.` cannot be read as two examples. A comma followed
/// by a digit is thousands grouping, not a separator, so `$1,200.00` stays
/// bare. The JSON view carries the raw value and needs neither.
pub fn show(value: &str) -> String {
    let flat = value.replace("\r\n", "⏎").replace(['\r', '\n'], "⏎");
    let separator_like = flat
        .as_bytes()
        .windows(2)
        .any(|w| w[0] == b',' && !w[1].is_ascii_digit())
        || flat.ends_with(',');
    if separator_like {
        format!("\"{flat}\"")
    } else {
        flat
    }
}

/// The column's example values, comma-separated for the reading.
fn examples(col: &Column) -> String {
    col.examples
        .iter()
        .map(|e| show(e))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn top_frequencies(col: &Column, n: usize) -> String {
    let mut pairs: Vec<(&String, &usize)> = col.freq.iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    pairs
        .iter()
        .take(n)
        .map(|(v, c)| format!("{} ×{}", show(v), c))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn resolve(col: &Column) -> Resolved {
    resolve_with_top(col, 4)
}

pub fn resolve_with_top(col: &Column, top: usize) -> Resolved {
    let base = Resolved {
        class: Class::Text,
        label: "text".into(),
        detail: String::new(),
        flag: None,
        mixed: 0,
        bool_mixed: false,
        float_noise: col.float_noise,
    };

    // A spacer is an empty column with no name either; a named column that is
    // empty is a column somebody meant to fill.
    if col.nonblank == 0 {
        return Resolved {
            class: Class::Empty,
            label: "empty".into(),
            detail: if col.header.trim().is_empty() {
                "spacer column — entirely empty"
            } else {
                "entirely empty"
            }
            .into(),
            ..base
        };
    }

    let leading = count(col, Kind::LeadingZero);
    let longid = count(col, Kind::LongId);
    let scientific = count(col, Kind::Scientific);
    let ints = count(col, Kind::Int);
    let decimals = count(col, Kind::Decimal);
    let currency = count(col, Kind::Currency);
    let booleans = count(col, Kind::Bool);
    let dates = count(col, Kind::Date);
    let text = count(col, Kind::Text);
    let numeric = ints + decimals;

    let examples = examples(col);
    let num_range = || match (col.num_min, col.num_max) {
        (Some(a), Some(b)) => format!("{} … {}", trim_num(a), trim_num(b)),
        _ => examples.clone(),
    };

    // Leading zeros anywhere dominate the keep-as-text decision.
    if leading > 0 && leading + ints >= text {
        return Resolved {
            class: Class::LeadingZero,
            label: "text · leading-0".into(),
            detail: examples,
            flag: Some("keep as text".into()),
            ..base
        };
    }
    // Overlong all-digit IDs: keep as text, same reflex as leading zeros.
    if longid > 0 && longid + ints + leading >= text {
        return Resolved {
            class: Class::LongId,
            label: "text · long-id".into(),
            detail: examples,
            flag: Some("keep as text".into()),
            ..base
        };
    }
    // E-notation is what Excel makes of a long number on export. It parses as a
    // float, which is the trap: the digits it dropped are not in this file.
    if scientific > 0 && scientific >= numeric && scientific >= text {
        return Resolved {
            class: Class::Scientific,
            label: "text · e-notation".into(),
            detail: examples,
            flag: Some("digits lost".into()),
            ..base
        };
    }
    if col.reads_decimal_comma {
        let mixed = col.nonblank - col.decimal_comma_numbers();
        let (label, flag) = if mixed > 0 {
            (
                "text · decimal comma · MIXED",
                format!("{mixed} non-numeric value{}", plural(mixed)),
            )
        } else {
            ("text · decimal comma", "not numeric".into())
        };
        return Resolved {
            class: Class::DecimalComma,
            label: label.into(),
            detail: examples,
            flag: Some(flag),
            mixed,
            ..base
        };
    }
    // Currency-formatted numbers are text, not numbers.
    if currency > 0 && currency >= numeric && currency >= text {
        let mut flag = String::from("not numeric");
        if col.float_noise {
            flag.push_str(" · float-noise");
        }
        return Resolved {
            class: Class::Currency,
            label: "text · currency".into(),
            detail: examples,
            flag: Some(flag),
            ..base
        };
    }
    // Everything past here is a majority read, so whatever is not the majority
    // kind is contamination — the stray sentinel, the one formatted value.
    if dates > 0 && dates >= numeric && dates >= text {
        let layout = date_layout(col);
        let mixed = col.nonblank - dates;
        let mut label = String::from("date");
        if layout != DateLayout::Iso {
            label.push_str(&format!(" · {}", layout.label(col)));
        }
        if mixed > 0 {
            label.push_str(" · MIXED");
        }
        let flag = if mixed > 0 {
            Some(format!("{mixed} non-date value{}", plural(mixed)))
        } else {
            match layout {
                DateLayout::Iso => None,
                DateLayout::Fixed | DateLayout::DayFirst | DateLayout::MonthFirst => {
                    Some("not ISO".into())
                }
                DateLayout::Ambiguous => Some("layout unknown".into()),
                DateLayout::Mixed => Some("mixed layouts".into()),
            }
        };
        return Resolved {
            class: Class::Date,
            label,
            detail: examples,
            flag,
            mixed,
            ..base
        };
    }
    // Booleans, flagged only when the file mixes representation *families* —
    // Y/N with yes/no, say. Y and N alone are the two values of one family, not
    // mixed forms, so a plain Y/N column must not trip this.
    if booleans > 0 && booleans >= numeric && booleans >= text {
        let families: std::collections::HashSet<u8> =
            col.bool_reprs.iter().map(|v| bool_family(v)).collect();
        let mixed_repr = families.len() > 1;
        let mixed = col.nonblank - booleans;
        let mut label = String::from("bool");
        if mixed_repr {
            label.push_str(" · mixed-repr");
        }
        if mixed > 0 {
            label.push_str(" · MIXED");
        }
        return Resolved {
            class: Class::Bool,
            label,
            detail: col.bool_reprs.join(" · "),
            flag: (mixed > 0).then(|| format!("{mixed} non-boolean value{}", plural(mixed))),
            mixed,
            bool_mixed: mixed_repr,
            ..base
        };
    }
    // Numeric-dominant. Any other non-blank cell is a mixed-type hazard.
    if numeric > 0 && numeric >= text {
        let (class, name) = if decimals > ints {
            (Class::Decimal, "decimal")
        } else {
            (Class::Int, "int")
        };
        let mixed = col.nonblank - numeric;
        if mixed > 0 {
            return Resolved {
                class,
                label: format!("{name} · MIXED"),
                detail: num_range(),
                flag: Some(format!("{mixed} non-numeric value{}", plural(mixed))),
                mixed,
                ..base
            };
        }
        return Resolved {
            class,
            label: name.into(),
            detail: num_range(),
            ..base
        };
    }
    // Text. Low cardinality reads as categorical and gets a top-N breakdown.
    let distinct = col.distinct_count();
    if !col.distinct_capped && distinct <= 20 && distinct * 2 <= col.nonblank {
        return Resolved {
            class: Class::Categorical,
            label: "text · categorical".into(),
            detail: top_frequencies(col, top),
            ..base
        };
    }
    Resolved {
        detail: examples,
        ..base
    }
}
