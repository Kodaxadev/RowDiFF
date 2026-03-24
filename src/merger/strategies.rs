// src/merger/strategies.rs — Three-way merge strategy engine.
// Step 16 of 20. Acceptance gate: all 3-way merge edge cases from §4.3.
//
// Implements the merge strategy dispatch for three-way CSV merges.
// Each row is classified into a scenario (both-added, both-deleted,
// both-modified, delete-vs-modify, etc.) and resolved according to
// the configured MergeStrategy.

use crate::types::{
    MergeConflict, MergeResult, MergeSource, MergeStrategy, MergedRow,
};

// ──────────────────────────────────────────────
// Row-level merge scenario classification
// ──────────────────────────────────────────────

/// Presence of a row across the three merge inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowPresence {
    /// Row exists with these values.
    Present(Vec<String>),
    /// Row does not exist in this input.
    Absent,
}

/// Classified scenario for a single key across base/ours/theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeScenario {
    /// Row unchanged in both branches (exists in base, ours, theirs identically).
    Unchanged(Vec<String>),
    /// Both branches added the same row (not in base, identical in ours+theirs).
    BothAddedIdentical(Vec<String>),
    /// Both branches added different rows with the same key.
    BothAddedDifferent {
        ours: Vec<String>,
        theirs: Vec<String>,
    },
    /// Both branches deleted the same row.
    BothDeleted,
    /// Both branches modified the row to the same result.
    BothModifiedSame(Vec<String>),
    /// Both branches modified the row differently.
    BothModifiedDifferent {
        base: Vec<String>,
        ours: Vec<String>,
        theirs: Vec<String>,
    },
    /// Only ours modified; theirs unchanged.
    OnlyOursModified(Vec<String>),
    /// Only theirs modified; ours unchanged.
    OnlyTheirsModified(Vec<String>),
    /// Only ours added (not in base or theirs).
    OnlyOursAdded(Vec<String>),
    /// Only theirs added (not in base or ours).
    OnlyTheirsAdded(Vec<String>),
    /// Only ours deleted; theirs unchanged.
    OnlyOursDeleted,
    /// Only theirs deleted; ours unchanged.
    OnlyTheirsDeleted,
    /// One branch deleted, other modified. ALWAYS a conflict.
    DeleteModifyConflict {
        deleted_by: &'static str,
        modified_by: &'static str,
        modified_values: Vec<String>,
    },
}

/// Classify the merge scenario for a single key.
pub fn classify_row(
    base: &RowPresence,
    ours: &RowPresence,
    theirs: &RowPresence,
) -> MergeScenario {
    match (base, ours, theirs) {
        // All three present.
        (
            RowPresence::Present(b),
            RowPresence::Present(o),
            RowPresence::Present(t),
        ) => {
            if b == o && b == t {
                MergeScenario::Unchanged(b.clone())
            } else if o == t {
                // Both modified to the same result.
                MergeScenario::BothModifiedSame(o.clone())
            } else if b == o {
                // Only theirs changed.
                MergeScenario::OnlyTheirsModified(t.clone())
            } else if b == t {
                // Only ours changed.
                MergeScenario::OnlyOursModified(o.clone())
            } else {
                // Both modified differently.
                MergeScenario::BothModifiedDifferent {
                    base: b.clone(),
                    ours: o.clone(),
                    theirs: t.clone(),
                }
            }
        }

        // Base absent, both added.
        (
            RowPresence::Absent,
            RowPresence::Present(o),
            RowPresence::Present(t),
        ) => {
            if o == t {
                MergeScenario::BothAddedIdentical(o.clone())
            } else {
                MergeScenario::BothAddedDifferent {
                    ours: o.clone(),
                    theirs: t.clone(),
                }
            }
        }

        // Base present, both deleted.
        (RowPresence::Present(_), RowPresence::Absent, RowPresence::Absent) => {
            MergeScenario::BothDeleted
        }

        // Only ours added.
        (RowPresence::Absent, RowPresence::Present(o), RowPresence::Absent) => {
            MergeScenario::OnlyOursAdded(o.clone())
        }

        // Only theirs added.
        (RowPresence::Absent, RowPresence::Absent, RowPresence::Present(t)) => {
            MergeScenario::OnlyTheirsAdded(t.clone())
        }

        // Ours deleted, theirs modified (or unchanged).
        (RowPresence::Present(b), RowPresence::Absent, RowPresence::Present(t)) => {
            if b == t {
                MergeScenario::OnlyOursDeleted
            } else {
                MergeScenario::DeleteModifyConflict {
                    deleted_by: "ours",
                    modified_by: "theirs",
                    modified_values: t.clone(),
                }
            }
        }

        // Theirs deleted, ours modified (or unchanged).
        (RowPresence::Present(b), RowPresence::Present(o), RowPresence::Absent) => {
            if b == o {
                MergeScenario::OnlyTheirsDeleted
            } else {
                MergeScenario::DeleteModifyConflict {
                    deleted_by: "theirs",
                    modified_by: "ours",
                    modified_values: o.clone(),
                }
            }
        }

        // All absent — nothing to do.
        (RowPresence::Absent, RowPresence::Absent, RowPresence::Absent) => {
            MergeScenario::BothDeleted // Treat as no-op.
        }
    }
}

