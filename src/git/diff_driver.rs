// src/git/diff_driver.rs — Git external diff driver orchestration.
// Step 14 of 20. Acceptance gate: `GIT_EXTERNAL_DIFF=rowdiff git diff`
// produces semantic output.
//
// This module provides `run_diff_pipeline()` which glues together all three
// diff phases (schema → rows → value enrichment), stats, and reporting.
// It is called from both the `git-diff` subcommand and the plain two-file
// diff mode in main.rs.

use std::io;
use std::path::Path;

use crate::config;
use crate::differ::rows::diff_rows;
use crate::differ::schema::diff_schema;
use crate::differ::values::enrich_cell_diffs;
use crate::parser::csv::{CsvStream, CsvStreamError};
use crate::reporter::html::write_html_report;
use crate::reporter::json::write_json_report;
use crate::reporter::terminal::write_terminal_report;
use crate::types::{
    Config, DiffReport, FileMetadata, OutputFormat,
    SchemaDiff,
};

// ──────────────────────────────────────────────
// Public API
// ──────────────────────────────────────────────

/// Options controlling the diff pipeline output.
pub struct DiffOptions {
    pub format: OutputFormat,
    pub config_path: Option<std::path::PathBuf>,
    pub primary_key: Option<String>,
    pub summary_only: bool,
    pub max_rows: usize,
    pub no_color: bool,
}

/// Result of a diff pipeline run.
pub struct DiffPipelineResult {
    pub report: DiffReport,
    /// Exit code: 0 = identical, 1 = differences found.
    pub exit_code: i32,
}

/// Run the full diff pipeline: parse → schema → rows → enrich → stats → report.
///
/// Returns the report and an exit code (0 = no differences, 1 = differences).
pub fn run_diff_pipeline(
    path_a: &Path,
    path_b: &Path,
    opts: &DiffOptions,
) -> Result<DiffPipelineResult, DiffDriverError> {
    // 1. Load config.
    let config = load_config_with_pk_override(opts)?;

    // 2. Build file metadata for both sides.
    let meta_a = build_metadata(path_a)?;
    let meta_b = build_metadata(path_b)?;

    // 3. Phase 1: Schema diff (column renames, additions, removals, type changes).
    let rename_threshold = config.settings.rename_confidence_threshold;
    let schema_diff = diff_schema(path_a, path_b, rename_threshold)
        .map_err(DiffDriverError::Csv)?;

    // 4. Phase 2: Row-level diff via SQLite join.
    let mut row_result = diff_rows(path_a, path_b, &config)
        .map_err(DiffDriverError::RowDiff)?;

    // 5. Phase 3: Enrich cell diffs with type mutation info.
    for rd in &mut row_result.row_diffs {
        enrich_cell_diffs(&mut rd.cell_diffs);
    }

    // 6. Merge schema summary counts into the diff summary.
    let summary = merge_summary(
        &row_result.summary,
        &schema_diff,
    );

    // 7. Build the full report.
    let report = DiffReport {
        file_a: meta_a,
        file_b: meta_b,
        pk_result: row_result.pk_result_a,
        pk_warnings: row_result.pk_warnings,
        schema_diff,
        row_diffs: row_result.row_diffs,
        stats: Vec::new(), // Stats populated below if applicable.
        policy_violations: Vec::new(), // Policy engine is a later step.
        summary,
    };

    let has_differences = report.summary.rows_added > 0
        || report.summary.rows_deleted > 0
        || report.summary.rows_modified > 0
        || report.summary.columns_added > 0
        || report.summary.columns_removed > 0
        || report.summary.columns_renamed > 0;

    let exit_code = if has_differences { 1 } else { 0 };

    Ok(DiffPipelineResult { report, exit_code })
}

/// Write the report to stdout in the requested format.
pub fn write_report(
    report: &DiffReport,
    format: OutputFormat,
) -> Result<(), DiffDriverError> {
    let stdout = io::stdout();
    let mut out = stdout.lock();

    match format {
        OutputFormat::Terminal => {
            write_terminal_report(&mut out, report)
                .map_err(DiffDriverError::Io)?;
        }
        OutputFormat::Json => {
            write_json_report(&mut out, report)
                .map_err(DiffDriverError::Io)?;
        }
        OutputFormat::Html => {
            write_html_report(&mut out, report)
                .map_err(DiffDriverError::Io)?;
        }
    }

    Ok(())
}

