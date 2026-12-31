---
name: xray
description: >-
  Profile a CSV/DSV read-only with `xray` — the first move on any delimited file you have
  not seen before, and the diagnostic step in the tabular family. Run it before the edit or
  the query, not only when profiling is the whole request. Fires on the complaint as well as
  the diagnosis: "why won't this import", "the row counts don't match", "Excel mangled this",
  "the numbers won't add up", "what's even in this file", "this export looks wrong". It
  reports what the file is (shape, delimiter, encoding, a buried header under a title block),
  what each column holds (type, fill, cardinality — stringly-typed, so leading zeros and
  16+-digit IDs stay text, not numbers), and what will bite a later step (ragged rows,
  pre-aggregated total rows, currency trapped as text, mixed types, duplicate keys, padded
  or case-split values, dates a parser will misread). With
  `--refer` it names the sibling that treats each hazard and writes the command where the
  repair is unambiguous. Better than `head`/`cat` or a pandas `df.info()`: it parses quotes
  and embedded commas correctly and ranks hazards rather than listing statistics. Read-only —
  it never changes a byte. Not for fixing values (xled), reshaping (xshape), or querying (xql).
---

# xray — a read-only profiler for tabular data

`xray` reads a CSV or DSV in one pass and tells you three things: **what the file is**,
**what each column holds**, and **what will break the next step**. It is the *look
before you touch* tool — the diagnostic that runs before you clean with [xled](https://github.com/excelano/xled)
or query with [xql](https://github.com/excelano/xql). Think of the mental model as
diagnostic imaging: a **film** of the whole file, a **reading** of each column, and a
ranked list of **findings**. It never writes.

The authoritative sources for xray's behavior are the binary itself (`xray --help`) and
the [README](https://github.com/excelano/xray/blob/main/README.md); if anything here
conflicts with them, they win. If a flag or section described here is missing from
`xray --help`, the installed copy predates it: upgrade with `sudo apt install
--only-upgrade xray` (Debian/Ubuntu), `winget upgrade Excelano.xray` (Windows), or
`cargo install x-ray` (crates.io).

## The family, and the one rule that places xray

The family's tools work over the same delimited file, split by *what changes*:

- **xray observes** — profiles the file, reports hazards, changes nothing.
- **xled edits** — rewrites *cell values* in place (strip currency, restore leading
  zeros, compute a column, crop junk, promote a buried header).
- **[xshape](https://github.com/excelano/xshape) reshapes** — changes the grid's
  *geometry* and never a value (unpivot a wide export, pivot, transpose, split a column,
  explode a delimited cell, merge columns).
- **xql queries** — set-level questions over the row *set* (filter, aggregate, group,
  sort, dedupe) in a SQL-shaped query language.

A join, which needs a second table, goes to a SQL engine such as DuckDB, and converting
between office formats goes to this2that.

xray is where you **start** on a file you don't yet trust. It produces no output file and
takes no destructive action; its job is to tell you which sibling to reach for, and why. When you already know the file, skip it.

## Running it

**Always pass `--refer`.** It is off by default because a person reading their own file
already knows the family and does not need to be told where xled is. You are not that
reader: the referral block is how you learn which sibling treats each hazard, and for the
cases with one unambiguous repair it hands you the command already written against this
file's name and headers. Running without it throws that away and leaves you guessing at
addressing you could have been given.

```sh
xray --refer file.csv         # the default invocation for an agent
xray file.csv                 # profile only: film, reading, findings
… | xray --refer              # piped data (`xray -` spells stdin explicitly)
xray --json --refer file.csv  # the same profile as structured JSON (for a program)
xray --header 3 file.csv      # force row 3 as the header (0 = no header)
xray --no-header file.csv     # the first row is data, not a header
xray -d '|' file.csv          # force the delimiter when the sniff misreads it
xray --color never file.csv   # plain output (auto-off when piped anyway)
```

xray reads a **file argument or stdin** — omit the file, or give `-`, to profile piped
data (reported as `(stdin)`). Human output goes to stdout; it is safe to redirect or
pipe. There is **no in-place flag and no write path** — by design, there is nothing for
xray to write.

The full flag table and the exit codes are in `reference.md`.

## The three registers (what the output means)

**FILM** — the whole-file shot: column count × row count, which row is the header (and
how much preamble sits above it), byte size, delimiter, encoding, BOM, line endings.

**READING** — one row per column: its letter, header, resolved **type**, **fill %**,
**distinct** count, and a **detail** cell with example values and any flag. The type is
*stringly-typed* (see below), so an ID column reads as `text · leading-0` with a `! keep
as text` flag, not as a number. A column whose values are all distinct and cover every
row is tagged `· unique key` — useful context, not a problem.

**FINDINGS** — the ranked problem list, most severe first, in three groups: `correctness`
(the data is wrong: no data rows, a non-UTF-8 file, ragged rows, pre-aggregated total
rows, a buried header, several tables in one file) → `type safety` (a value will be
corrupted or missed by a naïve cast, parse or comparison: leading-zero text, 16+-digit
IDs, E-notation, currency text, mixed types, mixed boolean spellings, padded values, case
variants, leftover HTML or backslash escaping, non-ISO, ambiguous or mixed date layouts) →
`structure` (shape smells: a BOM, mixed line endings, empty/spacer columns, constant
columns, duplicate keys, multi-value cells, sparse columns, duplicate headers).
Correctness and type-safety items are marked `!`; structure notes are marked `·`. A clean
file prints `FINDINGS  (0)   clean — nothing flagged`.

**REFERRAL** (only with `--refer`) — hands each hazard to the sibling that treats it,
naming the column it is about: preamble, stacked tables, pre-aggregated and ragged rows →
xled; currency text, dates, padding and case variants → xled; multi-value cells → xshape;
leading-zero and long-ID columns → xled, where the right move is to leave them alone;
numbers trapped as text → xql once those columns are clean.

Where the repair is a single unambiguous invocation, the referral prints **the command**
on the line beneath it, already addressed to this file's name and headers:

```
FY25 Spend ($) (E) is currency text → xled   strip the formatting before any math
    xled '[FY25 Spend ($)] s/[$,]//g' vendor_spend.csv
```

Run it as given. The bracket addressing is what survives a header carrying spaces, parens
or a `$`, which is where hand-written addressing usually goes wrong.

Most referrals carry no command, and that is deliberate rather than unfinished. xray emits
one only where the fix follows from what it can see. Which boolean spelling should win,
what a duplicate header ought to become, whether a sparse column is merged cells or
genuinely optional data — those are yours to decide, and a profiler guessing at them would
produce a command that runs and is wrong. Read the prose and write the command yourself.

The commands **read rather than write**: there is no `-i`, so you see the transform before
it touches anything. Add `-i` once the preview is right.

## The type model (the part that matters)

xray classifies **stringly** — a value stays text until it is unambiguously not — because
that is the discipline xled and xql rely on. The consequences to internalize:

- **Leading zeros stay text.** `0012`, a zip like `02139`, an account number — reported
  as `text · leading-0` with `keep as text`, never as an integer. A numeric cast would
  strip the zeros.
- **Long all-digit IDs stay text.** A run of 16+ digits (Snowflake/BIGINT-style) is
  `text · long-id`: it exceeds exact numeric range, so xray refuses to treat it as a
  number and reports its min/max as null. Keep it as text.
- **E-notation is lost digits.** `1.23E+15` is what Excel makes of a long number on
  export; it parses as a float, which is the trap. xray reads it as `text · e-notation`
  and flags `digits lost` — if it was an ID, the file no longer holds it.
- **A date's layout is read from evidence, never guessed.** `2026-10-23` is ISO and reads
  `date`. A slash date is `D/M/Y` only when some cell's first part is over 12
  (`23/10/2026`), and `M/D/Y` only when a second part is. When no cell settles it, the
  column reads `date · D/M or M/D` and the finding says to confirm the layout at the
  source; xled refuses to guess the same question. A date that spells its month
  (`23-Oct-26`) or puts the year first (`2026/10/23`) reads one way and is only not ISO.

Currency (`$1,200.00`) is reported as `text · currency`, not a number — the `$` and
thousands commas make it a string until xled strips them. European numbers (`1.234,50`)
read as `text · decimal comma`, and in a file that has them `1.234` means 1234. In a
comma-separated file, `99,50` alone stays `text · currency` with no command: confirm that
the comma is a decimal mark first, because removing it turns `99,50` into `9950`. When xray
flags float-precision noise (`449.29999999999995`), that is an already-damaged value, not
xray's rounding.

## Worked reading

```sh
# profile an unfamiliar export first — what is it, and what will bite?
xray --refer vendor_spend.csv
#   → FILM: 8 cols × 10 rows, header row 1
#   → READING flags column B leading-0, E currency+float-noise, F mixed, G mixed-bool
#   → FINDINGS: ragged row 11, total row 10, then the type-safety items
#   → REFERRAL: the sibling for each hazard, and for the currency column the
#     command to run — xled '[FY25 Spend ($)] s/[$,]//g' vendor_spend.csv
# now you know the order: repair the rows, strip the currency, then query with xql.

# a title block above the real header? force it, or let auto-detect try
xray --header 4 quarterly_report.csv

# feed the profile to a script (stable class/kind/column keys; no color)
xray --json vendor_spend.csv | jq '.findings[] | select(.group=="correctness")'

# confirm a file is clean before trusting it
xray employees.csv        # → FINDINGS (0)  clean — nothing flagged
```

## When to stop and switch

xray never fixes and never queries — it points. Once you know what's wrong:

- **Fixing values** — strip the currency, restore the zeros, crop the total row, promote
  the buried header, compute a column → **xled** (`skills/xled`).
- **Reshaping the grid** — unpivot a wide export, pivot, transpose, split a column,
  explode a delimited cell, merge columns → **xshape** (`skills/xshape`).
- **Querying the row set** — group, aggregate, sort, dedupe, filter rows in or out
  → **xql** (`skills/xql`).
- **Joining tables** — a second table → a SQL engine such as DuckDB.
- **Converting between office formats** → **this2that**.

If you catch yourself wanting xray to *change* the file or *answer a question about the
rows*, that's the signal to hand off. xray's job ends at the diagnosis.

See `reference.md` in this directory for the full flag list, every column class, the
complete findings taxonomy with its groups and glyphs, the detection heuristics, and the
`--json` schema.
