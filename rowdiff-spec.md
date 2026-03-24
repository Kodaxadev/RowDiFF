# rowdiff — Hardened Product Specification (2026)

> This document supersedes the draft spec. Every section has been corrected,
> extended, or stress-tested. Changes from the draft are marked **[CORRECTED]**
> or **[NEW]** inline. Read the delta notes before handing this to any code generator.

---

## Part 1 — The Problem (unchanged, solid)

Data engineers are versioning CSVs in Git. Not because it's good — because it's
already there. The pain hits hardest at three moments:

- **PR review** — GitHub renders a CSV change as a wall of line diffs. A
  reordered column makes every single row look changed.
- **Merge conflict** — Git's line-based merge leaves half the file with
  `<<<<<<< HEAD` markers, corrupting data.
- **Audit trail** — "What changed in this dataset between last Tuesday and the
  deploy?" requires manual diffing.

The existing market splits into two camps neither of which helps:

- **Generic diff tools** (WinMerge, Beyond Compare) — text-aware, not
  data-aware.
- **"Git for data" platforms** (Dolt, LakeFS, DVC) — require migrating your
  entire storage model.

Neither camp owns the `gitattributes` driver slot. That integration point is
wide open.

---

## Part 2 — Competitive Landscape (corrected)

**[CORRECTED]** The draft claimed "no real competition." That's wrong and will
get you laughed out of investor meetings. Know the field accurately.

### Actual competitors

| Tool | Key-diff | Rename | Type drift | Git-native | Merge | Stats |
|---|---|---|---|---|---|---|
| `git diff` (raw) | ❌ | ❌ | ❌ | ✅ | ✅ | ❌ |
| `csv-diff` (Willison) | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| `pycel` / `xlcalculator` | N/A | N/A | N/A | ❌ | ❌ | ❌ |
| Datablist CSV Diff | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| Dolt | ✅ | ❌ | ✅ | ✅ | ✅ | ❌ |
| **rowdiff** | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |

### Why Coherent Spark is NOT your direct competitor

The draft positioned Coherent Spark as a direct threat. It isn't — it's a
different product in a different market. Coherent Spark converts Excel
spreadsheets into hosted executable APIs, targeting insurance actuaries and
banking risk teams. It requires hosting your model on their platform, has an
enterprise sales cycle, and has no CLI or `gitattributes` integration.

`rowdiff` targets data engineers who already live in Git and want to stay there.
These audiences don't overlap much. Mention Coherent Spark only when selling to
fintech teams who also use Excel models — even then, you're solving a different
problem.

### Dolt is your only serious overlap

Dolt is the one competitor with real feature parity *in theory*, but it requires
migrating to their storage format. You can't use Dolt on an existing repo without
committing to their database model. `rowdiff` installs in 30 seconds via
`.gitattributes`. That zero-migration moat is durable because Dolt's entire
business model depends on keeping their storage format.

---

## Part 3 — Technical Architecture (corrected)

### 3.1 Module Structure

```
rowdiff/
├── src/
│   ├── types.rs           # All shared types, enums, structs (build first)
│   ├── config.rs          # .rowdiff.yml parsing (serde_yaml)
│   ├── parser/
│   │   ├── mod.rs
│   │   ├── csv.rs         # Streaming CSV parser (csv crate, NOT polars)
│   │   └── detect.rs      # BOM, line ending, delimiter detection
│   ├── indexer/
│   │   ├── mod.rs
│   │   ├── sqlite.rs      # B-tree indexed SQLite tables [CORRECTED: not FTS]
│   │   └── pk.rs          # PK detection algorithm with thresholds
│   ├── differ/
│   │   ├── mod.rs
│   │   ├── schema.rs      # Phase 1: column-level diff
│   │   ├── rows.rs        # Phase 2: key-based row matching
│   │   └── values.rs      # Phase 3: cell-level type-aware diff
│   ├── stats/
│   │   └── summary.rs     # Statistical summary (uses Polars Series)
│   ├── merger/
│   │   ├── mod.rs
│   │   ├── strategies.rs  # pk-wins, interleave, last-write-wins
│   │   └── semantic.rs    # delta vs cumulative column enforcement [NEW]
│   ├── reporter/
│   │   ├── mod.rs
│   │   ├── terminal.rs    # Colored terminal output
│   │   ├── json.rs        # --format=json
│   │   └── html.rs        # --format=html
│   ├── git/
│   │   ├── mod.rs
│   │   ├── diff_driver.rs # git-diff shim
│   │   └── merge_driver.rs # git-merge shim with 3-way edge cases
│   └── main.rs            # CLI entry point (clap)
├── tests/
│   ├── fixtures/          # 6 canonical CSV fixtures
│   └── integration/       # assert_cmd test suite
└── Cargo.toml
```

