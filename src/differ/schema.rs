// src/differ/schema.rs — Phase 1: column-level diff with rename detection (§3.5).
// Step 7 of 20. Acceptance gate: rename detection scores match decision table.
//
// Runs BEFORE any row comparison. Produces ColumnMapping list + type mutations.
// Two signals combined: name similarity (Levenshtein normalized) + content
// correlation (Jaccard on sampled values).

use std::collections::HashSet;
use std::path::Path;

use strsim::levenshtein;

use crate::parser::csv::{CsvStream, CsvStreamError};
use crate::types::{
    ColumnMapping, ColumnTypeMutation, InferredType, RenameCandidate,
    RenameVerdict, SchemaDiff, TypeMutation,
};

/// Max values to sample per column for Jaccard content correlation.
const JACCARD_SAMPLE_SIZE: usize = 500;

/// Type inference sample: first 1000 + last 100 rows per §3.6.
const TYPE_SAMPLE_FIRST: usize = 1000;
const TYPE_SAMPLE_LAST: usize = 100;

/// Threshold for type inference: ≥ 90% of non-null values must parse.
const TYPE_INFERENCE_THRESHOLD: f64 = 0.90;

// ── Public API ─────────────────────────────────

/// Compute the full schema diff between two CSV files.
/// Returns column mappings (matched/renamed/added/removed) and type mutations.
pub fn diff_schema(
    path_a: &Path,
    path_b: &Path,
    rename_threshold: f64,
) -> Result<SchemaDiff, CsvStreamError> {
    let (headers_a, samples_a) = read_column_samples(path_a)?;
    let (headers_b, samples_b) = read_column_samples(path_b)?;

    let mappings = compute_mappings(
        &headers_a,
        &headers_b,
        &samples_a,
        &samples_b,
        rename_threshold,
    );

    let type_mutations = compute_type_mutations(
        &mappings,
        &headers_a,
        &headers_b,
        &samples_a,
        &samples_b,
    );

    Ok(SchemaDiff {
        mappings,
        type_mutations,
    })
}

// ── Rename Detection ───────────────────────────

/// Compute normalized Levenshtein name similarity (§3.5 Signal 1).
/// Returns value in [0.0, 1.0] where 1.0 = identical.
pub fn name_similarity(a: &str, b: &str) -> f64 {
    let max_len = a.len().max(b.len());
    if max_len == 0 {
        return 1.0;
    }
    let dist = levenshtein(a, b);
    1.0 - (dist as f64 / max_len as f64)
}

/// Compute Jaccard similarity on two sets of sampled string values (§3.5 Signal 2).
pub fn jaccard_similarity(values_a: &[String], values_b: &[String]) -> f64 {
    if values_a.is_empty() && values_b.is_empty() {
        return 1.0;
    }
    let set_a: HashSet<&str> = values_a.iter().map(|s| s.as_str()).collect();
    let set_b: HashSet<&str> = values_b.iter().map(|s| s.as_str()).collect();

    let intersection = set_a.intersection(&set_b).count();
    let union = set_a.union(&set_b).count();

    if union == 0 {
        return 0.0;
    }
    intersection as f64 / union as f64
}

/// Apply the §3.5 decision table to determine rename verdict.
pub fn rename_verdict(name_score: f64, jaccard_score: f64) -> RenameVerdict {
    if jaccard_score < 0.40 {
        RenameVerdict::NotARename
    } else if name_score >= 0.80 && jaccard_score >= 0.70 {
        RenameVerdict::Rename
    } else if name_score >= 0.50 && jaccard_score >= 0.70 {
        RenameVerdict::PossibleRename
    } else if name_score < 0.50 && jaccard_score >= 0.85 {
        RenameVerdict::PossibleSemanticRename
    } else {
        RenameVerdict::NotARename
    }
}

// ── Type Inference (§3.6) ──────────────────────

/// Infer the type of a column from sampled values.
pub fn infer_type(values: &[String], threshold: f64) -> InferredType {
    let non_null: Vec<&str> = values
        .iter()
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
        .collect();

    if non_null.is_empty() {
        return InferredType::String;
    }

    let total = non_null.len() as f64;

    let int_count = non_null.iter().filter(|v| v.parse::<i64>().is_ok()).count();
    if int_count as f64 / total >= threshold {
        return InferredType::Integer;
    }

    let float_count = non_null.iter().filter(|v| v.parse::<f64>().is_ok()).count();
    if float_count as f64 / total >= threshold {
        return InferredType::Float;
    }

    InferredType::String
}