// ──────────────────────────────────────────────
// Strategy resolution
// ──────────────────────────────────────────────

/// Resolve a single row scenario using the given strategy.
/// Returns either a resolved row or a conflict.
pub fn resolve_row(
    key: &str,
    scenario: &MergeScenario,
    strategy: &MergeStrategy,
) -> RowResolution {
    match scenario {
        // Non-conflicting scenarios — strategy doesn't matter.
        MergeScenario::Unchanged(vals) => RowResolution::Resolved(MergedRow {
            key: key.to_string(),
            values: vals.clone(),
            source: MergeSource::Base,
        }),

        MergeScenario::BothAddedIdentical(vals) => {
            RowResolution::Resolved(MergedRow {
                key: key.to_string(),
                values: vals.clone(),
                source: MergeSource::BothIdentical,
            })
        }

        MergeScenario::BothDeleted => RowResolution::Deleted,

        MergeScenario::BothModifiedSame(vals) => {
            RowResolution::Resolved(MergedRow {
                key: key.to_string(),
                values: vals.clone(),
                source: MergeSource::BothIdentical,
            })
        }

        MergeScenario::OnlyOursModified(vals)
        | MergeScenario::OnlyOursAdded(vals) => {
            RowResolution::Resolved(MergedRow {
                key: key.to_string(),
                values: vals.clone(),
                source: MergeSource::Ours,
            })
        }

        MergeScenario::OnlyTheirsModified(vals)
        | MergeScenario::OnlyTheirsAdded(vals) => {
            RowResolution::Resolved(MergedRow {
                key: key.to_string(),
                values: vals.clone(),
                source: MergeSource::Theirs,
            })
        }

        MergeScenario::OnlyOursDeleted | MergeScenario::OnlyTheirsDeleted => {
            RowResolution::Deleted
        }

        // §4.3: Delete vs modify = ALWAYS conflict.
        MergeScenario::DeleteModifyConflict {
            deleted_by,
            modified_by,
            modified_values,
        } => RowResolution::Conflict(MergeConflict {
            key: key.to_string(),
            reason: format!(
                "CONFLICT: row '{}' deleted in {} but modified in {}",
                key, deleted_by, modified_by
            ),
            ours: if *deleted_by == "ours" {
                None
            } else {
                Some(modified_values.clone())
            },
            theirs: if *deleted_by == "theirs" {
                None
            } else {
                Some(modified_values.clone())
            },
        }),

        // Strategy-dependent: both added different values.
        MergeScenario::BothAddedDifferent { ours, theirs } => {
            resolve_conflict(key, ours, theirs, strategy)
        }

        // Strategy-dependent: both modified differently.
        MergeScenario::BothModifiedDifferent {
            ours, theirs, ..
        } => resolve_conflict(key, ours, theirs, strategy),
    }
}

