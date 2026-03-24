// src/reporter/terminal.rs — Colored terminal output for diff reports.
// Step 12 of 20. Acceptance gate: renders without panic on all fixtures.
//
// ANSI color codes used directly (no extra dependency needed):
//   Red = deleted/removed, Green = added, Yellow = modified/warning, Cyan = info.

use std::io::{self, Write};

use crate::types::{
    ColumnMapping, ColumnTypeMutation, DiffReport, PkResult, PkWarning,
    PolicyViolation, RenameVerdict, RowDiff, RowStatus, Severity,
    StatsAnomaly, StatsSummary,
};

// ── ANSI color codes ───────────────────────────

const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// Write a full colored diff report to a writer (typically stdout).
pub fn write_terminal_report<W: Write>(
    writer: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    write_header(writer, report)?;
    write_pk_info(writer, report)?;
    write_schema_section(writer, report)?;
    write_row_summary(writer, report)?;
    write_row_details(writer, report)?;
    write_stats_section(writer, report)?;
    write_policy_section(writer, report)?;
    Ok(())
}

// ── Header ─────────────────────────────────────

fn write_header<W: Write>(w: &mut W, report: &DiffReport) -> io::Result<()> {
    writeln!(w, "{BOLD}rowdiff{RESET} — semantic CSV diff")?;
    writeln!(w)?;
    writeln!(
        w,
        "  {DIM}A:{RESET} {} ({} rows, {} cols)",
        report.file_a.path.display(),
        report.file_a.row_count,
        report.file_a.column_count,
    )?;
    writeln!(
        w,
        "  {DIM}B:{RESET} {} ({} rows, {} cols)",
        report.file_b.path.display(),
        report.file_b.row_count,
        report.file_b.column_count,
    )?;
    writeln!(w)?;
    Ok(())
}

// ── PK info ────────────────────────────────────

fn write_pk_info<W: Write>(w: &mut W, report: &DiffReport) -> io::Result<()> {
    write!(w, "  {CYAN}Primary key:{RESET} ")?;
    match &report.pk_result {
        PkResult::SingleColumn {
            column,
            cardinality_ratio,
            ..
        } => {
            writeln!(
                w,
                "{column} {DIM}(auto-detected, cardinality {:.2}%){RESET}",
                cardinality_ratio * 100.0,
            )?;
        }
        PkResult::CompositeKey {
            columns,
            joint_cardinality,
        } => {
            writeln!(
                w,
                "({}, {}) {DIM}(composite, cardinality {:.2}%){RESET}",
                columns.0,
                columns.1,
                joint_cardinality * 100.0,
            )?;
        }
        PkResult::ContentHashFallback => {
            writeln!(
                w,
                "{YELLOW}content hash fallback{RESET} {DIM}(no PK detected){RESET}",
            )?;
        }
        PkResult::Explicit { columns } => {
            writeln!(
                w,
                "{} {DIM}(explicit from config){RESET}",
                columns.join(", "),
            )?;
        }
    }

    for warning in &report.pk_warnings {
        match warning {
            PkWarning::NoPkDetected => {
                writeln!(
                    w,
                    "  {YELLOW}WARNING:{RESET} No PK detected; using content hash. \
                     Renames will appear as delete+add pairs.",
                )?;
            }
            PkWarning::DuplicatesFound {
                column,
                duplicate_count,
                cardinality_ratio,
            } => {
                writeln!(
                    w,
                    "  {YELLOW}WARNING:{RESET} Column '{column}' selected as PK but \
                     {duplicate_count} duplicate values found (cardinality {:.2}%).",
                    cardinality_ratio * 100.0,
                )?;
            }
        }
    }

    writeln!(w)?;
    Ok(())
}

// ── Schema section ─────────────────────────────