### 3.2 Dependency Choices (corrected)

**[CORRECTED]** The draft said "zero-copy CSV parser wrapping polars/arrow2."
That phrase is imprecise in two ways:

1. **Polars and arrow2 are not alternatives to each other** — Polars is a
   DataFrame library; arrow2 was a lower-level Arrow memory implementation.
   Listing them together as interchangeable is wrong.

2. **arrow2 is effectively unmaintained.** Its author (jorgecarleitao) moved to
   Polars core development. In 2026, use either the `arrow` crate from the Apache
   Arrow project, or just use Polars directly. Do not depend on `arrow2`.

**Correct dependency plan:**

| Layer | Crate | Reason |
|---|---|---|
| CSV streaming | `csv` (BurntSushi) | Battle-tested, handles BOM/CRLF/quoted fields, true streaming, no schema overhead |
| Statistical summary | `polars` (lazy mode) | Best-in-class for descriptive stats on large numeric columns; LazyFrame avoids full load |
| SQLite indexing | `rusqlite` | Mature, well-documented, no ORM overhead |
| CLI | `clap` v4 | Derive macros, good UX defaults |
| Config parsing | `serde` + `serde_yaml` | Standard |
| Similarity scoring | `strsim` | Levenshtein + Jaro-Winkler, no need to roll your own |
| Testing | `assert_cmd` + `predicates` | Integration test assertions on CLI output |
| Hashing | `xxhash-rust` | Fast row content hashing for fallback key |

**Why `csv` crate for parsing instead of Polars:** When diffing, you need to
control exactly how rows stream through memory. Polars' DataFrame model wants to
own the data layout. For the indexer pass (loading into SQLite), streaming with
the `csv` crate and batching inserts is more predictable. Polars' LazyFrame is
brought in only for the stats summary pass, where its vectorized aggregations
genuinely earn their keep.

### 3.3 SQLite Indexer Schema (corrected)

**[CORRECTED]** The draft described the indexer as "SQLite FTS." FTS (Full-Text
Search) is a SQLite module for tokenizing and ranking text content — think
search engines. It has nothing to do with cardinality detection or row JOIN
matching. Using FTS here is a category error that would produce a non-functional
indexer.

**Correct approach:**

```sql
-- For each file being diffed, create a temp table with B-tree index on PK col(s).
-- Use WITHOUT ROWID for pure PK lookup tables (no hidden rowid overhead).

CREATE TEMPORARY TABLE file_a (
    __rowdiff_key TEXT NOT NULL,   -- serialized PK value(s)
    __rowdiff_hash TEXT NOT NULL,  -- xxhash of full row content
    __rowdiff_rownum INTEGER,      -- original row number for diagnostics
    -- all original columns stored as TEXT (type coercion happens in Phase 3)
    PRIMARY KEY (__rowdiff_key)
) WITHOUT ROWID;

CREATE TEMPORARY TABLE file_b (
    __rowdiff_key TEXT NOT NULL,
    __rowdiff_hash TEXT NOT NULL,
    __rowdiff_rownum INTEGER,
    PRIMARY KEY (__rowdiff_key)
) WITHOUT ROWID;

-- Row diff via outer join:
-- Rows only in A → deleted
-- Rows only in B → added
-- Rows in both where hash differs → modified
-- Rows in both where hash matches → unchanged

SELECT
    COALESCE(a.__rowdiff_key, b.__rowdiff_key) AS key,
    CASE
        WHEN a.__rowdiff_key IS NULL THEN 'added'
        WHEN b.__rowdiff_key IS NULL THEN 'deleted'
        WHEN a.__rowdiff_hash != b.__rowdiff_hash THEN 'modified'
        ELSE 'unchanged'
    END AS status
FROM file_a a
FULL OUTER JOIN file_b b ON a.__rowdiff_key = b.__rowdiff_key;
```

