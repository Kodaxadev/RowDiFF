// src/merger/semantic.rs — Delta vs cumulative column enforcement for merge.
// Step 15 of 20. Acceptance gate: `sum` on cumulative column returns error.
//
// Implements §4.1: `--strategy=sum` is ONLY valid for columns annotated as
// `semantic: delta`. Attempting `sum` on a cumulative (default) column
// is a hard error with a helpful message suggesting `pk-wins-ours`.
//
// This module validates merge strategy + column annotation combinations
// BEFORE any merge operation begins, so we fail fast with a clear message.

use std::collections::HashMap;

use crate::types::{
    FileConfig, MergeStrategy, RowDiffError, SemanticKind, TypeOverride,
};

// ──────────────────────────────────────────────
// Public API
// ──────────────────────────────────────────────

/// Validate that the merge strategy is compatible with column annotations.
///
/// Must be called before executing any merge. Returns `Ok(())` if all
/// columns pass validation, or `Err` with a descriptive message if
/// any column violates the semantic constraint.
pub fn validate_merge_strategy(
    file_config: &FileConfig,
    columns: &[String],
) -> Result<(), RowDiffError> {
    let strategy = match &file_config.merge_strategy {
        Some(s) => s,
        None => return Ok(()), // No strategy = nothing to validate.
    };

    // Only `Sum` has semantic restrictions.
    if !matches!(strategy, MergeStrategy::Sum) {
        return Ok(());
    }

    // Sum strategy: every column must be validated.
    validate_sum_strategy(&file_config.type_overrides, columns)
}

/// Validate that `sum` is only applied to delta columns.
///
/// For `sum` to be valid, EVERY numeric column that will be summed
/// must have `semantic: delta` in its type override. Columns without
/// a type override default to `semantic: cumulative` (per §4.1).
fn validate_sum_strategy(
    overrides: &HashMap<String, TypeOverride>,
    columns: &[String],
) -> Result<(), RowDiffError> {
    for col in columns {
        let semantic = column_semantic_kind(overrides, col);
        if semantic == SemanticKind::Cumulative {
            return Err(RowDiffError::InvalidMergeStrategy {
                strategy: "sum".to_string(),
                column: col.clone(),
                reason: format!(
                    "column '{}' is marked semantic:cumulative (the default). \
                     Sum-on-merge is only valid for delta columns \
                     (semantic: delta). Did you mean --strategy=pk-wins-ours?",
                    col
                ),
            });
        }
    }
    Ok(())
}

/// Look up the semantic kind for a column.
/// Returns `Cumulative` (the default) if no override is set.
pub fn column_semantic_kind(
    overrides: &HashMap<String, TypeOverride>,
    column: &str,
) -> SemanticKind {
    overrides
        .get(column)
        .map(|o| o.semantic)
        .unwrap_or_default()
}

/// Check if a specific column is eligible for sum-on-merge.
pub fn is_sum_eligible(
    overrides: &HashMap<String, TypeOverride>,
    column: &str,
) -> bool {
    column_semantic_kind(overrides, column) == SemanticKind::Delta
}

/// Validate a single column for sum compatibility.
/// Returns a human-readable error message if invalid, or None if OK.
pub fn check_sum_column(
    overrides: &HashMap<String, TypeOverride>,
    column: &str,
) -> Option<String> {
    let semantic = column_semantic_kind(overrides, column);
    if semantic == SemanticKind::Cumulative {
        Some(format!(
            "ERROR: --strategy=sum applied to column '{}' which is marked \
             semantic:cumulative.\nSum-on-merge is only valid for delta \
             columns (semantic: delta).\nDid you mean --strategy=pk-wins-ours?",
            column
        ))
    } else {
        None
    }
}

/// Build a map of column → SemanticKind for all columns in a file.
pub fn build_semantic_map(
    overrides: &HashMap<String, TypeOverride>,
    columns: &[String],
) -> HashMap<String, SemanticKind> {
    columns
        .iter()
        .map(|col| {
            let kind = column_semantic_kind(overrides, col);
            (col.clone(), kind)
        })
        .collect()
}

/// Filter columns to only those eligible for sum-on-merge.
pub fn delta_columns(
    overrides: &HashMap<String, TypeOverride>,
    columns: &[String],
) -> Vec<String> {
    columns
        .iter()
        .filter(|col| is_sum_eligible(overrides, col))
        .cloned()
        .collect()
}