/// Classify the type mutation between two inferred types (§3.6).
pub fn classify_type_mutation(
    from: InferredType,
    to: InferredType,
) -> Option<TypeMutation> {
    if from == to {
        return None;
    }
    match (from, to) {
        (InferredType::Integer, InferredType::Float) => {
            Some(TypeMutation::IntegerToFloat)
        }
        (InferredType::Float, InferredType::Integer) => {
            Some(TypeMutation::FloatToInteger)
        }
        (a, b) if a.widens_to(b) => {
            Some(TypeMutation::Widened { from: a, to: b })
        }
        (a, b) => Some(TypeMutation::Narrowed { from: a, to: b }),
    }
}

// ── Internal helpers ───────────────────────────

/// Read column samples from a CSV file for rename detection + type inference.
/// Returns (headers, per-column sample values).
fn read_column_samples(
    path: &Path,
) -> Result<(Vec<String>, Vec<Vec<String>>), CsvStreamError> {
    let mut stream = CsvStream::open(path, None)?;
    let headers = stream.headers().to_vec();
    let col_count = headers.len();

    // Collect first TYPE_SAMPLE_FIRST rows and track last TYPE_SAMPLE_LAST.
    let mut first_rows: Vec<Vec<String>> = Vec::new();
    let mut ring_buf: Vec<Vec<String>> = Vec::with_capacity(TYPE_SAMPLE_LAST);
    let mut total_rows = 0usize;

    stream.for_each_row(|_, record| {
        let row: Vec<String> = record.iter().map(|f| f.to_string()).collect();
        if first_rows.len() < TYPE_SAMPLE_FIRST {
            first_rows.push(row.clone());
        }
        // Ring buffer for last N rows.
        if ring_buf.len() < TYPE_SAMPLE_LAST {
            ring_buf.push(row);
        } else {
            ring_buf[total_rows % TYPE_SAMPLE_LAST] = row;
        }
        total_rows += 1;
        Ok(())
    })?;

    // Build per-column sample: first rows + last rows (deduplicated).
    let mut col_samples: Vec<Vec<String>> = vec![Vec::new(); col_count];

    for row in &first_rows {
        for (i, val) in row.iter().enumerate() {
            if i < col_count {
                col_samples[i].push(val.clone());
            }
        }
    }

    // Add last rows if they're beyond the first sample.
    if total_rows > TYPE_SAMPLE_FIRST {
        for row in &ring_buf {
            for (i, val) in row.iter().enumerate() {
                if i < col_count {
                    col_samples[i].push(val.clone());
                }
            }
        }
    }

    Ok((headers, col_samples))
}