**Performance notes:**
- SQLite's `WITHOUT ROWID` tables use the PK as the B-tree key directly.
  For single-column string PKs this is significantly faster than a rowid table
  with a secondary index.
- For composite PKs, serialize as `col1||'\x1F'||col2` (using ASCII Unit
  Separator as delimiter — safe because it never appears in real data).
- Batch inserts in transactions of 10,000 rows for optimal write throughput.
- At 1M rows, expect ~8–12 seconds on an M-class Mac. At 10M rows, expect
  80–120 seconds. Document this; don't pretend it's instant.

### 3.4 PK Detection Algorithm (corrected and fully specified)

**[NEW]** The draft said "find the column(s) with the highest cardinality that
never repeat." This breaks silently on dirty real-world data. Here is the full
algorithm:

```
PK_UNIQUENESS_THRESHOLD = 0.98   # configurable in .rowdiff.yml
PK_MAX_NULL_RATIO       = 0.00   # PKs cannot have nulls (strict)
PK_NAME_BONUS           = 0.02   # boost score if column name contains "id"
PK_NUMERIC_BONUS        = 0.01   # boost score for numeric columns (less collision risk)

Algorithm:
  1. Sample min(total_rows, 50_000) rows for speed on huge files.
  2. For each column c:
       null_ratio = null_count(c) / sample_size
       if null_ratio > PK_MAX_NULL_RATIO: discard c entirely
       cardinality_ratio = unique_count(c) / sample_size
       if cardinality_ratio < PK_UNIQUENESS_THRESHOLD: discard c
       score(c) = cardinality_ratio
                + (PK_NAME_BONUS if "id" in lower(c.name) else 0)
                + (PK_NUMERIC_BONUS if c.inferred_type == integer|float else 0)
  3. If exactly one column remains: use it as PK.
  4. If multiple columns remain: use highest score.
  5. If zero columns remain:
       Try composite PK search (pairs only — no combinatorial explosion):
         For each pair (c1, c2) not already discarded individually due to nulls:
           joint_cardinality = unique_count(c1 + SEP + c2) / sample_size
           if joint_cardinality >= PK_UNIQUENESS_THRESHOLD: candidate pair
         Take highest joint_cardinality pair if any found.
  6. If no composite pair qualifies: fall back to full-row content hash.
     Emit a WARNING to stderr: "No PK detected; using content hash. Renames
     will appear as delete+add pairs. Specify primary_key in .rowdiff.yml
     to improve accuracy."
  7. If cardinality_ratio >= threshold but < 1.00:
     Emit a WARNING: "Column '{name}' selected as PK but {N} duplicate values
     found in sample. Results may contain false positives. Consider specifying
     primary_key explicitly."
```

**Why 0.98 and not 1.00:** Real-world data frequently has a small number of
duplicate IDs due to ETL bugs, test rows, or soft-deletes. Requiring 1.00
cardinality would force content-hash fallback on most production CSVs.
The threshold is configurable precisely because different datasets have different
tolerances.

### 3.5 Column Rename Detection

Rename detection runs in Phase 1 before any row comparison. Two signals are
combined:

**Signal 1 — Name similarity (Levenshtein normalized):**

```
name_score = 1.0 - (levenshtein(col_a, col_b) / max(len(col_a), len(col_b)))
```

**Signal 2 — Content correlation (Jaccard on sampled values):**

```
Sample 500 values from col_a and 500 from col_b.
jaccard_score = |intersection| / |union|
```

**Decision table:**

| name_score | jaccard_score | Verdict |
|---|---|---|
| ≥ 0.80 | ≥ 0.70 | **RENAME** (high confidence, auto-report) |
| ≥ 0.50 | ≥ 0.70 | **POSSIBLE RENAME** (content match, name diverged — flag for manual review) |
| < 0.50 | ≥ 0.85 | **POSSIBLE SEMANTIC RENAME** (e.g., `user_id` → `account_number`) — flag with explicit warning |
| any | < 0.40 | **NOT A RENAME** |

