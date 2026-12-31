# xray reference

Complete reference for the `xray` CLI. Load this when `SKILL.md` isn't specific enough —
every flag, every column class, the full findings taxonomy, the detection heuristics, and
the `--json` schema. xray reads a delimited file and reports on it; it never writes.

## Invocation and flags

```
xray [OPTIONS] [FILE]
```

`[FILE]` is optional: omit it, or give `-`, and xray profiles stdin instead, reporting the
source as `(stdin)`. A pipe and a file produce an identical profile — the whole input is
read before parsing either way, since the delimiter sniff and the header look-ahead both
re-read the front. A bare `xray` at a terminal, with nothing piped in, is a usage error
rather than a silent wait. Human output goes to stdout; there is no in-place mode and no
output file, because xray does not mutate.

| Flag | Meaning |
|---|---|
| `--refer` | also print the REFERRAL block: which family tool (xled / xshape / xql) treats each finding, named by column, with a runnable command where the repair is unambiguous. Off by default — the profile stands on its own — but an agent should always pass it |
| `--json` | emit the profile as JSON instead of the human render. Always plain (no color). Stable `class` / `kind` / `column` keys for a machine reader |
| `--top <N>` | set the maximum number of frequent values for categorical columns in the human detail and JSON `top` array; positive integer. Without it, existing defaults remain: 4 in the human detail and 10 in JSON |
| `--header <ROW>` | set the header row explicitly, 1-based, counting blank lines as every row number here does. `0` means the file has no header (row 1 is data). Out of range, or a blank line, is an error, not a clamp. Omit to auto-detect a buried header |
| `--no-header` | the family spelling for `--header 0`; giving both is an error |
| `-d`, `--delim <CHAR>` | override the sniffed delimiter; `\t` spells tab |
| `--color <WHEN>` | `auto` (default) colors a terminal and goes plain when piped or read by a program (honors `NO_COLOR`); `always` forces color; `never` forces plain |
| `--install-skill` / `--uninstall-skill` | write this skill into `~/.claude/skills/xray/` (or remove it) and exit; safe to re-run |
| `-V`, `--version` / `-h`, `--help` | standard |

xray exits `0` whether the file is clean or full of findings — it reports, it does not
judge, so a caller must read the verdict rather than the exit status to learn what the
file is. `1` means bad input: an unreadable file, undecodable data, a `--header` past the
last row. `2` means a bad invocation: an unknown flag, a missing argument, contradictory
options.

## The three registers

### FILM — the whole-file shot

Column count × row count (data rows, header excluded), the header row number and how many
preamble rows sit above it, byte size, delimiter (quote-aware sniff, not char-counting),
encoding (`utf-8` or `non-utf-8` — a non-UTF-8 file is decoded lossily so the profile
still runs), BOM presence, and line endings (`LF`, `CRLF`, or `mixed`, counted over every
record terminator; a newline inside a quoted cell is data and does not count).

### READING — one row per column

| Field | Meaning |
|---|---|
| `col` | spreadsheet letter (A, B, … past Z: AA, AB) |
| `header` | the header text, or `‹blank›` |
| `type` | the resolved class label (see below), e.g. `text · leading-0`, `int · MIXED` |
| `fill` | percent of rows non-blank |
| `distinct` | distinct non-blank values (exact up to the cardinality cap of 10 000, then `N+`) |
| `detail` | example values, a `· unique key` tag for a candidate key, and any `!`-flag |

A **candidate key** (every value distinct and present across all data rows) is surfaced
here as `· unique key` context — it is *not* a finding, because it is good news.

### FINDINGS — the ranked problem list

Ordered by group severity, most severe first, discovery order preserved within a group.
The header line tallies the groups, e.g. `FINDINGS  (7)   2 correctness · 4 type safety ·
1 structure`. A clean file prints `FINDINGS  (0)   clean — nothing flagged`.

Glyphs: `!` for correctness and type-safety items (they will corrupt data), `·` for
structure notes (shape smells).

Four or more sparse, empty or spacer columns share one line that lists them and counts as
that many in the numbering, so a wide file keeps its other findings in sight. `--json`
still has one entry per column.

### REFERRAL — opt-in hand-off (`--refer` only)

Hands each hazard to the treating tool, naming the column it is about. Empty when there
is nothing to hand off.