// ──────────────────────────────────────────────
// Tests
// ──────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{MergeStrategy, SemanticKind, TypeOverride};

    fn make_override(semantic: SemanticKind) -> TypeOverride {
        TypeOverride {
            type_name: "integer".to_string(),
            semantic,
        }
    }

    fn make_file_config(
        strategy: Option<MergeStrategy>,
        overrides: HashMap<String, TypeOverride>,
    ) -> FileConfig {
        FileConfig {
            primary_key: None,
            pk_uniqueness_threshold: None,
            foreign_keys: Vec::new(),
            type_overrides: overrides,
            merge_strategy: strategy,
        }
    }

    // ── §4.1: Sum on cumulative = error ──────────

    #[test]
    fn sum_on_cumulative_column_returns_error() {
        let overrides = HashMap::new(); // No override → default cumulative.
        let fc = make_file_config(Some(MergeStrategy::Sum), overrides);
        let cols = vec!["quantity".to_string()];

        let result = validate_merge_strategy(&fc, &cols);
        assert!(result.is_err());

        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("cumulative"),
            "Error should mention 'cumulative': {err}"
        );
        assert!(
            err.contains("quantity"),
            "Error should mention column name: {err}"
        );
        assert!(
            err.contains("pk-wins-ours"),
            "Error should suggest alternative: {err}"
        );
    }

    #[test]
    fn sum_on_explicitly_cumulative_column_returns_error() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "current_stock".to_string(),
            make_override(SemanticKind::Cumulative),
        );

        let fc = make_file_config(Some(MergeStrategy::Sum), overrides);
        let cols = vec!["current_stock".to_string()];

        let result = validate_merge_strategy(&fc, &cols);
        assert!(result.is_err());

        let err = result.unwrap_err().to_string();
        assert!(err.contains("current_stock"));
    }

    #[test]
    fn sum_on_delta_column_succeeds() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "units_sold_delta".to_string(),
            make_override(SemanticKind::Delta),
        );

        let fc = make_file_config(Some(MergeStrategy::Sum), overrides);
        let cols = vec!["units_sold_delta".to_string()];

        let result = validate_merge_strategy(&fc, &cols);
        assert!(result.is_ok());
    }

    #[test]
    fn sum_fails_if_any_column_is_cumulative() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "delta_col".to_string(),
            make_override(SemanticKind::Delta),
        );
        // "other_col" has no override → cumulative by default.

        let fc = make_file_config(Some(MergeStrategy::Sum), overrides);
        let cols = vec![
            "delta_col".to_string(),
            "other_col".to_string(),
        ];

        let result = validate_merge_strategy(&fc, &cols);
        assert!(result.is_err());

        let err = result.unwrap_err().to_string();
        assert!(err.contains("other_col"));
    }

    // ── Non-sum strategies always pass ───────────

    #[test]
    fn pk_wins_ours_always_valid() {
        let fc = make_file_config(
            Some(MergeStrategy::PkWinsOurs),
            HashMap::new(),
        );
        let cols = vec!["any_column".to_string()];

        assert!(validate_merge_strategy(&fc, &cols).is_ok());
    }

    #[test]
    fn pk_wins_theirs_always_valid() {
        let fc = make_file_config(
            Some(MergeStrategy::PkWinsTheirs),
            HashMap::new(),
        );
        let cols = vec!["any_column".to_string()];

        assert!(validate_merge_strategy(&fc, &cols).is_ok());
    }

    #[test]
    fn interleave_always_valid() {
        let fc = make_file_config(
            Some(MergeStrategy::Interleave),
            HashMap::new(),
        );
        let cols = vec!["any_column".to_string()];

        assert!(validate_merge_strategy(&fc, &cols).is_ok());
    }

    #[test]
    fn last_write_wins_always_valid() {
        let fc = make_file_config(
            Some(MergeStrategy::LastWriteWinsBy {
                column: "updated_at".to_string(),
            }),
            HashMap::new(),
        );
        let cols = vec!["any_column".to_string()];

        assert!(validate_merge_strategy(&fc, &cols).is_ok());
    }

    #[test]
    fn no_strategy_always_valid() {
        let fc = make_file_config(None, HashMap::new());
        let cols = vec!["any_column".to_string()];

        assert!(validate_merge_strategy(&fc, &cols).is_ok());
    }

    // ── Helper function tests ────────────────────

    #[test]
    fn column_semantic_defaults_to_cumulative() {
        let overrides = HashMap::new();
        assert_eq!(
            column_semantic_kind(&overrides, "anything"),
            SemanticKind::Cumulative
        );
    }

    #[test]
    fn column_semantic_respects_override() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "delta_col".to_string(),
            make_override(SemanticKind::Delta),
        );

        assert_eq!(
            column_semantic_kind(&overrides, "delta_col"),
            SemanticKind::Delta
        );
        assert_eq!(
            column_semantic_kind(&overrides, "other"),
            SemanticKind::Cumulative
        );
    }

    #[test]
    fn is_sum_eligible_checks_delta() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "delta_col".to_string(),
            make_override(SemanticKind::Delta),
        );

        assert!(is_sum_eligible(&overrides, "delta_col"));
        assert!(!is_sum_eligible(&overrides, "cumulative_col"));
    }

    #[test]
    fn check_sum_column_returns_message_for_cumulative() {
        let overrides = HashMap::new();
        let msg = check_sum_column(&overrides, "quantity");
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("quantity"));
    }

    #[test]
    fn check_sum_column_returns_none_for_delta() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "delta_col".to_string(),
            make_override(SemanticKind::Delta),
        );

        assert!(check_sum_column(&overrides, "delta_col").is_none());
    }

    #[test]
    fn build_semantic_map_covers_all_columns() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "delta_col".to_string(),
            make_override(SemanticKind::Delta),
        );

        let cols = vec![
            "delta_col".to_string(),
            "regular_col".to_string(),
        ];

        let map = build_semantic_map(&overrides, &cols);
        assert_eq!(map.len(), 2);
        assert_eq!(map["delta_col"], SemanticKind::Delta);
        assert_eq!(map["regular_col"], SemanticKind::Cumulative);
    }

    #[test]
    fn delta_columns_filters_correctly() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "delta_a".to_string(),
            make_override(SemanticKind::Delta),
        );
        overrides.insert(
            "delta_b".to_string(),
            make_override(SemanticKind::Delta),
        );
        overrides.insert(
            "cumulative_c".to_string(),
            make_override(SemanticKind::Cumulative),
        );

        let cols = vec![
            "delta_a".to_string(),
            "cumulative_c".to_string(),
            "delta_b".to_string(),
            "no_override".to_string(),
        ];

        let deltas = delta_columns(&overrides, &cols);
        assert_eq!(deltas, vec!["delta_a", "delta_b"]);
    }

    // ── Error message format matches spec ────────

    #[test]
    fn error_message_matches_spec_format() {
        let overrides = HashMap::new();
        let fc = make_file_config(Some(MergeStrategy::Sum), overrides);
        let cols = vec!["quantity".to_string()];

        let err = validate_merge_strategy(&fc, &cols).unwrap_err();
        let msg = err.to_string();

        // §4.1 mandates this message format:
        // "Merge strategy 'sum' is invalid for column 'quantity': ..."
        assert!(msg.contains("sum"));
        assert!(msg.contains("quantity"));
        assert!(msg.contains("cumulative"));
        assert!(msg.contains("delta"));
        assert!(msg.contains("pk-wins-ours"));
    }

    #[test]
    fn sum_with_all_delta_columns_succeeds() {
        let mut overrides = HashMap::new();
        overrides.insert("a".to_string(), make_override(SemanticKind::Delta));
        overrides.insert("b".to_string(), make_override(SemanticKind::Delta));
        overrides.insert("c".to_string(), make_override(SemanticKind::Delta));

        let fc = make_file_config(Some(MergeStrategy::Sum), overrides);
        let cols = vec![
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
        ];

        assert!(validate_merge_strategy(&fc, &cols).is_ok());
    }

    #[test]
    fn sum_with_empty_columns_succeeds() {
        // No columns to validate → passes.
        let fc = make_file_config(
            Some(MergeStrategy::Sum),
            HashMap::new(),
        );
        let cols: Vec<String> = Vec::new();

        assert!(validate_merge_strategy(&fc, &cols).is_ok());
    }
}