fn write_schema_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    let mappings = &report.schema_diff.mappings;
    let has_changes = mappings
        .iter()
        .any(|m| !matches!(m, ColumnMapping::Matched { .. }));

    if !has_changes && report.schema_diff.type_mutations.is_empty() {
        writeln!(w, "  {DIM}Schema: no changes{RESET}")?;
        writeln!(w)?;
        return Ok(());
    }

    writeln!(w, "  {BOLD}Schema changes:{RESET}")?;

    for mapping in mappings {
        match mapping {
            ColumnMapping::Matched { .. } => {} // Skip matched columns.
            ColumnMapping::Renamed(rc) => {
                let label = match rc.verdict {
                    RenameVerdict::Rename => format!("{GREEN}RENAME{RESET}"),
                    RenameVerdict::PossibleRename => {
                        format!("{YELLOW}POSSIBLE RENAME{RESET}")
                    }
                    RenameVerdict::PossibleSemanticRename => {
                        format!("{YELLOW}POSSIBLE SEMANTIC RENAME{RESET}")
                    }
                    RenameVerdict::NotARename => {
                        format!("{DIM}NOT A RENAME{RESET}")
                    }
                };
                writeln!(
                    w,
                    "    {label}: {rc_a} → {rc_b} \
                     {DIM}(name: {name:.2}, content: {jacc:.2}){RESET}",
                    rc_a = rc.col_a,
                    rc_b = rc.col_b,
                    name = rc.name_score,
                    jacc = rc.jaccard_score,
                )?;
            }
            ColumnMapping::Added { name } => {
                writeln!(w, "    {GREEN}+ column: {name}{RESET}")?;
            }
            ColumnMapping::Removed { name } => {
                writeln!(w, "    {RED}- column: {name}{RESET}")?;
            }
        }
    }

    for tm in &report.schema_diff.type_mutations {
        write_type_mutation(w, tm)?;
    }

    writeln!(w)?;
    Ok(())
}

fn write_type_mutation<W: Write>(
    w: &mut W,
    tm: &ColumnTypeMutation,
) -> io::Result<()> {
    writeln!(
        w,
        "    {YELLOW}TYPE:{RESET} {col} {a:?} → {b:?} ({mutation:?})",
        col = tm.column_a,
        a = tm.type_a,
        b = tm.type_b,
        mutation = tm.mutation,
    )
}

// ── Row summary ────────────────────────────────

fn write_row_summary<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    let s = &report.summary;
    writeln!(w, "  {BOLD}Rows:{RESET}")?;

    if s.rows_added > 0 {
        writeln!(w, "    {GREEN}+ {count} added{RESET}", count = s.rows_added)?;
    }
    if s.rows_deleted > 0 {
        writeln!(
            w,
            "    {RED}- {count} deleted{RESET}",
            count = s.rows_deleted,
        )?;
    }
    if s.rows_modified > 0 {
        writeln!(
            w,
            "    {YELLOW}~ {count} modified{RESET}",
            count = s.rows_modified,
        )?;
    }
    writeln!(
        w,
        "    {DIM}  {count} unchanged{RESET}",
        count = s.rows_unchanged,
    )?;
    writeln!(w)?;
    Ok(())
}

// ── Row details ────────────────────────────────

fn write_row_details<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    if report.row_diffs.is_empty() {
        return Ok(());
    }

    // Cap detail output at 50 rows to avoid terminal flood.
    let max_detail = 50;
    let remaining = report.row_diffs.len().saturating_sub(max_detail);

    writeln!(w, "  {BOLD}Details:{RESET}")?;

    for diff in report.row_diffs.iter().take(max_detail) {
        write_row_diff(w, diff)?;
    }

    if remaining > 0 {
        writeln!(
            w,
            "    {DIM}... and {remaining} more rows (use --format=json for full output){RESET}",
        )?;
    }

    writeln!(w)?;
    Ok(())
}