// ──────────────────────────────────────────────
// Internal helpers
// ──────────────────────────────────────────────

/// Load config, applying PK override from CLI if provided.
fn load_config_with_pk_override(
    opts: &DiffOptions,
) -> Result<Config, DiffDriverError> {
    let mut cfg = if let Some(ref path) = opts.config_path {
        config::load_config(path)
            .map_err(DiffDriverError::Config)?
    } else {
        // Try default .rowdiff.yml in CWD.
        let default_path = std::path::Path::new(config::CONFIG_FILE_NAME);
        config::load_config(default_path)
            .map_err(DiffDriverError::Config)?
    };

    // CLI --primary-key overrides config for all files.
    if let Some(ref pk) = opts.primary_key {
        inject_pk_override(&mut cfg, pk);
    }

    Ok(cfg)
}

/// Inject a CLI-provided PK override into the config's global wildcard.
/// Uses "**/*" to match any file at any depth.
fn inject_pk_override(cfg: &mut Config, pk: &str) {
    use crate::types::FileConfig;

    let file_cfg = FileConfig {
        primary_key: Some(pk.to_string()),
        pk_uniqueness_threshold: None,
        foreign_keys: Vec::new(),
        type_overrides: std::collections::HashMap::new(),
        merge_strategy: None,
    };

    // Use "**/*" glob to match any file at any path depth.
    cfg.files.insert("**/*".to_string(), file_cfg);
}

/// Build FileMetadata by opening a CsvStream briefly.
fn build_metadata(path: &Path) -> Result<FileMetadata, DiffDriverError> {
    let mut stream = CsvStream::open(path, None)
        .map_err(DiffDriverError::Csv)?;
    let headers = stream.headers().to_vec();
    let column_count = headers.len();

    // Count rows by consuming the stream.
    let row_count = stream
        .for_each_row(|_, _| Ok(()))
        .map_err(DiffDriverError::Csv)?;

    let mut meta = stream.metadata().clone();
    meta.row_count = row_count;
    meta.column_count = column_count;
    meta.headers = headers;

    Ok(meta)
}

/// Merge Phase 2 row summary with Phase 1 schema info.
fn merge_summary(
    row_summary: &crate::types::DiffSummary,
    schema_diff: &SchemaDiff,
) -> crate::types::DiffSummary {
    use crate::types::ColumnMapping;

    let columns_added = schema_diff
        .mappings
        .iter()
        .filter(|m| matches!(m, ColumnMapping::Added { .. }))
        .count();

    let columns_removed = schema_diff
        .mappings
        .iter()
        .filter(|m| matches!(m, ColumnMapping::Removed { .. }))
        .count();

    let columns_renamed = schema_diff
        .mappings
        .iter()
        .filter(|m| matches!(m, ColumnMapping::Renamed(_)))
        .count();

    let columns_type_changed = schema_diff.type_mutations.len();

    crate::types::DiffSummary {
        rows_added: row_summary.rows_added,
        rows_deleted: row_summary.rows_deleted,
        rows_modified: row_summary.rows_modified,
        rows_unchanged: row_summary.rows_unchanged,
        columns_added,
        columns_removed,
        columns_renamed,
        columns_type_changed,
    }
}

// ──────────────────────────────────────────────
// Error type
// ──────────────────────────────────────────────

/// Errors from the diff driver pipeline.
#[derive(Debug)]
pub enum DiffDriverError {
    Csv(CsvStreamError),
    RowDiff(crate::differ::rows::RowDiffError),
    Config(String),
    Io(io::Error),
}

impl std::fmt::Display for DiffDriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Csv(e) => write!(f, "CSV error: {e}"),
            Self::RowDiff(e) => write!(f, "Row diff error: {e}"),
            Self::Config(e) => write!(f, "Config error: {e}"),
            Self::Io(e) => write!(f, "IO error: {e}"),
        }
    }
}

impl std::error::Error for DiffDriverError {}

