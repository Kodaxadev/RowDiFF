// src/git/merge_driver.rs — Git merge driver for three-way CSV merges.
// Step 17 of 20. Acceptance gate: merge driver resolves fixture conflicts.
//
// Implements §5.2: `rowdiff git-merge %O %A %B %L %P`
// Loads three CSV files (ancestor, ours, theirs), detects PK from
// ancestor, classifies each row's merge scenario, applies the
// configured strategy, and writes the result to the "ours" path.

use std::collections::BTreeSet;
use std::path::Path;

use crate::config;
use crate::indexer::pk::detect_pk;
use crate::merger::semantic::validate_merge_strategy;
use crate::merger::strategies::{
    check_schema_divergence, execute_merge, RowPresence,
};
use crate::parser::csv::{read_all_rows, CsvStreamError};
use crate::types::{
    Config, MergeResult, MergeStrategy, PkResult,
};

// ──────────────────────────────────────────────
// Public API
// ──────────────────────────────────────────────

/// Options for the merge driver.
pub struct MergeOptions {
    pub config_path: Option<std::path::PathBuf>,
    pub strategy_override: Option<MergeStrategy>,
    pub path_hint: String,
}

/// Run the three-way merge pipeline.
///
/// Returns the MergeResult and the merged CSV content as a string.
/// Exit codes: 0 = clean merge, 1 = conflicts, 2 = schema divergence.
pub fn run_merge_pipeline(
    ancestor_path: &Path,
    ours_path: &Path,
    theirs_path: &Path,
    opts: &MergeOptions,
) -> Result<MergePipelineResult, MergeDriverError> {
    // 1. Load config.
    let config = load_merge_config(opts)?;

    // 2. Read all three files into memory.
    let (headers_base, rows_base) = read_csv(ancestor_path)?;
    let (headers_ours, rows_ours) = read_csv(ours_path)?;
    let (headers_theirs, rows_theirs) = read_csv(theirs_path)?;

    // 3. Check schema divergence (§4.3).
    if let Err(msg) = check_schema_divergence(&headers_ours, &headers_theirs) {
        return Ok(MergePipelineResult {
            result: MergeResult {
                resolved_rows: Vec::new(),
                conflicts: Vec::new(),
                exit_code: 2,
            },
            merged_csv: String::new(),
            error_message: Some(msg),
        });
    }

    // 4. Determine PK from ancestor.
    let pk_result = detect_merge_pk(ancestor_path, &config, &opts.path_hint)?;

    // 5. Determine merge strategy.
    let strategy = resolve_strategy(&config, opts)?;

    // 6. Validate strategy against semantic annotations (§4.1).
    if let Some(fc) = config.file_config(&opts.path_hint) {
        validate_merge_strategy(fc, &headers_base)
            .map_err(|e| MergeDriverError::Validation(e.to_string()))?;
    }

    // 7. Build keyed row maps for all three inputs.
    let pk_indices = resolve_pk_col_indices(&pk_result, &headers_base);
    let base_map = build_keyed_rows(&rows_base, &pk_indices);
    let ours_map = build_keyed_rows(&rows_ours, &pk_indices);
    let theirs_map = build_keyed_rows(&rows_theirs, &pk_indices);

    // 8. Collect all unique keys in stable order.
    let all_keys = collect_all_keys(&base_map, &ours_map, &theirs_map);

    // 9. Build merge input tuples.
    let merge_rows: Vec<(String, RowPresence, RowPresence, RowPresence)> =
        all_keys
            .iter()
            .map(|key| {
                let b = lookup_presence(&base_map, key);
                let o = lookup_presence(&ours_map, key);
                let t = lookup_presence(&theirs_map, key);
                (key.clone(), b, o, t)
            })
            .collect();

    // 10. Execute merge.
    let result = execute_merge(&merge_rows, &strategy);

    // 11. Build merged CSV output.
    let merged_csv = build_merged_csv(&headers_ours, &result);

    Ok(MergePipelineResult {
        result,
        merged_csv,
        error_message: None,
    })
}

/// Write the merge result to the "ours" file (Git convention).
pub fn write_merge_output(
    ours_path: &Path,
    merged_csv: &str,
) -> Result<(), MergeDriverError> {
    std::fs::write(ours_path, merged_csv)
        .map_err(MergeDriverError::Io)
}

/// Full result of the merge pipeline.
pub struct MergePipelineResult {
    pub result: MergeResult,
    pub merged_csv: String,
    pub error_message: Option<String>,
}

