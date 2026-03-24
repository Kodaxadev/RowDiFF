// src/reporter/html.rs — HTML output format for diff reports.
// Step 18 of 20. Acceptance gate: `--format=html` produces valid HTML with stats table.
//
// Generates a self-contained HTML document with embedded CSS.
// Sections: header, PK info, schema changes, row summary,
// row details table, statistics, policy violations.

use std::io::{self, Write};

use crate::types::{
    ColumnMapping, DiffReport, PkResult, RowDiff, RowStatus,
    Severity, StatsAnomaly,
};

/// Write a complete HTML diff report to a writer.
pub fn write_html_report<W: Write>(
    writer: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    write_html_head(writer)?;
    write_body_open(writer)?;
    write_header_section(writer, report)?;
    write_pk_section(writer, report)?;
    write_schema_section(writer, report)?;
    write_summary_section(writer, report)?;
    write_row_details_section(writer, report)?;
    write_stats_section(writer, report)?;
    write_policy_section(writer, report)?;
    write_body_close(writer)?;
    Ok(())
}

/// Generate the full HTML report as a string.
pub fn to_html_string(report: &DiffReport) -> Result<String, String> {
    let mut buf = Vec::new();
    write_html_report(&mut buf, report)
        .map_err(|e| format!("HTML generation error: {e}"))?;
    String::from_utf8(buf)
        .map_err(|e| format!("UTF-8 error: {e}"))
}

// ──────────────────────────────────────────────
// HTML structure
// ──────────────────────────────────────────────

fn write_html_head<W: Write>(w: &mut W) -> io::Result<()> {
    writeln!(w, "<!DOCTYPE html>\n<html lang=\"en\">\n<head>")?;
    writeln!(w, "<meta charset=\"UTF-8\">")?;
    write!(w, "<meta name=\"viewport\" ")?;
    writeln!(w, "content=\"width=device-width, initial-scale=1.0\">")?;
    writeln!(w, "<title>rowdiff report</title>")?;
    write_css(w)?;
    writeln!(w, "</head>")
}

fn write_css<W: Write>(w: &mut W) -> io::Result<()> {
    writeln!(
        w,
        "<style>\n\
        body {{ font-family: -apple-system, BlinkMacSystemFont, \
               'Segoe UI', Roboto, monospace; margin: 2em; \
               color: #24292e; background: #fff; }}\n\
        h1 {{ border-bottom: 2px solid #e1e4e8; padding-bottom: 0.3em; }}\n\
        h2 {{ color: #0366d6; margin-top: 1.5em; }}\n\
        table {{ border-collapse: collapse; width: 100%; \
                margin: 0.5em 0 1em 0; }}\n\
        th, td {{ border: 1px solid #e1e4e8; padding: 6px 12px; \
                  text-align: left; font-size: 0.9em; }}\n\
        th {{ background: #f6f8fa; font-weight: 600; }}\n\
        .added {{ background: #dcffe4; }}\n\
        .deleted {{ background: #ffeef0; }}\n\
        .modified {{ background: #fff5b1; }}\n\
        .unchanged {{ background: #f6f8fa; }}\n\
        .count {{ font-weight: bold; font-size: 1.1em; }}\n\
        .summary-grid {{ display: grid; grid-template-columns: \
                        repeat(4, 1fr); gap: 1em; margin: 1em 0; }}\n\
        .summary-card {{ border: 1px solid #e1e4e8; border-radius: 6px; \
                        padding: 1em; text-align: center; }}\n\
        .summary-card.add {{ border-left: 4px solid #28a745; }}\n\
        .summary-card.del {{ border-left: 4px solid #d73a49; }}\n\
        .summary-card.mod {{ border-left: 4px solid #f9c513; }}\n\
        .summary-card.same {{ border-left: 4px solid #6a737d; }}\n\
        .anomaly {{ color: #d73a49; font-weight: bold; }}\n\
        .meta {{ color: #6a737d; font-size: 0.85em; }}\n\
        .val-old {{ color: #d73a49; text-decoration: line-through; }}\n\
        .val-new {{ color: #28a745; font-weight: 600; }}\n\
        .warn {{ color: #e36209; }}\n\
        .error {{ color: #d73a49; }}\n\
        </style>"
    )
}