fn write_row_diff<W: Write>(w: &mut W, diff: &RowDiff) -> io::Result<()> {
    let (color, symbol) = match diff.status {
        RowStatus::Added => (GREEN, "+"),
        RowStatus::Deleted => (RED, "-"),
        RowStatus::Modified => (YELLOW, "~"),
        RowStatus::Unchanged => (DIM, " "),
    };

    write!(w, "    {color}{symbol} [key={key}]{RESET}", key = diff.key)?;

    if let (Some(a), Some(b)) = (diff.rownum_a, diff.rownum_b) {
        write!(w, " {DIM}(row {a} → {b}){RESET}")?;
    } else if let Some(a) = diff.rownum_a {
        write!(w, " {DIM}(row {a}){RESET}")?;
    } else if let Some(b) = diff.rownum_b {
        write!(w, " {DIM}(row {b}){RESET}")?;
    }

    writeln!(w)?;

    // Show cell-level diffs for modified rows.
    for cd in &diff.cell_diffs {
        let va = cd.value_a.as_deref().unwrap_or("(null)");
        let vb = cd.value_b.as_deref().unwrap_or("(null)");
        write!(
            w,
            "      {YELLOW}{col}:{RESET} {RED}{va}{RESET} → {GREEN}{vb}{RESET}",
            col = cd.column,
        )?;

        if let Some(ref mutation) = cd.type_mutation {
            write!(w, " {YELLOW}[{mutation:?}]{RESET}")?;
        }

        writeln!(w)?;
    }

    Ok(())
}

// ── Stats section ──────────────────────────────

fn write_stats_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    if report.stats.is_empty() {
        return Ok(());
    }

    writeln!(w, "  {BOLD}Statistics:{RESET}")?;

    for stat in &report.stats {
        write_stat_summary(w, stat)?;
    }

    writeln!(w)?;
    Ok(())
}

fn write_stat_summary<W: Write>(
    w: &mut W,
    stat: &StatsSummary,
) -> io::Result<()> {
    writeln!(w, "    {CYAN}{col}:{RESET}", col = stat.column)?;

    let b = &stat.before;
    writeln!(
        w,
        "      before: count={} mean={:.2} stddev={:.2} nulls={:.1}% \
         p5={:.2} p95={:.2} range=[{:.2}, {:.2}]",
        b.count,
        b.mean,
        b.stddev,
        b.null_ratio * 100.0,
        b.p5,
        b.p95,
        b.min,
        b.max,
    )?;

    let a = &stat.after;
    writeln!(
        w,
        "      after:  count={} mean={:.2} stddev={:.2} nulls={:.1}% \
         p5={:.2} p95={:.2} range=[{:.2}, {:.2}]",
        a.count,
        a.mean,
        a.stddev,
        a.null_ratio * 100.0,
        a.p5,
        a.p95,
        a.min,
        a.max,
    )?;

    // Delta line.
    if b.mean.abs() > f64::EPSILON {
        let mean_delta = (a.mean - b.mean) / b.mean * 100.0;
        write!(w, "      delta:  {mean_delta:+.1}% mean shift")?;
    } else {
        write!(w, "      delta:  mean {:.2} → {:.2}", b.mean, a.mean)?;
    }

    if b.stddev.abs() > f64::EPSILON {
        let std_delta = (a.stddev - b.stddev) / b.stddev * 100.0;
        write!(w, " | stddev {std_delta:+.0}%")?;
    }

    writeln!(w)?;

    for anomaly in &stat.anomalies {
        write_anomaly(w, anomaly)?;
    }

    Ok(())
}

fn write_anomaly<W: Write>(w: &mut W, anomaly: &StatsAnomaly) -> io::Result<()> {
    match anomaly {
        StatsAnomaly::SignificantShift { delta_pct } => {
            writeln!(
                w,
                "      {YELLOW}SIGNIFICANT SHIFT:{RESET} mean changed {delta_pct:.1}%",
            )?;
        }
        StatsAnomaly::NewOutliers { count } => {
            writeln!(
                w,
                "      {YELLOW}OUTLIERS:{RESET} {count} new values outside previous range",
            )?;
        }
        StatsAnomaly::NullabilityChange {
            before_pct,
            after_pct,
        } => {
            writeln!(
                w,
                "      {YELLOW}NULLABILITY CHANGE:{RESET} {before_pct:.1}% → {after_pct:.1}%",
            )?;
        }
        StatsAnomaly::DistributionWidened { increase_pct } => {
            writeln!(
                w,
                "      {YELLOW}DISTRIBUTION WIDENED:{RESET} stddev +{increase_pct:.0}%",
            )?;
        }
    }
    Ok(())
}

// ── Policy section ─────────────────────────────

