// src/differ/values.rs — Phase 3: cell-level type-aware diff (§3.6).
// Step 9 of 20. Acceptance gate: all type lattice transitions correctly classified.
//
// Enriches CellDiff entries produced by Phase 2 (rows.rs) with type mutation
// information. Detects semantic encoding changes that the raw string comparison
// in Phase 2 cannot catch (e.g., "true" → "1", ISO-8601 → epoch, null → "").

use crate::types::{CellDiff, InferredType, TypeMutation};

// ── Value-level type detection ─────────────────

/// Detect the type of a single cell value.
pub fn detect_cell_type(value: &str) -> CellType {
    if value.is_empty() {
        return CellType::Empty;
    }

    let lower = value.to_lowercase();
    if lower == "null" || lower == "na" || lower == "n/a" || lower == "none" {
        return CellType::Null;
    }

    if lower == "true" || lower == "false" || lower == "yes" || lower == "no" {
        return CellType::Boolean;
    }

    if value.parse::<i64>().is_ok() {
        // Check if it could be a boolean encoded as 0/1.
        if value == "0" || value == "1" {
            return CellType::IntOrBool;
        }
        // Check if it looks like a unix epoch (10 or 13 digits, reasonable range).
        if is_plausible_epoch(value) {
            return CellType::IntOrEpoch;
        }
        return CellType::Integer;
    }

    if value.parse::<f64>().is_ok() {
        return CellType::Float;
    }

    if is_iso8601(value) {
        return CellType::Iso8601;
    }

    CellType::String
}

/// Classify the type mutation between two cell values.
/// Returns None if no semantic mutation is detected.
pub fn classify_cell_mutation(
    value_a: &str,
    value_b: &str,
) -> Option<TypeMutation> {
    let type_a = detect_cell_type(value_a);
    let type_b = detect_cell_type(value_b);

    // Same type → no mutation.
    if type_a == type_b {
        return None;
    }

    // Nullability changes (§3.6).
    match (&type_a, &type_b) {
        (CellType::Null, CellType::Empty) => {
            return Some(TypeMutation::NullabilityCollapse);
        }
        (CellType::Empty, CellType::Null) => {
            return Some(TypeMutation::NullabilityExpansion);
        }
        _ => {}
    }

    // Boolean ↔ Integer encoding changes.
    match (&type_a, &type_b) {
        (CellType::Boolean, CellType::IntOrBool)
        | (CellType::Boolean, CellType::Integer) => {
            return Some(TypeMutation::BoolToInt);
        }
        (CellType::IntOrBool, CellType::Boolean)
        | (CellType::Integer, CellType::Boolean) => {
            return Some(TypeMutation::IntToBool);
        }
        _ => {}
    }

    // Date ↔ Epoch encoding changes.
    match (&type_a, &type_b) {
        (CellType::Iso8601, CellType::IntOrEpoch)
        | (CellType::Iso8601, CellType::Integer) => {
            return Some(TypeMutation::DateToEpoch);
        }
        (CellType::IntOrEpoch, CellType::Iso8601)
        | (CellType::Integer, CellType::Iso8601) => {
            return Some(TypeMutation::EpochToDate);
        }
        _ => {}
    }

    // Integer ↔ Float precision changes.
    let inferred_a = type_a.to_inferred();
    let inferred_b = type_b.to_inferred();

    match (inferred_a, inferred_b) {
        (InferredType::Integer, InferredType::Float) => {
            Some(TypeMutation::IntegerToFloat)
        }
        (InferredType::Float, InferredType::Integer) => {
            Some(TypeMutation::FloatToInteger)
        }
        (a, b) if a != b && a.widens_to(b) => {
            Some(TypeMutation::Widened { from: a, to: b })
        }
        (a, b) if a != b && b.widens_to(a) => {
            Some(TypeMutation::Narrowed { from: a, to: b })
        }
        _ => None,
    }
}

/// Enrich a list of CellDiffs with type mutation information.
/// This is the Phase 3 pass that runs after Phase 2 produces raw diffs.
pub fn enrich_cell_diffs(diffs: &mut [CellDiff]) {
    for diff in diffs.iter_mut() {
        let va = diff.value_a.as_deref().unwrap_or("");
        let vb = diff.value_b.as_deref().unwrap_or("");
        diff.type_mutation = classify_cell_mutation(va, vb);
    }
}

/// Enrich a single CellDiff with type mutation info.
pub fn enrich_cell_diff(diff: &mut CellDiff) {
    let va = diff.value_a.as_deref().unwrap_or("");
    let vb = diff.value_b.as_deref().unwrap_or("");
    diff.type_mutation = classify_cell_mutation(va, vb);
}