/// Resolution outcome for a single row.
#[derive(Debug, Clone, PartialEq)]
pub enum RowResolution {
    /// Row resolved to a specific value.
    Resolved(MergedRow),
    /// Row deleted (not in output).
    Deleted,
    /// Unresolvable conflict.
    Conflict(MergeConflict),
}

/// Apply strategy to resolve a conflict between ours and theirs.
fn resolve_conflict(
    key: &str,
    ours: &[String],
    theirs: &[String],
    strategy: &MergeStrategy,
) -> RowResolution {
    match strategy {
        MergeStrategy::PkWinsOurs => RowResolution::Resolved(MergedRow {
            key: key.to_string(),
            values: ours.to_vec(),
            source: MergeSource::Ours,
        }),

        MergeStrategy::PkWinsTheirs => RowResolution::Resolved(MergedRow {
            key: key.to_string(),
            values: theirs.to_vec(),
            source: MergeSource::Theirs,
        }),

        MergeStrategy::Interleave => {
            // Interleave cannot resolve same-key conflicts.
            RowResolution::Conflict(MergeConflict {
                key: key.to_string(),
                reason: format!(
                    "CONFLICT: row '{}' has different values on both branches \
                     and interleave strategy cannot resolve same-key conflicts",
                    key
                ),
                ours: Some(ours.to_vec()),
                theirs: Some(theirs.to_vec()),
            })
        }

        MergeStrategy::Sum => {
            // Sum is validated elsewhere (semantic.rs); if we get here, it
            // means all columns are delta-eligible. Sum numeric values.
            let summed = sum_row_values(ours, theirs);
            RowResolution::Resolved(MergedRow {
                key: key.to_string(),
                values: summed,
                source: MergeSource::BothIdentical, // Synthetic result.
            })
        }

        MergeStrategy::LastWriteWinsBy { .. } => {
            // Timestamp comparison requires column lookup; for now this is
            // a conflict until the merge driver wires in column resolution.
            RowResolution::Conflict(MergeConflict {
                key: key.to_string(),
                reason: format!(
                    "CONFLICT: row '{}' modified on both branches. \
                     last-write-wins requires timestamp comparison \
                     (not yet resolved at strategy layer)",
                    key
                ),
                ours: Some(ours.to_vec()),
                theirs: Some(theirs.to_vec()),
            })
        }
    }
}

/// Sum numeric cell values from both branches.
/// Non-numeric cells take ours' value as fallback.
fn sum_row_values(ours: &[String], theirs: &[String]) -> Vec<String> {
    let len = ours.len().max(theirs.len());
    let mut result = Vec::with_capacity(len);

    for i in 0..len {
        let o = ours.get(i).map(|s| s.as_str()).unwrap_or("");
        let t = theirs.get(i).map(|s| s.as_str()).unwrap_or("");

        let summed = match (o.parse::<f64>(), t.parse::<f64>()) {
            (Ok(a), Ok(b)) => {
                let s = a + b;
                // Preserve integer formatting if both inputs were integers.
                if o.contains('.') || t.contains('.') {
                    format!("{s}")
                } else {
                    format!("{}", s as i64)
                }
            }
            _ => o.to_string(), // Non-numeric: keep ours.
        };
        result.push(summed);
    }
    result
}

// ──────────────────────────────────────────────
// Full merge execution
// ──────────────────────────────────────────────

/// Execute a three-way merge across all keys.
///
/// `rows` is a list of (key, base, ours, theirs) tuples where each
/// presence indicates whether the row exists in that input.
pub fn execute_merge(
    rows: &[(String, RowPresence, RowPresence, RowPresence)],
    strategy: &MergeStrategy,
) -> MergeResult {
    let mut resolved_rows = Vec::new();
    let mut conflicts = Vec::new();

    for (key, base, ours, theirs) in rows {
        let scenario = classify_row(base, ours, theirs);
        let resolution = resolve_row(key, &scenario, strategy);

        match resolution {
            RowResolution::Resolved(row) => resolved_rows.push(row),
            RowResolution::Deleted => {} // Omit from output.
            RowResolution::Conflict(c) => conflicts.push(c),
        }
    }

    let exit_code = if conflicts.is_empty() { 0 } else { 1 };

    MergeResult {
        resolved_rows,
        conflicts,
        exit_code,
    }
}