The `POSSIBLE SEMANTIC RENAME` case matters. A column where values match
strongly but names don't might indicate a business logic change (field was
reused for a different purpose). This is worse than a rename — it's a silent
data model change. Surface it prominently.

### 3.6 Type Inference Lattice

Sample size: first 1,000 rows + last 100 rows of each column. This is fast and
catches both header-adjacent anomalies and trailing data issues (e.g., summary
rows appended by Excel exports).

Type inference threshold: a column is inferred as type T if ≥ 90% of non-null
values parse as T. The 90% threshold handles dirty data without false negatives.

```
Lattice (widening order, each step is "usually safe"):
  integer → float → string

Semantic mutations (always FLAG regardless of widening):
  ISO-8601 string → unix epoch integer    (encoding change)
  "true"/"false"  → 1/0                   (encoding change)
  null            → ""                    (nullability collapse)
  ""              → null                  (nullability expansion)
  integer         → float                 (precision risk in financial data)

Type mutation tracking is per-column-pair across the schema diff, not
per-cell. Cell-level type changes within a column are reported as
value mutations under the column's detected type mutation.
```

### 3.7 Statistical Summary

Computed on all rows (not a sample) for modified columns. Uses Polars LazyFrame
to stream computation without loading the full file into memory.

For each numeric column with any modified rows:

```
column: revenue
  before: count=10,420  mean=4.21    stddev=1.08   nulls=3.1%  p5=0.10   p95=8.90   range=[0.10, 892.00]
  after:  count=10,561  mean=8.14    stddev=2.41   nulls=0.0%  range=[0.10, 1204.50]
  Δ:      +93.3% mean shift | stddev +123% | nulls eliminated | 3 new values above previous max
```

**[NEW] Anomaly flags on the summary:**
- Mean shift > 50%: emit `⚠️ SIGNIFICANT SHIFT`
- New values outside previous `[min, max]` range: emit count of outliers
- Null ratio change > 5 percentage points: emit `⚠️ NULLABILITY CHANGE`
- stddev increase > 100%: emit `⚠️ DISTRIBUTION WIDENED`

---

## Part 4 — Merge Strategies (corrected)

### 4.1 The `--strategy=sum` Problem (corrected)

**[CORRECTED]** The draft offered `--strategy=sum` for numeric columns without
guard rails. This is dangerous. If Branch A and Branch B both added a row with
`quantity=5` for the same product key, summing gives `quantity=10`. That's a
silent data corruption — wrong, and undetectable without re-running the original
logic.

**Sum is only semantically valid for delta columns** — columns representing
changes to a quantity, not the quantity itself. Example: `units_sold_delta` is a
delta; `current_stock` is cumulative.

**Fix: require `semantic` annotation before `sum` is permitted.**

In `.rowdiff.yml`:

```yaml
type_overrides:
  quantity:
    type: integer
    semantic: cumulative   # default — represents current state
  units_sold_delta:
    type: integer
    semantic: delta        # represents a change; sum-on-merge is valid
```

`rowdiff` MUST error at merge time if `--strategy=sum` is applied to a column
without `semantic: delta`:

```
ERROR: --strategy=sum applied to column 'quantity' which is marked semantic:cumulative.
Sum-on-merge is only valid for delta columns (semantic: delta).
Did you mean --strategy=pk-wins-ours?
```

### 4.2 Merge Strategy Reference

| Strategy | Description | Valid for |
|---|---|---|
| `pk-wins-ours` | On conflict, keep our version | Any column |
| `pk-wins-theirs` | On conflict, keep their version | Any column |
| `interleave` | Add all non-conflicting rows from both branches | Append-only datasets |
| `sum` | Sum numeric values across both branches | `semantic: delta` columns only |
| `last-write-wins-by: <col>` | Use timestamp column to pick winner | Columns with a reliable updated_at |

### 4.3 Three-Way Merge Edge Cases

**[NEW]** Git's merge driver receives four arguments:

