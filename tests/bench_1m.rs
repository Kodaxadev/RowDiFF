// tests/bench_1m.rs — Performance benchmark for 1M-row CSV diff.
// Step 20 of 20. Acceptance gate: completes in < 30s on commodity hardware.
//
// This test is marked #[ignore] so it does not run during `cargo test`.
// Run explicitly with:
//   cargo test --release --test bench_1m -- --ignored --nocapture
//
// It generates two 1M-row CSV files (base + modified variant),
// runs the full diff pipeline, and asserts wall-clock time < 30s.

use std::io::Write;
use std::time::Instant;

/// Number of rows in the generated fixture.
const ROW_COUNT: usize = 1_000_000;

/// Maximum allowed wall-clock time in seconds.
const MAX_SECONDS: u64 = 30;

/// Percentage of rows to modify between base and variant.
const MODIFY_PCT: f64 = 0.05;

/// Percentage of rows to add in variant (not present in base).
const ADD_PCT: f64 = 0.02;

/// Percentage of rows to delete from variant (present in base only).
const DELETE_PCT: f64 = 0.01;

// ──────────────────────────────────────────────
// CSV generation helpers
// ──────────────────────────────────────────────

/// Generate a deterministic base CSV with ROW_COUNT rows and 8 columns.
///
/// Schema: id, name, email, department, age, salary, score, active
fn generate_base_csv(path: &std::path::Path) {
    let file = std::fs::File::create(path).unwrap();
    let mut w = std::io::BufWriter::new(file);

    writeln!(w, "id,name,email,department,age,salary,score,active").unwrap();

    let departments = ["engineering", "sales", "marketing", "support", "hr"];

    for i in 1..=ROW_COUNT {
        let dept = departments[i % departments.len()];
        let age = 22 + (i % 40);
        let salary = 50000 + (i % 80000);
        let score = ((i * 7 + 13) % 1000) as f64 / 10.0;
        let active = if i % 11 == 0 { "false" } else { "true" };

        writeln!(
            w,
            "{},user_{},user_{}@example.com,{},{},{},{:.1},{}",
            i, i, i, dept, age, salary, score, active
        )
        .unwrap();
    }

    w.flush().unwrap();
}

/// Generate a variant CSV that differs from base:
/// - ~5% rows modified (salary and score changed)
/// - ~2% rows added (ids beyond ROW_COUNT)
/// - ~1% rows deleted (skipped from base)
fn generate_variant_csv(path: &std::path::Path) {
    let file = std::fs::File::create(path).unwrap();
    let mut w = std::io::BufWriter::new(file);

    writeln!(w, "id,name,email,department,age,salary,score,active").unwrap();

    let departments = ["engineering", "sales", "marketing", "support", "hr"];

    let delete_mod = (1.0 / DELETE_PCT) as usize; // every Nth row deleted
    let modify_mod = (1.0 / MODIFY_PCT) as usize; // every Nth row modified

    for i in 1..=ROW_COUNT {
        // Skip ~1% of rows (deletions).
        if i % delete_mod == 0 {
            continue;
        }

        let dept = departments[i % departments.len()];
        let age = 22 + (i % 40);
        let active = if i % 11 == 0 { "false" } else { "true" };

        if i % modify_mod == 0 {
            // Modified row: bump salary and score.
            let salary = 50000 + (i % 80000) + 5000;
            let score = (((i * 7 + 13) % 1000) as f64 / 10.0) + 5.0;
            writeln!(
                w,
                "{},user_{},user_{}@example.com,{},{},{},{:.1},{}",
                i, i, i, dept, age, salary, score, active
            )
            .unwrap();
        } else {
            // Unchanged row.
            let salary = 50000 + (i % 80000);
            let score = ((i * 7 + 13) % 1000) as f64 / 10.0;
            writeln!(
                w,
                "{},user_{},user_{}@example.com,{},{},{},{:.1},{}",
                i, i, i, dept, age, salary, score, active
            )
            .unwrap();
        }
    }

    // Add ~2% new rows.
    let add_count = (ROW_COUNT as f64 * ADD_PCT) as usize;
    for i in 0..add_count {
        let id = ROW_COUNT + 1 + i;
        let dept = departments[id % departments.len()];
        let age = 22 + (id % 40);
        let salary = 55000 + (id % 60000);
        let score = ((id * 7 + 13) % 1000) as f64 / 10.0;
        writeln!(
            w,
            "{},user_{},user_{}@example.com,{},{},{},{:.1},true",
            id, id, id, dept, age, salary, score
        )
        .unwrap();
    }

    w.flush().unwrap();
}