| Trigger | Tool | Action | Command |
|---|---|---|---|
| preamble rows above the header | xled | read with `--no-header`, crop, promote the header row | `xled --no-header '4:$ crop` ⏎ `1 header' file.csv` |
| *n* tables stacked, or side by side | xled | crop to one table at a time, then profile each; where the stack is only the first header repeated, drop the repeated rows | — |
| pre-aggregated row *n* | xled | crop past the summary line before aggregating | — |
| *n* ragged rows | xled | repair the stray delimiters (rows too wide) or restore the missing cells (rows too short); later addresses depend on the width | — |
| *col* is currency text | xled | strip the formatting before any math | `xled '[col] s/[$,]//g' file.csv`, when every comma groups digits; none when one may be a decimal mark (`99,50`), where the action is to confirm that first |
| *col* is written with decimal commas | xled | drop the thousands separators and turn the comma into a point | `xled '[col] s/[^0-9,+-]//g` ⏎ `[col] s/,/./' file.csv`, when every cell is a number; none when stray values such as `n/a` would be emptied |
| *col* is D/M/Y dates (or M/D/Y, `D MMM YYYY`, `YYYY/M/D` and the like) | xled | convert to ISO with `date()` under that layout | `xled '[col] = date([col], "D/M/YYYY")' file.csv`, when one layout, one separator and one year width read every cell, none carries a time, and the column has a name |
| *col* reads D/M or M/D | xled | confirm the layout at the source, then convert with `date()` | — |
| *col* mixes date layouts | xled | separate the layouts first; `date()` reads one at a time | — |
| *cols* padded | xled | trim before any join or comparison | `xled '[col] s/^\s+\|\s+$//g' file.csv`, one line per padded column |
| *cols* case variants | xled | choose the spelling, then normalize | — |
| *cols* escaped text | xled | replace each entity or escape with the character it stands for | — |
| *cols* multi-value cells | xshape | `explode` on the line break, one row per value; columns packed in step pair up line by line, so check for that first | — |
| *cols* stay text | xled | a numeric cast strips the zeros — cast at math time, not in the file | — |
| numbers trapped as text | xql | filter or aggregate once those columns are clean | — |

A command appears only where the repair follows unambiguously from what xray can see. The
blanks are not gaps waiting to be filled: which boolean spelling wins, what a duplicate
header becomes, and whether a sparse column is merged cells or optional data are decisions
the profiler is not entitled to make, and a plausible guess that happens to run is worse
than silence.

Commands read rather than write — no `-i`. xray never changes a byte and does not hand
over something that changes one by proxy; the preview is where the transform gets checked.

Every command reads the table xray read. It carries `-d` when the delimiter is not the
one xled assumes from the file name (comma, or tab for a `.tsv`), and `--no-header` when
the header is not on row 1. Over a buried header, each column command begins with the same
crop and promotion, so the column it names exists by the time it runs. The crop runs to the
last row and discards only the preamble; a total row below the table is left for its own
referral. A script of more than one line spans lines inside its quotes (⏎ above), since
xled does not take `;` between commands.

Column addressing is the bracketed header name, spelled as the file has it, falling back
to the spreadsheet letter when the header is blank or holds a `]` or a line break. xled
takes a letter as an address but not inside an expression, so a command that needs one
(the date conversion) is omitted for such a column. A quote in the name is escaped for the shell.
The file path is shell-quoted when it needs it, and the command is omitted entirely for
piped stdin, where there is no file to name. A file that is not UTF-8 gets no
commands either, because xled will not read it.

## Column classes

The classifier is **stringly-typed**: a value stays text until it is unambiguously not.
The `class` (the stable JSON value) and its human label:

| class | label | What it is |
|---|---|---|
| `empty` | `empty` | no non-blank values; a spacer if the header is also blank |
| `leading_zero` | `text · leading-0` | all-digit values with a significant leading zero — flagged `keep as text` (a cast strips the zeros) |
| `long_id` | `text · long-id` | an all-digit run of 16+ digits — exceeds exact numeric range, so it stays text and reports null min/max |
| `scientific` | `text · e-notation` | `1.23E+15`: what Excel makes of a long number on export. It parses as a float, which is the trap — the dropped digits are not in the file. Flagged `digits lost`, null min/max |
| `currency` | `text · currency` | `$` and thousands-comma money — text until de-currencied; may flag `float-noise` |
| `decimal_comma` | `text · decimal comma` (or `text · decimal comma · MIXED`) | numbers with a decimal comma, with dots or spaces between thousands and a currency sign or code at either end (`1.234,50 €`). See the rule below; null min/max |
| `bool` | `bool` (or `bool · mixed-repr`, `bool · MIXED`) | boolean-valued; `mixed-repr` when more than one spelling family appears (Y/N vs yes/no vs true/false); `MIXED` when stray non-boolean values (`NA`, `Unknown`) contaminate the column |
| `date` | `date` (or `date · D/M/Y`, `date · M/D/Y`, `date · D/M or M/D`, `date · D MMM YYYY` and other single-reading layouts, `date · mixed layouts`, plus `· MIXED`) | ISO dates (`2026-10-23`), or day/month dates with a trailing year (`23/10/2026`, `5.3.2026`, `1-2-2026`; a two-digit year only after `/`), or dates that spell the month or put the year first (`23 Oct 2026`, `23-Oct-26`, `Oct 23, 2026`, `2026/10/23`), each optionally followed by a time. The day has to exist in its month, 29 February only in a leap year, so `31/02/2026` or `2025-02-29` counts as text. The layout comes from the cells: a first part over 12 proves day-first, a second part over 12 proves month-first, neither leaves it ambiguous. `MIXED` when stray non-date values contaminate the column |
| `int` | `int` (or `int · MIXED`) | integers; `MIXED` when a few non-numeric values (`n/a`, a lone `$5`) contaminate the column |
| `decimal` | `decimal` (or `decimal · MIXED`) | real numbers; `MIXED` as for `int` |
| `categorical` | `text · categorical` | low-cardinality text; detail shows the top values with counts, up to `--top` (default 4 in the human render) |
| `text` | `text` | free text |

A decimal comma is read from evidence. `1.234,50` or `99,50 €` proves it in any file, and
`99,50` proves it in a file whose delimiter is not a comma. One column that proves it
settles the file's other columns, so `1.234` beside such a column is 1234, not 1.234. A
column with a decimal point in any cell (`12.5`, `1,200.50`) is never read this way. With
no proof in the file, `1.234` reads as `decimal` and `1,234` as `currency`.

## Findings taxonomy

Every finding kind, its group, and its stable JSON `kind`. Correctness and type-safety
render with `!`; structure with `·`.

**Correctness** (the data is wrong; row-level):

| kind | Fires when |
|---|---|
| `no_data` | the input is empty, or a header with nothing under it. Pre-empts every other finding: with no rows there is nothing else to say |
| `non_utf8` | bytes that are not valid UTF-8 (shown as �); usually a Windows-1252 export — transcode before anything reads it |
| `buried_header` | a preamble/title block sits above the real header row |
| `ragged_row` | a row's field count differs from the table width (too wide: usually a stray delimiter in an unquoted cell; too short: missing cells or a line break in an unquoted cell) |
| `multiple_tables` | the file holds more than one table. Stacked: the first header repeated further down, or a different header with values under its names, either below a blank row or sharing a column name with the first. Side by side: headers that repeat across a blank column, the leading one included. Every column figure mixes the tables until they are separated |
| `total_row` | a pre-aggregated summary line — not data: a row labeled `Total` (or `Subtotal`, `Grand total`, `Summe`, `Gesamt`) with only numbers after the label, or a nearly blank row with a number and nothing in the first column |

**Type safety** (a naïve cast, parse or comparison will corrupt or miss a value; column-scoped):

| kind | Fires when |
|---|---|
| `leading_zero` | leading-zero text — a numeric cast strips the zeros |
| `long_id` | a 16+-digit numeric ID — exceeds exact number range, keep as text |
| `scientific_notation` | values in E-notation — Excel's export form for a long number; an ID here is unrecoverable |
| `currency_text` | `$`/comma currency (optionally plus float-precision noise) — de-currency before math. Names a cell such as `99,50` or `1.234,56` when its comma may be a decimal mark, which stripping would corrupt |
| `decimal_comma` | numbers written with a decimal comma, or with dots between thousands in a file that uses decimal commas — a cast rejects them or reads `1.234` a thousand times too small |
| `mixed_type` | a numeric-dominant column with stray non-numeric values (`num()` skips them), a date column with stray non-date values, or a boolean-dominant column with stray non-boolean sentinels |
| `mixed_bool` | a boolean column mixing spelling families — normalize before logic |
| `case_variant` | a text column holding values that differ only in case (`Active` / `active`), padding set aside — a group-by or join splits them. An id-named column and a value holding a digit are left out, since case-sensitive keys differ by case on purpose |
| `whitespace_pad` | values with leading or trailing whitespace, any class — an equality test or join misses them |
| `escaped_text` | cells holding HTML entities (`&amp;`, `&#39;`) or a backslash before a quote or a dollar amount (`\$500`) — the text will not match its clean spelling. Curly quotes and dashes are ordinary text and do not count |
| `non_iso_date` | day/month dates in a proven order, where a reader assuming the other order swaps day and month or rejects the cell; or dates that spell the month or put the year first, which a reader expecting ISO rejects or keeps as text |
| `ambiguous_date` | day/month dates where no part is over 12, so every value reads both ways — confirm the layout at the source |
| `mixed_date_format` | more than one layout in a column, or cells proving both orders — usually two sources merged |