// ──────────────────────────────────────────────
// Internal helpers
// ──────────────────────────────────────────────

/// Keyed row: (key_string, values).
type KeyedRows = Vec<(String, Vec<String>)>;

fn read_csv(
    path: &Path,
) -> Result<(Vec<String>, Vec<Vec<String>>), MergeDriverError> {
    read_all_rows(path).map_err(MergeDriverError::Csv)
}

fn load_merge_config(
    opts: &MergeOptions,
) -> Result<Config, MergeDriverError> {
    if let Some(ref path) = opts.config_path {
        config::load_config(path)
            .map_err(MergeDriverError::Config)
    } else {
        let default_path = std::path::Path::new(config::CONFIG_FILE_NAME);
        config::load_config(default_path)
            .map_err(MergeDriverError::Config)
    }
}

fn detect_merge_pk(
    ancestor_path: &Path,
    config: &Config,
    path_hint: &str,
) -> Result<PkResult, MergeDriverError> {
    // Check config for explicit PK first.
    if let Some(fc) = config.file_config(path_hint) {
        if let Some(ref pk_name) = fc.primary_key {
            if pk_name != "auto" {
                let columns: Vec<String> = pk_name
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .collect();
                return Ok(PkResult::Explicit { columns });
            }
        }
    }

    // Auto-detect from ancestor.
    let params = config.pk_params_for(path_hint);
    let (pk_result, _warnings) =
        detect_pk(ancestor_path, &params).map_err(MergeDriverError::Csv)?;
    Ok(pk_result)
}

fn resolve_strategy(
    config: &Config,
    opts: &MergeOptions,
) -> Result<MergeStrategy, MergeDriverError> {
    // CLI override takes priority.
    if let Some(ref s) = opts.strategy_override {
        return Ok(s.clone());
    }

    // Check config for file-specific strategy.
    if let Some(fc) = config.file_config(&opts.path_hint) {
        if let Some(ref s) = fc.merge_strategy {
            return Ok(s.clone());
        }
    }

    // Default to pk-wins-ours.
    Ok(MergeStrategy::PkWinsOurs)
}

/// Get column indices for PK columns.
fn resolve_pk_col_indices(pk: &PkResult, headers: &[String]) -> Vec<usize> {
    let pk_cols = match pk {
        PkResult::SingleColumn { column, .. } => vec![column.clone()],
        PkResult::CompositeKey { columns, .. } => {
            vec![columns.0.clone(), columns.1.clone()]
        }
        PkResult::Explicit { columns } => columns.clone(),
        PkResult::ContentHashFallback => return Vec::new(),
    };

    pk_cols
        .iter()
        .filter_map(|col| headers.iter().position(|h| h == col))
        .collect()
}

/// Build a keyed row list from raw rows using PK column indices.
fn build_keyed_rows(
    rows: &[Vec<String>],
    pk_indices: &[usize],
) -> KeyedRows {
    rows.iter()
        .map(|row| {
            let key = if pk_indices.is_empty() {
                // Content hash fallback: use all values joined.
                row.join("\x1F")
            } else {
                pk_indices
                    .iter()
                    .map(|&i| row.get(i).map(|s| s.as_str()).unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join("\x1F")
            };
            (key, row.clone())
        })
        .collect()
}

/// Collect all unique keys across three inputs in insertion order.
fn collect_all_keys(
    base: &KeyedRows,
    ours: &KeyedRows,
    theirs: &KeyedRows,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut keys = Vec::new();

    for (key, _) in base.iter().chain(ours.iter()).chain(theirs.iter()) {
        if seen.insert(key.clone()) {
            keys.push(key.clone());
        }
    }
    keys
}

/// Look up a key in a keyed row list.
fn lookup_presence(keyed: &KeyedRows, key: &str) -> RowPresence {
    keyed
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, vals)| RowPresence::Present(vals.clone()))
        .unwrap_or(RowPresence::Absent)
}

/// Build CSV output from merge result.
fn build_merged_csv(
    headers: &[String],
    result: &MergeResult,
) -> String {
    let mut out = String::new();

    // Header row.
    out.push_str(&csv_escape_row(headers));
    out.push('\n');

    // Data rows.
    for row in &result.resolved_rows {
        out.push_str(&csv_escape_row(&row.values));
        out.push('\n');
    }

    out
}

