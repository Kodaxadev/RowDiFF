// src/reporter/json.rs — JSON output format for diff reports.
// Step 11 of 20. Acceptance gate: produces valid JSON from fixtures.
//
// Serializes a DiffReport (or parts of it) to JSON using serde_json.
// The output is designed to be machine-readable for CI pipelines,
// GitHub App PR comments, and downstream tooling.

use std::io::{self, Write};

use serde::Serialize;

use crate::types::{
    ColumnMapping, DiffReport, DiffSummary, PkResult, PkWarning,
    PolicyViolation, StatsSummary,
};

/// Write a full DiffReport as pretty-printed JSON to a writer.
pub fn write_json_report<W: Write>(
    writer: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    let json = serde_json::to_string_pretty(report)
        .map_err(io::Error::other)?;
    writer.write_all(json.as_bytes())?;
    writer.write_all(b"\n")?;
    Ok(())
}

/// Write a full DiffReport as compact JSON (single line) to a writer.
pub fn write_json_compact<W: Write>(
    writer: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    let json = serde_json::to_string(report)
        .map_err(io::Error::other)?;
    writer.write_all(json.as_bytes())?;
    writer.write_all(b"\n")?;
    Ok(())
}

/// Serialize a DiffReport to a JSON string (pretty).
pub fn to_json_string(report: &DiffReport) -> Result<String, String> {
    serde_json::to_string_pretty(report)
        .map_err(|e| format!("JSON serialization error: {e}"))
}

