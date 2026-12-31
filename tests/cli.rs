// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

//! End-to-end tests: run the built `xray` binary against synthetic fixtures and
//! assert on its --json output. These lock in the corpus-tuned heuristics
//! (delimiter sniff, buried-header, boolean families, near-unique keys, long
//! IDs) so a future change can't silently regress them. Fixtures are synthetic
//! by policy — real client data never enters this repo.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;

fn run(args: &[&str]) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_xray"))
        .args(args)
        .output()
        .expect("failed to run xray");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// Run xray with `input` on stdin rather than a file argument.
fn run_piped(args: &[&str], input: &[u8]) -> (String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xray"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("failed to run xray");
    child
        .stdin
        .take()
        .expect("no stdin")
        .write_all(input)
        .expect("failed to write to xray's stdin");
    let out = child.wait_with_output().expect("failed to wait for xray");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn profile(path: &str) -> Value {
    profile_with(&["--json", path])
}

fn profile_with(args: &[&str]) -> Value {
    let (stdout, code) = run(args);
    assert_eq!(code, 0, "xray exited {code} on {args:?}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("invalid json for {args:?}: {e}"))
}

fn kinds(v: &Value) -> Vec<String> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["kind"].as_str().unwrap().to_string())
        .collect()
}

fn column<'a>(v: &'a Value, letter: &str) -> &'a Value {
    v["reading"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["letter"] == letter)
        .unwrap_or_else(|| panic!("no column {letter}"))
}

#[test]
fn messy_file_reports_the_expected_hazards() {
    let v = profile("fixtures/messy/vendor_spend.csv");
    assert_eq!(v["film"]["header_row"], 1);
    let k = kinds(&v);
    for expected in [
        "leading_zero",
        "currency_text",
        "mixed_type",
        "mixed_bool",
        "total_row",
        "ragged_row",
        "spacer_column",
    ] {
        assert!(
            k.contains(&expected.to_string()),
            "missing finding: {expected}"
        );
    }
}

fn total_rows(csv: &str) -> Vec<String> {
    let (out, _) = run_piped(&["--json"], csv.as_bytes());
    let v: Value = serde_json::from_str(&out).expect("invalid JSON");
    v["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["kind"] == "total_row")
        .map(|f| f["subject"].as_str().expect("subject").to_string())
        .collect()
}

#[test]
fn a_row_labeled_total_is_a_total_row_wherever_its_label_stands() {
    let rows = "id,name,cost,seats\n1,Ledger,$125.50,10\n2,Timecard,$12.25,4\n";
    for total in [
        "Total,,$137.75,14",
        "TOTALS:,,$137.75,",
        ",Grand total,$137.75,14",
        "Subtotal,,$137.75,14",
        "Summe,,$137.75,14",
    ] {
        assert_eq!(
            total_rows(&format!("{rows}{total}\n")),
            ["total row 4"],
            "{total}"
        );
    }
    assert_eq!(
        total_rows("item,cost\nPaper,12\nInk,30\nTotal,42\n"),
        ["total row 4"]
    );
}

#[test]
fn a_record_that_only_mentions_total_is_data() {
    for csv in [
        "vendor,country,cost\nShell,UK,12\nTotal,France,30\nBP,UK,9\n",
        "name,note,cost\nTotal Wine,,12\nAce,,30\nAlice,,42.50\n",
        "metric,unit,value\nTotal,,\nMean,,\n",
    ] {
        assert!(total_rows(csv).is_empty(), "{csv}");
    }
}

#[test]
fn clean_file_gets_a_clean_bill() {
    let v = profile("fixtures/clean/employees.csv");
    assert_eq!(v["film"]["header_row"], 1);
    assert!(
        kinds(&v).is_empty(),
        "clean file should have no findings: {:?}",
        kinds(&v)
    );
}

#[test]
fn the_verdict_is_data_not_a_sentence_to_be_parsed() {
    let clean = profile("fixtures/clean/employees.csv");
    assert_eq!(clean["verdict"]["clean"], true);
    assert_eq!(clean["verdict"]["total"], 0);
    assert_eq!(clean["verdict"]["worst"], Value::Null);

    let messy = profile("fixtures/messy/vendor_spend.csv");
    assert_eq!(messy["verdict"]["clean"], false);
    let counts = &messy["verdict"]["counts"];
    let summed: u64 = ["correctness", "type_safety", "structure"]
        .iter()
        .map(|g| counts[g].as_u64().expect("count is a number"))
        .sum();
    assert_eq!(
        summed,
        messy["verdict"]["total"].as_u64().unwrap(),
        "the per-group counts must add up to the total"
    );
    // `worst` names the most severe group that actually fired, in report order.
    let worst = messy["verdict"]["worst"].as_str().expect("a worst group");
    assert!(counts[worst].as_u64().unwrap() > 0);
}

#[test]
fn every_finding_carries_a_machine_severity() {
    let v = profile("fixtures/messy/vendor_spend.csv");
    let fs = v["findings"].as_array().expect("findings array");
    assert!(!fs.is_empty(), "fixture should produce findings");
    for f in fs {
        let group = f["group"].as_str().expect("a group");
        let severity = f["severity"].as_str().expect("a severity");
        assert!(
            matches!(group, "correctness" | "type_safety" | "structure"),
            "group must be the snake_case key, got {group:?}"
        );
        let expected = if group == "structure" { "note" } else { "warn" };
        assert_eq!(severity, expected, "severity must follow the group");
    }
}

#[test]
fn buried_header_is_detected() {
    let v = profile("fixtures/messy/risk_log.csv");
    assert_eq!(v["film"]["header_row"], 6);
    assert_eq!(v["film"]["preamble"], 5);
    assert!(kinds(&v).contains(&"buried_header".to_string()));
}

#[test]
fn quoted_commas_do_not_fool_the_delimiter() {
    // Regression: commas inside quoted fields once made this sniff as semicolon.
    let v = profile("fixtures/messy/quoted_commas.csv");
    assert_eq!(v["film"]["delimiter"], ",");
    assert_eq!(v["film"]["columns"], 4);
    assert_eq!(v["film"]["header_row"], 1);
}

#[test]
fn an_example_holding_a_comma_is_quoted_in_the_reading() {
    // Regression: `Acme, Inc., Globex, LLC, Initech` read as five examples
    // where there were three.
    let (stdout, _) = run(&["--color", "never", "fixtures/messy/quoted_commas.csv"]);
    assert!(
        stdout.contains("\"Acme, Inc.\", \"Globex, LLC\", Initech"),
        "vendor examples are not quoted:\n{stdout}"
    );
    // A thousands comma is grouping, not a separator: money stays bare.
    assert!(
        stdout.contains("1,200.00, 12,000.00, 3,300.00"),
        "grouped numbers must not be quoted:\n{stdout}"
    );
    // The JSON view carries the raw value; quoting is a render concern.
    let v = profile("fixtures/messy/quoted_commas.csv");
    assert_eq!(column(&v, "B")["examples"][0], "Acme, Inc.");
}

#[test]
fn an_embedded_newline_does_not_break_the_reading_table() {
    // Regression: a quoted cell with a newline printed the newline raw, so one
    // column took two lines and the table lost its alignment.
    let (stdout, _) = run(&["--color", "never", "fixtures/messy/multiline.csv"]);
    assert!(
        stdout.contains("line one⏎line two, plain"),
        "newline not flattened:\n{stdout}"
    );
    let reading_lines = stdout
        .lines()
        .skip_while(|l| !l.starts_with("READING"))
        .take_while(|l| !l.is_empty())
        .count();
    assert_eq!(
        reading_lines, 4,
        "READING must be a title, a header, one line per column"
    );
}

#[test]
fn a_named_empty_column_is_not_called_a_spacer() {
    // Regression: the reading said "spacer column" for every empty column,
    // while the finding correctly kept "spacer" for the blank-header case.
    let v = profile("fixtures/messy/empty_named.csv");
    assert_eq!(column(&v, "B")["class"], "empty");
    assert!(kinds(&v).contains(&"empty_column".to_string()));
    assert!(!kinds(&v).contains(&"spacer_column".to_string()));
    let (stdout, _) = run(&["--color", "never", "fixtures/messy/empty_named.csv"]);
    assert!(
        !stdout.contains("spacer"),
        "a named column must not read as a spacer:\n{stdout}"
    );
}

#[test]
fn the_currency_finding_names_what_it_saw() {
    // Regression: every currency finding said "$ and thousands commas", even
    // for a column that never carried a $.
    fn currency_detail(path: &str) -> String {
        let v = profile(path);
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["kind"] == "currency_text")
            .unwrap_or_else(|| panic!("no currency finding in {path}"))["detail"]
            .as_str()
            .unwrap()
            .to_string()
    }
    let both = currency_detail("fixtures/messy/vendor_spend.csv");
    assert!(both.starts_with("$ and thousands commas"), "{both:?}");
    let commas_only = currency_detail("fixtures/messy/quoted_commas.csv");
    assert!(
        commas_only.starts_with("thousands commas"),
        "{commas_only:?}"
    );
    assert!(!commas_only.contains('$'), "{commas_only:?}");
}