/// Escape a row of values for CSV output.
fn csv_escape_row(values: &[String]) -> String {
    values
        .iter()
        .map(|v| csv_escape_field(v))
        .collect::<Vec<_>>()
        .join(",")
}

/// Escape a single CSV field (RFC 4180).
fn csv_escape_field(field: &str) -> String {
    if field.contains(',')
        || field.contains('"')
        || field.contains('\n')
        || field.contains('\r')
    {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

// ──────────────────────────────────────────────
// Error type
// ──────────────────────────────────────────────

#[derive(Debug)]
pub enum MergeDriverError {
    Csv(CsvStreamError),
    Config(String),
    Validation(String),
    Io(std::io::Error),
}

impl std::fmt::Display for MergeDriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Csv(e) => write!(f, "CSV error: {e}"),
            Self::Config(e) => write!(f, "Config error: {e}"),
            Self::Validation(e) => write!(f, "Validation error: {e}"),
            Self::Io(e) => write!(f, "IO error: {e}"),
        }
    }
}

impl std::error::Error for MergeDriverError {}

// ──────────────────────────────────────────────
// Tests
// ──────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    /// Write CSV content to a temp file and return its path.
    fn write_temp_csv(content: &str) -> NamedTempFile {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f.flush().unwrap();
        f
    }

    fn default_opts() -> MergeOptions {
        MergeOptions {
            config_path: None,
            strategy_override: None,
            path_hint: "test.csv".to_string(),
        }
    }

    // ── §4.3: Both added same row → deduplicate ──

    #[test]
    fn merge_both_added_identical_deduplicates() {
        let base = write_temp_csv("id,name,age\n");
        let ours = write_temp_csv("id,name,age\n4,Diana,28\n");
        let theirs = write_temp_csv("id,name,age\n4,Diana,28\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert_eq!(result.result.resolved_rows.len(), 1);
        assert!(result.result.conflicts.is_empty());
        assert!(result.merged_csv.contains("Diana"));
    }

    // ── §4.3: Both deleted same row ──

    #[test]
    fn merge_both_deleted_same_row() {
        let base = write_temp_csv("id,name\n1,Alice\n2,Bob\n");
        let ours = write_temp_csv("id,name\n1,Alice\n");
        let theirs = write_temp_csv("id,name\n1,Alice\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert_eq!(result.result.resolved_rows.len(), 1);
        // Only Alice should remain.
        assert!(result.merged_csv.contains("Alice"));
        assert!(!result.merged_csv.contains("Bob"));
    }

    // ── §4.3: Both modified same row, same result ──

    #[test]
    fn merge_both_modified_same_result() {
        let base = write_temp_csv("id,name,age\n1,Alice,30\n");
        let ours = write_temp_csv("id,name,age\n1,Alice,31\n");
        let theirs = write_temp_csv("id,name,age\n1,Alice,31\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert!(result.merged_csv.contains("31"));
    }

    // ── §4.3: Both modified differently + pk-wins-ours ──

    #[test]
    fn merge_both_modified_different_pk_wins_ours() {
        let base = write_temp_csv("id,name,age\n1,Alice,30\n");
        let ours = write_temp_csv("id,name,age\n1,Alice,31\n");
        let theirs = write_temp_csv("id,name,age\n1,Alice,32\n");

        let opts = MergeOptions {
            strategy_override: Some(MergeStrategy::PkWinsOurs),
            ..default_opts()
        };

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &opts,
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert!(result.merged_csv.contains("31"));
        assert!(!result.merged_csv.contains("32"));
    }

    // ── §4.3: Both modified differently + pk-wins-theirs ──

    #[test]
    fn merge_both_modified_different_pk_wins_theirs() {
        let base = write_temp_csv("id,name,age\n1,Alice,30\n");
        let ours = write_temp_csv("id,name,age\n1,Alice,31\n");
        let theirs = write_temp_csv("id,name,age\n1,Alice,32\n");

        let opts = MergeOptions {
            strategy_override: Some(MergeStrategy::PkWinsTheirs),
            ..default_opts()
        };

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &opts,
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert!(result.merged_csv.contains("32"));
    }

    // ── §4.3: Delete vs modify = ALWAYS conflict ──

    #[test]
    fn merge_delete_vs_modify_always_conflicts() {
        let base = write_temp_csv("id,name,age\n1,Alice,30\n2,Bob,25\n");
        let ours = write_temp_csv("id,name,age\n1,Alice,30\n");
        let theirs = write_temp_csv("id,name,age\n1,Alice,30\n2,Bob,26\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 1);
        assert_eq!(result.result.conflicts.len(), 1);
        assert!(result.result.conflicts[0].reason.contains("deleted"));
    }

    // ── §4.3: Schema divergence → exit 2 ──

    #[test]
    fn merge_schema_divergence_exits_2() {
        let base = write_temp_csv("id,name,age\n1,Alice,30\n");
        let ours = write_temp_csv("id,name,score\n1,Alice,95\n");
        let theirs = write_temp_csv("id,name,rank\n1,Alice,1\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 2);
        assert!(result.error_message.is_some());
        assert!(result.error_message.unwrap().contains("SCHEMA CONFLICT"));
    }

    // ── Non-conflicting: ours-only changes ──

    #[test]
    fn merge_only_ours_modified() {
        let base = write_temp_csv("id,name\n1,Alice\n2,Bob\n");
        let ours = write_temp_csv("id,name\n1,Alice\n2,Bobby\n");
        let theirs = write_temp_csv("id,name\n1,Alice\n2,Bob\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert!(result.merged_csv.contains("Bobby"));
    }

    // ── Non-conflicting: theirs-only additions ──

    #[test]
    fn merge_theirs_adds_rows() {
        let base = write_temp_csv("id,name\n1,Alice\n");
        let ours = write_temp_csv("id,name\n1,Alice\n");
        let theirs = write_temp_csv("id,name\n1,Alice\n2,Bob\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert_eq!(result.result.resolved_rows.len(), 2);
        assert!(result.merged_csv.contains("Bob"));
    }

    // ── Clean merge with mixed changes ──

    #[test]
    fn merge_mixed_non_conflicting_changes() {
        let base = write_temp_csv(
            "id,name,age\n1,Alice,30\n2,Bob,25\n3,Carol,28\n",
        );
        // Ours: modify Alice age, add Diana.
        let ours = write_temp_csv(
            "id,name,age\n1,Alice,31\n2,Bob,25\n3,Carol,28\n4,Diana,22\n",
        );
        // Theirs: modify Bob age, delete Carol.
        let theirs = write_temp_csv(
            "id,name,age\n1,Alice,30\n2,Bob,26\n",
        );

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        // Alice=31 (ours), Bob=26 (theirs), Carol deleted, Diana added.
        assert!(result.merged_csv.contains("31")); // Alice's age from ours.
        assert!(result.merged_csv.contains("26")); // Bob's age from theirs.
        assert!(!result.merged_csv.contains("Carol"));
        assert!(result.merged_csv.contains("Diana"));
        assert_eq!(result.result.resolved_rows.len(), 3);
    }

    // ── Write merge output ──

    #[test]
    fn write_merge_output_creates_file() {
        let base = write_temp_csv("id,name\n1,Alice\n");
        let ours = write_temp_csv("id,name\n1,Alice\n");
        let theirs = write_temp_csv("id,name\n1,Alice\n2,Bob\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        // Write to a new temp file.
        let output = NamedTempFile::new().unwrap();
        write_merge_output(output.path(), &result.merged_csv).unwrap();

        let content = std::fs::read_to_string(output.path()).unwrap();
        assert!(content.contains("id,name"));
        assert!(content.contains("Bob"));
    }

    // ── CSV escaping ──

    #[test]
    fn csv_escape_handles_commas() {
        assert_eq!(csv_escape_field("hello,world"), "\"hello,world\"");
    }

    #[test]
    fn csv_escape_handles_quotes() {
        assert_eq!(csv_escape_field("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    #[test]
    fn csv_escape_plain_value() {
        assert_eq!(csv_escape_field("hello"), "hello");
    }

    // ── Identical files = clean merge ──

    #[test]
    fn merge_identical_files_clean() {
        let base = write_temp_csv("id,name\n1,Alice\n2,Bob\n");
        let ours = write_temp_csv("id,name\n1,Alice\n2,Bob\n");
        let theirs = write_temp_csv("id,name\n1,Alice\n2,Bob\n");

        let result = run_merge_pipeline(
            base.path(),
            ours.path(),
            theirs.path(),
            &default_opts(),
        )
        .unwrap();

        assert_eq!(result.result.exit_code, 0);
        assert_eq!(result.result.resolved_rows.len(), 2);
        assert!(result.result.conflicts.is_empty());
    }
}
