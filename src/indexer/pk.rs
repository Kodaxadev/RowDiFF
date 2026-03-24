// src/indexer/pk.rs — PK detection algorithm from spec §3.4.
// Step 5 of 20. Acceptance gate: unit tests on all 6 fixtures + dirty data.
//
// Algorithm summary:
// 1. Sample min(total_rows, 50_000) rows.
// 2. Score each column: discard nulls > threshold, discard cardinality < threshold.
// 3. Apply name bonus ("id") and numeric bonus.
// 4. Single winner → PK. Multiple → highest score. Zero → try composite pairs.
// 5. No composite pair → content hash fallback + warning.

use std::collections::HashSet;
use std::path::Path;

use crate::parser::csv::{CsvStream, CsvStreamError};
use crate::types::{InferredType, PkDetectionParams, PkResult, PkWarning};

/// ASCII Unit Separator for composite key serialization (§3.3).
pub const COMPOSITE_KEY_SEP: &str = "\x1F";

/// Type alias for composite-pair scoring: (col_a index+name, col_b index+name, cardinality).
type BestPair = ((usize, String), (usize, String), f64);

/// Run PK detection on a CSV file.
/// Returns the PK result and any warnings.
pub fn detect_pk(
    path: &Path,
    params: &PkDetectionParams,
) -> Result<(PkResult, Vec<PkWarning>), CsvStreamError> {
    let mut stream = CsvStream::open(path, None)?;
    let headers = stream.headers().to_vec();
    let col_count = headers.len();

    if col_count == 0 {
        return Ok((PkResult::ContentHashFallback, vec![PkWarning::NoPkDetected]));
    }

    // Collect sample rows (up to sample_size).
    let mut sample: Vec<Vec<String>> = Vec::new();
    stream.for_each_row(|row_num, record| {
        if row_num < params.sample_size {
            let row: Vec<String> = record.iter().map(|f| f.to_string()).collect();
            sample.push(row);
        }
        Ok(())
    })?;

    let sample_size = sample.len();
    if sample_size == 0 {
        return Ok((PkResult::ContentHashFallback, vec![PkWarning::NoPkDetected]));
    }

    detect_pk_from_sample(&headers, &sample, params)
}