#[test]
fn a_stray_sentinel_does_not_hide_inside_a_boolean_or_numeric_column() {
    // Regression: Y/N/NA read as a clean `bool`, and `$5` in an int column
    // vanished from the profile. Both are the minority the profile exists to
    // report, so both fold into mixed_type.
    let v = profile("fixtures/messy/contaminated.csv");
    let active = column(&v, "B");
    assert_eq!(active["class"], "bool");
    assert_eq!(active["type"], "bool · MIXED");
    assert_eq!(active["flag"], "1 non-boolean value");
    let amt = column(&v, "C");
    assert_eq!(amt["class"], "int");
    assert_eq!(amt["type"], "int · MIXED");
    assert_eq!(amt["flag"], "1 non-numeric value");
    let mixed: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "mixed_type")
        .map(|f| f["column"].as_str().unwrap())
        .collect();
    assert_eq!(mixed, ["B", "C"]);
}

#[test]
fn row_and_distinct_counts_carry_thousands_separators() {
    // The README shows `4,812 rows`; the render must agree with it.
    let mut input = String::from("id,v\n");
    for i in 0..1200 {
        input.push_str(&format!("{i},x\n"));
    }
    let (stdout, code) = run_piped(&["--color", "never"], input.as_bytes());
    assert_eq!(code, 0);
    assert!(stdout.contains("× 1,200 rows"), "{stdout}");
    assert!(stdout.contains("     1,200  0 … 1199"), "{stdout}");
    // JSON stays bare numbers.
    let (json, _) = run_piped(&["--json"], input.as_bytes());
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["film"]["rows"], 1200);
}

#[test]
fn plain_yes_no_is_not_mixed_bool() {
    // Regression: Y and N are the two values of one family, not "mixed forms".
    let v = profile("fixtures/messy/flags.csv");
    assert!(
        !kinds(&v).contains(&"mixed_bool".to_string()),
        "Y/N wrongly flagged"
    );
    assert!(
        !kinds(&v).contains(&"duplicate_key".to_string()),
        "'paid' wrongly flagged"
    );
}

#[test]
fn long_ids_stay_text_and_do_not_corrupt_stats() {
    // Regression: 18-digit ids must not pass through f64.
    let v = profile("fixtures/messy/big_ids.csv");
    let msg_id = column(&v, "A");
    assert_eq!(msg_id["class"], "long_id");
    assert!(
        msg_id["min"].is_null(),
        "long id must not have a numeric min"
    );
    assert!(kinds(&v).contains(&"long_id".to_string()));
    // The plain integer column is unaffected.
    assert_eq!(column(&v, "B")["class"], "int");
}

#[test]
fn schema_smells_each_fire_once_on_the_column_they_describe() {
    // The four structure kinds that shipped without a test. Each is pinned to
    // its column so a heuristic drifting onto a neighbour fails loudly.
    let v = profile("fixtures/messy/schema_smells.csv");
    let at = |kind: &str| -> Vec<&str> {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["kind"] == kind)
            .map(|f| f["column"].as_str().unwrap())
            .collect()
    };
    // 1010 appears twice in an id-like column that is otherwise unique.
    assert_eq!(at("duplicate_key"), ["A"]);
    // Column B repeats column A's header.
    assert_eq!(at("duplicate_header"), ["B"]);
    // Every status is "open".
    assert_eq!(at("constant_column"), ["C"]);
    // One note in eleven rows.
    assert_eq!(at("sparse_column"), ["D"]);
    assert_eq!(v["verdict"]["worst"], "structure");
}

#[test]
fn distinct_counts_saturate_at_the_cardinality_cap() {
    // 10,001 distinct values: the count stops at the cap and says so, rather
    // than growing a hash set without bound on a wide, deep file.
    let mut input = String::from("id\n");
    for i in 0..10_001 {
        input.push_str(&format!("{i}\n"));
    }
    let (json, code) = run_piped(&["--json"], input.as_bytes());
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&json).unwrap();
    let id = column(&v, "A");
    assert_eq!(id["distinct"], 10_000);
    assert_eq!(id["distinct_capped"], true);
    // A capped column cannot be called a key: it may or may not be unique.
    assert_eq!(id["candidate_key"], false);
    let (stdout, _) = run_piped(&["--color", "never"], input.as_bytes());
    assert!(stdout.contains("10,000+"), "{stdout}");
}

#[test]
fn a_missing_file_is_bad_input_and_says_which_file() {
    let out = Command::new(env!("CARGO_BIN_EXE_xray"))
        .arg("fixtures/no_such_file.csv")
        .output()
        .expect("failed to run xray");
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.starts_with("xray: fixtures/no_such_file.csv: "),
        "diagnostic must carry the tool prefix and the path: {stderr:?}"
    );
}

#[test]
fn an_unknown_flag_is_bad_invocation() {
    let (_, code) = run(&["--bogus", "fixtures/clean/employees.csv"]);
    assert_eq!(code, 2);
}

#[test]
fn nothing_under_the_header_is_a_finding_not_a_clean_bill() {
    // An empty input and a header-only file both used to report "clean", and
    // the header-only case listed every column as empty. One finding, and it
    // pre-empts the per-column noise.
    let (json, code) = run_piped(&["--json"], b"");
    assert_eq!(code, 0);
    let empty: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(kinds(&empty), ["no_data"]);
    assert_eq!(empty["verdict"]["clean"], false);

    let (json, _) = run_piped(&["--json"], b"a,b,c\n");
    let header_only: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(kinds(&header_only), ["no_data"]);
    assert_eq!(header_only["film"]["columns"], 3);
}

#[test]
fn a_non_utf8_file_is_flagged_not_merely_noted_in_the_film() {
    let v = profile("fixtures/messy/latin1.csv");
    assert_eq!(v["film"]["encoding"], "non-utf-8");
    assert_eq!(kinds(&v), ["non_utf8"]);
    assert_eq!(v["verdict"]["worst"], "correctness");
    // The profile still runs: the damaged cells are read, not skipped.
    assert_eq!(column(&v, "B")["nonblank"], 3);
}

#[test]
fn a_bom_is_a_structure_note() {
    let v = profile("fixtures/messy/bom.csv");
    assert_eq!(v["film"]["bom"], true);
    assert_eq!(v["film"]["encoding"], "utf-8");
    assert_eq!(kinds(&v), ["bom"]);
    // The BOM is stripped before the header is read.
    assert_eq!(column(&v, "A")["header"], "id");
}

#[test]
fn e_notation_is_flagged_as_lost_digits_not_read_as_text() {
    // 1.23E+15 is what Excel makes of a 16-digit ID on export. It parses as a
    // float, which is the trap: the digits it dropped are not in the file.
    let v = profile("fixtures/messy/scientific.csv");
    let sku = column(&v, "A");
    assert_eq!(sku["class"], "scientific");
    assert!(sku["min"].is_null(), "e-notation must not pass through f64");
    assert_eq!(sku["candidate_key"], false);
    assert_eq!(kinds(&v), ["scientific_notation"]);
    // A plain decimal column beside it is untouched.
    assert_eq!(column(&v, "B")["class"], "decimal");
}