/// Compute column mappings between two header sets.
fn compute_mappings(
    headers_a: &[String],
    headers_b: &[String],
    samples_a: &[Vec<String>],
    samples_b: &[Vec<String>],
    _rename_threshold: f64,
) -> Vec<ColumnMapping> {
    let set_a: HashSet<&str> = headers_a.iter().map(|s| s.as_str()).collect();
    let set_b: HashSet<&str> = headers_b.iter().map(|s| s.as_str()).collect();

    let mut mappings = Vec::new();
    let mut matched_b: HashSet<usize> = HashSet::new();

    // Pass 1: exact matches.
    for name_a in headers_a.iter() {
        if let Some(idx_b) = headers_b.iter().position(|h| h == name_a) {
            mappings.push(ColumnMapping::Matched {
                name: name_a.clone(),
            });
            matched_b.insert(idx_b);
        }
    }

    // Pass 2: rename detection for unmatched columns.
    let unmatched_a: Vec<(usize, &String)> = headers_a
        .iter()
        .enumerate()
        .filter(|(_, name)| !set_b.contains(name.as_str()))
        .collect();

    let unmatched_b: Vec<(usize, &String)> = headers_b
        .iter()
        .enumerate()
        .filter(|(idx, _)| !matched_b.contains(idx))
        .filter(|(_, name)| !set_a.contains(name.as_str()))
        .collect();

    // Track which B columns get matched as renames.
    let mut rename_matched_b: HashSet<usize> = HashSet::new();

    // Score all pairs, pick best matches greedily.
    let mut candidates: Vec<(usize, usize, RenameCandidate)> = Vec::new();

    for &(idx_a, name_a) in &unmatched_a {
        for &(idx_b, name_b) in &unmatched_b {
            let ns = name_similarity(name_a, name_b);

            // Sample values for Jaccard.
            let vals_a: Vec<String> = samples_a
                .get(idx_a)
                .map(|v| {
                    v.iter().take(JACCARD_SAMPLE_SIZE).cloned().collect()
                })
                .unwrap_or_default();
            let vals_b: Vec<String> = samples_b
                .get(idx_b)
                .map(|v| {
                    v.iter().take(JACCARD_SAMPLE_SIZE).cloned().collect()
                })
                .unwrap_or_default();

            let js = jaccard_similarity(&vals_a, &vals_b);
            let verdict = rename_verdict(ns, js);

            if verdict != RenameVerdict::NotARename {
                candidates.push((
                    idx_a,
                    idx_b,
                    RenameCandidate {
                        col_a: name_a.clone(),
                        col_b: name_b.clone(),
                        name_score: ns,
                        jaccard_score: js,
                        verdict,
                    },
                ));
            }
        }
    }

    // Sort by combined score descending for greedy matching.
    candidates.sort_by(|a, b| {
        let score_a = a.2.name_score + a.2.jaccard_score;
        let score_b = b.2.name_score + b.2.jaccard_score;
        score_b
            .partial_cmp(&score_a)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut rename_matched_a: HashSet<usize> = HashSet::new();

    for (idx_a, idx_b, candidate) in candidates {
        if rename_matched_a.contains(&idx_a) || rename_matched_b.contains(&idx_b)
        {
            continue;
        }
        mappings.push(ColumnMapping::Renamed(candidate));
        rename_matched_a.insert(idx_a);
        rename_matched_b.insert(idx_b);
    }

    // Pass 3: remaining unmatched = removed / added.
    for &(_, name_a) in &unmatched_a {
        let idx_a = headers_a.iter().position(|h| h == name_a).unwrap();
        if !rename_matched_a.contains(&idx_a) {
            mappings.push(ColumnMapping::Removed {
                name: name_a.clone(),
            });
        }
    }

    for &(idx_b, name_b) in &unmatched_b {
        if !rename_matched_b.contains(&idx_b) {
            mappings.push(ColumnMapping::Added {
                name: name_b.clone(),
            });
        }
    }

    mappings
}

/// Compute type mutations for mapped column pairs.
fn compute_type_mutations(
    mappings: &[ColumnMapping],
    headers_a: &[String],
    headers_b: &[String],
    samples_a: &[Vec<String>],
    samples_b: &[Vec<String>],
) -> Vec<ColumnTypeMutation> {
    let mut mutations = Vec::new();

    for mapping in mappings {
        let (name_a, name_b) = match mapping {
            ColumnMapping::Matched { name } => (name.as_str(), name.as_str()),
            ColumnMapping::Renamed(rc) => (rc.col_a.as_str(), rc.col_b.as_str()),
            _ => continue,
        };

        let idx_a = match headers_a.iter().position(|h| h == name_a) {
            Some(i) => i,
            None => continue,
        };
        let idx_b = match headers_b.iter().position(|h| h == name_b) {
            Some(i) => i,
            None => continue,
        };

        let type_a = infer_type(
            samples_a.get(idx_a).map(|v| v.as_slice()).unwrap_or(&[]),
            TYPE_INFERENCE_THRESHOLD,
        );
        let type_b = infer_type(
            samples_b.get(idx_b).map(|v| v.as_slice()).unwrap_or(&[]),
            TYPE_INFERENCE_THRESHOLD,
        );

        if let Some(mutation) = classify_type_mutation(type_a, type_b) {
            mutations.push(ColumnTypeMutation {
                column_a: name_a.to_string(),
                column_b: name_b.to_string(),
                type_a,
                type_b,
                mutation,
            });
        }
    }

    mutations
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

    // ── Name similarity ────────────────────────

    #[test]
    fn name_sim_identical() {
        assert!((name_similarity("user_id", "user_id") - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn name_sim_close_rename() {
        // user_id → userId: fairly similar
        let score = name_similarity("user_id", "userId");
        assert!(score >= 0.50, "score={score}, expected ≥ 0.50");
    }

    #[test]
    fn name_sim_different() {
        let score = name_similarity("user_id", "account_number");
        assert!(score < 0.50, "score={score}, expected < 0.50");
    }

    #[test]
    fn name_sim_empty_strings() {
        assert!((name_similarity("", "") - 1.0).abs() < f64::EPSILON);
    }

    // ── Jaccard similarity ─────────────────────

    #[test]
    fn jaccard_identical() {
        let vals: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        assert!((jaccard_similarity(&vals, &vals) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn jaccard_disjoint() {
        let a: Vec<String> = (0..10).map(|i| format!("a_{i}")).collect();
        let b: Vec<String> = (0..10).map(|i| format!("b_{i}")).collect();
        assert!((jaccard_similarity(&a, &b)).abs() < f64::EPSILON);
    }

    #[test]
    fn jaccard_partial_overlap() {
        let a: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        let b: Vec<String> = (5..15).map(|i| i.to_string()).collect();
        // Intersection: {5,6,7,8,9} = 5, Union: {0..14} = 15
        let j = jaccard_similarity(&a, &b);
        assert!((j - 5.0 / 15.0).abs() < 0.01);
    }

    #[test]
    fn jaccard_both_empty() {
        let empty: Vec<String> = Vec::new();
        assert!((jaccard_similarity(&empty, &empty) - 1.0).abs() < f64::EPSILON);
    }

    // ── Decision table (§3.5) ──────────────────

    #[test]
    fn verdict_high_confidence_rename() {
        // name_score ≥ 0.80, jaccard ≥ 0.70
        assert_eq!(rename_verdict(0.85, 0.75), RenameVerdict::Rename);
        assert_eq!(rename_verdict(0.80, 0.70), RenameVerdict::Rename);
        assert_eq!(rename_verdict(1.00, 1.00), RenameVerdict::Rename);
    }

    #[test]
    fn verdict_possible_rename() {
        // name_score ≥ 0.50 but < 0.80, jaccard ≥ 0.70
        assert_eq!(rename_verdict(0.60, 0.75), RenameVerdict::PossibleRename);
        assert_eq!(rename_verdict(0.50, 0.70), RenameVerdict::PossibleRename);
        assert_eq!(rename_verdict(0.79, 0.70), RenameVerdict::PossibleRename);
    }

    #[test]
    fn verdict_possible_semantic_rename() {
        // name_score < 0.50, jaccard ≥ 0.85
        assert_eq!(
            rename_verdict(0.30, 0.90),
            RenameVerdict::PossibleSemanticRename,
        );
        assert_eq!(
            rename_verdict(0.10, 0.85),
            RenameVerdict::PossibleSemanticRename,
        );
        assert_eq!(
            rename_verdict(0.49, 0.85),
            RenameVerdict::PossibleSemanticRename,
        );
    }

    #[test]
    fn verdict_not_a_rename() {
        // jaccard < 0.40
        assert_eq!(rename_verdict(0.95, 0.30), RenameVerdict::NotARename);
        assert_eq!(rename_verdict(0.10, 0.10), RenameVerdict::NotARename);
        // jaccard in [0.40, 0.70) with name < 0.50
        assert_eq!(rename_verdict(0.30, 0.50), RenameVerdict::NotARename);
    }

    #[test]
    fn verdict_boundary_cases() {
        // Exactly at boundaries
        assert_eq!(rename_verdict(0.80, 0.70), RenameVerdict::Rename);
        assert_eq!(rename_verdict(0.50, 0.70), RenameVerdict::PossibleRename);
        assert_eq!(
            rename_verdict(0.49, 0.85),
            RenameVerdict::PossibleSemanticRename,
        );
        assert_eq!(rename_verdict(0.80, 0.39), RenameVerdict::NotARename);
    }

    // ── Type inference ─────────────────────────

    #[test]
    fn infer_integer() {
        let vals: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        assert_eq!(infer_type(&vals, 0.90), InferredType::Integer);
    }

    #[test]
    fn infer_float() {
        let vals: Vec<String> = (0..100).map(|i| format!("{}.5", i)).collect();
        assert_eq!(infer_type(&vals, 0.90), InferredType::Float);
    }

    #[test]
    fn infer_string() {
        let vals: Vec<String> = (0..100).map(|i| format!("name_{i}")).collect();
        assert_eq!(infer_type(&vals, 0.90), InferredType::String);
    }

    #[test]
    fn infer_mixed_below_threshold() {
        // 80% integers, 20% strings — below 90% threshold.
        let mut vals: Vec<String> = (0..80).map(|i| i.to_string()).collect();
        vals.extend((0..20).map(|i| format!("x_{i}")));
        assert_eq!(infer_type(&vals, 0.90), InferredType::String);
    }

    #[test]
    fn infer_with_nulls() {
        // Nulls/empty should be ignored.
        let mut vals: Vec<String> = (0..90).map(|i| i.to_string()).collect();
        vals.extend(std::iter::repeat_n("".to_string(), 10));
        assert_eq!(infer_type(&vals, 0.90), InferredType::Integer);
    }

    // ── Type mutation classification ───────────

    #[test]
    fn mutation_int_to_float() {
        assert_eq!(
            classify_type_mutation(InferredType::Integer, InferredType::Float),
            Some(TypeMutation::IntegerToFloat),
        );
    }

    #[test]
    fn mutation_float_to_int() {
        assert_eq!(
            classify_type_mutation(InferredType::Float, InferredType::Integer),
            Some(TypeMutation::FloatToInteger),
        );
    }

    #[test]
    fn mutation_int_to_string() {
        assert_eq!(
            classify_type_mutation(InferredType::Integer, InferredType::String),
            Some(TypeMutation::Widened {
                from: InferredType::Integer,
                to: InferredType::String,
            }),
        );
    }

    #[test]
    fn mutation_same_type_is_none() {
        assert_eq!(
            classify_type_mutation(InferredType::Integer, InferredType::Integer),
            None,
        );
    }

    // ── Fixture-based schema diff ──────────────

    #[test]
    fn fixture_base_vs_adds_no_schema_change() {
        let diff = diff_schema(
            &fixture_path("a_base.csv"),
            &fixture_path("b_adds.csv"),
            0.80,
        )
        .unwrap();

        // Same schema — all columns matched.
        let matched_count = diff
            .mappings
            .iter()
            .filter(|m| matches!(m, ColumnMapping::Matched { .. }))
            .count();
        assert_eq!(matched_count, 5);
        assert!(diff.type_mutations.is_empty());
    }

    #[test]
    fn fixture_base_vs_renamed_col() {
        let diff = diff_schema(
            &fixture_path("a_base.csv"),
            &fixture_path("b_renamed_col.csv"),
            0.80,
        )
        .unwrap();

        // user_id → userId should be detected as a rename.
        let renames: Vec<&RenameCandidate> = diff
            .mappings
            .iter()
            .filter_map(|m| match m {
                ColumnMapping::Renamed(rc) => Some(rc),
                _ => None,
            })
            .collect();

        assert_eq!(renames.len(), 1, "Expected 1 rename, got {:?}", renames);
        assert_eq!(renames[0].col_a, "user_id");
        assert_eq!(renames[0].col_b, "userId");
        assert!(
            renames[0].name_score >= 0.50,
            "name_score={}, expected ≥ 0.50",
            renames[0].name_score,
        );
        assert!(
            renames[0].jaccard_score >= 0.70,
            "jaccard_score={}, expected ≥ 0.70",
            renames[0].jaccard_score,
        );
    }

    #[test]
    fn fixture_base_vs_reordered_all_matched() {
        let diff = diff_schema(
            &fixture_path("a_base.csv"),
            &fixture_path("b_reordered.csv"),
            0.80,
        )
        .unwrap();

        // Reordered but same column names — all matched, no renames.
        let matched_count = diff
            .mappings
            .iter()
            .filter(|m| matches!(m, ColumnMapping::Matched { .. }))
            .count();
        assert_eq!(matched_count, 5);

        let rename_count = diff
            .mappings
            .iter()
            .filter(|m| matches!(m, ColumnMapping::Renamed(_)))
            .count();
        assert_eq!(rename_count, 0);
    }

    #[test]
    fn added_and_removed_columns_detected() {
        // Create temp CSVs with different schemas.
        let dir = tempfile::tempdir().unwrap();

        let path_a = dir.path().join("a.csv");
        std::fs::write(&path_a, "id,name,old_col\n1,Alice,x\n2,Bob,y\n")
            .unwrap();

        let path_b = dir.path().join("b.csv");
        std::fs::write(&path_b, "id,name,new_col\n1,Alice,a\n2,Bob,b\n")
            .unwrap();

        let diff = diff_schema(&path_a, &path_b, 0.80).unwrap();

        let has_removed = diff
            .mappings
            .iter()
            .any(|m| matches!(m, ColumnMapping::Removed { name } if name == "old_col"));
        let has_added = diff
            .mappings
            .iter()
            .any(|m| matches!(m, ColumnMapping::Added { name } if name == "new_col"));

        assert!(has_removed, "Should detect old_col as removed");
        assert!(has_added, "Should detect new_col as added");
    }
}