**Structure** (shape smells; column-scoped unless noted):

| kind | Fires when |
|---|---|
| `bom` | a UTF-8 byte-order mark before the header (row-level); xray strips it, a naïve reader glues U+FEFF onto column A's name |
| `mixed_line_endings` | some records end CRLF and some LF (row-level); a line-based tool sees a stray carriage return on some rows |
| `empty_column` | a named column that is entirely empty |
| `spacer_column` | a blank-header column that is entirely empty |
| `constant_column` | one value repeated across every non-blank row |
| `duplicate_key` | an id-like column that is *near*-unique (≥90 % distinct) but has a few duplicates — a key with stray dups |
| `multi_value_cell` | cells with several values on separate lines (contract numbers, prices): every line short and the same shape, with a number in it or a word or two on each of three or more lines. Wrapped prose and addresses do not count |
| `sparse_column` | fill between 1 % and 40 % — mostly blank |
| `duplicate_header` | a header name repeats an earlier column's |

Notes on the heuristics: `duplicate_key` deliberately fires only on near-unique columns,
so a low-cardinality reference column (a repeating category that happens to end in `id`)
is *not* flagged as a broken key. A candidate key (fully unique) is reported in the
READING as `· unique key`, not as a finding.

## The `--json` schema

Top-level keys: `xray` (the version that wrote the profile), `file`, `film`, `reading`,
`findings`, `verdict` (and `referral` only with `--refer`).

```
xray:    "<version>"
film:    { columns, rows, bytes, delimiter, encoding, bom, line_endings,
           header_row, preamble, ragged_rows }
reading: [ { letter, header, type, class, fill_pct, nonblank, total, distinct,
             distinct_capped, candidate_key, flag, min, max, examples, top } ]
findings:[ { group, severity, kind, column, subject, detail } ]
verdict: { clean, total, worst, counts: { correctness, type_safety, structure },
           summary }
referral:[ { trigger, tool, action, command } ]           (only with --refer;
                                                           command is null unless the
                                                           repair is unambiguous)
```

A machine reader should branch on the stable `class` (reading) and `kind` (findings)
values, not on the prose `type`/`detail`/`subject` strings. The same rule governs the
verdict: read `clean`, `worst`, and `counts`, and leave `summary` (the sentence the
human render prints) to a person. `group` is the snake-case key `correctness`,
`type_safety`, or `structure`; `severity` collapses those three to the two levels the
render draws as `!` and `·` — `warn` for correctness and type safety, `note` for
structure. `worst` is the most severe group that actually fired, or `null` on a clean
file. `column` is the column letter
a finding is scoped to, or `null` for a row-level (correctness) finding. `min`/`max` are
`null` for any non-numeric class (including `long_id`, which is numeric-looking but kept
as text). `top` is populated only for the `categorical` class and contains up to
`--top` entries (10 by default).

## Crosswalk from qsv and csvstat

An agent that would reach for qsv or csvstat finds the same answers in one profile, at
these `--json` locations.

| Idiom | `--json` location |
|---|---|
| `qsv headers`, `csvcut -n` | `reading[].letter`, `reading[].header`, `film.columns` |
| `qsv stats`, `csvstat` | `reading[]`: `class`, `fill_pct`, `nonblank`, `total`, `distinct`, `min`, `max`, `examples` |
| `qsv frequency`, `csvstat --freq` | `reading[].top`, for the `categorical` class |

## What stays stable

The JSON keys above, the `class` and `kind` vocabularies, the `group` and `severity`
values, and the exit codes are the contract. Within a major version they are only
ever added to: a new class or kind may appear in a minor release, and nothing is renamed
or removed. The prose fields — `type`, `detail`, `subject`, `summary`, and the whole human
render — may be reworded in any release, which is why a machine reader branches on the
stable values and not on them. `xray` at the root says which version wrote the profile,
so a reader can tell a kind that is absent because the file is clean from one the build
did not know.

## What xray does not do

No writing, no in-place edit, no output file — cleaning is xled's job. No query,
aggregate, group, sort, or row filter — that is xql. No pivot or unpivot — that is xshape.
No join — that is a SQL engine such as DuckDB. xray reads and reports; the `--refer`
block names where to go next.