fn write_policy_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    if report.policy_violations.is_empty() {
        return Ok(());
    }

    writeln!(w, "  {BOLD}Policy violations:{RESET}")?;

    for v in &report.policy_violations {
        write_violation(w, v)?;
    }

    writeln!(w)?;
    Ok(())
}

fn write_violation<W: Write>(
    w: &mut W,
    v: &PolicyViolation,
) -> io::Result<()> {
    let (color, label) = match v.severity {
        Severity::Error => (RED, "ERROR"),
        Severity::Warn => (YELLOW, "WARN"),
    };
    writeln!(
        w,
        "    {color}{label}:{RESET} [{rule}] {msg}",
        rule = v.rule,
        msg = v.message,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::*;
    use std::path::PathBuf;

    fn make_base_report() -> DiffReport {
        DiffReport {
            file_a: FileMetadata {
                path: PathBuf::from("a_base.csv"),
                bom: BomType::None,
                line_ending: LineEnding::Lf,
                delimiter: Delimiter::Comma,
                row_count: 10,
                column_count: 5,
                headers: vec![
                    "user_id".into(),
                    "name".into(),
                    "email".into(),
                    "age".into(),
                    "score".into(),
                ],
            },
            file_b: FileMetadata {
                path: PathBuf::from("b_modified.csv"),
                bom: BomType::None,
                line_ending: LineEnding::Lf,
                delimiter: Delimiter::Comma,
                row_count: 10,
                column_count: 5,
                headers: vec![
                    "user_id".into(),
                    "name".into(),
                    "email".into(),
                    "age".into(),
                    "score".into(),
                ],
            },
            pk_result: PkResult::SingleColumn {
                column: "user_id".into(),
                cardinality_ratio: 1.0,
                score: 1.03,
            },
            pk_warnings: Vec::new(),
            schema_diff: SchemaDiff {
                mappings: vec![
                    ColumnMapping::Matched { name: "user_id".into() },
                    ColumnMapping::Matched { name: "name".into() },
                    ColumnMapping::Matched { name: "email".into() },
                    ColumnMapping::Matched { name: "age".into() },
                    ColumnMapping::Matched { name: "score".into() },
                ],
                type_mutations: Vec::new(),
            },
            row_diffs: vec![
                RowDiff {
                    key: "2".into(),
                    status: RowStatus::Modified,
                    rownum_a: Some(1),
                    rownum_b: Some(1),
                    cell_diffs: vec![CellDiff {
                        column: "email".into(),
                        value_a: Some("bob@example.com".into()),
                        value_b: Some("bob@newdomain.com".into()),
                        type_mutation: None,
                    }],
                },
            ],
            stats: Vec::new(),
            policy_violations: Vec::new(),
            summary: DiffSummary {
                rows_added: 0,
                rows_deleted: 0,
                rows_modified: 1,
                rows_unchanged: 9,
                columns_added: 0,
                columns_removed: 0,
                columns_renamed: 0,
                columns_type_changed: 0,
            },
        }
    }

    /// Core test: rendering does not panic.
    #[test]
    fn render_without_panic() {
        let report = make_base_report();
        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(!output.is_empty());
    }

    #[test]
    fn output_contains_file_names() {
        let report = make_base_report();
        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("a_base.csv"));
        assert!(output.contains("b_modified.csv"));
    }

    #[test]
    fn output_contains_pk_info() {
        let report = make_base_report();
        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("user_id"));
        assert!(output.contains("auto-detected"));
    }

    #[test]
    fn output_contains_row_counts() {
        let report = make_base_report();
        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("1 modified"));
        assert!(output.contains("9 unchanged"));
    }

    #[test]
    fn output_contains_cell_diff() {
        let report = make_base_report();
        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("bob@example.com"));
        assert!(output.contains("bob@newdomain.com"));
    }

    #[test]
    fn renders_with_adds() {
        let mut report = make_base_report();
        report.summary.rows_added = 3;
        report.row_diffs.push(RowDiff {
            key: "11".into(),
            status: RowStatus::Added,
            rownum_a: None,
            rownum_b: Some(10),
            cell_diffs: Vec::new(),
        });

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("3 added"));
        assert!(output.contains("[key=11]"));
    }

    #[test]
    fn renders_with_deletes() {
        let mut report = make_base_report();
        report.summary.rows_deleted = 2;
        report.row_diffs.push(RowDiff {
            key: "3".into(),
            status: RowStatus::Deleted,
            rownum_a: Some(2),
            rownum_b: None,
            cell_diffs: Vec::new(),
        });

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("2 deleted"));
    }

    #[test]
    fn renders_schema_changes() {
        let mut report = make_base_report();
        report.schema_diff.mappings.push(ColumnMapping::Renamed(
            RenameCandidate {
                col_a: "user_id".into(),
                col_b: "userId".into(),
                name_score: 0.75,
                jaccard_score: 1.0,
                verdict: RenameVerdict::PossibleRename,
            },
        ));
        report.schema_diff.mappings.push(ColumnMapping::Added {
            name: "new_col".into(),
        });
        report.schema_diff.mappings.push(ColumnMapping::Removed {
            name: "old_col".into(),
        });

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("POSSIBLE RENAME"));
        assert!(output.contains("user_id"));
        assert!(output.contains("userId"));
        assert!(output.contains("+ column: new_col"));
        assert!(output.contains("- column: old_col"));
    }

    #[test]
    fn renders_stats_section() {
        let mut report = make_base_report();
        report.stats.push(StatsSummary {
            column: "score".into(),
            before: ColumnStats {
                count: 10,
                mean: 85.0,
                stddev: 7.0,
                min: 73.8,
                max: 95.0,
                p5: 74.0,
                p95: 94.5,
                null_ratio: 0.0,
            },
            after: ColumnStats {
                count: 10,
                mean: 86.5,
                stddev: 6.0,
                min: 76.1,
                max: 95.0,
                p5: 76.5,
                p95: 94.8,
                null_ratio: 0.0,
            },
            anomalies: vec![StatsAnomaly::NewOutliers { count: 2 }],
        });

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("Statistics"));
        assert!(output.contains("score"));
        assert!(output.contains("before:"));
        assert!(output.contains("after:"));
        assert!(output.contains("OUTLIERS"));
    }

    #[test]
    fn renders_policy_violations() {
        let mut report = make_base_report();
        report.policy_violations.push(PolicyViolation {
            rule: "no_type_widening".into(),
            severity: Severity::Warn,
            message: "Column 'age' widened from integer to float".into(),
            columns: vec!["age".into()],
        });
        report.policy_violations.push(PolicyViolation {
            rule: "no_pk_deletion".into(),
            severity: Severity::Error,
            message: "PK rows deleted".into(),
            columns: Vec::new(),
        });

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("WARN"));
        assert!(output.contains("ERROR"));
        assert!(output.contains("no_type_widening"));
    }

    #[test]
    fn renders_pk_warnings() {
        let mut report = make_base_report();
        report.pk_warnings.push(PkWarning::DuplicatesFound {
            column: "user_id".into(),
            duplicate_count: 5,
            cardinality_ratio: 0.98,
        });

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("WARNING"));
        assert!(output.contains("5 duplicate"));
    }

    #[test]
    fn renders_content_hash_fallback() {
        let mut report = make_base_report();
        report.pk_result = PkResult::ContentHashFallback;
        report.pk_warnings.push(PkWarning::NoPkDetected);

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("content hash fallback"));
        assert!(output.contains("No PK detected"));
    }

    #[test]
    fn renders_empty_diff() {
        let mut report = make_base_report();
        report.row_diffs.clear();
        report.summary.rows_modified = 0;
        report.summary.rows_unchanged = 10;

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("10 unchanged"));
    }

    #[test]
    fn renders_type_mutation_in_cell() {
        let mut report = make_base_report();
        report.row_diffs[0].cell_diffs[0].type_mutation =
            Some(TypeMutation::IntegerToFloat);

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("IntegerToFloat"));
    }

    #[test]
    fn caps_detail_output_at_50() {
        let mut report = make_base_report();
        report.row_diffs.clear();
        for i in 0..60 {
            report.row_diffs.push(RowDiff {
                key: format!("{i}"),
                status: RowStatus::Modified,
                rownum_a: Some(i),
                rownum_b: Some(i),
                cell_diffs: Vec::new(),
            });
        }

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("10 more rows"));
    }
}