fn write_body_open<W: Write>(w: &mut W) -> io::Result<()> {
    writeln!(w, "<body>")
}

fn write_body_close<W: Write>(w: &mut W) -> io::Result<()> {
    writeln!(w, "</body>\n</html>")
}

// ──────────────────────────────────────────────
// Sections
// ──────────────────────────────────────────────

fn write_header_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    writeln!(w, "<h1>rowdiff report</h1>")?;
    write!(w, "<p class=\"meta\">")?;
    write!(
        w,
        "<strong>File A:</strong> {} ({} rows, {} cols) &mdash; ",
        esc(&report.file_a.path.display().to_string()),
        report.file_a.row_count,
        report.file_a.column_count
    )?;
    write!(
        w,
        "<strong>File B:</strong> {} ({} rows, {} cols)",
        esc(&report.file_b.path.display().to_string()),
        report.file_b.row_count,
        report.file_b.column_count
    )?;
    writeln!(w, "</p>")
}

fn write_pk_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    writeln!(w, "<h2>Primary Key</h2>")?;
    let pk_desc = match &report.pk_result {
        PkResult::SingleColumn { column, score, .. } => {
            format!("{} (score: {:.2})", column, score)
        }
        PkResult::CompositeKey { columns, .. } => {
            format!("({}, {})", columns.0, columns.1)
        }
        PkResult::Explicit { columns } => {
            format!("{} (explicit)", columns.join(", "))
        }
        PkResult::ContentHashFallback => {
            "content hash (no unique column found)".to_string()
        }
    };
    writeln!(w, "<p>{}</p>", esc(&pk_desc))?;

    if !report.pk_warnings.is_empty() {
        writeln!(w, "<ul class=\"warn\">")?;
        for warn in &report.pk_warnings {
            writeln!(w, "<li>{}</li>", esc(&format!("{:?}", warn)))?;
        }
        writeln!(w, "</ul>")?;
    }
    Ok(())
}

fn write_schema_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    let has_changes = report.schema_diff.mappings.iter().any(|m| {
        !matches!(m, ColumnMapping::Matched { .. })
    });

    if !has_changes && report.schema_diff.type_mutations.is_empty() {
        return Ok(());
    }

    writeln!(w, "<h2>Schema Changes</h2>")?;
    writeln!(w, "<table>\n<tr><th>Change</th><th>Details</th></tr>")?;

    for mapping in &report.schema_diff.mappings {
        match mapping {
            ColumnMapping::Matched { .. } => {}
            ColumnMapping::Renamed(rc) => {
                writeln!(
                    w,
                    "<tr class=\"modified\"><td>Renamed</td>\
                     <td>{} &rarr; {} (confidence: {:.0}%)</td></tr>",
                    esc(&rc.col_a),
                    esc(&rc.col_b),
                    rc.name_score * 100.0
                )?;
            }
            ColumnMapping::Added { name } => {
                writeln!(
                    w,
                    "<tr class=\"added\"><td>Added</td>\
                     <td>{}</td></tr>",
                    esc(name)
                )?;
            }
            ColumnMapping::Removed { name } => {
                writeln!(
                    w,
                    "<tr class=\"deleted\"><td>Removed</td>\
                     <td>{}</td></tr>",
                    esc(name)
                )?;
            }
        }
    }

    for tm in &report.schema_diff.type_mutations {
        writeln!(
            w,
            "<tr class=\"modified\"><td>Type Change</td>\
             <td>{}: {:?} &rarr; {:?} ({:?})</td></tr>",
            esc(&tm.column_a),
            tm.type_a,
            tm.type_b,
            tm.mutation
        )?;
    }

    writeln!(w, "</table>")
}

fn write_summary_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    writeln!(w, "<h2>Summary</h2>")?;
    writeln!(w, "<div class=\"summary-grid\">")?;

    write_summary_card(w, "add", "Added", report.summary.rows_added)?;
    write_summary_card(w, "del", "Deleted", report.summary.rows_deleted)?;
    write_summary_card(w, "mod", "Modified", report.summary.rows_modified)?;
    write_summary_card(w, "same", "Unchanged", report.summary.rows_unchanged)?;

    writeln!(w, "</div>")
}

