// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

//! Human render of the film, reading, and findings registers. Plain text for
//! now; colour (anstyle/anstream) and --refer / --json layer on later.

use crate::findings::{self, delim_name, Finding, Group};
use crate::resolve::{col_letter, resolve_with_top, Class};
use crate::scan::Scan;
use crate::theme::{self, paint};
use unicode_width::UnicodeWidthStr;

/// Left-align `s` in `width` terminal columns. `format!("{:<w$}")` pads by
/// char count, which is wrong by one column per CJK character and by one the
/// other way per combining mark; the reading table is aligned by display
/// width instead.
fn pad(s: &str, width: usize) -> String {
    let fill = width.saturating_sub(s.width());
    format!("{s}{}", " ".repeat(fill))
}

fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// A count with thousands separators: 4812 → 4,812. The render only; the JSON
/// view carries bare numbers.
fn group(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One line for a kind that says the same of many columns: its subject, the
/// columns, and how many findings it stands for. A wide export can leave a
/// hundred columns mostly blank, and a line each buries every other finding.
/// The JSON view keeps them all.
fn fold(fs: &[Finding], kind: &str) -> Option<(String, String, usize)> {
    const FEWEST: usize = 4;
    const SHOWN: usize = 10;
    let what = match kind {
        "sparse_column" => "columns are mostly blank",
        "empty_column" => "columns are entirely empty",
        "spacer_column" => "columns are spacers, with no header and no values",
        _ => return None,
    };
    let columns: Vec<&str> = fs
        .iter()
        .filter(|f| f.kind == kind)
        .filter_map(|f| f.column.as_deref())
        .collect();
    let count = columns.len();
    if count < FEWEST {
        return None;
    }
    let mut shown = columns[..count.min(SHOWN)].join(", ");
    if count > SHOWN {
        shown.push_str(&format!(" (+{} more)", count - SHOWN));
    }
    Some((format!("{count} {what}"), shown, count))
}

/// `name` is the short label for the header line; `path` is the input file as
/// the caller named it, used to write copy-pasteable referral commands, and is
/// `None` for piped stdin.
pub fn render(name: &str, path: Option<&str>, scan: &Scan, refer: bool, top: usize) -> String {
    let mut out = String::new();
    out.push_str(&format!("{} · {name}\n\n", paint(theme::HEADER, "xray")));

    // ---- FILM ----
    out.push_str(&paint(theme::HEADER, "FILM"));
    out.push('\n');
    let header_desc = match scan.header_row {
        0 => "header: none".to_string(),
        1 => "header: row 1".to_string(),
        n => format!(
            "header: row {n} ({} preamble row{})",
            scan.preamble,
            if scan.preamble == 1 { "" } else { "s" }
        ),
    };
    let columns = scan.columns.len();
    out.push_str(&format!(
        "  {columns} column{} × {} row{}       {}       {}\n",
        if columns == 1 { "" } else { "s" },
        group(scan.data_rows),
        if scan.data_rows == 1 { "" } else { "s" },
        header_desc,
        human_size(scan.bytes),
    ));
    out.push_str(&format!(
        "  delimiter {}   encoding {}{}   line endings {}\n",
        delim_name(scan.delimiter),
        if scan.utf8 { "utf-8" } else { "non-utf-8" },
        if scan.bom { " (BOM)" } else { "" },
        scan.line_endings.as_str(),
    ));

    // ---- READING ----
    out.push('\n');
    out.push_str(&paint(theme::HEADER, "READING"));
    out.push('\n');
    let reads: Vec<_> = scan
        .columns
        .iter()
        .map(|col| resolve_with_top(col, top))
        .collect();
    let name_w = scan
        .columns
        .iter()
        .map(|c| c.header.width().max(1))
        .max()
        .unwrap_or(6)
        .max(6);
    let ty_w = reads
        .iter()
        .map(|r| r.label.len())
        .max()
        .unwrap_or(4)
        .max(4);

    out.push_str(&format!(
        "  col  {}  {:<ty_w$}  fill  distinct  detail\n",
        pad("header", name_w),
        "type",
    ));
    for (i, (col, read)) in scan.columns.iter().zip(&reads).enumerate() {
        let header = if col.header.trim().is_empty() {
            "‹blank›".to_string()
        } else {
            col.header.clone()
        };
        let fill = crate::resolve::fill_pct(col.nonblank, col.total);
        let distinct = format!(
            "{}{}",
            group(col.distinct_count()),
            if col.distinct_capped { "+" } else { "" }
        );
        // A candidate key is useful context, not a problem — surface it here in
        // the reading rather than in the findings damage list.
        let key_eligible = matches!(
            read.class,
            Class::LeadingZero | Class::LongId | Class::Int | Class::Text
        );
        let is_key = key_eligible
            && !col.distinct_capped
            && col.distinct_count() == col.nonblank
            && col.nonblank == scan.data_rows
            && scan.data_rows > 1;
        let base_detail = if is_key {
            format!("{} · unique key", read.detail)
        } else {
            read.detail.clone()
        };
        // Colour only the flag (line end) and the letter (padded outside the
        // colour), never inside the width-aligned fields — so alignment holds
        // whether anstream keeps the codes or strips them.
        let detail = match &read.flag {
            Some(f) => format!(
                "{}  {}",
                pad(&base_detail, 24),
                paint(theme::WARN, &format!("! {f}"))
            ),
            None => base_detail,
        };
        let letter = col_letter(i);
        let letter_cell = format!(
            "{}{}",
            paint(theme::ACCENT, &letter),
            " ".repeat(3usize.saturating_sub(letter.chars().count())),
        );
        out.push_str(&format!(
            "  {}  {}  {:<ty_w$}  {:>3}%  {:>8}  {}\n",
            letter_cell,
            pad(&header, name_w),
            read.label,
            fill,
            distinct,
            detail.trim_end(),
        ));
    }

    // ---- FINDINGS ----
    let fs = findings::findings(scan);
    out.push('\n');
    out.push_str(&format!(
        "{}  ({})   {}\n",
        paint(theme::HEADER, "FINDINGS"),
        fs.len(),
        paint(theme::FAINT, &findings::verdict(&fs)),
    ));
    let mut group: Option<Group> = None;
    let mut folded: Vec<&str> = Vec::new();
    let mut number = 1;
    for f in &fs {
        if folded.contains(&f.kind) {
            continue;
        }
        if group != Some(f.group) {
            out.push_str(&format!("  {}\n", paint(theme::FAINT, f.group.label())));
            group = Some(f.group);
        }
        let sev = match f.group {
            Group::Correctness => theme::CRIT,
            Group::TypeSafety => theme::WARN,
            Group::Structure => theme::NOTE,
        };
        let (subject, detail, count) = match fold(&fs, f.kind) {
            Some((subject, columns, count)) => {
                folded.push(f.kind);
                (subject, columns, count)
            }
            None => (f.subject.clone(), f.detail.clone(), 1),
        };
        out.push_str(&format!(
            "  {number:>2}  {} — {detail}\n",
            paint(sev, &format!("{} {subject}", f.group.glyph())),
        ));
        number += count;
    }

    // ---- REFERRAL (opt-in) ----
    if refer {
        let refs = findings::referral(scan, path);
        if !refs.is_empty() {
            out.push('\n');
            out.push_str(&paint(theme::HEADER, "REFERRAL"));
            out.push('\n');
            for r in refs {
                // The space before the arrow is load-bearing: a trigger that
                // names a long header runs past the padding, and without it the
                // text collides with the arrow it is supposed to point at.
                out.push_str(&format!(
                    "  {:<31} → {:<6} {}\n",
                    r.trigger, r.tool, r.action
                ));
                // The command sits on its own line under the referral it
                // belongs to, indented past the trigger column, so it can be
                // copied without picking up the prose around it.
                // A multi-line script keeps the indent on every line; xled
                // ignores leading space, so the block still pastes and runs.
                if let Some(cmd) = &r.command {
                    for line in cmd.lines() {
                        out.push_str(&format!(
                            "  {}\n",
                            paint(theme::FAINT, &format!("  {line}"))
                        ));
                    }
                }
            }
        }
    }

    out
}