/// Core PK detection logic operating on in-memory sample data.
/// Separated from IO for testability.
pub fn detect_pk_from_sample(
    headers: &[String],
    sample: &[Vec<String>],
    params: &PkDetectionParams,
) -> Result<(PkResult, Vec<PkWarning>), CsvStreamError> {
    let sample_size = sample.len();
    let mut warnings = Vec::new();

    // Phase 1: Score individual columns.
    let mut candidates: Vec<ColumnCandidate> = Vec::new();

    for (col_idx, col_name) in headers.iter().enumerate() {
        let values: Vec<&str> = sample
            .iter()
            .filter_map(|row| row.get(col_idx).map(|s| s.as_str()))
            .collect();

        let stats = column_stats(&values);

        // Discard if too many nulls.
        if stats.null_ratio > params.max_null_ratio {
            continue;
        }

        // Discard if cardinality below threshold.
        if stats.cardinality_ratio < params.uniqueness_threshold {
            continue;
        }

        // Compute score with bonuses.
        let mut score = stats.cardinality_ratio;
        if col_name.to_lowercase().contains("id") {
            score += params.name_bonus;
        }
        if stats.inferred_type == InferredType::Integer
            || stats.inferred_type == InferredType::Float
        {
            score += params.numeric_bonus;
        }

        candidates.push(ColumnCandidate {
            name: col_name.clone(),
            index: col_idx,
            cardinality_ratio: stats.cardinality_ratio,
            score,
        });
    }

    // Step 3-4: Pick winner from candidates.
    if candidates.len() == 1 {
        let c = &candidates[0];
        if c.cardinality_ratio < 1.0 {
            let dup_count =
                sample_size - (c.cardinality_ratio * sample_size as f64) as usize;
            warnings.push(PkWarning::DuplicatesFound {
                column: c.name.clone(),
                duplicate_count: dup_count,
                cardinality_ratio: c.cardinality_ratio,
            });
        }
        return Ok((
            PkResult::SingleColumn {
                column: c.name.clone(),
                cardinality_ratio: c.cardinality_ratio,
                score: c.score,
            },
            warnings,
        ));
    }

    if candidates.len() > 1 {
        // Pick highest score.
        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let c = &candidates[0];
        if c.cardinality_ratio < 1.0 {
            let dup_count =
                sample_size - (c.cardinality_ratio * sample_size as f64) as usize;
            warnings.push(PkWarning::DuplicatesFound {
                column: c.name.clone(),
                duplicate_count: dup_count,
                cardinality_ratio: c.cardinality_ratio,
            });
        }
        return Ok((
            PkResult::SingleColumn {
                column: c.name.clone(),
                cardinality_ratio: c.cardinality_ratio,
                score: c.score,
            },
            warnings,
        ));
    }

    // Step 5: No single-column candidate. Try composite pairs.
    // Only consider columns not discarded due to nulls.
    let eligible_cols: Vec<(usize, &String)> = headers
        .iter()
        .enumerate()
        .filter(|(col_idx, _)| {
            let values: Vec<&str> = sample
                .iter()
                .filter_map(|row| row.get(*col_idx).map(|s| s.as_str()))
                .collect();
            let stats = column_stats(&values);
            stats.null_ratio <= params.max_null_ratio
        })
        .collect();

    let mut best_pair: Option<BestPair> = None;

    for i in 0..eligible_cols.len() {
        for j in (i + 1)..eligible_cols.len() {
            let (idx_a, name_a) = eligible_cols[i];
            let (idx_b, name_b) = eligible_cols[j];

            // Compute joint cardinality.
            let mut unique_pairs = HashSet::new();
            for row in sample {
                let val_a = row.get(idx_a).map(|s| s.as_str()).unwrap_or("");
                let val_b = row.get(idx_b).map(|s| s.as_str()).unwrap_or("");
                let composite = format!("{}{}{}", val_a, COMPOSITE_KEY_SEP, val_b);
                unique_pairs.insert(composite);
            }

            let joint_card = unique_pairs.len() as f64 / sample_size as f64;
            if joint_card >= params.uniqueness_threshold {
                let is_better = match &best_pair {
                    None => true,
                    Some((.., best_card)) => joint_card > *best_card,
                };
                if is_better {
                    best_pair = Some((
                        (idx_a, name_a.clone()),
                        (idx_b, name_b.clone()),
                        joint_card,
                    ));
                }
            }
        }
    }

    if let Some(((_, name_a), (_, name_b), joint_card)) = best_pair {
        return Ok((
            PkResult::CompositeKey {
                columns: (name_a, name_b),
                joint_cardinality: joint_card,
            },
            warnings,
        ));
    }

    // Step 6: Fallback to content hash.
    warnings.push(PkWarning::NoPkDetected);
    Ok((PkResult::ContentHashFallback, warnings))
}

/// Serialize a row's PK value(s) into a single string key.
pub fn serialize_pk(
    row: &[String],
    pk_col_indices: &[usize],
) -> String {
    if pk_col_indices.len() == 1 {
        row.get(pk_col_indices[0])
            .cloned()
            .unwrap_or_default()
    } else {
        pk_col_indices
            .iter()
            .map(|&idx| row.get(idx).map(|s| s.as_str()).unwrap_or(""))
            .collect::<Vec<_>>()
            .join(COMPOSITE_KEY_SEP)
    }
}