#[test]
fn line_endings_are_counted_over_every_record_not_sampled() {
    // Regression: the film read the first 4 KB and called a file CRLF if it
    // saw one; a file that changes style partway through was mis-reported.
    let (json, _) = run_piped(&["--json"], b"a,b\n1,2\r\n3,4\r\n");
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["film"]["line_endings"], "mixed");
    assert_eq!(kinds(&v), ["mixed_line_endings"]);

    // Only record terminators count. An Excel export ends its rows CRLF while
    // a wrapped cell holds bare LF; that is one style, not two.
    let (json, _) = run_piped(&["--json"], b"id,note\r\n1,\"x\ny\"\r\n2,z\r\n");
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["film"]["line_endings"], "CRLF");
    assert!(kinds(&v).is_empty(), "{:?}", kinds(&v));

    // No trailing newline on the last record is not a third style.
    let (json, _) = run_piped(&["--json"], b"a,b\n1,2\n3,4");
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["film"]["line_endings"], "LF");
}

#[test]
fn the_reading_aligns_by_display_width_not_char_count() {
    // A CJK header is two terminal columns per character; padding by chars
    // shifted every cell to its right by one column per character.
    let (stdout, _) = run_piped(
        &["--color", "never"],
        "id,名前,note\n1,太郎,x\n2,花子,y\n".as_bytes(),
    );
    let rows: Vec<&str> = stdout
        .lines()
        .skip_while(|l| !l.starts_with("READING"))
        .skip(2) // the title and the column-header line
        .take_while(|l| !l.is_empty())
        .collect();
    assert_eq!(rows.len(), 3);
    // The fill cell ends at the same display column on every row.
    let fill_col = |l: &str| {
        let upto = &l[..l.find('%').expect("a fill cell")];
        unicode_width::UnicodeWidthStr::width(upto)
    };
    for row in &rows[1..] {
        assert_eq!(fill_col(row), fill_col(rows[0]), "misaligned:\n{stdout}");
    }
}

#[test]
fn the_json_says_which_xray_wrote_it() {
    let v = profile("fixtures/clean/employees.csv");
    let (version, _) = run(&["--version"]);
    let named = format!("xray {} (skill ", v["xray"].as_str().unwrap());
    assert!(version.trim().starts_with(&named), "{version:?}");
}

#[test]
fn header_past_end_is_an_error_not_a_wrong_answer() {
    let (_, code) = run(&["--header", "99", "fixtures/clean/employees.csv"]);
    assert_ne!(code, 0, "--header past the last row should fail");
}

#[test]
fn delim_override_beats_the_sniff() {
    // The sniff reads employees.csv as comma-separated; --delim says otherwise
    // and wins, collapsing every line into one field. Contrived here, but it is
    // the escape hatch for a file whose delimiter the sniff genuinely misreads.
    let v = profile_with(&["--json", "-d", ";", "fixtures/clean/employees.csv"]);
    assert_eq!(v["film"]["delimiter"], ";");
    assert_eq!(v["film"]["columns"], 1);
}

#[test]
fn tab_delimiter_takes_the_backslash_t_escape() {
    // A literal tab is awkward to type and most shells eat it, so `\t` spells it.
    // The fixture's commas sit inside values, so this also fails loudly if the
    // escape were ignored and the sniff picked comma instead.
    let v = profile_with(&["--json", "--delim", "\\t", "fixtures/clean/regions.tsv"]);
    assert_eq!(v["film"]["delimiter"], "\t");
    assert_eq!(v["film"]["columns"], 2);
    assert_eq!(column(&v, "B")["class"], "int");
}

#[test]
fn no_header_matches_header_zero() {
    let sugar = profile_with(&["--json", "--no-header", "fixtures/clean/employees.csv"]);
    let explicit = profile_with(&["--json", "--header", "0", "fixtures/clean/employees.csv"]);
    assert_eq!(sugar["film"]["header_row"], 0);
    assert_eq!(sugar, explicit, "--no-header must mean exactly --header 0");
}

#[test]
fn no_header_with_an_explicit_header_row_is_refused() {
    let (_, code) = run(&[
        "--no-header",
        "--header",
        "2",
        "fixtures/clean/employees.csv",
    ]);
    assert_ne!(
        code, 0,
        "--no-header and --header disagree; that must not pass"
    );
}

/// Profile piped bytes, asserting a clean exit and returning the parsed JSON.
fn profile_piped(args: &[&str], path: &str) -> Value {
    let input = std::fs::read(path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let (stdout, code) = run_piped(args, &input);
    assert_eq!(code, 0, "xray exited {code} on piped {path}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("invalid json for piped {path}: {e}"))
}

#[test]
fn piped_input_reads_the_same_as_the_file() {
    let mut piped = profile_piped(&["--json"], "fixtures/messy/vendor_spend.csv");
    let mut from_file = profile("fixtures/messy/vendor_spend.csv");
    // The only honest difference: a pipe has no filename to report.
    assert_eq!(piped["file"], "(stdin)");
    assert_eq!(from_file["file"], "vendor_spend.csv");
    piped["file"] = Value::Null;
    from_file["file"] = Value::Null;
    assert_eq!(
        piped, from_file,
        "a pipe and a file must profile identically"
    );
}

#[test]
fn dash_is_the_explicit_spelling_for_stdin() {
    let dash = profile_piped(&["--json", "-"], "fixtures/clean/employees.csv");
    let bare = profile_piped(&["--json"], "fixtures/clean/employees.csv");
    assert_eq!(dash, bare, "`-` and an omitted file both mean stdin");
}

#[test]
fn flags_still_apply_over_a_pipe() {
    // The overrides are not a file-only feature — a pipe is the case where a
    // sniff has the least to go on, so they matter more there, not less.
    let v = profile_piped(
        &["--json", "--no-header", "--delim", ","],
        "fixtures/clean/employees.csv",
    );
    assert_eq!(v["film"]["header_row"], 0);
    assert_eq!(v["film"]["delimiter"], ",");
}

#[test]
fn piped_output_has_no_ansi_escapes() {
    // Not a TTY here, so auto should emit plain text.
    let (stdout, _) = run(&["fixtures/messy/vendor_spend.csv"]);
    assert!(!stdout.contains('\u{1b}'), "piped output must be plain");
}

// ---- referral (--refer) ----

fn referrals(v: &Value) -> &Vec<Value> {
    v["referral"].as_array().expect("no referral array")
}

#[test]
fn referral_is_absent_until_asked_for() {
    let v = profile("fixtures/messy/vendor_spend.csv");
    assert!(
        v.get("referral").is_none(),
        "referral must stay opt-in; it appeared without --refer"
    );
}

#[test]
fn referral_names_the_column_it_is_about() {
    let v = profile_with(&["--json", "--refer", "fixtures/messy/vendor_spend.csv"]);
    let currency = referrals(&v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains("currency text"))
        .expect("no currency referral");
    // The aggregate phrasing this replaced ("leading-zero / currency text")
    // left the reader to work out which column was meant.
    assert!(
        currency["trigger"]
            .as_str()
            .unwrap()
            .contains("FY25 Spend ($)"),
        "trigger {:?} does not name its column",
        currency["trigger"]
    );
}

#[test]
fn currency_referral_emits_a_runnable_command() {
    let path = "fixtures/messy/vendor_spend.csv";
    let v = profile_with(&["--json", "--refer", path]);
    let cmd = referrals(&v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains("currency text"))
        .and_then(|r| r["command"].as_str())
        .expect("currency referral carries no command");

    // Addressed by bracketed header name, which is what survives a header
    // holding spaces, parens and a `$` — the case that would otherwise send an
    // agent back to guessing.
    assert_eq!(cmd, format!("xled '[FY25 Spend ($)] s/[$,]//g' {path}"));
    // Read, not write: xray never changes a byte and must not hand over
    // something that does it by proxy.
    assert!(
        !cmd.contains(" -i"),
        "referral command must not write in place"
    );
}

#[test]
fn referrals_without_an_unambiguous_repair_carry_no_command() {
    let v = profile_with(&["--json", "--refer", "fixtures/messy/vendor_spend.csv"]);
    let protect = referrals(&v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains("stays text"))
        .expect("no leading-zero referral");
    // The correct action here is to do nothing, so there is nothing to run.
    assert!(protect["command"].is_null());
}

#[test]
fn long_id_referral_does_not_talk_about_zeros() {
    // Regression: leading-zero and long-ID columns shared one "stays text"
    // line, so an 18-digit ID was told a cast would strip its zeros.
    let v = profile_with(&["--json", "--refer", "fixtures/messy/big_ids.csv"]);
    let stays = referrals(&v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains("stays text"))
        .expect("no long-id referral");
    let action = stays["action"].as_str().unwrap();
    assert!(
        !action.contains("zero"),
        "long-id action talks about zeros: {action:?}"
    );
    assert!(stays["command"].is_null());
}

#[test]
fn piped_input_gets_referrals_but_no_commands() {
    let v = profile_piped(&["--json", "--refer"], "fixtures/messy/vendor_spend.csv");
    assert!(
        !referrals(&v).is_empty(),
        "stdin should still get referrals"
    );
    for r in referrals(&v) {
        assert!(
            r["command"].is_null(),
            "stdin has no file to name, so {:?} cannot carry a command",
            r["trigger"]
        );
    }
}

#[test]
fn the_buried_header_finding_names_the_no_header_step() {
    // Following the bare finding without --no-header drops the header and
    // shifts every row address by one, at exit 0.
    let v = profile("fixtures/messy/risk_log.csv");
    let buried = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "buried_header")
        .expect("no buried_header finding");
    let detail = buried["detail"].as_str().unwrap();
    assert!(detail.contains("--no-header"), "detail {detail:?}");
    assert!(detail.contains("row 6"), "detail {detail:?}");
}

#[test]
fn buried_header_referral_emits_the_crop_and_promotion() {
    let path = "fixtures/messy/risk_log.csv";
    let v = profile_with(&["--json", "--refer", path]);
    let cmd = referrals(&v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains("above the header"))
        .and_then(|r| r["command"].as_str())
        .expect("buried-header referral carries no command");
    assert_eq!(cmd, format!("xled --no-header '6:$ crop\n1 header' {path}"));
}

#[test]
fn a_blank_line_counts_as_a_row() {
    // The CSV reader skips blank lines and xled keeps them, so an address that
    // ignored them would crop to the wrong row.
    for eol in ["\n", "\r\n"] {
        let input =
            "Spend Report\n\n\nVendor,Amount,Region\nAcme,10,N\n\n\"Ini\ntech\",20,S\nGlobex,30\n"
                .replace('\n', eol);
        let v = refer_on("blank.csv", &input);
        assert_eq!(v["film"]["header_row"], 4, "{eol:?}");
        assert_eq!(v["film"]["preamble"], 3, "{eol:?}");
        assert_eq!(v["film"]["rows"], 3, "{eol:?}");
        let cmd = command_for(&v, "above the header");
        assert!(
            cmd.as_str().unwrap().contains("'4:$ crop\n1 header'"),
            "{eol:?}: command {cmd:?}"
        );
        let ragged = v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["kind"] == "ragged_row")
            .expect("no ragged_row finding");
        assert!(
            ragged["detail"].as_str().unwrap().starts_with("row 8 "),
            "{eol:?}: {ragged:?}"
        );
    }
}