```
rowdiff git-merge %O %A %B %L %P
  %O = common ancestor (base)
  %A = ours (current branch, will be overwritten with result)
  %B = theirs (incoming branch)
  %L = conflict marker length (default 7)
  %P = path of the file being merged (for config lookup)
```

The driver MUST handle these cases explicitly:

| Scenario | Correct behavior |
|---|---|
| Both branches added the same row (identical key + content) | Deduplicate: include once. No conflict. |
| Both branches deleted the same row | Accept deletion. No conflict. |
| Both branches modified the same row, same result | Accept result. No conflict. |
| Both branches modified the same row, different results | Apply configured strategy. If no strategy covers it: emit conflict markers, exit 1. |
| One branch deleted a row the other branch modified | **ALWAYS flag as conflict.** Never silently resolve. Emit: `CONFLICT: row {key} deleted in {branch} but modified in {other}`. |
| Schema changed on both branches (different columns) | Abort with error: `SCHEMA CONFLICT: column sets diverged. Manual resolution required.` Exit 2. |
| Binary content detected | Pass through unchanged. Emit warning. |

---

## Part 5 — Git Integration

### 5.1 Diff Driver Setup

```ini
# .gitattributes
*.csv diff=rowdiff
*.tsv diff=rowdiff

# ~/.gitconfig or repo .git/config
[diff "rowdiff"]
    command = rowdiff git-diff
```

`rowdiff git-diff` receives the standard git external diff arguments:
`path old-file old-hex old-mode new-file new-hex new-mode`

### 5.2 Merge Driver Setup

```ini
# .gitattributes
*.csv merge=rowdiff

# ~/.gitconfig or repo .git/config
[merge "rowdiff"]
    name = CSV semantic merge
    driver = rowdiff git-merge %O %A %B %L %P
```

### 5.3 GitHub App (corrected auth)

**[CORRECTED]** The draft mentioned "OAuth." GitHub Apps and OAuth Apps are
different authentication systems. GitHub Apps use **installation access tokens**,
not OAuth flows.

**Correct auth flow:**

```
1. Generate a JWT:
   - Header: {"alg": "RS256", "typ": "JWT"}
   - Payload: {"iat": now-60, "exp": now+600, "iss": APP_ID}
   - Sign with your App's private key (PEM format)
   - JWT is valid for 10 minutes max

2. Get installation token:
   POST /app/installations/{installation_id}/access_tokens
   Authorization: Bearer {JWT}
   → returns {"token": "ghs_...", "expires_at": "..."}

3. Use installation token for all API calls:
   Authorization: token {installation_token}
   Token expires in 1 hour. Refresh before expiry.

4. Verify webhook payloads:
   X-Hub-Signature-256: sha256=<HMAC-SHA256(webhook_secret, raw_body)>
   ALWAYS verify before processing. Reject mismatched signatures with 401.
```

**GitHub App PR comment flow:**

```
Event: pull_request (opened, synchronize, reopened)
→ Identify .csv files changed in the PR
→ For each CSV: fetch base ref and head ref blobs
→ Run rowdiff on the pair
→ POST comment to PR via /repos/{owner}/{repo}/issues/{pr_number}/comments
  (or PATCH existing comment if already posted — avoid duplicate comments)
```

**Note on merge driver and GitHub:** GitHub does not support server-side custom
merge drivers for cloud-hosted repos. The merge driver runs client-side only.
The App handles the PR comment/analysis layer. GitLab self-managed does support
server-side merge drivers — document this clearly for self-managed installs.

---

## Part 6 — Config DSL (`.rowdiff.yml`) Extended