/// Resolve PK column name(s) to column indices.
pub fn resolve_pk_indices(
    headers: &[String],
    pk_result: &PkResult,
) -> Vec<usize> {
    match pk_result {
        PkResult::SingleColumn { column, .. } => {
            headers
                .iter()
                .position(|h| h == column)
                .map(|i| vec![i])
                .unwrap_or_default()
        }
        PkResult::CompositeKey { columns, .. } => {
            let mut indices = Vec::new();
            if let Some(i) = headers.iter().position(|h| h == &columns.0) {
                indices.push(i);
            }
            if let Some(i) = headers.iter().position(|h| h == &columns.1) {
                indices.push(i);
            }
            indices
        }
        PkResult::Explicit { columns } => columns
            .iter()
            .filter_map(|c| headers.iter().position(|h| h == c))
            .collect(),
        PkResult::ContentHashFallback => Vec::new(),
    }
}

// ── Internal helpers ───────────────────────────

struct ColumnCandidate {
    name: String,
    #[allow(dead_code)]
    index: usize,
    cardinality_ratio: f64,
    score: f64,
}

struct ColumnAnalysis {
    null_ratio: f64,
    cardinality_ratio: f64,
    inferred_type: InferredType,
}

fn column_stats(values: &[&str]) -> ColumnAnalysis {
    let total = values.len();
    if total == 0 {
        return ColumnAnalysis {
            null_ratio: 1.0,
            cardinality_ratio: 0.0,
            inferred_type: InferredType::String,
        };
    }

    let null_count = values
        .iter()
        .filter(|v| v.is_empty() || v.eq_ignore_ascii_case("null") || v.eq_ignore_ascii_case("na"))
        .count();
    let null_ratio = null_count as f64 / total as f64;

    let mut unique = HashSet::new();
    for v in values {
        unique.insert(*v);
    }
    let cardinality_ratio = unique.len() as f64 / total as f64;

    let inferred_type = infer_column_type(values);

    ColumnAnalysis {
        null_ratio,
        cardinality_ratio,
        inferred_type,
    }
}