#[test]
fn a_blank_line_above_the_header_is_preamble() {
    let v = refer_on("lead.csv", "\n\na,b\n1,2\n");
    assert_eq!(v["film"]["header_row"], 3);
    assert_eq!(v["film"]["preamble"], 2);
}

#[test]
fn the_header_flag_counts_blank_lines() {
    let input = b"Report\n\na,b\n1,2\n3,4\n";
    let (stdout, code) = run_piped(&["--json", "--header", "3"], input);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["film"]["header_row"], 3);
    assert_eq!(column(&v, "A")["header"], "a");
    for row in ["2", "6"] {
        let (_, code) = run_piped(&["--json", "--header", row], input);
        assert_eq!(code, 1, "--header {row} names no usable row");
    }
}

#[test]
fn a_column_command_reads_the_table_xray_read() {
    // A title block and a semicolon: xled would otherwise take the title as
    // the header and split on commas, and the named column would not exist.
    let path = "fixtures/messy/titled_spend.csv";
    let v = profile_with(&["--json", "--refer", path]);
    let cmd = referrals(&v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains("currency text"))
        .and_then(|r| r["command"].as_str())
        .expect("currency referral carries no command");
    assert_eq!(
        cmd,
        format!("xled -d ';' --no-header '4:$ crop\n1 header\n[Amount] s/[$,]//g' {path}")
    );
}