// ── Internal types and helpers ─────────────────

/// Fine-grained cell type for mutation detection.
/// More granular than InferredType to catch encoding changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellType {
    Empty,       // "" (empty string)
    Null,        // "null", "NA", "N/A", "None"
    Boolean,     // "true", "false", "yes", "no"
    IntOrBool,   // "0" or "1" (ambiguous: integer or boolean)
    Integer,     // Parseable as i64
    IntOrEpoch,  // Integer that looks like a unix timestamp
    Float,       // Parseable as f64 but not i64
    Iso8601,     // ISO-8601 date/datetime string
    String,      // Everything else
}

impl CellType {
    /// Map to the coarser InferredType for lattice comparisons.
    pub fn to_inferred(self) -> InferredType {
        match self {
            CellType::Empty | CellType::Null | CellType::String => {
                InferredType::String
            }
            CellType::Boolean => InferredType::String,
            CellType::Integer | CellType::IntOrBool | CellType::IntOrEpoch => {
                InferredType::Integer
            }
            CellType::Float => InferredType::Float,
            CellType::Iso8601 => InferredType::String,
        }
    }
}

/// Check if a string looks like an ISO-8601 date or datetime.
fn is_iso8601(value: &str) -> bool {
    let v = value.trim();
    let len = v.len();

    // Date only: YYYY-MM-DD (10 chars)
    if len == 10 {
        return is_iso_date(v);
    }

    // Datetime: YYYY-MM-DDTHH:MM:SS or with timezone
    if len >= 19 && (v.as_bytes().get(10) == Some(&b'T') || v.as_bytes().get(10) == Some(&b' ')) {
        return is_iso_date(&v[..10]) && is_iso_time(&v[11..]);
    }

    false
}

fn is_iso_date(s: &str) -> bool {
    if s.len() != 10 {
        return false;
    }
    let bytes = s.as_bytes();
    bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
}

fn is_iso_time(s: &str) -> bool {
    // Accept HH:MM:SS with optional fractional seconds and timezone.
    let s = s.trim_end_matches('Z');
    // Strip timezone offset like +00:00 or -05:00
    let s = if s.len() > 6 {
        let tail = &s[s.len() - 6..];
        if (tail.starts_with('+') || tail.starts_with('-'))
            && tail.as_bytes()[3] == b':'
        {
            &s[..s.len() - 6]
        } else {
            s
        }
    } else {
        s
    };

    if s.len() < 8 {
        return false;
    }
    let bytes = s.as_bytes();
    bytes[2] == b':'
        && bytes[5] == b':'
        && bytes[..2].iter().all(|b| b.is_ascii_digit())
        && bytes[3..5].iter().all(|b| b.is_ascii_digit())
        && bytes[6..8].iter().all(|b| b.is_ascii_digit())
}