```yaml
# .rowdiff.yml — full schema with all corrected fields

files:
  "data/customers.csv":
    primary_key: customer_id
    pk_uniqueness_threshold: 0.98   # [NEW] override global default per-file
    foreign_keys:
      - column: region_id
        references: "data/regions.csv:id"
    type_overrides:
      created_at:
        type: iso8601
        semantic: cumulative    # [NEW] required for sum strategy validation
      revenue:
        type: currency_usd
        semantic: cumulative
      units_delta:
        type: integer
        semantic: delta         # [NEW] sum strategy is only valid here

  "exports/*.csv":
    primary_key: auto           # auto-detect with default threshold
    merge_strategy: last-write-wins-by: updated_at

policies:
  - rule: no_pk_deletion
    severity: error             # blocks merge via App; exit 1 in CLI
  - rule: no_type_widening
    severity: warn
  - rule: stat_shift_threshold
    column: revenue
    max_mean_delta_pct: 50
    severity: error
  - rule: no_nullability_expansion   # [NEW]
    severity: warn                   # null → "" is a silent data loss risk
  - rule: no_semantic_rename         # [NEW]
    severity: warn                   # catches user_id → account_number pattern

settings:
  pk_uniqueness_threshold: 0.98  # [NEW] global default, overridable per-file
  rename_confidence_threshold: 0.80  # [NEW] name_score threshold for auto-rename
  type_inference_threshold: 0.90     # [NEW] % of values that must match a type
  stats_always_show: true            # always emit stats even if no numeric changes
```

---

## Part 7 — Build Order (20 Steps, Corrected)

Each step has an acceptance gate. Do not proceed until the gate passes.
Use an environment that can actually execute `cargo check` — a chat session
cannot verify compilation.

| Step | File(s) | Acceptance gate |
|---|---|---|
| 1 | `src/types.rs` | `cargo check` passes. All core enums/structs defined. |
| 2 | `src/config.rs` | `cargo test config::tests` passes. Round-trip YAML parse. |
| 3 | `src/parser/detect.rs` | Unit tests: BOM detection, CRLF normalization, delimiter sniff. |
| 4 | `src/parser/csv.rs` | Unit tests: streams 100K rows without heap blowup. |
| 5 | `src/indexer/pk.rs` | Unit tests: PK detection on all 6 fixtures + dirty data cases. |
| 6 | `src/indexer/sqlite.rs` | Integration test: load fixture, query join result. |
| 7 | `src/differ/schema.rs` | Unit tests: rename detection scores match decision table. |
| 8 | `src/differ/rows.rs` | Integration test: added/deleted/modified counts match fixture expectations. |
| 9 | `src/differ/values.rs` | Unit tests: all type lattice transitions correctly classified. |
| 10 | `src/stats/summary.rs` | Unit tests: mean/stddev/p5/p95 match reference values. |
| 11 | `src/reporter/json.rs` | `rowdiff a.csv b.csv --format=json` produces valid JSON. |
| 12 | `src/reporter/terminal.rs` | `rowdiff a.csv b.csv` renders without panic on all fixtures. |
| 13 | `src/main.rs` (CLI skeleton) | `rowdiff --help` prints. All flags parse. |
| 14 | `src/git/diff_driver.rs` | `GIT_EXTERNAL_DIFF=rowdiff git diff` produces semantic output. |
| 15 | `src/merger/semantic.rs` | Unit tests: `sum` on cumulative column returns error. |
| 16 | `src/merger/strategies.rs` | Unit tests: all 3-way merge edge cases from §4.3. |
| 17 | `src/git/merge_driver.rs` | Integration test: merge driver resolves fixture conflicts correctly. |
| 18 | `src/reporter/html.rs` | `--format=html` produces valid HTML with stats table. |
| 19 | `tests/integration/` | All assert_cmd integration tests pass. |
| 20 | Performance benchmark | 1M-row fixture completes in < 30s on commodity hardware. |

### Fixture Files (6 required)

| Fixture | Purpose |
|---|---|
| `a_base.csv` | Clean baseline, integer PK, 5 columns |
| `b_adds.csv` | Same schema, 3 rows added |
| `b_removes.csv` | Same schema, 2 rows removed |
| `b_modified.csv` | Same schema, 5 rows modified including type drift |
| `b_renamed_col.csv` | Same schema but `user_id` → `userId` |
| `b_reordered.csv` | Same rows but columns in different order |

---

## Part 8 — Business Model (hardened)

### 8.1 The FK Paywall Problem (corrected)

**[CORRECTED]** The draft gated FK integrity checks entirely behind the Pro tier.
This is a mistake. The FK check — "3 rows in orders.csv reference customer IDs
deleted in this PR" — is the sentence that makes DevSecOps buyers forward the
link to their manager. If free-tier users never see it, it can't drive word of
mouth or conversion.