/// Profile `contents` written to a scratch file named `name`, with `--refer`,
/// for the cases where the referral command needs a real path.
fn refer_on(name: &str, contents: &str) -> Value {
    let dir = std::env::temp_dir().join(format!("xray-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(name);
    std::fs::write(&file, contents).unwrap();
    let v = profile_with(&["--json", "--refer", file.to_str().unwrap()]);
    std::fs::remove_dir_all(&dir).unwrap();
    v
}

fn currency_command(v: &Value) -> String {
    referrals(v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains("currency text"))
        .and_then(|r| r["command"].as_str())
        .expect("currency referral carries no command")
        .to_string()
}

#[test]
fn a_tab_file_names_its_delimiter_unless_the_extension_does() {
    // xled assumes a tab for `.tsv` alone; under any other name it would split
    // on commas and find no such column.
    let contents = "id\tamt\n1\t$5.00\n2\t$6.50\n";
    let txt = currency_command(&refer_on("tab.txt", contents));
    assert!(
        txt.starts_with(r"xled -d '\t' '[amt] s/[$,]//g' "),
        "command {txt:?}"
    );
    let tsv = currency_command(&refer_on("tab.tsv", contents));
    assert!(
        tsv.starts_with("xled '[amt] s/[$,]//g' "),
        "command {tsv:?}"
    );
}

#[test]
fn a_comma_that_may_be_a_decimal_mark_gets_no_strip_command() {
    // Stripping the comma would turn 99,50 into 9950. In a comma-separated file
    // nothing else says which country's numbers these are.
    for cell in ["99,50", "1234,567", "0,125", "$5,5"] {
        let v = refer_on("eu.csv", &format!("id,amt\n1,\"{cell}\"\n2,\"1,200\"\n"));
        assert!(
            command_for(&v, "currency text").is_null(),
            "{cell} has a command"
        );
        let detail = finding(&v, "currency_text", "B")["detail"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(detail.contains(cell), "detail {detail:?}");
        assert!(detail.contains("decimal mark"), "detail {detail:?}");
        assert!(!detail.contains("thousands commas"), "detail {detail:?}");
    }
}

fn classes(v: &Value) -> Vec<&str> {
    v["reading"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["class"].as_str().unwrap())
        .collect()
}

#[test]
fn a_german_export_reads_as_decimal_commas() {
    let v = profile_with(&["--json", "--refer", "fixtures/messy/decimal_comma.csv"]);
    assert_eq!(
        classes(&v),
        [
            "leading_zero",
            "text",
            "date",
            "decimal_comma",
            "decimal_comma",
            "decimal_comma",
            "decimal_comma"
        ]
    );
    // Read as decimals they would run from 1.234 to 850, which is wrong.
    assert!(column(&v, "D")["min"].is_null());
    // Nothing in the quantities alone says 1.234 is over a thousand; the
    // prices beside them do.
    let quantity = finding(&v, "decimal_comma", "D")["detail"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(quantity.contains("1.234"), "detail {quantity:?}");
    assert!(quantity.contains("thousands"), "detail {quantity:?}");
    assert_eq!(
        command_for(&v, "Betrag"),
        "xled -d ';' '[Betrag] s/[^0-9,+-]//g\n[Betrag] s/,/./' fixtures/messy/decimal_comma.csv"
    );
}

#[test]
fn decimal_commas_need_evidence() {
    let class_of_b = |contents: &str| {
        let v = refer_on("evidence.csv", contents);
        classes(&v)[1].to_string()
    };
    // Shapes only a decimal comma explains, whatever the delimiter.
    for cell in [
        "1.234,56",
        "1.234.567,50",
        "\u{20ac} 1.234,50",
        "1\u{a0}234,50",
        "99,50 EUR",
    ] {
        assert_eq!(
            class_of_b(&format!("id,amt\n1,\"{cell}\"\n2,12\n")),
            "decimal_comma",
            "{cell}"
        );
    }
    assert_eq!(class_of_b("id;amt\n1;99,50\n2;1,200\n"), "decimal_comma");
    assert_eq!(class_of_b("id\tamt\n1\t99,50\n2\t7\n"), "decimal_comma");
    // A column of 1.234 alone settles nothing, and neither does 1,234.
    assert_eq!(class_of_b("id;qty\n1;1.234\n2;12.500\n"), "decimal");
    assert_eq!(class_of_b("id;amt\n1;1,234\n2;5,678\n"), "currency");
    // A dot used as a decimal mark contradicts it.
    assert_eq!(class_of_b("id;amt\n1;99,50\n2;1,200.50\n"), "currency");
    // One price inside prose is not a column of numbers.
    assert_eq!(
        class_of_b("id;note\n1;99,50\n2;paid late\n3;call back\n4;closed\n"),
        "text"
    );
}

#[test]
fn a_decimal_comma_column_with_strays_gets_no_command() {
    let v = refer_on("stray.csv", "id;amt\n1;99,50\n2;n/a\n3;1.200,00\n");
    assert_eq!(classes(&v)[1], "decimal_comma");
    assert!(finding(&v, "mixed_type", "B").is_object());
    assert!(command_for(&v, "decimal comma").is_null());
}

#[test]
fn a_comma_that_groups_digits_still_gets_the_strip_command() {
    for cell in ["1,200", "$1,200.50", "-12,345,678", "$ 1,200", "12,34,567"] {
        let v = refer_on("us.csv", &format!("id;amt\n1;{cell}\n2;$20\n"));
        let cmd = currency_command(&v);
        assert!(cmd.contains("[amt] s/[$,]//g"), "{cell}: command {cmd:?}");
    }
}

#[test]
fn the_human_referral_prints_every_line_of_a_command() {
    let path = "fixtures/messy/titled_spend.csv";
    let (plain, code) = run(&["--color", "never", path]);
    assert_eq!(code, 0);
    assert!(!plain.contains("REFERRAL"), "unasked referral:\n{plain}");

    let (stdout, code) = run(&["--color", "never", "--refer", path]);
    assert_eq!(code, 0);
    let (_, referral) = stdout
        .split_once("\nREFERRAL\n")
        .unwrap_or_else(|| panic!("no REFERRAL section:\n{stdout}"));
    let line = referral
        .lines()
        .position(|l| l.contains("currency text") && l.contains("→ xled"))
        .unwrap_or_else(|| panic!("no currency referral:\n{referral}"));
    let command: Vec<&str> = referral.lines().skip(line + 1).take(3).collect();
    assert_eq!(
        command,
        [
            "    xled -d ';' --no-header '4:$ crop",
            "    1 header",
            &format!("    [Amount] s/[$,]//g' {path}"),
        ]
    );
}

#[test]
fn a_quote_in_a_header_does_not_break_the_command() {
    let v = refer_on("quote.csv", "Name,Vendor's Cost\nA,\"$1,000\"\nB,$20\n");
    let cmd = currency_command(&v);
    assert!(
        cmd.starts_with(r"xled '[Vendor'\''s Cost] s/[$,]//g' "),
        "command {cmd:?}"
    );
}

#[test]
fn a_padded_header_is_addressed_as_the_file_spells_it() {
    let v = refer_on("pad.csv", "Amount ,b\n\"$1,000\",1\n$20,2\n");
    let cmd = currency_command(&v);
    assert!(cmd.starts_with("xled '[Amount ] s/"), "command {cmd:?}");
}

#[test]
fn a_reader_that_stops_early_is_not_a_crash() {
    // Wide enough that the JSON overflows a pipe buffer, so the write is still
    // going when the reader hangs up.
    let header: Vec<String> = (0..3000).map(|i| format!("c{i}")).collect();
    let row: Vec<String> = (0..3000).map(|i| i.to_string()).collect();
    let input = format!("{}\n{}\n", header.join(","), row.join(","));

    let mut child = Command::new(env!("CARGO_BIN_EXE_xray"))
        .args(["--json", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run xray");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let mut first = [0u8; 1];
    std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut first).unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "xray panicked: {stderr}");
}

#[test]
fn a_header_with_a_line_break_is_addressed_by_letter() {
    let v = refer_on("ml.csv", "\"Ship\nDate\",N\n\"$1,000\",x\n$2,y\n");
    let cmd = currency_command(&v);
    assert!(cmd.starts_with("xled 'A s/[$,]//g' "), "command {cmd:?}");
    let trigger = referrals(&v)[0]["trigger"].as_str().unwrap().to_string();
    assert!(trigger.starts_with("Ship⏎Date (A)"), "trigger {trigger:?}");
}

fn finding<'a>(v: &'a Value, kind: &str, letter: &str) -> &'a Value {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == kind && f["column"] == letter)
        .unwrap_or_else(|| panic!("no {kind} finding on column {letter}"))
}

#[test]
fn iso_dates_read_as_dates_and_are_clean() {
    let v = profile("fixtures/clean/orders.csv");
    assert_eq!(column(&v, "B")["class"], "date");
    // A time after the date is still ISO; xled's date() truncates it.
    assert_eq!(column(&v, "C")["class"], "date");
    assert!(kinds(&v).is_empty(), "kinds {:?}", kinds(&v));
}

#[test]
fn a_date_layout_is_read_from_the_cells_that_prove_it() {
    let v = profile("fixtures/messy/crm_export.csv");
    for letter in ["C", "D", "E", "F"] {
        assert_eq!(column(&v, letter)["class"], "date", "column {letter}");
    }
    // 23/10/2026 can only be day-first.
    assert!(finding(&v, "non_iso_date", "C")["detail"]
        .as_str()
        .unwrap()
        .contains("23/10/2026"));
    // Every part is 12 or less: no cell settles the order.
    finding(&v, "ambiguous_date", "D");
    // ISO beside a slash date, and a day-first cell beside a month-first one.
    finding(&v, "mixed_date_format", "E");
    finding(&v, "mixed_date_format", "F");
    // A version number is not a date.
    assert_eq!(column(&v, "G")["class"], "text");
}

#[test]
fn a_day_its_month_does_not_have_is_not_a_date() {
    // 31/02, 30/02, 29 February outside a leap year and 31 April would each
    // fail or roll over in a date parse, so they are strays in a date column.
    let v = profile("fixtures/messy/impossible_dates.csv");
    for letter in ["B", "C"] {
        assert_eq!(column(&v, letter)["class"], "date", "column {letter}");
        assert!(finding(&v, "mixed_type", letter)["detail"]
            .as_str()
            .unwrap()
            .contains("2 non-date values"));
    }
}

#[test]
fn padding_and_case_variants_are_findings() {
    let v = profile("fixtures/messy/crm_export.csv");
    assert!(finding(&v, "whitespace_pad", "A")["detail"]
        .as_str()
        .unwrap()
        .contains("\"Acme Corp \""));
    let cased = finding(&v, "case_variant", "B")["detail"]
        .as_str()
        .unwrap()
        .to_string();
    // " ACTIVE" is padded as well; it counts as a spelling of the same value.
    for form in ["\"Active\"", "\"active\"", "\"ACTIVE\""] {
        assert!(cased.contains(form), "detail {cased:?} lacks {form}");
    }
    // Client values differ by more than case.
    assert!(!v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["kind"] == "case_variant" && f["column"] == "A"));
}

#[test]
fn a_proven_date_layout_and_padding_get_commands_and_the_rest_do_not() {
    let path = "fixtures/messy/crm_export.csv";
    let v = profile_with(&["--json", "--refer", path]);
    let command_for = |needle: &str| {
        referrals(&v)
            .iter()
            .find(|r| r["trigger"].as_str().unwrap().contains(needle))
            .unwrap_or_else(|| panic!("no referral for {needle}"))["command"]
            .clone()
    };
    assert_eq!(
        command_for("Signed (C)"),
        format!("xled '[Signed] = date([Signed], \"D/M/YYYY\")' {path}")
    );
    assert_eq!(
        command_for("padded"),
        format!("xled '[Client] s/^\\s+|\\s+$//g\n[Status] s/^\\s+|\\s+$//g' {path}")
    );
    // Which layout or which spelling is right is not xray's to decide.
    for needle in ["Renewed (D)", "Due (E)", "Logged (F)", "case variants"] {
        assert!(command_for(needle).is_null(), "{needle} carries a command");
    }
}

fn command_for(v: &Value, needle: &str) -> Value {
    referrals(v)
        .iter()
        .find(|r| r["trigger"].as_str().unwrap().contains(needle))
        .unwrap_or_else(|| panic!("no referral for {needle}"))["command"]
        .clone()
}

#[test]
fn a_column_without_a_usable_name_gets_no_expression_command() {
    // xled takes a bare letter as an address but not inside an expression, so
    // the date conversion has no command; the trim is an s/// and still runs.
    let dir = std::env::temp_dir().join(format!("xray-{}-noname", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("nh.csv");
    std::fs::write(&file, "23/10/2026, x\n1/2/2026,y\n").unwrap();
    let path = file.to_str().unwrap();
    let v = profile_with(&["--json", "--refer", "--header", "0", path]);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(command_for(&v, "D/M/Y").is_null());
    let cmd = command_for(&v, "padded");
    assert!(
        cmd.as_str()
            .unwrap()
            .starts_with(r"xled --no-header 'B s/^\s+|\s+$//g' "),
        "command {cmd:?}"
    );
}

#[test]
fn case_variants_skip_case_sensitive_keys() {
    let v = refer_on(
        "ids.csv",
        "AccountId,Ref,Status\n001A000001abcDE,a1B,Open\n001A000001ABCde,A1b,open\n",
    );
    let cased: Vec<&Value> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "case_variant")
        .collect();
    assert_eq!(cased.len(), 1, "findings {cased:?}");
    assert_eq!(cased[0]["column"], "C");
}

#[test]
fn a_stray_value_in_a_date_column_is_not_a_trapped_number() {
    let v = refer_on("when.csv", "Id,When\n1,2026-10-23\n2,2026-10-24\n3,N/A\n");
    assert!(kinds(&v).contains(&"mixed_type".to_string()));
    assert!(!referrals(&v)
        .iter()
        .any(|r| r["trigger"] == "numbers trapped as text"));
}

#[test]
fn a_dated_time_reads_as_a_date_but_gets_no_command() {
    // date() under a plain date format would skip the cells with a time.
    let v = refer_on(
        "logged.csv",
        "Logged\n10/23/2026 14:30\n10/24/2026 2:30 PM\n10/25/2026\n",
    );
    assert_eq!(column(&v, "A")["class"], "date");
    assert!(kinds(&v).contains(&"non_iso_date".to_string()));
    assert!(command_for(&v, "M/D/Y").is_null());
}

#[test]
fn a_month_first_column_converts_month_first() {
    let v = refer_on("due.csv", "id,due\n1,03/25/2024\n2,04/30/2024\n");
    let cmd = command_for(&v, "due (B)");
    let cmd = cmd.as_str().expect("no command for a proven layout");
    assert!(
        cmd.starts_with("xled '[due] = date([due], \"M/D/YYYY\")' "),
        "command {cmd:?}"
    );
}

#[test]
fn a_cell_missing_from_a_short_row_counts_as_blank() {
    let (stdout, code) = run_piped(
        &["--json"],
        b"id,name,city\n1,Ann,Oslo\n2,Bob\n3\n4,Dee,Rome\n",
    );
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["film"]["ragged_rows"], 2);
    for (letter, nonblank, fill) in [("A", 4, 100), ("B", 3, 75), ("C", 2, 50)] {
        let col = column(&v, letter);
        assert_eq!(col["total"], 4, "column {letter}");
        assert_eq!(col["nonblank"], nonblank, "column {letter}");
        assert_eq!(col["fill_pct"], fill, "column {letter}");
    }
}

#[test]
fn a_ragged_row_is_explained_by_the_way_it_misses_the_width() {
    let ragged = |name: &str, rows: &str| {
        let v = refer_on(name, &format!("id,name,city\n1,Ann,Oslo\n{rows}"));
        let detail = v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["kind"] == "ragged_row")
            .expect("no ragged_row finding")["detail"]
            .as_str()
            .unwrap()
            .to_string();
        let action = referrals(&v)
            .iter()
            .find(|r| r["trigger"].as_str().unwrap().contains("ragged row"))
            .expect("no ragged referral")["action"]
            .as_str()
            .unwrap()
            .to_string();
        (detail, action)
    };

    let (detail, action) = ragged("wide.csv", "2,Bob,Rome,Italy\n");
    assert!(detail.contains("stray commas"), "detail {detail:?}");
    assert!(!detail.contains("missing cells"), "detail {detail:?}");
    assert!(action.contains("stray delimiters"), "action {action:?}");

    // A stray comma adds a field; it cannot be why a row has too few.
    let (detail, action) = ragged("short.csv", "2,Bob\n");
    assert!(detail.contains("missing cells"), "detail {detail:?}");
    assert!(!detail.contains("stray commas"), "detail {detail:?}");
    assert!(action.contains("missing cells"), "action {action:?}");
    assert!(!action.contains("stray delimiters"), "action {action:?}");

    let (detail, action) = ragged("both.csv", "2,Bob\n3,Cy,Rome,Italy\n");
    for cause in ["1 too wide", "1 too short", "stray commas", "missing cells"] {
        assert!(detail.contains(cause), "detail {detail:?} lacks {cause}");
    }
    for repair in ["stray delimiters", "missing cells"] {
        assert!(action.contains(repair), "action {action:?} lacks {repair}");
    }
}

