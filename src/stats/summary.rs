// src/stats/summary.rs — Statistical summary for numeric columns (§3.7).
// Step 10 of 20. Acceptance gate: mean/stddev/p5/p95 match reference values.
//
// Computes descriptive stats on all rows (not sampled) for modified columns.
// Uses Polars Series for vectorized aggregations. Data is pulled from the
// SQLite index to avoid re-reading CSVs.

use crate::types::{ColumnStats, StatsAnomaly, StatsSummary};

/// Compute stats for a single numeric column from a vector of f64 values.
pub fn compute_column_stats(values: &[f64], total_with_nulls: usize) -> ColumnStats {
    if values.is_empty() {
        return ColumnStats {
            count: total_with_nulls,
            mean: 0.0,
            stddev: 0.0,
            min: 0.0,
            max: 0.0,
            p5: 0.0,
            p95: 0.0,
            null_ratio: if total_with_nulls > 0 { 1.0 } else { 0.0 },
        };
    }

    let count = values.len();
    let null_count = total_with_nulls - count;
    let null_ratio = if total_with_nulls > 0 {
        null_count as f64 / total_with_nulls as f64
    } else {
        0.0
    };

    let mean = values.iter().sum::<f64>() / count as f64;

    let variance = if count > 1 {
        values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1) as f64
    } else {
        0.0
    };
    let stddev = variance.sqrt();

    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let min = sorted[0];
    let max = sorted[sorted.len() - 1];
    let p5 = percentile(&sorted, 0.05);
    let p95 = percentile(&sorted, 0.95);

    ColumnStats {
        count: total_with_nulls,
        mean,
        stddev,
        min,
        max,
        p5,
        p95,
        null_ratio,
    }
}

/// Compute a statistical summary comparing before/after for a column.
pub fn compute_stats_summary(
    column: &str,
    values_before: &[f64],
    total_before: usize,
    values_after: &[f64],
    total_after: usize,
) -> StatsSummary {
    let before = compute_column_stats(values_before, total_before);
    let after = compute_column_stats(values_after, total_after);
    let anomalies = detect_anomalies(&before, &after, values_after);

    StatsSummary {
        column: column.to_string(),
        before,
        after,
        anomalies,
    }
}

/// Detect anomalies by comparing before/after stats (§3.7).
pub fn detect_anomalies(
    before: &ColumnStats,
    after: &ColumnStats,
    values_after: &[f64],
) -> Vec<StatsAnomaly> {
    let mut anomalies = Vec::new();

    // Mean shift > 50%.
    if before.mean.abs() > f64::EPSILON {
        let delta_pct = ((after.mean - before.mean) / before.mean * 100.0).abs();
        if delta_pct > 50.0 {
            anomalies.push(StatsAnomaly::SignificantShift { delta_pct });
        }
    }

    // New values outside previous [min, max] range.
    let outlier_count = values_after
        .iter()
        .filter(|&&v| v < before.min || v > before.max)
        .count();
    if outlier_count > 0 {
        anomalies.push(StatsAnomaly::NewOutliers {
            count: outlier_count,
        });
    }

    // Null ratio change > 5 percentage points.
    let null_delta = (after.null_ratio - before.null_ratio).abs() * 100.0;
    if null_delta > 5.0 {
        anomalies.push(StatsAnomaly::NullabilityChange {
            before_pct: before.null_ratio * 100.0,
            after_pct: after.null_ratio * 100.0,
        });
    }

    // Stddev increase > 100%.
    if before.stddev > f64::EPSILON {
        let increase_pct = (after.stddev - before.stddev) / before.stddev * 100.0;
        if increase_pct > 100.0 {
            anomalies.push(StatsAnomaly::DistributionWidened { increase_pct });
        }
    }

    anomalies
}

/// Extract numeric values from a string column, skipping non-numeric entries.
/// Returns (parsed_f64_values, total_row_count_including_nulls).
pub fn extract_numeric_values(string_values: &[String]) -> (Vec<f64>, usize) {
    let total = string_values.len();
    let values: Vec<f64> = string_values
        .iter()
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    (values, total)
}

/// Check if a column is predominantly numeric (≥ 50% of non-null values parse).
pub fn is_numeric_column(string_values: &[String]) -> bool {
    let non_null: Vec<&String> = string_values
        .iter()
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
        .collect();

    if non_null.is_empty() {
        return false;
    }

    let numeric_count = non_null.iter().filter(|s| s.parse::<f64>().is_ok()).count();
    numeric_count as f64 / non_null.len() as f64 >= 0.50
}

// ── Internal helpers ───────────────────────────