/// Check for schema divergence between two branch headers.
/// Returns Ok(()) if compatible, Err with message if diverged.
pub fn check_schema_divergence(
    headers_ours: &[String],
    headers_theirs: &[String],
) -> Result<(), String> {
    if headers_ours != headers_theirs {
        Err(
            "SCHEMA CONFLICT: column sets diverged. \
             Manual resolution required."
                .to_string(),
        )
    } else {
        Ok(())
    }
}

// ──────────────────────────────────────────────
// Tests
// ──────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn row(vals: &[&str]) -> RowPresence {
        RowPresence::Present(vals.iter().map(|s| s.to_string()).collect())
    }

    fn absent() -> RowPresence {
        RowPresence::Absent
    }

    fn vals(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // ── §4.3 Edge Case: Both added same row (deduplicate) ──

    #[test]
    fn both_added_identical_deduplicate() {
        let scenario = classify_row(
            &absent(),
            &row(&["Alice", "30"]),
            &row(&["Alice", "30"]),
        );
        assert_eq!(
            scenario,
            MergeScenario::BothAddedIdentical(vals(&["Alice", "30"]))
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsOurs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::BothIdentical);
                assert_eq!(r.values, vals(&["Alice", "30"]));
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }

    // ── §4.3 Edge Case: Both deleted same row ──

    #[test]
    fn both_deleted_same_row() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &absent(),
            &absent(),
        );
        assert_eq!(scenario, MergeScenario::BothDeleted);

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsOurs);
        assert_eq!(res, RowResolution::Deleted);
    }

    // ── §4.3 Edge Case: Both modified same result ──

    #[test]
    fn both_modified_same_result() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
            &row(&["Alice", "31"]),
        );
        assert_eq!(
            scenario,
            MergeScenario::BothModifiedSame(vals(&["Alice", "31"]))
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsOurs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::BothIdentical);
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }

    // ── §4.3 Edge Case: Both modified differently + pk-wins-ours ──

    #[test]
    fn both_modified_different_pk_wins_ours() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
            &row(&["Alice", "32"]),
        );
        assert!(matches!(
            scenario,
            MergeScenario::BothModifiedDifferent { .. }
        ));

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsOurs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::Ours);
                assert_eq!(r.values, vals(&["Alice", "31"]));
            }
            other => panic!("Expected Resolved(Ours), got {:?}", other),
        }
    }

    // ── §4.3 Edge Case: Both modified differently + pk-wins-theirs ──

    #[test]
    fn both_modified_different_pk_wins_theirs() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
            &row(&["Alice", "32"]),
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsTheirs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::Theirs);
                assert_eq!(r.values, vals(&["Alice", "32"]));
            }
            other => panic!("Expected Resolved(Theirs), got {:?}", other),
        }
    }

    // ── §4.3 Edge Case: Both modified differently + no strategy = conflict ──

    #[test]
    fn both_modified_different_interleave_conflicts() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
            &row(&["Alice", "32"]),
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::Interleave);
        match res {
            RowResolution::Conflict(c) => {
                assert!(c.reason.contains("CONFLICT"));
                assert!(c.ours.is_some());
                assert!(c.theirs.is_some());
            }
            other => panic!("Expected Conflict, got {:?}", other),
        }
    }

    // ── §4.3 Edge Case: Delete vs modify = ALWAYS conflict ──

    #[test]
    fn delete_in_ours_modify_in_theirs_is_conflict() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &absent(),
            &row(&["Alice", "31"]),
        );
        assert!(matches!(
            scenario,
            MergeScenario::DeleteModifyConflict { .. }
        ));

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsOurs);
        match res {
            RowResolution::Conflict(c) => {
                assert!(c.reason.contains("deleted in ours"));
                assert!(c.reason.contains("modified in theirs"));
                assert!(c.ours.is_none()); // Ours deleted it.
                assert!(c.theirs.is_some());
            }
            other => panic!("Expected Conflict, got {:?}", other),
        }
    }

    #[test]
    fn delete_in_theirs_modify_in_ours_is_conflict() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
            &absent(),
        );
        assert!(matches!(
            scenario,
            MergeScenario::DeleteModifyConflict { .. }
        ));

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsTheirs);
        match res {
            RowResolution::Conflict(c) => {
                assert!(c.reason.contains("deleted in theirs"));
                assert!(c.reason.contains("modified in ours"));
                assert!(c.ours.is_some());
                assert!(c.theirs.is_none());
            }
            other => panic!("Expected Conflict, got {:?}", other),
        }
    }

    // ── §4.3 Edge Case: Schema divergence ──

    #[test]
    fn schema_divergence_detected() {
        let ours = vec!["id".to_string(), "name".to_string(), "age".to_string()];
        let theirs = vec![
            "id".to_string(),
            "name".to_string(),
            "score".to_string(),
        ];

        let result = check_schema_divergence(&ours, &theirs);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.contains("SCHEMA CONFLICT"));
        assert!(err.contains("column sets diverged"));
    }

    #[test]
    fn schema_identical_passes() {
        let ours = vec!["id".to_string(), "name".to_string()];
        let theirs = vec!["id".to_string(), "name".to_string()];

        assert!(check_schema_divergence(&ours, &theirs).is_ok());
    }

    // ── Non-conflicting scenarios ────────────────

    #[test]
    fn unchanged_row_passes_through() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "30"]),
            &row(&["Alice", "30"]),
        );
        assert_eq!(
            scenario,
            MergeScenario::Unchanged(vals(&["Alice", "30"]))
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsOurs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::Base);
            }
            other => panic!("Expected Resolved(Base), got {:?}", other),
        }
    }

    #[test]
    fn only_ours_modified() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
            &row(&["Alice", "30"]),
        );
        assert_eq!(
            scenario,
            MergeScenario::OnlyOursModified(vals(&["Alice", "31"]))
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsTheirs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::Ours);
                assert_eq!(r.values, vals(&["Alice", "31"]));
            }
            other => panic!("Expected Resolved(Ours), got {:?}", other),
        }
    }

    #[test]
    fn only_theirs_modified() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
        );
        assert_eq!(
            scenario,
            MergeScenario::OnlyTheirsModified(vals(&["Alice", "31"]))
        );
    }

    #[test]
    fn only_ours_added() {
        let scenario = classify_row(
            &absent(),
            &row(&["Alice", "30"]),
            &absent(),
        );
        assert_eq!(
            scenario,
            MergeScenario::OnlyOursAdded(vals(&["Alice", "30"]))
        );
    }

    #[test]
    fn only_theirs_added() {
        let scenario = classify_row(
            &absent(),
            &absent(),
            &row(&["Alice", "30"]),
        );
        assert_eq!(
            scenario,
            MergeScenario::OnlyTheirsAdded(vals(&["Alice", "30"]))
        );
    }

    #[test]
    fn only_ours_deleted() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &absent(),
            &row(&["Alice", "30"]),
        );
        assert_eq!(scenario, MergeScenario::OnlyOursDeleted);
    }

    #[test]
    fn only_theirs_deleted() {
        let scenario = classify_row(
            &row(&["Alice", "30"]),
            &row(&["Alice", "30"]),
            &absent(),
        );
        assert_eq!(scenario, MergeScenario::OnlyTheirsDeleted);
    }

    // ── Sum strategy ─────────────────────────────

    #[test]
    fn sum_strategy_adds_numeric_values() {
        let scenario = classify_row(
            &row(&["product_a", "10"]),
            &row(&["product_a", "15"]),
            &row(&["product_a", "20"]),
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::Sum);
        match res {
            RowResolution::Resolved(r) => {
                // Non-numeric col keeps ours' value; numeric 15 + 20 = 35.
                assert_eq!(r.values[0], "product_a"); // Non-numeric: ours.
                assert_eq!(r.values[1], "35");         // Numeric sum.
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }

    #[test]
    fn sum_preserves_float_format() {
        let summed = sum_row_values(
            &vals(&["10.5", "abc"]),
            &vals(&["20.3", "def"]),
        );
        // 10.5 + 20.3 = 30.8
        assert_eq!(summed[0].parse::<f64>().unwrap(), 30.8);
        // Non-numeric keeps ours.
        assert_eq!(summed[1], "abc");
    }

    #[test]
    fn sum_preserves_integer_format() {
        let summed = sum_row_values(
            &vals(&["10", "20"]),
            &vals(&["5", "30"]),
        );
        assert_eq!(summed, vals(&["15", "50"]));
    }

    // ── Full merge execution ─────────────────────

    #[test]
    fn execute_merge_clean() {
        let rows = vec![
            ("1".into(), row(&["Alice", "30"]), row(&["Alice", "30"]), row(&["Alice", "30"])),
            ("2".into(), row(&["Bob", "25"]), row(&["Bob", "26"]), row(&["Bob", "25"])),
            ("3".into(), absent(), row(&["Carol", "28"]), absent()),
        ];

        let result = execute_merge(&rows, &MergeStrategy::PkWinsOurs);
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.resolved_rows.len(), 3);
        assert!(result.conflicts.is_empty());
    }

    #[test]
    fn execute_merge_with_conflicts() {
        let rows = vec![
            (
                "1".into(),
                row(&["Alice", "30"]),
                row(&["Alice", "31"]),
                row(&["Alice", "32"]),
            ),
        ];

        let result = execute_merge(&rows, &MergeStrategy::Interleave);
        assert_eq!(result.exit_code, 1);
        assert!(result.resolved_rows.is_empty());
        assert_eq!(result.conflicts.len(), 1);
    }

    #[test]
    fn execute_merge_delete_modify_always_conflicts() {
        // Even with pk-wins-ours, delete-vs-modify is ALWAYS a conflict.
        let rows = vec![
            (
                "1".into(),
                row(&["Alice", "30"]),
                absent(),
                row(&["Alice", "31"]),
            ),
        ];

        let result = execute_merge(&rows, &MergeStrategy::PkWinsOurs);
        assert_eq!(result.exit_code, 1);
        assert_eq!(result.conflicts.len(), 1);
        assert!(result.conflicts[0].reason.contains("deleted"));
    }

    #[test]
    fn execute_merge_mixed_scenarios() {
        let rows = vec![
            // Unchanged.
            ("1".into(), row(&["A"]), row(&["A"]), row(&["A"])),
            // Only ours added.
            ("2".into(), absent(), row(&["B"]), absent()),
            // Both deleted.
            ("3".into(), row(&["C"]), absent(), absent()),
            // Delete-modify conflict.
            ("4".into(), row(&["D"]), absent(), row(&["D2"])),
        ];

        let result = execute_merge(&rows, &MergeStrategy::PkWinsOurs);
        assert_eq!(result.resolved_rows.len(), 2); // #1 unchanged, #2 added.
        assert_eq!(result.conflicts.len(), 1); // #4 conflict.
        assert_eq!(result.exit_code, 1);
    }

    // ── Both added different values ──────────────

    #[test]
    fn both_added_different_pk_wins_ours() {
        let scenario = classify_row(
            &absent(),
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
        );
        assert!(matches!(
            scenario,
            MergeScenario::BothAddedDifferent { .. }
        ));

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsOurs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::Ours);
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }

    #[test]
    fn both_added_different_pk_wins_theirs() {
        let scenario = classify_row(
            &absent(),
            &row(&["Alice", "30"]),
            &row(&["Alice", "31"]),
        );

        let res = resolve_row("k1", &scenario, &MergeStrategy::PkWinsTheirs);
        match res {
            RowResolution::Resolved(r) => {
                assert_eq!(r.source, MergeSource::Theirs);
                assert_eq!(r.values, vals(&["Alice", "31"]));
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }
}