#[test]
fn a_ragged_row_names_the_delimiter_and_counts_its_fields() {
    let detail = |delimiter: &str, rows: &str| {
        let input = format!("id,name,city\n1,Ann,Oslo\n{rows}").replace(',', delimiter);
        let (stdout, code) = run_piped(&["--json", "--delim", delimiter], input.as_bytes());
        assert_eq!(code, 0);
        let v: Value = serde_json::from_str(&stdout).unwrap();
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["kind"] == "ragged_row")
            .expect("no ragged_row finding")["detail"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for (delimiter, name) in [
        (",", "commas"),
        (";", "semicolons"),
        ("\t", "tabs"),
        ("|", "pipes"),
        ("~", "'~'s"),
    ] {
        let detail = detail(delimiter, "2,Bob,Rome,Italy\n");
        assert!(
            detail.contains(&format!("likely stray {name} in an unquoted cell")),
            "detail {detail:?}"
        );
    }
    let one = detail(",", "2\n");
    assert!(one.contains("has 1 field;"), "detail {one:?}");
    let two = detail(",", "2,Bob\n");
    assert!(two.contains("has 2 fields;"), "detail {two:?}");
}

#[test]
fn top_sets_categorical_depth_in_human_and_json_output() {
    let mut input = String::from("kind\n");
    for (letter, count) in ('A'..='L').zip((1..=12).rev()) {
        for _ in 0..count {
            input.push(letter);
            input.push('\n');
        }
    }
    let input = input.as_bytes();

    let (stdout, code) = run_piped(&["--color", "never", "--top", "2"], input);
    assert_eq!(code, 0);
    assert!(
        stdout.contains("A ×12 · B ×11"),
        "unexpected output:\n{stdout}"
    );
    assert!(
        !stdout.contains("C ×10"),
        "top 2 included a third value:\n{stdout}"
    );

    let (stdout, code) = run_piped(&["--json", "--top", "2"], input);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(column(&v, "A")["top"].as_array().unwrap().len(), 2);
    assert_eq!(column(&v, "A")["top"][0]["value"], "A");
    assert_eq!(column(&v, "A")["top"][1]["value"], "B");

    let (stdout, code) = run_piped(&["--json"], input);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(column(&v, "A")["top"].as_array().unwrap().len(), 10);

    let (stdout, code) = run_piped(&["--color", "never"], input);
    assert_eq!(code, 0);
    assert!(stdout.contains("A ×12 · B ×11 · C ×10 · D ×9"));
    assert!(!stdout.contains("E ×8"));

    let (_, code) = run(&["--top", "0", "fixtures/clean/employees.csv"]);
    assert_eq!(code, 2, "--top must reject zero");
}

#[test]
fn a_run_of_blank_columns_folds_in_the_render_and_not_in_the_json() {
    // Ten columns: a key, five sparse, three empty, one constant.
    let mut input = String::from("id,s1,s2,s3,s4,s5,e1,e2,e3,k\n1,a,b,c,d,e,,,,x\n");
    for id in 2..=5 {
        input.push_str(&format!("{id},,,,,,,,,x\n"));
    }
    let (stdout, code) = run_piped(&["--color", "never"], input.as_bytes());
    assert_eq!(code, 0);
    assert!(
        stdout.contains("5 columns are mostly blank — B, C, D, E, F"),
        "output:\n{stdout}"
    );
    assert!(!stdout.contains("s1 (B) is mostly blank"), "{stdout}");
    // Three is few enough to read one by one.
    assert!(stdout.contains("empty column I"), "{stdout}");
    // The fold keeps the count, so the next finding is number 6.
    assert!(stdout.contains("FINDINGS  (9)"), "{stdout}");
    assert!(stdout.contains("   6  · empty column G"), "{stdout}");

    let (stdout, _) = run_piped(&["--json"], input.as_bytes());
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        kinds(&v).iter().filter(|k| *k == "sparse_column").count(),
        5
    );
    assert_eq!(v["verdict"]["total"], 9);
}