/// Linear interpolation percentile on a sorted slice.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }

    let rank = p * (sorted.len() - 1) as f64;
    let lower = rank.floor() as usize;
    let upper = rank.ceil() as usize;

    if lower == upper {
        sorted[lower]
    } else {
        let frac = rank - lower as f64;
        sorted[lower] * (1.0 - frac) + sorted[upper] * frac
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Reference values (hand-computed) ───────
    //
    // Test dataset: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]
    // mean = 5.5
    // stddev (sample) = sqrt(sum((xi - 5.5)^2) / 9) = sqrt(82.5/9) = sqrt(9.1667) ≈ 3.0277
    // min = 1.0, max = 10.0
    // p5 = 1.0 + 0.05*9 * (2.0-1.0) = 1.45
    // p95 = 1.0 + 0.95*9 * ... = 9.55

    fn reference_data() -> Vec<f64> {
        vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]
    }

    #[test]
    fn stats_mean() {
        let stats = compute_column_stats(&reference_data(), 10);
        assert!((stats.mean - 5.5).abs() < 0.001, "mean={}", stats.mean);
    }

    #[test]
    fn stats_stddev() {
        let stats = compute_column_stats(&reference_data(), 10);
        // Sample stddev: sqrt(82.5/9) ≈ 3.0277
        assert!(
            (stats.stddev - 3.0277).abs() < 0.01,
            "stddev={}",
            stats.stddev,
        );
    }

    #[test]
    fn stats_min_max() {
        let stats = compute_column_stats(&reference_data(), 10);
        assert!((stats.min - 1.0).abs() < f64::EPSILON);
        assert!((stats.max - 10.0).abs() < f64::EPSILON);
    }

    #[test]
    fn stats_p5() {
        let stats = compute_column_stats(&reference_data(), 10);
        // p5: rank = 0.05 * 9 = 0.45 → lerp(sorted[0], sorted[1], 0.45)
        // = 1.0 * 0.55 + 2.0 * 0.45 = 0.55 + 0.90 = 1.45
        assert!((stats.p5 - 1.45).abs() < 0.01, "p5={}", stats.p5);
    }

    #[test]
    fn stats_p95() {
        let stats = compute_column_stats(&reference_data(), 10);
        // p95: rank = 0.95 * 9 = 8.55 → lerp(sorted[8], sorted[9], 0.55)
        // = 9.0 * 0.45 + 10.0 * 0.55 = 4.05 + 5.50 = 9.55
        assert!((stats.p95 - 9.55).abs() < 0.01, "p95={}", stats.p95);
    }

    #[test]
    fn stats_null_ratio() {
        // 10 total rows, 8 numeric values → 2 nulls → 20% null ratio.
        let values = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let stats = compute_column_stats(&values, 10);
        assert!((stats.null_ratio - 0.2).abs() < 0.001);
        assert_eq!(stats.count, 10);
    }

    #[test]
    fn stats_empty_values() {
        let stats = compute_column_stats(&[], 5);
        assert_eq!(stats.count, 5);
        assert!((stats.null_ratio - 1.0).abs() < f64::EPSILON);
        assert!((stats.mean - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn stats_single_value() {
        let stats = compute_column_stats(&[42.0], 1);
        assert!((stats.mean - 42.0).abs() < f64::EPSILON);
        assert!((stats.min - 42.0).abs() < f64::EPSILON);
        assert!((stats.max - 42.0).abs() < f64::EPSILON);
        assert!((stats.p5 - 42.0).abs() < f64::EPSILON);
        assert!((stats.p95 - 42.0).abs() < f64::EPSILON);
        assert!((stats.stddev - 0.0).abs() < f64::EPSILON);
    }

    // ── Anomaly detection ──────────────────────

    #[test]
    fn anomaly_significant_shift() {
        let before = compute_column_stats(&[1.0, 2.0, 3.0, 4.0, 5.0], 5);
        // After: mean shifts from 3.0 to 10.0 → 233% shift.
        let after = compute_column_stats(&[8.0, 9.0, 10.0, 11.0, 12.0], 5);
        let after_vals = vec![8.0, 9.0, 10.0, 11.0, 12.0];

        let anomalies = detect_anomalies(&before, &after, &after_vals);
        assert!(
            anomalies.iter().any(|a| matches!(a, StatsAnomaly::SignificantShift { .. })),
            "Expected SignificantShift, got {:?}",
            anomalies,
        );
    }

    #[test]
    fn anomaly_new_outliers() {
        let before = compute_column_stats(&[1.0, 2.0, 3.0, 4.0, 5.0], 5);
        // After has values outside [1.0, 5.0].
        let after_vals = vec![1.0, 2.0, 3.0, 4.0, 5.0, 10.0, -1.0];
        let after = compute_column_stats(&after_vals, 7);

        let anomalies = detect_anomalies(&before, &after, &after_vals);
        let outlier = anomalies
            .iter()
            .find(|a| matches!(a, StatsAnomaly::NewOutliers { .. }));
        assert!(outlier.is_some(), "Expected NewOutliers");
        if let Some(StatsAnomaly::NewOutliers { count }) = outlier {
            assert_eq!(*count, 2); // 10.0 and -1.0
        }
    }

    #[test]
    fn anomaly_nullability_change() {
        let before = compute_column_stats(&[1.0, 2.0, 3.0], 10); // 70% null
        let after = compute_column_stats(&[1.0, 2.0, 3.0], 5);   // 40% null

        let anomalies = detect_anomalies(&before, &after, &[1.0, 2.0, 3.0]);
        assert!(
            anomalies.iter().any(|a| matches!(a, StatsAnomaly::NullabilityChange { .. })),
            "Expected NullabilityChange, got {:?}",
            anomalies,
        );
    }

    #[test]
    fn anomaly_distribution_widened() {
        // Before: tight distribution.
        let before = compute_column_stats(&[4.0, 5.0, 5.0, 5.0, 6.0], 5);
        // After: wide distribution (stddev more than doubles).
        let after_vals = vec![1.0, 3.0, 5.0, 7.0, 20.0];
        let after = compute_column_stats(&after_vals, 5);

        let anomalies = detect_anomalies(&before, &after, &after_vals);
        assert!(
            anomalies.iter().any(|a| matches!(a, StatsAnomaly::DistributionWidened { .. })),
            "Expected DistributionWidened, got {:?}",
            anomalies,
        );
    }

    #[test]
    fn no_anomalies_when_similar() {
        let before = compute_column_stats(&[1.0, 2.0, 3.0, 4.0, 5.0], 5);
        let after_vals = vec![1.5, 2.5, 3.5, 4.5, 5.0];
        let after = compute_column_stats(&after_vals, 5);

        let anomalies = detect_anomalies(&before, &after, &after_vals);
        // Mean shift is small (~17%), no outliers, no null change, no distribution widening.
        assert!(
            !anomalies.iter().any(|a| matches!(a, StatsAnomaly::SignificantShift { .. })),
            "Should not have SignificantShift: {:?}",
            anomalies,
        );
    }

    // ── Full summary ───────────────────────────

    #[test]
    fn compute_full_summary() {
        let summary = compute_stats_summary(
            "revenue",
            &[1.0, 2.0, 3.0, 4.0, 5.0],
            5,
            &[10.0, 20.0, 30.0, 40.0, 50.0],
            5,
        );

        assert_eq!(summary.column, "revenue");
        assert!((summary.before.mean - 3.0).abs() < 0.001);
        assert!((summary.after.mean - 30.0).abs() < 0.001);
        // 900% mean shift → should flag.
        assert!(summary
            .anomalies
            .iter()
            .any(|a| matches!(a, StatsAnomaly::SignificantShift { .. })));
    }

    // ── Extract numeric values ─────────────────

    #[test]
    fn extract_numeric_from_strings() {
        let strings = vec![
            "1.5".to_string(),
            "2.0".to_string(),
            "".to_string(),
            "null".to_string(),
            "3.0".to_string(),
            "not_a_number".to_string(),
        ];
        let (values, total) = extract_numeric_values(&strings);
        assert_eq!(total, 6);
        assert_eq!(values.len(), 3);
        assert!((values[0] - 1.5).abs() < f64::EPSILON);
        assert!((values[1] - 2.0).abs() < f64::EPSILON);
        assert!((values[2] - 3.0).abs() < f64::EPSILON);
    }

    #[test]
    fn is_numeric_column_check() {
        let numeric = vec![
            "1".to_string(),
            "2.5".to_string(),
            "3".to_string(),
            "".to_string(),
        ];
        assert!(is_numeric_column(&numeric));

        let non_numeric = vec![
            "Alice".to_string(),
            "Bob".to_string(),
            "Carol".to_string(),
        ];
        assert!(!is_numeric_column(&non_numeric));

        let empty: Vec<String> = vec![];
        assert!(!is_numeric_column(&empty));
    }

    // ── Percentile edge cases ──────────────────

    #[test]
    fn percentile_empty() {
        assert!((percentile(&[], 0.50) - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn percentile_single() {
        assert!((percentile(&[5.0], 0.50) - 5.0).abs() < f64::EPSILON);
    }

    #[test]
    fn percentile_median() {
        let sorted = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        // p50: rank = 0.50 * 4 = 2.0 → sorted[2] = 3.0
        assert!((percentile(&sorted, 0.50) - 3.0).abs() < 0.001);
    }

    #[test]
    fn percentile_interpolation() {
        let sorted = vec![10.0, 20.0, 30.0, 40.0];
        // p25: rank = 0.25 * 3 = 0.75 → lerp(10, 20, 0.75) = 17.5
        assert!((percentile(&sorted, 0.25) - 17.5).abs() < 0.001);
    }
}