/// A lightweight JSON summary for quick CI checks.
/// Contains only counts and policy violations — no row-level detail.
#[derive(Debug, Clone, Serialize)]
pub struct JsonSummaryReport {
    pub file_a: String,
    pub file_b: String,
    pub primary_key: PkSummary,
    pub summary: DiffSummary,
    pub schema_changes: SchemaSummary,
    pub stats: Vec<StatsSummary>,
    pub policy_violations: Vec<PolicyViolation>,
    pub pk_warnings: Vec<PkWarning>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PkSummary {
    pub method: String,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SchemaSummary {
    pub matched: usize,
    pub renamed: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// Build a lightweight summary report from a DiffReport.
pub fn build_summary_report(report: &DiffReport) -> JsonSummaryReport {
    let pk_summary = match &report.pk_result {
        PkResult::SingleColumn { column, .. } => PkSummary {
            method: "auto-detected".to_string(),
            columns: vec![column.clone()],
        },
        PkResult::CompositeKey { columns, .. } => PkSummary {
            method: "auto-detected-composite".to_string(),
            columns: vec![columns.0.clone(), columns.1.clone()],
        },
        PkResult::ContentHashFallback => PkSummary {
            method: "content-hash-fallback".to_string(),
            columns: Vec::new(),
        },
        PkResult::Explicit { columns } => PkSummary {
            method: "explicit".to_string(),
            columns: columns.clone(),
        },
    };

    let mut matched = 0;
    let mut renamed = 0;
    let mut added = Vec::new();
    let mut removed = Vec::new();

    for mapping in &report.schema_diff.mappings {
        match mapping {
            ColumnMapping::Matched { .. } => matched += 1,
            ColumnMapping::Renamed(_) => renamed += 1,
            ColumnMapping::Added { name } => added.push(name.clone()),
            ColumnMapping::Removed { name } => removed.push(name.clone()),
        }
    }

    JsonSummaryReport {
        file_a: report.file_a.path.to_string_lossy().to_string(),
        file_b: report.file_b.path.to_string_lossy().to_string(),
        primary_key: pk_summary,
        summary: report.summary.clone(),
        schema_changes: SchemaSummary {
            matched,
            renamed,
            added,
            removed,
        },
        stats: report.stats.clone(),
        policy_violations: report.policy_violations.clone(),
        pk_warnings: report.pk_warnings.clone(),
    }
}

/// Write the lightweight summary as JSON.
pub fn write_json_summary<W: Write>(
    writer: &mut W,
    report: &DiffReport,
) -> io::Result<()> {
    let summary = build_summary_report(report);
    let json = serde_json::to_string_pretty(&summary)
        .map_err(io::Error::other)?;
    writer.write_all(json.as_bytes())?;
    writer.write_all(b"\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::*;
    use std::path::PathBuf;

    fn make_test_report() -> DiffReport {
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
                RowDiff {
                    key: "3".into(),
                    status: RowStatus::Modified,
                    rownum_a: Some(2),
                    rownum_b: Some(2),
                    cell_diffs: vec![CellDiff {
                        column: "age".into(),
                        value_a: Some("28".into()),
                        value_b: Some("29".into()),
                        type_mutation: None,
                    }],
                },
            ],
            stats: vec![StatsSummary {
                column: "score".into(),
                before: ColumnStats {
                    count: 10,
                    mean: 85.26,
                    stddev: 7.12,
                    min: 73.8,
                    max: 95.0,
                    p5: 74.0,
                    p95: 94.5,
                    null_ratio: 0.0,
                },
                after: ColumnStats {
                    count: 10,
                    mean: 86.54,
                    stddev: 6.10,
                    min: 76.1,
                    max: 95.0,
                    p5: 76.5,
                    p95: 94.8,
                    null_ratio: 0.0,
                },
                anomalies: Vec::new(),
            }],
            policy_violations: Vec::new(),
            summary: DiffSummary {
                rows_added: 0,
                rows_deleted: 0,
                rows_modified: 2,
                rows_unchanged: 8,
                columns_added: 0,
                columns_removed: 0,
                columns_renamed: 0,
                columns_type_changed: 0,
            },
        }
    }

    #[test]
    fn json_output_is_valid_json() {
        let report = make_test_report();
        let json_str = to_json_string(&report).unwrap();

        // Parse it back to verify it's valid JSON.
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).expect("Invalid JSON produced");

        assert!(parsed.is_object());
    }

    #[test]
    fn json_contains_required_fields() {
        let report = make_test_report();
        let json_str = to_json_string(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        // Top-level fields.
        assert!(parsed.get("file_a").is_some());
        assert!(parsed.get("file_b").is_some());
        assert!(parsed.get("pk_result").is_some());
        assert!(parsed.get("schema_diff").is_some());
        assert!(parsed.get("row_diffs").is_some());
        assert!(parsed.get("stats").is_some());
        assert!(parsed.get("summary").is_some());
        assert!(parsed.get("policy_violations").is_some());
    }

    #[test]
    fn json_summary_counts_correct() {
        let report = make_test_report();
        let json_str = to_json_string(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        let summary = parsed.get("summary").unwrap();
        assert_eq!(summary["rows_added"], 0);
        assert_eq!(summary["rows_deleted"], 0);
        assert_eq!(summary["rows_modified"], 2);
        assert_eq!(summary["rows_unchanged"], 8);
    }

    #[test]
    fn json_row_diffs_have_cell_details() {
        let report = make_test_report();
        let json_str = to_json_string(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        let row_diffs = parsed.get("row_diffs").unwrap().as_array().unwrap();
        assert_eq!(row_diffs.len(), 2);

        let first = &row_diffs[0];
        assert_eq!(first["key"], "2");
        assert_eq!(first["status"], "modified");

        let cell_diffs = first["cell_diffs"].as_array().unwrap();
        assert_eq!(cell_diffs.len(), 1);
        assert_eq!(cell_diffs[0]["column"], "email");
        assert_eq!(cell_diffs[0]["value_a"], "bob@example.com");
        assert_eq!(cell_diffs[0]["value_b"], "bob@newdomain.com");
    }

    #[test]
    fn json_pk_result_serialized() {
        let report = make_test_report();
        let json_str = to_json_string(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        let pk = parsed.get("pk_result").unwrap();
        assert!(pk.get("SingleColumn").is_some());
        assert_eq!(pk["SingleColumn"]["column"], "user_id");
    }

    #[test]
    fn json_stats_included() {
        let report = make_test_report();
        let json_str = to_json_string(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        let stats = parsed.get("stats").unwrap().as_array().unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0]["column"], "score");
        assert!(stats[0]["before"]["mean"].as_f64().unwrap() > 80.0);
    }

    #[test]
    fn json_write_to_buffer() {
        let report = make_test_report();
        let mut buf = Vec::new();
        write_json_report(&mut buf, &report).unwrap();

        let output = String::from_utf8(buf).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&output).expect("Buffer output is valid JSON");
        assert!(parsed.is_object());
    }

    #[test]
    fn json_compact_is_single_line() {
        let report = make_test_report();
        let mut buf = Vec::new();
        write_json_compact(&mut buf, &report).unwrap();

        let output = String::from_utf8(buf).unwrap();
        // Compact JSON should be a single line (plus trailing newline).
        let lines: Vec<&str> = output.trim().split('\n').collect();
        assert_eq!(lines.len(), 1, "Compact JSON should be one line");

        // Still valid JSON.
        let _: serde_json::Value =
            serde_json::from_str(&output).expect("Compact output is valid JSON");
    }

    #[test]
    fn json_summary_report() {
        let report = make_test_report();
        let mut buf = Vec::new();
        write_json_summary(&mut buf, &report).unwrap();

        let output = String::from_utf8(buf).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();

        assert_eq!(parsed["primary_key"]["method"], "auto-detected");
        assert_eq!(parsed["primary_key"]["columns"][0], "user_id");
        assert_eq!(parsed["schema_changes"]["matched"], 5);
        assert_eq!(parsed["schema_changes"]["renamed"], 0);
        assert_eq!(parsed["summary"]["rows_modified"], 2);
    }

    #[test]
    fn json_round_trip_preserves_data() {
        let report = make_test_report();
        let json_str = to_json_string(&report).unwrap();

        // Deserialize back to DiffReport.
        let deserialized: DiffReport =
            serde_json::from_str(&json_str).expect("Round-trip deserialization failed");

        assert_eq!(deserialized.summary, report.summary);
        assert_eq!(deserialized.row_diffs.len(), report.row_diffs.len());
        assert_eq!(deserialized.row_diffs[0].key, "2");
        assert_eq!(deserialized.stats.len(), 1);
    }

    #[test]
    fn json_with_policy_violations() {
        let mut report = make_test_report();
        report.policy_violations.push(PolicyViolation {
            rule: "no_type_widening".into(),
            severity: Severity::Warn,
            message: "Column 'age' widened from integer to float".into(),
            columns: vec!["age".into()],
        });

        let json_str = to_json_string(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        let violations = parsed["policy_violations"].as_array().unwrap();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0]["rule"], "no_type_widening");
        assert_eq!(violations[0]["severity"], "warn");
    }

    #[test]
    fn json_with_renamed_columns() {
        let mut report = make_test_report();
        report.schema_diff.mappings.push(ColumnMapping::Renamed(
            RenameCandidate {
                col_a: "user_id".into(),
                col_b: "userId".into(),
                name_score: 0.75,
                jaccard_score: 1.0,
                verdict: RenameVerdict::PossibleRename,
            },
        ));

        let json_str = to_json_string(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        let mappings = parsed["schema_diff"]["mappings"].as_array().unwrap();
        let renamed = mappings
            .iter()
            .find(|m| m.get("Renamed").is_some())
            .expect("Should have Renamed mapping");
        assert_eq!(renamed["Renamed"]["col_a"], "user_id");
        assert_eq!(renamed["Renamed"]["col_b"], "userId");
    }
}