#[test]
fn a_long_fold_names_the_first_columns_and_counts_the_rest() {
    let header: Vec<String> = (0..13).map(|i| format!("c{i}")).collect();
    let input = format!(
        "id,{}\n1{}\n2{}\n",
        header.join(","),
        ",".repeat(13),
        ",".repeat(13)
    );
    let (stdout, code) = run_piped(&["--color", "never"], input.as_bytes());
    assert_eq!(code, 0);
    assert!(
        stdout.contains("13 columns are entirely empty — B, C, D, E, F, G, H, I, J, K (+3 more)"),
        "output:\n{stdout}"
    );
}

fn table_details(v: &Value) -> Vec<String> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "multiple_tables")
        .map(|f| f["detail"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_second_header_below_a_blank_row_is_a_stacked_table() {
    let path = "fixtures/messy/stacked_tables.csv";
    let v = profile_with(&["--json", "--refer", path]);
    let details = table_details(&v);
    assert_eq!(details.len(), 1, "details {details:?}");
    assert!(details[0].contains("row 8"), "details {details:?}");
    // Which table to keep is not xray's to decide.
    assert!(command_for(&v, "stacked").is_null());

    // Truly blank lines separate tables as well, a narrower table included,
    // and so does a header that repeats the first one over text columns.
    for input in [
        "Dept,Apps,Cost\nFire,3,10.5\nEMS,4,11.5\n\n\nVendor,Count\nAcme,9\n",
        "Name,Team\nAnn,Red\nBob,Blue\n,\n\nName,Team\nCy,Red\n",
        // A title over the second table, and a header cell that reads as a boolean.
        "Dept,Apps,Cost\nFire,3,10.5\nEMS,4,11.5\n\nSpend,,\nVendor,Count,Rate\nAcme,9,1.5\n",
        "Dept,Apps,Cost\nFire,3,10.5\nEMS,4,11.5\n\n\nNo,Count,Rate\n1,9,1.5\n",
    ] {
        let details = table_details(&refer_on("stack.csv", input));
        assert_eq!(details.len(), 1, "{input:?}: {details:?}");
        assert!(details[0].contains("row 6"), "{input:?}: {details:?}");
    }
}

#[test]
fn a_header_sharing_a_name_starts_a_stacked_table_without_a_blank_row() {
    for input in [
        "Dept,Apps,Cost\nFire,3,10\nVendor,Count,Cost\nAcme,9,1.5\n",
        "Dept,2024,2025\nFire,3,10\nVendor,2024,2025\nAcme,9,1\n",
    ] {
        let details = table_details(&refer_on("adjacent.csv", input));
        assert_eq!(details.len(), 1, "{input:?}: {details:?}");
        assert!(
            details[0].contains("another header at row 3"),
            "{input:?}: {details:?}"
        );
    }
}

#[test]
fn a_stacked_table_can_have_years_as_column_names() {
    for input in [
        "Dept,2024,2025\nFire,3,10\n\nVendor,2024,2025\nAcme,9,1\n",
        "Dept,Apps,Cost\nFire,3,10\n\nVendor,2024,2025\nAcme,9,1\n",
    ] {
        let details = table_details(&refer_on("years.csv", input));
        assert_eq!(details.len(), 1, "{input:?}: {details:?}");
        assert!(
            details[0].contains("another header at row 4"),
            "{input:?}: {details:?}"
        );
    }
}

#[test]
fn data_and_section_titles_do_not_start_a_stacked_table() {
    for input in [
        "Dept,Apps,Cost\nFire,3,10\nAcme,9,1.5\nEMS,4,11\n",
        "Dept,Apps,Cost\nFire,3,10\nContractors,,\nAcme,9,1.5\n",
        "Name,Role,Rate\nAnn,Dev,100\nBob,PM,pending\nCy,Dev,120\n",
        "Name,Rate,Hours\nAnn,100,8\nBob,pending,\nCy,120,9\n",
        "Name,Rate,Hours\nAnn,100,8\nBob,pending,waived\nCy,120,9\n",
        "Task,Start,End\nA,2024-01-02,2024-02-01\nB,on hold,not set\nC,2024-03-01,2024-04-01\n",
        "Subject,Age,Score,Weight\nS1,34,88,70\nS2,refused,absent,missing\nS3,41,90,65\n",
        "Name,Active,Paid\nAnn,Y,N\nBob,N,Y\nCy,1,0\n",
        "Dept,Apps,Cost\nFire,3,10\nAcme,Pending,Review\n\nEMS,4,11\n",
        "Dept,Apps,Cost\nFire,3,10\nAcme,2024,2025\nEMS,4,11\n",
        "Name,Start,End\nAnn,2022,2023\n\nBob,2024,2025\nCy,2025,2026\n",
        "A,B,C\n1,2,3\n\n2023,2024,2025\n4,5,6\n",
    ] {
        let details = table_details(&refer_on("data.csv", input));
        assert!(details.is_empty(), "{input:?}: {details:?}");
    }
}

#[test]
fn a_blank_row_inside_one_table_does_not_make_two() {
    for input in [
        "Name,Role,Rate\nAnn,Dev,100\n,,\nBob,PM,120\n",
        // A sentinel where a number belongs is a value, not a header.
        "Name,Role,Rate\nAnn,Dev,100\n\nSmith,Dev,TBN\nJones,PM,120\n",
        "Name,Rate,Hours\nAnn,100,8\n\nSmith,TBN,TBN\nJones,120,8\n",
        "Name,Team\nAnn,Red\n\nBob,Blue\nCy,Red\n",
        // A section label fills one cell.
        "Name,Role,Rate\nAnn,Dev,100\n\nContractors,,\nBob,PM,120\n",
        "Name,Rate\nAnn,100\n\n\n",
        "Name,Active,Paid\nAnn,Y,N\n\nBob,N,Y\nCy,Y,N\n",
    ] {
        let details = table_details(&refer_on("one.csv", input));
        assert!(details.is_empty(), "{input:?}: {details:?}");
    }
}

#[test]
fn headers_repeated_across_a_blank_column_are_side_by_side_tables() {
    let path = "fixtures/messy/side_by_side.csv";
    let v = profile_with(&["--json", "--refer", path]);
    let details = table_details(&v);
    assert_eq!(details.len(), 1, "details {details:?}");
    assert!(details[0].contains("columns A–C"), "details {details:?}");
    assert!(details[0].contains("E–G"), "details {details:?}");
    assert!(command_for(&v, "side by side").is_null());

    // A blank column between different headers is only a spacer.
    // So is one between two groups of measures that share a key column.
    for input in [
        "a,b,,c,a\n1,2,,3,4\n",
        "Item,Jan,Feb,,Jan,Feb\nx,1,2,,3,4\n",
    ] {
        let details = table_details(&refer_on("spacer.csv", input));
        assert!(details.is_empty(), "{input:?}: {details:?}");
    }
}

#[test]
fn a_cell_holding_a_list_of_values_is_flagged_and_goes_to_xshape() {
    let v = profile_with(&["--json", "--refer", "fixtures/messy/packed_cells.csv"]);
    let detail = finding(&v, "multi_value_cell", "B")["detail"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(detail.contains("2 cells"), "detail {detail:?}");
    assert!(detail.contains("MA-4400⏎MA-4401"), "detail {detail:?}");
    let refer = referrals(&v)
        .iter()
        .find(|r| r["tool"] == "xshape")
        .expect("no xshape referral");
    assert!(refer["trigger"].as_str().unwrap().contains("Contracts (B)"));
    // A second packed column may pair with the first line by line, and
    // exploding one alone would break the pairs.
    assert!(refer["command"].is_null());
}

#[test]
fn a_line_break_in_prose_or_an_address_is_not_a_list() {
    for cell in [
        "Called back.\nWill renew in 2027.",
        "12 Main St\nAustin TX 78701",
        "first draft\nsecond pass",
        "Call the vendor\nSend the form\nClose the ticket",
        "MA-4400\n",
    ] {
        let v = refer_on("prose.csv", &format!("id,note\n1,\"{cell}\"\n2,x\n"));
        assert!(
            !kinds(&v).contains(&"multi_value_cell".to_string()),
            "{cell:?} read as a list"
        );
    }
}

#[test]
fn leftover_escaping_is_flagged() {
    let v = profile_with(&["--json", "--refer", "fixtures/messy/packed_cells.csv"]);
    let detail = finding(&v, "escaped_text", "C")["detail"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(detail.contains("2 cells"), "detail {detail:?}");
    assert!(detail.contains("Terms &amp; pricing"), "detail {detail:?}");
    assert!(command_for(&v, "escaped text").is_null());

    for (cell, flagged) in [
        ("&#x2013;", true),
        ("&#39;", true),
        ("&nbsp;", true),
        ("caf&eacute;", true),
        ("&copy; 2026", true),
        (r"\$500", true),
        // In a regular expression the backslash belongs.
        (r"^a\$", false),
        (r"^\$\d+", false),
        ("AT&T; Verizon", false),
        ("Tom & Jerry", false),
        ("R&D", false),
        ("&#;", false),
        (r"C:\$Recycle.Bin", false),
        (r"\\server\$share", false),
        ("It’s “fine” – really", false),
    ] {
        let v = refer_on("esc.csv", &format!("id,note\n1,{cell}\n2,x\n"));
        assert_eq!(
            kinds(&v).contains(&"escaped_text".to_string()),
            flagged,
            "{cell:?}"
        );
    }
}

#[test]
fn a_file_xled_cannot_read_gets_no_command() {
    let dir = std::env::temp_dir().join(format!("xray-{}-latin1", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("latin1.csv");
    std::fs::write(&file, b"Name,Cost\nCaf\xe9,$20\nBar,$30\n").unwrap();
    let v = profile_with(&["--json", "--refer", file.to_str().unwrap()]);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(kinds(&v).contains(&"non_utf8".to_string()));
    assert!(command_for(&v, "currency text").is_null());
}

#[test]
fn a_count_of_one_is_singular() {
    let (stdout, code) = run_piped(&["--color", "never"], b"a\n1\n");
    assert_eq!(code, 0);
    assert!(stdout.contains("  1 column × 1 row   "), "{stdout}");
    let (stdout, _) = run_piped(&["--color", "never"], b"a,b\n1,2\n3,4\n");
    assert!(stdout.contains("  2 columns × 2 rows   "), "{stdout}");

    let error = |input: &str| {
        let dir = std::env::temp_dir().join(format!("xray-{}-one", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("one.csv");
        std::fs::write(&file, input).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_xray"))
            .args(["--header", "9", file.to_str().unwrap()])
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        String::from_utf8(out.stderr).unwrap()
    };
    assert!(error("a\n").contains("(only 1 row in view)"));
    assert!(error("a\n1\n").contains("(only 2 rows in view)"));
}

#[test]
fn a_repeated_header_is_a_stacked_table_without_a_blank_row() {
    for input in [
        "Dept,Apps,Cost\nFire,3,10\nDept,Apps,Cost\nEMS,9,1\n",
        "Dept,2024,2025\nFire,3,10\nDept,2024,2025\nEMS,9,1\n",
    ] {
        let v = refer_on("pasted.csv", input);
        let details = table_details(&v);
        assert_eq!(details.len(), 1, "{input:?}: {details:?}");
        assert!(
            details[0].contains("row 3 repeats the header"),
            "{input:?}: {details:?}"
        );
        let refer = referrals(&v)
            .iter()
            .find(|r| r["trigger"].as_str().unwrap().contains("stacked"))
            .expect("no stacked referral");
        assert!(refer["action"]
            .as_str()
            .unwrap()
            .contains("repeated header"));
    }
    // One column wide, a repeat is only a value.
    let v = refer_on("single.csv", "Dept\nFire\nDept\n");
    assert!(table_details(&v).is_empty());

    // A repeated header with years isn't evidence for a new header above it.
    let input = "Dept,2024,2025\nFire,3,10\nEMS,Pending,Review\nDept,2024,2025\nParks,4,11\n";
    let details = table_details(&refer_on("repeated.csv", input));
    assert_eq!(details.len(), 1, "{details:?}");
    assert!(
        details[0].contains("row 4 repeats the header"),
        "{details:?}"
    );
}

#[test]
fn month_name_and_year_first_dates_are_dates_with_a_command() {
    for (cells, format) in [
        (["23 Oct 2026", "1 November 2026"], "D MMM YYYY"),
        (["23-Oct-26", "01-NOV-26"], "D-MMM-YY"),
        (["23-Oct-2026", "1-May-2026"], "D-MMM-YYYY"),
        (["Oct 23, 2026", "May 1, 2026"], "MMM D, YYYY"),
        (["Oct 23 2026", "May 1 2026"], "MMM D YYYY"),
        (["2026/10/23", "2026/1/5"], "YYYY/M/D"),
    ] {
        let v = refer_on(
            "named.csv",
            &format!("id,due\n1,\"{}\"\n2,\"{}\"\n", cells[0], cells[1]),
        );
        assert_eq!(column(&v, "B")["class"], "date", "{format}");
        assert_eq!(column(&v, "B")["type"], format!("date · {format}"));
        finding(&v, "non_iso_date", "B");
        let cmd = command_for(&v, "due (B)");
        assert!(
            cmd.as_str()
                .unwrap()
                .contains(&format!("[due] = date([due], \"{format}\")")),
            "{format}: command {cmd:?}"
        );
    }
}

#[test]
fn a_named_date_beside_another_layout_is_mixed() {
    for cells in [
        ["23 Oct 2026", "2026-10-24"],
        ["23 Oct 2026", "2026/10/24"],
        ["23 Oct 2026", "24/10/2026"],
    ] {
        let v = refer_on(
            "mix.csv",
            &format!("id,due\n1,{}\n2,{}\n", cells[0], cells[1]),
        );
        let detail = finding(&v, "mixed_date_format", "B")["detail"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(detail.contains("23 Oct 2026"), "{cells:?}: {detail:?}");
        assert!(command_for(&v, "due (B)").is_null(), "{cells:?}");
    }
    // A time would be lost under a plain date format.
    let v = refer_on("timed.csv", "id,due\n1,23 Oct 2026 14:30\n2,24 Oct 2026\n");
    assert_eq!(column(&v, "B")["class"], "date");
    assert!(command_for(&v, "due (B)").is_null());
}

#[test]
fn text_near_a_date_is_not_a_date() {
    for cell in [
        "31 Feb 2026",
        "2026/13/01",
        "2026/10",
        "Oct 2026",
        "23 Octopus 2026",
        "Sept 5, 2026",
        "1 March",
        "5 may 26",
        "2024.1.5",
        "Mark 5, 2026",
    ] {
        let v = refer_on(
            "near.csv",
            &format!("id,note\n1,\"{cell}\"\n2,\"{cell}\"\n"),
        );
        assert_ne!(column(&v, "B")["class"], "date", "{cell:?}");
    }
}