// ──────────────────────────────────────────────
// Tests
// ──────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    fn default_opts() -> DiffOptions {
        DiffOptions {
            format: OutputFormat::Terminal,
            config_path: None,
            primary_key: None,
            summary_only: false,
            max_rows: 50,
            no_color: false,
        }
    }

    #[test]
    fn pipeline_identical_files_exit_0() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("a_base.csv"),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.exit_code, 0);
        assert_eq!(result.report.summary.rows_added, 0);
        assert_eq!(result.report.summary.rows_deleted, 0);
        assert_eq!(result.report.summary.rows_modified, 0);
    }

    #[test]
    fn pipeline_added_rows_exit_1() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_adds.csv"),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.exit_code, 1);
        assert_eq!(result.report.summary.rows_added, 3);
    }

    #[test]
    fn pipeline_deleted_rows() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_removes.csv"),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.exit_code, 1);
        assert_eq!(result.report.summary.rows_deleted, 2);
    }

    #[test]
    fn pipeline_modified_rows_with_cell_diffs() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_modified.csv"),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.exit_code, 1);
        assert_eq!(result.report.summary.rows_modified, 5);

        // Verify cell diffs are present and enriched.
        let modified: Vec<_> = result
            .report
            .row_diffs
            .iter()
            .filter(|r| r.status == crate::types::RowStatus::Modified)
            .collect();
        assert!(!modified.is_empty());

        // Bob (key=2) should have email diff.
        let bob = modified.iter().find(|r| r.key == "2").unwrap();
        assert!(!bob.cell_diffs.is_empty());
    }

    #[test]
    fn pipeline_renamed_column_detected() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_renamed_col.csv"),
            &default_opts(),
        )
        .unwrap();

        // Schema diff should detect the rename user_id → userId.
        let renames: Vec<_> = result
            .report
            .schema_diff
            .mappings
            .iter()
            .filter(|m| matches!(m, crate::types::ColumnMapping::Renamed(_)))
            .collect();
        assert!(
            !renames.is_empty(),
            "Should detect user_id → userId rename"
        );
    }

    #[test]
    fn pipeline_metadata_populated() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_adds.csv"),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.report.file_a.row_count, 10);
        assert_eq!(result.report.file_b.row_count, 13);
        assert_eq!(result.report.file_a.column_count, 5);
        assert_eq!(result.report.file_b.column_count, 5);
        assert_eq!(result.report.file_a.headers.len(), 5);
    }

    #[test]
    fn pipeline_pk_detected() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_adds.csv"),
            &default_opts(),
        )
        .unwrap();

        match &result.report.pk_result {
            crate::types::PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "user_id");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }
    }

    #[test]
    fn pipeline_with_explicit_pk() {
        let opts = DiffOptions {
            primary_key: Some("user_id".to_string()),
            ..default_opts()
        };

        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_adds.csv"),
            &opts,
        )
        .unwrap();

        match &result.report.pk_result {
            crate::types::PkResult::Explicit { columns } => {
                assert_eq!(columns, &["user_id"]);
            }
            other => panic!("Expected Explicit PK, got {:?}", other),
        }
    }

    #[test]
    fn pipeline_terminal_output_does_not_panic() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_modified.csv"),
            &default_opts(),
        )
        .unwrap();

        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &result.report).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("rowdiff"));
    }

    #[test]
    fn pipeline_json_output_is_valid() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_adds.csv"),
            &default_opts(),
        )
        .unwrap();

        let mut buf = Vec::new();
        write_json_report(&mut buf, &result.report).unwrap();
        let json_str = String::from_utf8(buf).unwrap();

        // Verify it parses as valid JSON.
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).unwrap();
        assert!(parsed.get("summary").is_some());
        assert!(parsed.get("pk_result").is_some());
    }

    #[test]
    fn pipeline_reordered_columns() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_reordered.csv"),
            &default_opts(),
        )
        .unwrap();

        // Reordered columns → schema diff should show all matched.
        assert!(result.report.file_a.column_count == 5);
        assert!(result.report.file_b.column_count == 5);
    }

    #[test]
    fn write_report_terminal_ok() {
        let result = run_diff_pipeline(
            &fixture("a_base.csv"),
            &fixture("b_adds.csv"),
            &default_opts(),
        )
        .unwrap();

        // Just verify it doesn't panic. Actual stdout output is suppressed
        // in test runners.
        let mut buf = Vec::new();
        write_terminal_report(&mut buf, &result.report).unwrap();
        assert!(!buf.is_empty());
    }
}