// ──────────────────────────────────────────────
// Benchmark test
// ──────────────────────────────────────────────

#[test]
#[ignore]
fn bench_1m_rows_under_30s() {
    let tmp = tempfile::tempdir().unwrap();
    let base_path = tmp.path().join("base_1m.csv");
    let variant_path = tmp.path().join("variant_1m.csv");

    // Phase 1: Generate fixtures.
    eprintln!("Generating 1M-row base CSV...");
    let gen_start = Instant::now();
    generate_base_csv(&base_path);
    let base_gen = gen_start.elapsed();
    eprintln!("  Base generated in {:.2}s", base_gen.as_secs_f64());

    eprintln!("Generating variant CSV (~5% modified, ~2% added, ~1% deleted)...");
    let gen_start = Instant::now();
    generate_variant_csv(&variant_path);
    let variant_gen = gen_start.elapsed();
    eprintln!("  Variant generated in {:.2}s", variant_gen.as_secs_f64());

    // Verify file sizes are reasonable.
    let base_size = std::fs::metadata(&base_path).unwrap().len();
    let variant_size = std::fs::metadata(&variant_path).unwrap().len();
    eprintln!(
        "  Base: {:.1} MB, Variant: {:.1} MB",
        base_size as f64 / 1_048_576.0,
        variant_size as f64 / 1_048_576.0
    );

    // Phase 2: Run the diff pipeline and time it.
    eprintln!("Running diff pipeline...");
    let diff_start = Instant::now();

    let opts = rowdiff::git::diff_driver::DiffOptions {
        format: rowdiff::types::OutputFormat::Json,
        config_path: None,
        primary_key: None,
        summary_only: false,
        max_rows: 100,
        no_color: true,
    };

    let result = rowdiff::git::diff_driver::run_diff_pipeline(
        &base_path,
        &variant_path,
        &opts,
    )
    .expect("Diff pipeline should succeed on 1M rows");

    let diff_elapsed = diff_start.elapsed();
    let diff_secs = diff_elapsed.as_secs_f64();

    // Phase 3: Report results.
    eprintln!("\n═══════════════════════════════════════════");
    eprintln!("  BENCHMARK RESULTS — 1M Row Diff");
    eprintln!("═══════════════════════════════════════════");
    eprintln!("  Diff time:       {:.2}s", diff_secs);
    eprintln!("  Exit code:       {}", result.exit_code);
    eprintln!("  Rows added:      {}", result.report.summary.rows_added);
    eprintln!("  Rows deleted:    {}", result.report.summary.rows_deleted);
    eprintln!("  Rows modified:   {}", result.report.summary.rows_modified);
    eprintln!("  Rows unchanged:  {}", result.report.summary.rows_unchanged);
    eprintln!("═══════════════════════════════════════════\n");

    // Sanity checks on diff correctness.
    assert_eq!(result.exit_code, 1, "Should detect differences");
    assert!(
        result.report.summary.rows_added > 0,
        "Should have added rows"
    );
    assert!(
        result.report.summary.rows_deleted > 0,
        "Should have deleted rows"
    );
    assert!(
        result.report.summary.rows_modified > 0,
        "Should have modified rows"
    );
    assert!(
        result.report.summary.rows_unchanged > 0,
        "Should have unchanged rows"
    );

    // The gate: must complete in under 30 seconds.
    assert!(
        diff_secs < MAX_SECONDS as f64,
        "BENCHMARK FAILED: Diff took {:.2}s, exceeds {}s limit",
        diff_secs,
        MAX_SECONDS
    );

    eprintln!("✓ BENCHMARK PASSED: {:.2}s < {}s", diff_secs, MAX_SECONDS);
}