**Fix: make FK checks free up to 2 reference files per CSV.**

This covers the vast majority of real use cases (one orders.csv referencing one
customers.csv). The user who has a star schema with 8 dimension tables upgrades.
The user with one FK relationship gets the "wow" moment and tells their team.

### 8.2 Revised Tier Structure

**Free (CLI + GitHub App on public repos):**
- All diff features (schema, row, value, type)
- Column rename detection
- Statistical summary (always free — this is your viral screenshot)
- FK integrity checks: up to 2 reference files per CSV
- No policy enforcement
- No private repo support in App

**Pro ($19/seat/month, billed annually):**
- Private repo support in GitHub App
- FK integrity checks: unlimited reference files
- Policy enforcement (exit 1 on error-severity rules; blocks App merge)
- Org-wide `.rowdiff.yml` management
- Slack/Teams notifications
- Priority support

**Team ($14/seat/month at 5+ seats):**
- Everything in Pro
- Org-wide config UI (web)
- Audit log export (CSV — obviously)
- SSO (SAML/OIDC)
- SLA

**Why $19 not $20:** $19 reads as a considered price, not a round-number
placeholder. It's still below the $25 individual expense approval threshold at
most companies.

### 8.3 Conversion Triggers

The free → Pro conversion should happen naturally at two inflection points:

1. **Private repo:** Team uses `rowdiff` on an open-source project, loves it,
   tries to enable the App on their private data warehouse repo. Gate appears.
   This is the primary conversion trigger for individual engineers.

2. **Third FK reference file:** Team has customers.csv → orders.csv → products.csv.
   They hit the 2-file limit. The error message says exactly: "You've reached the
   free limit of 2 reference files. Upgrade to Pro for unlimited FK checks."
   This hits the data engineer who cares about referential integrity — the exact
   buyer for Pro.

Do **not** gate the stats summary. It is your acquisition asset. Every time
a data engineer shares a `rowdiff` PR comment screenshot in Slack, the stats
summary is what people point at. Paywalling it removes the acquisition loop.

### 8.4 Pricing Psychology Notes

- $19/seat/month × 12 = $228/year. Below the "ask finance" threshold at most
  startups (typically $500–1000/year/tool).
- One data engineer signs up on a team of 5. They mention it in standup.
  Two more sign up. You're now at $57/month. That team's manager sees the PR
  comments working and buys 10 seats. That's how seat-based tools grow.
- Do not offer monthly billing at launch. Annual only. Monthly can come at $500K
  ARR when you can afford the churn.

---

## Part 9 — Go-to-Market (refined)

Channels ranked by effort-to-return ratio:

**1. `gitattributes` SEO (highest return, lowest effort)**
A blog post titled "Semantic git diff for CSV files" will rank within 60 days
because the existing results are garbage. The install path is one copy-paste.
This is your primary acquisition channel for the first 6 months.

**2. r/dataengineering**
Post when the stats summary is working (end of Weekend 2). The screenshot
is the thing — a PR comment showing "revenue column mean shifted +93%, 3 new
outliers above previous max" sells itself. Do not post before the stats are done.

**3. Simon Willison's `csv-diff`**
A legitimate GitHub issue or PR to his README adding "see also: rowdiff for
git integration" is not spam — it's a useful contribution. His tool has no
git integration and he knows it. This requires being genuinely useful, not just
self-promotional.

**4. GitHub Marketplace**
Free listing. Category: "Code review." Data engineers search here. List it the
moment the App is functional, even if features are limited.

**5. Data newsletters**
DataTalks.Club, The Data Engineering Weekly. A single sponsorship in these
newsletters converts 50–100 trial signups at ~$500–1500/sponsorship. Do this
at Month 3 when the App is live and you can handle the signups.

---

## Part 10 — Risk Register (updated)