/// Check if an integer string is a plausible unix epoch timestamp.
/// Epoch seconds: 10 digits, range ~2001-2033.
/// Epoch millis: 13 digits, same range × 1000.
fn is_plausible_epoch(value: &str) -> bool {
    let digits = value.trim_start_matches('-');
    let len = digits.len();
    if len == 10 {
        if let Ok(n) = value.parse::<i64>() {
            // ~2001-09-09 to ~2286-11-20
            return (1_000_000_000..=9_999_999_999).contains(&n);
        }
    }
    if len == 13 {
        if let Ok(n) = value.parse::<i64>() {
            return (1_000_000_000_000..=9_999_999_999_999).contains(&n);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Cell type detection ────────────────────

    #[test]
    fn detect_empty() {
        assert_eq!(detect_cell_type(""), CellType::Empty);
    }

    #[test]
    fn detect_null_variants() {
        assert_eq!(detect_cell_type("null"), CellType::Null);
        assert_eq!(detect_cell_type("NULL"), CellType::Null);
        assert_eq!(detect_cell_type("NA"), CellType::Null);
        assert_eq!(detect_cell_type("N/A"), CellType::Null);
        assert_eq!(detect_cell_type("None"), CellType::Null);
    }

    #[test]
    fn detect_boolean() {
        assert_eq!(detect_cell_type("true"), CellType::Boolean);
        assert_eq!(detect_cell_type("false"), CellType::Boolean);
        assert_eq!(detect_cell_type("True"), CellType::Boolean);
        assert_eq!(detect_cell_type("FALSE"), CellType::Boolean);
        assert_eq!(detect_cell_type("yes"), CellType::Boolean);
        assert_eq!(detect_cell_type("no"), CellType::Boolean);
    }

    #[test]
    fn detect_int_or_bool() {
        assert_eq!(detect_cell_type("0"), CellType::IntOrBool);
        assert_eq!(detect_cell_type("1"), CellType::IntOrBool);
    }

    #[test]
    fn detect_integer() {
        assert_eq!(detect_cell_type("42"), CellType::Integer);
        assert_eq!(detect_cell_type("-100"), CellType::Integer);
        assert_eq!(detect_cell_type("999999"), CellType::Integer);
    }

    #[test]
    fn detect_int_or_epoch() {
        assert_eq!(detect_cell_type("1700000000"), CellType::IntOrEpoch);
        assert_eq!(detect_cell_type("1700000000000"), CellType::IntOrEpoch);
    }

    #[test]
    fn detect_float() {
        assert_eq!(detect_cell_type("3.14"), CellType::Float);
        assert_eq!(detect_cell_type("-0.5"), CellType::Float);
        assert_eq!(detect_cell_type("1.0e10"), CellType::Float);
    }

    #[test]
    fn detect_iso8601_date() {
        assert_eq!(detect_cell_type("2025-01-15"), CellType::Iso8601);
    }

    #[test]
    fn detect_iso8601_datetime() {
        assert_eq!(detect_cell_type("2025-01-15T10:30:00"), CellType::Iso8601);
        assert_eq!(detect_cell_type("2025-01-15T10:30:00Z"), CellType::Iso8601);
        assert_eq!(
            detect_cell_type("2025-01-15T10:30:00+05:00"),
            CellType::Iso8601,
        );
        assert_eq!(
            detect_cell_type("2025-01-15 10:30:00"),
            CellType::Iso8601,
        );
    }

    #[test]
    fn detect_string() {
        assert_eq!(detect_cell_type("Alice"), CellType::String);
        assert_eq!(detect_cell_type("hello world"), CellType::String);
        assert_eq!(detect_cell_type("alice@example.com"), CellType::String);
    }

    // ── Type lattice transitions (§3.6) ────────

    #[test]
    fn mutation_null_to_empty_is_collapse() {
        assert_eq!(
            classify_cell_mutation("null", ""),
            Some(TypeMutation::NullabilityCollapse),
        );
        assert_eq!(
            classify_cell_mutation("NULL", ""),
            Some(TypeMutation::NullabilityCollapse),
        );
        assert_eq!(
            classify_cell_mutation("NA", ""),
            Some(TypeMutation::NullabilityCollapse),
        );
    }

    #[test]
    fn mutation_empty_to_null_is_expansion() {
        assert_eq!(
            classify_cell_mutation("", "null"),
            Some(TypeMutation::NullabilityExpansion),
        );
        assert_eq!(
            classify_cell_mutation("", "None"),
            Some(TypeMutation::NullabilityExpansion),
        );
    }

    #[test]
    fn mutation_bool_to_int() {
        // "true"/"false" → "1"/"0"
        assert_eq!(
            classify_cell_mutation("true", "1"),
            Some(TypeMutation::BoolToInt),
        );
        assert_eq!(
            classify_cell_mutation("false", "0"),
            Some(TypeMutation::BoolToInt),
        );
    }

    #[test]
    fn mutation_int_to_bool() {
        assert_eq!(
            classify_cell_mutation("1", "true"),
            Some(TypeMutation::IntToBool),
        );
        assert_eq!(
            classify_cell_mutation("0", "false"),
            Some(TypeMutation::IntToBool),
        );
    }

    #[test]
    fn mutation_iso8601_to_epoch() {
        assert_eq!(
            classify_cell_mutation("2025-01-15T10:30:00", "1736935800"),
            Some(TypeMutation::DateToEpoch),
        );
    }

    #[test]
    fn mutation_epoch_to_iso8601() {
        assert_eq!(
            classify_cell_mutation("1736935800", "2025-01-15T10:30:00"),
            Some(TypeMutation::EpochToDate),
        );
    }

    #[test]
    fn mutation_integer_to_float() {
        assert_eq!(
            classify_cell_mutation("42", "42.0"),
            Some(TypeMutation::IntegerToFloat),
        );
        assert_eq!(
            classify_cell_mutation("100", "3.14"),
            Some(TypeMutation::IntegerToFloat),
        );
    }

    #[test]
    fn mutation_float_to_integer() {
        assert_eq!(
            classify_cell_mutation("3.14", "42"),
            Some(TypeMutation::FloatToInteger),
        );
    }

    #[test]
    fn mutation_int_to_string_is_widened() {
        assert_eq!(
            classify_cell_mutation("42", "Alice"),
            Some(TypeMutation::Widened {
                from: InferredType::Integer,
                to: InferredType::String,
            }),
        );
    }

    #[test]
    fn mutation_same_type_no_mutation() {
        assert_eq!(classify_cell_mutation("42", "99"), None);
        assert_eq!(classify_cell_mutation("Alice", "Bob"), None);
        assert_eq!(classify_cell_mutation("3.14", "2.71"), None);
        assert_eq!(classify_cell_mutation("", ""), None);
        assert_eq!(classify_cell_mutation("null", "NULL"), None);
    }

    // ── Enrich cell diffs ──────────────────────

    #[test]
    fn enrich_adds_mutation_info() {
        let mut diffs = vec![
            CellDiff {
                column: "flag".to_string(),
                value_a: Some("true".to_string()),
                value_b: Some("1".to_string()),
                type_mutation: None,
            },
            CellDiff {
                column: "score".to_string(),
                value_a: Some("85".to_string()),
                value_b: Some("85.5".to_string()),
                type_mutation: None,
            },
            CellDiff {
                column: "name".to_string(),
                value_a: Some("Alice".to_string()),
                value_b: Some("Bob".to_string()),
                type_mutation: None,
            },
        ];

        enrich_cell_diffs(&mut diffs);

        assert_eq!(diffs[0].type_mutation, Some(TypeMutation::BoolToInt));
        assert_eq!(diffs[1].type_mutation, Some(TypeMutation::IntegerToFloat));
        assert_eq!(diffs[2].type_mutation, None); // String→String
    }

    #[test]
    fn enrich_handles_none_values() {
        let mut diff = CellDiff {
            column: "col".to_string(),
            value_a: None,
            value_b: Some("42".to_string()),
            type_mutation: None,
        };

        enrich_cell_diff(&mut diff);
        // None maps to "" which is Empty; "42" is Integer.
        // Empty → Integer is a type change.
        assert!(diff.type_mutation.is_some());
    }

    // ── ISO-8601 edge cases ────────────────────

    #[test]
    fn iso8601_rejects_invalid() {
        // Structural mismatches are rejected.
        assert_ne!(detect_cell_type("not-a-date"), CellType::Iso8601);
        assert_ne!(detect_cell_type("2025"), CellType::Iso8601);
        assert_ne!(detect_cell_type("20-01-2025"), CellType::Iso8601); // DD-MM-YYYY
        assert_ne!(detect_cell_type("2025/01/15"), CellType::Iso8601); // Wrong separator
        // Note: "2025-13-40" passes structural check (valid format, invalid
        // month/day). Full calendar validation is out of scope for a diff tool.
    }

    #[test]
    fn iso8601_date_only() {
        assert_eq!(detect_cell_type("2025-01-01"), CellType::Iso8601);
        assert_eq!(detect_cell_type("1999-12-31"), CellType::Iso8601);
    }

    // ── Epoch edge cases ───────────────────────

    #[test]
    fn epoch_rejects_small_numbers() {
        // Small integers should not be epochs.
        assert_ne!(detect_cell_type("42"), CellType::IntOrEpoch);
        assert_ne!(detect_cell_type("100000"), CellType::IntOrEpoch);
    }

    #[test]
    fn epoch_accepts_valid_ranges() {
        // Unix epoch seconds (2023)
        assert_eq!(detect_cell_type("1672531200"), CellType::IntOrEpoch);
        // Unix epoch millis (2023)
        assert_eq!(detect_cell_type("1672531200000"), CellType::IntOrEpoch);
    }

    // ── CellType to InferredType mapping ───────

    #[test]
    fn cell_type_to_inferred() {
        assert_eq!(CellType::Empty.to_inferred(), InferredType::String);
        assert_eq!(CellType::Null.to_inferred(), InferredType::String);
        assert_eq!(CellType::Boolean.to_inferred(), InferredType::String);
        assert_eq!(CellType::Integer.to_inferred(), InferredType::Integer);
        assert_eq!(CellType::IntOrBool.to_inferred(), InferredType::Integer);
        assert_eq!(CellType::IntOrEpoch.to_inferred(), InferredType::Integer);
        assert_eq!(CellType::Float.to_inferred(), InferredType::Float);
        assert_eq!(CellType::Iso8601.to_inferred(), InferredType::String);
        assert_eq!(CellType::String.to_inferred(), InferredType::String);
    }
}