fn write_summary_card<W: Write>(
    w: &mut W,
    class: &str,
    label: &str,
    count: usize,
) -> io::Result<()> {
    writeln!(
        w,
        "<div class=\"summary-card {class}\">\
         <div class=\"count\">{count}</div>\
         <div>{label}</div></div>"
    )
}

fn write_row_details_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    if report.row_diffs.is_empty() {
        return Ok(());
    }

    writeln!(w, "<h2>Row Details</h2>")?;

    // Cap at 50 rows for HTML output.
    let max_display = 50;
    let display_count = report.row_diffs.len().min(max_display);

    writeln!(
        w,
        "<table>\n<tr><th>Key</th><th>Status</th>\
         <th>Changes</th></tr>"
    )?;

    for rd in report.row_diffs.iter().take(max_display) {
        write_row_detail(w, rd)?;
    }

    writeln!(w, "</table>")?;

    if report.row_diffs.len() > max_display {
        writeln!(
            w,
            "<p class=\"meta\">Showing {} of {} changes.</p>",
            display_count,
            report.row_diffs.len()
        )?;
    }
    Ok(())
}

fn write_row_detail<W: Write>(
    w: &mut W,
    rd: &RowDiff,
) -> io::Result<()> {
    let (class, label) = match rd.status {
        RowStatus::Added => ("added", "Added"),
        RowStatus::Deleted => ("deleted", "Deleted"),
        RowStatus::Modified => ("modified", "Modified"),
        RowStatus::Unchanged => ("unchanged", "Unchanged"),
    };

    let changes = if rd.cell_diffs.is_empty() {
        "&mdash;".to_string()
    } else {
        rd.cell_diffs
            .iter()
            .map(|cd| {
                let old = cd.value_a.as_deref().unwrap_or("&empty;");
                let new = cd.value_b.as_deref().unwrap_or("&empty;");
                let mutation = cd
                    .type_mutation
                    .as_ref()
                    .map(|m| format!(" <em>({:?})</em>", m))
                    .unwrap_or_default();
                format!(
                    "<strong>{}</strong>: \
                     <span class=\"val-old\">{}</span> &rarr; \
                     <span class=\"val-new\">{}</span>{}",
                    esc(&cd.column),
                    esc(old),
                    esc(new),
                    mutation
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    };

    writeln!(
        w,
        "<tr class=\"{class}\"><td>{}</td><td>{label}</td>\
         <td>{changes}</td></tr>",
        esc(&rd.key)
    )
}

fn write_stats_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    if report.stats.is_empty() {
        return Ok(());
    }

    writeln!(w, "<h2>Statistics</h2>")?;
    writeln!(
        w,
        "<table>\n<tr><th>Column</th><th>Mean A</th><th>Mean B</th>\
         <th>StdDev A</th><th>StdDev B</th><th>Min A</th><th>Max A</th>\
         <th>Min B</th><th>Max B</th><th>Anomalies</th></tr>"
    )?;

    for stat in &report.stats {
        writeln!(
            w,
            "<tr><td>{}</td>\
             <td>{:.2}</td><td>{:.2}</td>\
             <td>{:.2}</td><td>{:.2}</td>\
             <td>{:.2}</td><td>{:.2}</td>\
             <td>{:.2}</td><td>{:.2}</td>\
             <td>{}</td></tr>",
            esc(&stat.column),
            stat.before.mean,
            stat.after.mean,
            stat.before.stddev,
            stat.after.stddev,
            stat.before.min,
            stat.before.max,
            stat.after.min,
            stat.after.max,
            format_anomalies(&stat.anomalies)
        )?;
    }

    writeln!(w, "</table>")
}

fn format_anomalies(anomalies: &[StatsAnomaly]) -> String {
    if anomalies.is_empty() {
        return "None".to_string();
    }
    anomalies
        .iter()
        .map(|a| format!("<span class=\"anomaly\">{:?}</span>", a))
        .collect::<Vec<_>>()
        .join(", ")
}

fn write_policy_section<W: Write>(
    w: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    if report.policy_violations.is_empty() {
        return Ok(());
    }

    writeln!(w, "<h2>Policy Violations</h2>")?;
    writeln!(
        w,
        "<table>\n<tr><th>Severity</th><th>Rule</th>\
         <th>Message</th></tr>"
    )?;

    for v in &report.policy_violations {
        let class = match v.severity {
            Severity::Warn => "warn",
            Severity::Error => "error",
        };
        writeln!(
            w,
            "<tr><td class=\"{class}\">{:?}</td>\
             <td>{}</td><td>{}</td></tr>",
            v.severity,
            esc(&v.rule),
            esc(&v.message)
        )?;
    }

    writeln!(w, "</table>")
}

// ──────────────────────────────────────────────
// Utility
// ──────────────────────────────────────────────

/// Escape HTML special characters.
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

// ──────────────────────────────────────────────
// Tests
// ──────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::*;
    use std::path::PathBuf;

    fn sample_report() -> DiffReport {
        DiffReport {
            file_a: FileMetadata {
                path: PathBuf::from("a.csv"),
                bom: BomType::None,
                line_ending: LineEnding::Lf,
                delimiter: Delimiter::Comma,
                row_count: 10,
                column_count: 3,
                headers: vec!["id".into(), "name".into(), "age".into()],
            },
            file_b: FileMetadata {
                path: PathBuf::from("b.csv"),
                bom: BomType::None,
                line_ending: LineEnding::Lf,
                delimiter: Delimiter::Comma,
                row_count: 12,
                column_count: 3,
                headers: vec!["id".into(), "name".into(), "age".into()],
            },
            pk_result: PkResult::SingleColumn {
                column: "id".into(),
                cardinality_ratio: 1.0,
                score: 1.03,
            },
            pk_warnings: Vec::new(),
            schema_diff: SchemaDiff {
                mappings: vec![
                    ColumnMapping::Matched { name: "id".into() },
                    ColumnMapping::Matched { name: "name".into() },
                    ColumnMapping::Matched { name: "age".into() },
                ],
                type_mutations: Vec::new(),
            },
            row_diffs: vec![
                RowDiff {
                    key: "11".into(),
                    status: RowStatus::Added,
                    rownum_a: None,
                    rownum_b: Some(11),
                    cell_diffs: Vec::new(),
                },
                RowDiff {
                    key: "2".into(),
                    status: RowStatus::Modified,
                    rownum_a: Some(2),
                    rownum_b: Some(2),
                    cell_diffs: vec![CellDiff {
                        column: "age".into(),
                        value_a: Some("25".into()),
                        value_b: Some("26".into()),
                        type_mutation: None,
                    }],
                },
            ],
            stats: Vec::new(),
            policy_violations: Vec::new(),
            summary: DiffSummary {
                rows_added: 2,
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

    #[test]
    fn html_output_is_valid_html() {
        let html = to_html_string(&sample_report()).unwrap();
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<html"));
        assert!(html.contains("</html>"));
        assert!(html.contains("<head>"));
        assert!(html.contains("</head>"));
        assert!(html.contains("<body>"));
        assert!(html.contains("</body>"));
    }

    #[test]
    fn html_contains_title() {
        let html = to_html_string(&sample_report()).unwrap();
        assert!(html.contains("<title>rowdiff report</title>"));
    }

    #[test]
    fn html_contains_file_metadata() {
        let html = to_html_string(&sample_report()).unwrap();
        assert!(html.contains("a.csv"));
        assert!(html.contains("b.csv"));
        assert!(html.contains("10 rows"));
        assert!(html.contains("12 rows"));
    }

    #[test]
    fn html_contains_pk_info() {
        let html = to_html_string(&sample_report()).unwrap();
        assert!(html.contains("Primary Key"));
        assert!(html.contains("id"));
    }

    #[test]
    fn html_contains_summary_counts() {
        let html = to_html_string(&sample_report()).unwrap();
        assert!(html.contains("Added"));
        assert!(html.contains("Modified"));
        assert!(html.contains("Unchanged"));
    }

    #[test]
    fn html_contains_row_details() {
        let html = to_html_string(&sample_report()).unwrap();
        assert!(html.contains("Row Details"));
        assert!(html.contains("11")); // Added row key.
        assert!(html.contains("25")); // Old age value.
        assert!(html.contains("26")); // New age value.
    }

    #[test]
    fn html_contains_css() {
        let html = to_html_string(&sample_report()).unwrap();
        assert!(html.contains("<style>"));
        assert!(html.contains(".added"));
        assert!(html.contains(".deleted"));
        assert!(html.contains(".modified"));
    }

    #[test]
    fn html_escapes_special_characters() {
        let escaped = esc("<script>alert('xss')</script>");
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
        assert!(escaped.contains("&lt;"));
        assert!(escaped.contains("&gt;"));
    }

    #[test]
    fn html_with_schema_changes() {
        let mut report = sample_report();
        report.schema_diff.mappings.push(ColumnMapping::Added {
            name: "score".into(),
        });
        report.schema_diff.mappings.push(ColumnMapping::Removed {
            name: "legacy".into(),
        });

        let html = to_html_string(&report).unwrap();
        assert!(html.contains("Schema Changes"));
        assert!(html.contains("score"));
        assert!(html.contains("legacy"));
    }

    #[test]
    fn html_with_renamed_column() {
        let mut report = sample_report();
        report
            .schema_diff
            .mappings
            .push(ColumnMapping::Renamed(RenameCandidate {
                col_a: "user_id".into(),
                col_b: "userId".into(),
                name_score: 0.85,
                jaccard_score: 0.92,
                verdict: RenameVerdict::Rename,
            }));

        let html = to_html_string(&report).unwrap();
        assert!(html.contains("user_id"));
        assert!(html.contains("userId"));
        assert!(html.contains("Renamed"));
    }

    #[test]
    fn html_with_stats_table() {
        let mut report = sample_report();
        report.stats.push(StatsSummary {
            column: "age".into(),
            before: ColumnStats {
                count: 10,
                mean: 30.0,
                stddev: 5.0,
                min: 20.0,
                max: 40.0,
                p5: 21.0,
                p95: 39.0,
                null_ratio: 0.0,
            },
            after: ColumnStats {
                count: 12,
                mean: 31.0,
                stddev: 5.5,
                min: 20.0,
                max: 42.0,
                p5: 21.0,
                p95: 41.0,
                null_ratio: 0.0,
            },
            anomalies: vec![StatsAnomaly::SignificantShift {
                delta_pct: 3.3,
            }],
        });

        let html = to_html_string(&report).unwrap();
        assert!(html.contains("Statistics"));
        assert!(html.contains("Mean A"));
        assert!(html.contains("Mean B"));
        assert!(html.contains("30.00"));
        assert!(html.contains("31.00"));
        assert!(html.contains("SignificantShift"));
    }

    #[test]
    fn html_with_policy_violations() {
        let mut report = sample_report();
        report.policy_violations.push(PolicyViolation {
            rule: "no_pk_deletion".into(),
            severity: Severity::Error,
            message: "PK column deleted".into(),
            columns: vec!["id".into()],
        });

        let html = to_html_string(&report).unwrap();
        assert!(html.contains("Policy Violations"));
        assert!(html.contains("no_pk_deletion"));
        assert!(html.contains("PK column deleted"));
    }

    #[test]
    fn html_empty_diff_produces_minimal_output() {
        let mut report = sample_report();
        report.row_diffs.clear();
        report.summary.rows_added = 0;
        report.summary.rows_modified = 0;

        let html = to_html_string(&report).unwrap();
        assert!(html.contains("rowdiff report"));
        // Should NOT contain row details section.
        assert!(!html.contains("Row Details"));
    }

    #[test]
    fn html_write_to_buffer_succeeds() {
        let mut buf = Vec::new();
        write_html_report(&mut buf, &sample_report()).unwrap();
        assert!(!buf.is_empty());
        let html = String::from_utf8(buf).unwrap();
        assert!(html.contains("<!DOCTYPE html>"));
    }
}