/// Quick type inference for PK scoring purposes.
/// Full type inference (§3.6) is more thorough; this just checks
/// if values are numeric for the bonus.
fn infer_column_type(values: &[&str]) -> InferredType {
    let non_null: Vec<&&str> = values
        .iter()
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("null"))
        .collect();

    if non_null.is_empty() {
        return InferredType::String;
    }

    let int_count = non_null
        .iter()
        .filter(|v| v.parse::<i64>().is_ok())
        .count();
    let int_ratio = int_count as f64 / non_null.len() as f64;
    if int_ratio >= 0.90 {
        return InferredType::Integer;
    }

    let float_count = non_null
        .iter()
        .filter(|v| v.parse::<f64>().is_ok())
        .count();
    let float_ratio = float_count as f64 / non_null.len() as f64;
    if float_ratio >= 0.90 {
        return InferredType::Float;
    }

    InferredType::String
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_path(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    fn default_params() -> PkDetectionParams {
        PkDetectionParams::default()
    }

    // ── Fixture tests ──────────────────────────

    #[test]
    fn fixture_a_base_detects_user_id() {
        let (result, warnings) =
            detect_pk(&fixture_path("a_base.csv"), &default_params()).unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "user_id");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }
        // Perfect cardinality → no duplicate warnings.
        assert!(
            !warnings.iter().any(|w| matches!(w, PkWarning::NoPkDetected)),
            "Should not fall back to content hash"
        );
    }

    #[test]
    fn fixture_b_adds_detects_user_id() {
        let (result, _) =
            detect_pk(&fixture_path("b_adds.csv"), &default_params()).unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "user_id");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }
    }

    #[test]
    fn fixture_b_removes_detects_user_id() {
        let (result, _) =
            detect_pk(&fixture_path("b_removes.csv"), &default_params()).unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "user_id");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }
    }

    #[test]
    fn fixture_b_modified_detects_user_id() {
        let (result, _) =
            detect_pk(&fixture_path("b_modified.csv"), &default_params()).unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "user_id");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }
    }

    #[test]
    fn fixture_b_renamed_col_detects_userid() {
        let (result, _) =
            detect_pk(&fixture_path("b_renamed_col.csv"), &default_params())
                .unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                // Column is "userId" (camelCase).
                assert_eq!(column, "userId");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }
    }

    #[test]
    fn fixture_b_reordered_detects_user_id() {
        let (result, _) =
            detect_pk(&fixture_path("b_reordered.csv"), &default_params())
                .unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "user_id");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }
    }

    // ── Dirty data / edge case tests ───────────

    #[test]
    fn all_duplicates_falls_back_to_hash() {
        let headers = vec!["status".to_string(), "count".to_string()];
        let sample: Vec<Vec<String>> = (0..100)
            .map(|i| {
                vec![
                    if i % 2 == 0 {
                        "active".to_string()
                    } else {
                        "inactive".to_string()
                    },
                    (i % 10).to_string(),
                ]
            })
            .collect();

        let (result, warnings) =
            detect_pk_from_sample(&headers, &sample, &default_params()).unwrap();
        assert_eq!(result, PkResult::ContentHashFallback);
        assert!(warnings.iter().any(|w| matches!(w, PkWarning::NoPkDetected)));
    }

    #[test]
    fn column_with_nulls_disqualified() {
        // "id" column has some nulls → should be disqualified (max_null_ratio=0.0).
        let headers = vec!["id".to_string(), "name".to_string()];
        let mut sample: Vec<Vec<String>> = (0..100)
            .map(|i| vec![i.to_string(), format!("name_{i}")])
            .collect();
        // Add a null to the id column.
        sample[50] = vec!["".to_string(), "name_50".to_string()];

        let (result, _) =
            detect_pk_from_sample(&headers, &sample, &default_params()).unwrap();
        // "id" is disqualified due to null. "name" is unique and should be PK.
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "name");
            }
            other => panic!("Expected SingleColumn(name), got {:?}", other),
        }
    }

    #[test]
    fn id_name_bonus_wins_tiebreak() {
        // Two columns both with perfect cardinality. "record_id" should
        // win over "email" because of the "id" name bonus.
        let headers = vec!["email".to_string(), "record_id".to_string()];
        let sample: Vec<Vec<String>> = (0..100)
            .map(|i| {
                vec![
                    format!("user{}@test.com", i),
                    i.to_string(),
                ]
            })
            .collect();

        let (result, _) =
            detect_pk_from_sample(&headers, &sample, &default_params()).unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "record_id");
            }
            other => panic!("Expected SingleColumn(record_id), got {:?}", other),
        }
    }

    #[test]
    fn numeric_bonus_applied() {
        // Two columns: both unique, neither has "id" in name.
        // Numeric column should get the bonus.
        let headers = vec!["code".to_string(), "sequence".to_string()];
        let sample: Vec<Vec<String>> = (0..100)
            .map(|i| {
                vec![
                    format!("code_{i}"),     // String type
                    i.to_string(),            // Integer type
                ]
            })
            .collect();

        let (result, _) =
            detect_pk_from_sample(&headers, &sample, &default_params()).unwrap();
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "sequence");
            }
            other => panic!("Expected SingleColumn(sequence), got {:?}", other),
        }
    }

    #[test]
    fn composite_key_detected() {
        // Neither column is unique alone, but together they are.
        // dept = i/20 → 5 unique values (0..4)
        // emp_num = i%20 → 20 unique values (0..19)
        // Together: 5×20 = 100 unique combos → cardinality 1.0
        // name = i%50 → 50 unique → 0.50 cardinality (below threshold)
        let headers = vec![
            "dept".to_string(),
            "emp_num".to_string(),
            "name".to_string(),
        ];
        let sample: Vec<Vec<String>> = (0..100)
            .map(|i| {
                vec![
                    format!("dept_{}", i / 20),   // 5 unique values.
                    format!("{}", i % 20),         // 20 unique values.
                    format!("name_{}", i % 50),    // 50 unique → 0.50
                ]
            })
            .collect();

        let (result, _) =
            detect_pk_from_sample(&headers, &sample, &default_params()).unwrap();
        match &result {
            PkResult::CompositeKey { columns, .. } => {
                assert!(
                    (columns.0 == "dept" && columns.1 == "emp_num")
                        || (columns.0 == "emp_num" && columns.1 == "dept"),
                    "Expected (dept, emp_num), got {:?}",
                    columns
                );
            }
            other => panic!("Expected CompositeKey, got {:?}", other),
        }
    }

    #[test]
    fn duplicate_warning_emitted() {
        // Column has 0.98 cardinality (2 dupes in 100).
        let headers = vec!["id".to_string(), "val".to_string()];
        let mut sample: Vec<Vec<String>> = (0..100)
            .map(|i| vec![i.to_string(), format!("v_{i}")])
            .collect();
        // Create 2 duplicates.
        sample[98] = vec!["0".to_string(), "v_98".to_string()];
        sample[99] = vec!["1".to_string(), "v_99".to_string()];

        let (result, warnings) =
            detect_pk_from_sample(&headers, &sample, &default_params()).unwrap();

        // Should still select "id" (cardinality = 0.98 = threshold).
        match &result {
            PkResult::SingleColumn { column, .. } => {
                assert_eq!(column, "id");
            }
            other => panic!("Expected SingleColumn, got {:?}", other),
        }

        // Should warn about duplicates.
        assert!(
            warnings.iter().any(|w| matches!(
                w,
                PkWarning::DuplicatesFound { column, .. } if column == "id"
            )),
            "Expected DuplicatesFound warning for id"
        );
    }

    #[test]
    fn empty_file_returns_fallback() {
        let headers: Vec<String> = vec!["a".to_string()];
        let sample: Vec<Vec<String>> = Vec::new();

        let (result, warnings) =
            detect_pk_from_sample(&headers, &sample, &default_params()).unwrap();
        assert_eq!(result, PkResult::ContentHashFallback);
        assert!(warnings.iter().any(|w| matches!(w, PkWarning::NoPkDetected)));
    }

    #[test]
    fn configurable_threshold() {
        // With threshold 1.0, a column with 0.99 cardinality should fail.
        let mut params = default_params();
        params.uniqueness_threshold = 1.0;

        let headers = vec!["id".to_string()];
        let mut sample: Vec<Vec<String>> =
            (0..100).map(|i| vec![i.to_string()]).collect();
        sample[99] = vec!["0".to_string()]; // One duplicate → 0.99

        let (result, _) =
            detect_pk_from_sample(&headers, &sample, &params).unwrap();
        assert_eq!(result, PkResult::ContentHashFallback);
    }

    // ── Utility tests ──────────────────────────

    #[test]
    fn serialize_pk_single() {
        let row = vec!["42".to_string(), "Alice".to_string()];
        assert_eq!(serialize_pk(&row, &[0]), "42");
    }

    #[test]
    fn serialize_pk_composite() {
        let row = vec!["dept_a".to_string(), "42".to_string(), "Alice".to_string()];
        let key = serialize_pk(&row, &[0, 1]);
        assert_eq!(key, format!("dept_a{}42", COMPOSITE_KEY_SEP));
    }

    #[test]
    fn resolve_pk_indices_single() {
        let headers = vec!["a".into(), "b".into(), "c".into()];
        let result = PkResult::SingleColumn {
            column: "b".into(),
            cardinality_ratio: 1.0,
            score: 1.0,
        };
        assert_eq!(resolve_pk_indices(&headers, &result), vec![1]);
    }

    #[test]
    fn resolve_pk_indices_composite() {
        let headers = vec!["x".into(), "y".into(), "z".into()];
        let result = PkResult::CompositeKey {
            columns: ("x".into(), "z".into()),
            joint_cardinality: 1.0,
        };
        assert_eq!(resolve_pk_indices(&headers, &result), vec![0, 2]);
    }

    #[test]
    fn resolve_pk_indices_fallback_empty() {
        let headers = vec!["a".into()];
        assert_eq!(
            resolve_pk_indices(&headers, &PkResult::ContentHashFallback),
            Vec::<usize>::new(),
        );
    }
}
