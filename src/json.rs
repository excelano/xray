//! The --json view: the same three registers as the human render, as structured
//! data. One model, two renderings — a machine reader branches on `class` and
//! finding `kind` instead of parsing prose. Always plain (no colour).
//
// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

use serde_json::{json, Value};

use crate::findings;
use crate::resolve::{col_letter, resolve_with_top, Class};
use crate::scan::Scan;

fn top_values(col: &crate::scan::Column, n: usize) -> Vec<Value> {
    let mut pairs: Vec<(&String, &usize)> = col.freq.iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    pairs
        .iter()
        .take(n)
        .map(|(v, c)| json!({ "value": v, "count": c }))
        .collect()
}

/// The verdict as data rather than as the prose the human render prints. A
/// reader that had to regex `"2 type safety · 1 structure"` to learn whether
/// the file is usable is a reader we made do our parsing; `clean` and `worst`
/// answer that in one field each.
fn verdict_json(fs: &[findings::Finding]) -> Value {
    let mut counts = serde_json::Map::new();
    let mut worst: Option<&'static str> = None;
    for g in findings::GROUPS {
        let n = fs.iter().filter(|f| f.group == g).count();
        if n > 0 && worst.is_none() {
            worst = Some(g.key());
        }
        counts.insert(g.key().to_string(), json!(n));
    }
    json!({
        "clean": fs.is_empty(),
        "total": fs.len(),
        "worst": worst,
        "counts": Value::Object(counts),
        "summary": findings::verdict(fs),
    })
}

/// `name` is the short label carried in the document; `path` is the input file
/// as the caller named it, used to write copy-pasteable referral commands, and
/// is `None` for piped stdin.
pub fn to_json(name: &str, path: Option<&str>, scan: &Scan, refer: bool, top_n: usize) -> Value {
    // ---- reading ----
    let reading: Vec<Value> = scan
        .columns
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let r = resolve_with_top(col, top_n);
            let fill_pct = crate::resolve::fill_pct(col.nonblank, col.total);
            let key_eligible = matches!(
                r.class,
                Class::LeadingZero | Class::LongId | Class::Int | Class::Text
            );
            let candidate_key = key_eligible
                && !col.distinct_capped
                && col.distinct_count() == col.nonblank
                && col.nonblank == scan.data_rows
                && scan.data_rows > 1;
            let top = if r.class == Class::Categorical {
                top_values(col, top_n)
            } else {
                Vec::new()
            };
            json!({
                "letter": col_letter(i),
                "header": col.header,
                "type": r.label,
                "class": r.class.as_str(),
                "fill_pct": fill_pct,
                "nonblank": col.nonblank,
                "total": col.total,
                "distinct": col.distinct_count(),
                "distinct_capped": col.distinct_capped,
                "candidate_key": candidate_key,
                "flag": r.flag,
                "min": col.num_min,
                "max": col.num_max,
                "examples": col.examples,
                "top": top,
            })
        })
        .collect();

    // ---- findings ----
    let fs = findings::findings(scan);
    let findings_json: Vec<Value> = fs
        .iter()
        .map(|f| {
            json!({
                "group": f.group.key(),
                "severity": f.group.severity(),
                "kind": f.kind,
                "column": f.column,
                "subject": f.subject,
                "detail": f.detail,
            })
        })
        .collect();

    let mut root = json!({
        // Which xray wrote this, so a consumer can tell a profile from an
        // older build apart from one that knows the newer kinds.
        "xray": env!("CARGO_PKG_VERSION"),
        "file": name,
        "film": {
            "columns": scan.columns.len(),
            "rows": scan.data_rows,
            "bytes": scan.bytes,
            "delimiter": (scan.delimiter as char).to_string(),
            "encoding": if scan.utf8 { "utf-8" } else { "non-utf-8" },
            "bom": scan.bom,
            "line_endings": scan.line_endings.as_str(),
            "header_row": scan.header_row,
            "preamble": scan.preamble,
            "ragged_rows": scan.ragged.len(),
        },
        "reading": reading,
        "findings": findings_json,
        "verdict": verdict_json(&fs),
    });

    if refer {
        let refs: Vec<Value> = findings::referral(scan, path)
            .iter()
            .map(|r| {
                json!({
                    "trigger": r.trigger,
                    "tool": r.tool,
                    "action": r.action,
                    "command": r.command,
                })
            })
            .collect();
        root["referral"] = Value::Array(refs);
    }

    root
}
