// tests/cli_integration.rs — End-to-end CLI integration tests.
// Step 19 of 20. Acceptance gate: all assert_cmd integration tests pass.
//
// Tests the compiled `rowdiff` binary as an external process using
// assert_cmd and predicates. Verifies CLI flags, output formats,
// exit codes, and error handling against the canonical fixtures.

use assert_cmd::Command;
use predicates::prelude::*;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn rowdiff() -> Command {
    Command::cargo_bin("rowdiff").unwrap()
}

// ──────────────────────────────────────────────
// Help and version
// ──────────────────────────────────────────────

#[test]
fn help_flag_prints_usage() {
    rowdiff()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("rowdiff"))
        .stdout(predicate::str::contains("--format"))
        .stdout(predicate::str::contains("--config"))
        .stdout(predicate::str::contains("--primary-key"));
}

#[test]
fn version_flag_prints_version() {
    rowdiff()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("rowdiff"));
}

// ──────────────────────────────────────────────
// Error cases
// ──────────────────────────────────────────────

#[test]
fn no_args_prints_error() {
    rowdiff()
        .assert()
        .failure()
        .stderr(predicate::str::contains("two CSV files required"));
}

#[test]
fn missing_file_a_prints_error() {
    rowdiff()
        .args(["nonexistent.csv", fixture("b_adds.csv").to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("file not found"));
}

#[test]
fn missing_file_b_prints_error() {
    rowdiff()
        .args([fixture("a_base.csv").to_str().unwrap(), "nonexistent.csv"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("file not found"));
}

#[test]
fn invalid_format_rejected() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "--format",
            "xml",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value"));
}

// ──────────────────────────────────────────────
// Exit codes
// ──────────────────────────────────────────────

#[test]
fn identical_files_exit_0() {
    let a = fixture("a_base.csv");
    rowdiff()
        .args([a.to_str().unwrap(), a.to_str().unwrap()])
        .assert()
        .code(0);
}

#[test]
fn added_rows_exit_1() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
        ])
        .assert()
        .code(1);
}

#[test]
fn deleted_rows_exit_1() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_removes.csv").to_str().unwrap(),
        ])
        .assert()
        .code(1);
}

#[test]
fn modified_rows_exit_1() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_modified.csv").to_str().unwrap(),
        ])
        .assert()
        .code(1);
}

// ──────────────────────────────────────────────
// Terminal output format (default)
// ──────────────────────────────────────────────

#[test]
fn terminal_output_contains_header() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("rowdiff"));
}

#[test]
fn terminal_output_shows_added_count() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("3 added"));
}

#[test]
fn terminal_output_shows_deleted_count() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_removes.csv").to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("2 deleted"));
}

#[test]
fn terminal_output_shows_modified_count() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_modified.csv").to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("5 modified"));
}

// ──────────────────────────────────────────────
// JSON output format
// ──────────────────────────────────────────────

#[test]
fn json_output_is_valid_json() {
    let output = rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stdout)
        .expect("Output should be valid JSON");

    assert!(parsed.get("summary").is_some());
    assert!(parsed.get("pk_result").is_some());
    assert!(parsed.get("row_diffs").is_some());
}

#[test]
fn json_output_has_correct_counts() {
    let output = rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "-f",
            "json",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    let summary = parsed.get("summary").unwrap();
    assert_eq!(summary["rows_added"], 3);
    assert_eq!(summary["rows_deleted"], 0);
    assert_eq!(summary["rows_modified"], 0);
}

#[test]
fn json_output_for_identical_files_is_empty_diff() {
    let a = fixture("a_base.csv");
    let output = rowdiff()
        .args([a.to_str().unwrap(), a.to_str().unwrap(), "-f", "json"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));

    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    let summary = parsed.get("summary").unwrap();
    assert_eq!(summary["rows_added"], 0);
    assert_eq!(summary["rows_deleted"], 0);
    assert_eq!(summary["rows_modified"], 0);
    assert_eq!(summary["rows_unchanged"], 10);
}

// ──────────────────────────────────────────────
// HTML output format
// ──────────────────────────────────────────────

#[test]
fn html_output_is_valid_html() {
    let output = rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "--format",
            "html",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("<!DOCTYPE html>"));
    assert!(stdout.contains("<html"));
    assert!(stdout.contains("</html>"));
    assert!(stdout.contains("rowdiff report"));
}

// ──────────────────────────────────────────────
// CLI flag combinations
// ──────────────────────────────────────────────

#[test]
fn primary_key_override_works() {
    let output = rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "--primary-key",
            "user_id",
            "-f",
            "json",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    // Should use explicit PK.
    let pk = parsed.get("pk_result").unwrap();
    assert!(
        pk.get("Explicit").is_some(),
        "Expected Explicit PK, got: {pk}"
    );
}

#[test]
fn no_color_flag_accepted() {
    // Just verify it doesn't error.
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "--no-color",
        ])
        .assert()
        .code(1);
}

#[test]
fn summary_only_flag_accepted() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "--summary-only",
        ])
        .assert()
        .code(1);
}

#[test]
fn max_rows_flag_accepted() {
    rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_adds.csv").to_str().unwrap(),
            "--max-rows",
            "10",
        ])
        .assert()
        .code(1);
}

// ──────────────────────────────────────────────
// Schema diff detection
// ──────────────────────────────────────────────

#[test]
fn renamed_column_detected_in_output() {
    let output = rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_renamed_col.csv").to_str().unwrap(),
            "-f",
            "json",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    let schema = parsed.get("schema_diff").unwrap();
    let mappings = schema.get("mappings").unwrap().as_array().unwrap();

    let has_rename = mappings.iter().any(|m| {
        m.get("Renamed").is_some()
    });
    assert!(has_rename, "Should detect column rename");
}

#[test]
fn reordered_columns_still_match() {
    let output = rowdiff()
        .args([
            fixture("a_base.csv").to_str().unwrap(),
            fixture("b_reordered.csv").to_str().unwrap(),
            "-f",
            "json",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    // All 5 columns should be matched (possibly in different order).
    let schema = parsed.get("schema_diff").unwrap();
    let mappings = schema.get("mappings").unwrap().as_array().unwrap();
    assert_eq!(mappings.len(), 5);
}

// ──────────────────────────────────────────────
// Git-diff subcommand
// ──────────────────────────────────────────────

#[test]
fn git_diff_help_prints() {
    rowdiff()
        .args(["git-diff", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("old-file")
            .or(predicate::str::contains("OLD_FILE")));
}

#[test]
fn git_diff_with_fixture_files() {
    rowdiff()
        .args([
            "git-diff",
            "data.csv",
            fixture("a_base.csv").to_str().unwrap(),
            "abc123",
            "100644",
            fixture("b_adds.csv").to_str().unwrap(),
            "def456",
            "100644",
        ])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("rowdiff"));
}

// ──────────────────────────────────────────────
// Git-merge subcommand
// ──────────────────────────────────────────────

#[test]
fn git_merge_help_prints() {
    rowdiff()
        .args(["git-merge", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ancestor")
            .or(predicate::str::contains("ANCESTOR")));
}