| Risk | Severity | Mitigation |
|---|---|---|
| Parquet replacing CSV long-term | Medium | Add Parquet support Month 5; diff engine is format-agnostic |
| GitHub builds this natively | Low | 10+ years of no movement on semantic diff; they optimize for text |
| Dolt/DVC adds git-native mode | Medium | Zero-migration moat; they're committed to their storage models |
| Performance on 10M-row files | High | Benchmark at Step 20 before shipping; cap free App tier at 500K rows |
| **[NEW] AI code generator drift across 20 modules** | High | Use execution environment, not chat session (see §11) |
| **[NEW] PK detection false positives on dirty data** | High | Configurable threshold + explicit warning when < 1.00 uniqueness |
| **[NEW] `--strategy=sum` data corruption** | High | Enforce `semantic: delta` requirement; error loudly if violated |
| **[NEW] GitHub webhook security** | Medium | HMAC-SHA256 verification on all payloads; reject without checking = auth bypass |
| **[NEW] Type inference false positives** | Medium | 90% threshold + configurable overrides in `.rowdiff.yml` |
| **[NEW] 3-way merge silent data loss** | High | Never silently resolve delete+modify conflict; always flag |
| SQLite temp table size on huge files | Medium | Chunk large files; document memory requirements |

---

## Part 11 — Implementation Workflow (corrected)

### 11.1 The Opus Chat Problem

The draft instructed: *"Paste the entire spec as the first message in a fresh
Opus session... After each section, output the complete file contents and confirm
it compiles before continuing."*

**This workflow has a critical flaw: Opus cannot compile Rust.** It will tell
you the code compiles. It is producing a plausible-sounding response, not running
`cargo build`. You will accumulate 20 sections of Rust that has never touched a
compiler, and you'll find out at the end when nothing works together.

Additionally, "output the complete file contents" after every section is
extremely token-expensive. On a 20-step spec with files growing from 50 to 300
lines, you're burning 50,000–100,000+ output tokens on repeated file dumps
before you've written a line of logic.

### 11.2 Correct Workflow

Use an execution environment that can actually run shell commands and compile
code. Options:

- **Claude Code (CLI)** — has bash access, runs `cargo check`/`cargo test`
  after each step, catches errors immediately
- **Cowork (this session)** — same capability, sandboxed Linux VM

**Revised prompting strategy:**

```
Give the AI one section at a time, not the whole spec.
Gate on actual compilation, not the AI's claim of compilation.
Do not ask for "complete file contents" — ask for diffs/edits on an existing file.
```

**Revised session setup for Section 1:**

> "Implement `src/types.rs` from the rowdiff spec. Here are the required types:
> [paste types section only]. Write the file, then run `cargo check` and show me
> the output. Do not proceed to Section 2 until `cargo check` passes."

This wastes zero tokens on repeated file dumps and actually verifies your code.

### 11.3 Column Name Quoting in SQL (watch carefully)

The spec originally flagged this for Section 8 (SQLite diffing). Repeat it here
prominently: **all column names in generated SQL MUST be double-quoted.**

```sql
-- CORRECT:
SELECT "user id", "created-at", "group" FROM file_a

-- WRONG (will fail on spaces, hyphens, reserved words):
SELECT user id, created-at, group FROM file_a
```

Any column from a user CSV can contain spaces, hyphens, or SQL reserved words
(`group`, `order`, `select`, `where`, `key`, `value`, etc.). Unquoted identifiers
will silently produce wrong results or outright errors. Add a unit test
specifically for a CSV with a column named `group` and a column named `order id`.

---

## Appendix — What's Unchanged and Why

The following sections from the draft are solid and required no structural changes:

- **The problem statement** — accurate and well-framed.
- **The `gitattributes` moat** — this is the real insight. No competitor has
  claimed this slot cleanly.
- **The three-phase diff structure** — schema → key → value is the right order.
  Types first prevents row-level comparison on incompatible schemas.
- **The GitHub App PR comment format** — the output format is well-designed.
  The FK warning at the bottom is the right call.
- **The build roadmap timing (relative)** — Weekend 1 for CLI MVP, Weekend 2
  for stats, Month 2 for merge driver, Month 3 for App. The relative ordering
  is correct. Just understand "weekend" means 2–3 solid weeks with AI assistance,
  not 16 hours.
- **The name** — `rowdiff` is good. One word, describes exactly what it does.
  Verify `rowdiff.dev` domain availability before committing.
