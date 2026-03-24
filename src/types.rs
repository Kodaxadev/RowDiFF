// src/types.rs — All shared types, enums, structs for rowdiff.
// Step 1 of 20. No logic lives here; only data definitions.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

// ──────────────────────────────────────────────
// §3.6 — Inferred column types (lattice order)
// ──────────────────────────────────────────────

/// The inferred data type of a column, ordered by widening:
/// Integer → Float → String.
/// Detection uses the 90% threshold from §3.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InferredType {
    Integer,
    Float,
    String,
}

impl InferredType {
    /// Returns the lattice rank (lower = narrower).
    /// Used to detect widening vs narrowing transitions.
    pub fn rank(self) -> u8 {
        match self {
            Self::Integer => 0,
            Self::Float => 1,
            Self::String => 2,
        }
    }

    /// True if moving from `self` to `other` is a widening cast.
    pub fn widens_to(self, other: Self) -> bool {
        self.rank() < other.rank()
    }
}

// ──────────────────────────────────────────────
// §3.6 — Semantic type mutations (always flagged)
// ──────────────────────────────────────────────

/// Semantic mutations that must be flagged regardless of
/// whether the lattice considers the change "safe."
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TypeMutation {
    /// ISO-8601 string → unix epoch integer (encoding change)
    DateToEpoch,
    /// unix epoch integer → ISO-8601 string (encoding change)
    EpochToDate,
    /// "true"/"false" → 1/0 (encoding change)
    BoolToInt,
    /// 1/0 → "true"/"false" (encoding change)
    IntToBool,
    /// null → "" (nullability collapse)
    NullabilityCollapse,
    /// "" → null (nullability expansion)
    NullabilityExpansion,
    /// integer → float (precision risk)
    IntegerToFloat,
    /// float → integer (truncation risk)
    FloatToInteger,
    /// Catch-all for lattice widening not covered above.
    Widened { from: InferredType, to: InferredType },
    /// Catch-all for lattice narrowing.
    Narrowed { from: InferredType, to: InferredType },
}

// ──────────────────────────────────────────────
// §4.1 — Semantic column annotation
// ──────────────────────────────────────────────

/// Whether a numeric column represents a current-state value
/// or a change/delta. Controls merge strategy validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SemanticKind {
    /// Represents current state (e.g., `current_stock`).
    /// `--strategy=sum` is INVALID for cumulative columns.
    #[default]
    Cumulative,
    /// Represents a change (e.g., `units_sold_delta`).
    /// `--strategy=sum` is valid only for delta columns.
    Delta,
}

// ──────────────────────────────────────────────
// §6 — Config type override
// ──────────────────────────────────────────────

/// A user-specified type override from `.rowdiff.yml`.
/// The `type_name` is freeform (e.g., "iso8601", "currency_usd")
/// because these are hints, not parsed into InferredType.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeOverride {
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(default)]
    pub semantic: SemanticKind,
}

// ──────────────────────────────────────────────
// §3.4 — PK detection results
// ──────────────────────────────────────────────

/// The outcome of primary-key detection for a single file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PkResult {
    /// A single column was selected as PK.
    SingleColumn {
        column: String,
        cardinality_ratio: f64,
        score: f64,
    },
    /// A composite pair was selected as PK.
    CompositeKey {
        columns: (String, String),
        joint_cardinality: f64,
    },
    /// No PK found; falling back to full-row content hash.
    ContentHashFallback,
    /// PK was explicitly specified in config (not auto-detected).
    Explicit { columns: Vec<String> },
}

/// Warnings emitted during PK detection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PkWarning {
    /// PK selected but has duplicate values in sample.
    DuplicatesFound {
        column: String,
        duplicate_count: usize,
        cardinality_ratio: f64,
    },
    /// No PK detected; using content hash fallback.
    NoPkDetected,
}

// ──────────────────────────────────────────────
// §3.4 — PK detection constants (configurable)
// ──────────────────────────────────────────────

/// Tuning knobs for the PK detection algorithm.
/// Defaults match the spec; overridable via `.rowdiff.yml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PkDetectionParams {
    /// Minimum uniqueness ratio to qualify as PK.
    pub uniqueness_threshold: f64,
    /// Maximum allowed null ratio (strict: 0.0).
    pub max_null_ratio: f64,
    /// Score bonus if column name contains "id".
    pub name_bonus: f64,
    /// Score bonus for numeric columns.
    pub numeric_bonus: f64,
    /// Max rows to sample for detection.
    pub sample_size: usize,
}

impl Default for PkDetectionParams {
    fn default() -> Self {
        Self {
            uniqueness_threshold: 0.98,
            max_null_ratio: 0.00,
            name_bonus: 0.02,
            numeric_bonus: 0.01,
            sample_size: 50_000,
        }
    }
}

// ──────────────────────────────────────────────
// §3.5 — Column rename detection
// ──────────────────────────────────────────────

/// The verdict from comparing two columns for rename detection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RenameVerdict {
    /// High confidence rename (name_score ≥ 0.80 AND jaccard ≥ 0.70).
    Rename,
    /// Content matches but name diverged (name_score ≥ 0.50 AND jaccard ≥ 0.70).
    PossibleRename,
    /// Values match strongly but names don't — possible semantic change
    /// (name_score < 0.50 AND jaccard ≥ 0.85).
    PossibleSemanticRename,
    /// Not a rename (jaccard < 0.40).
    NotARename,
}

/// A scored rename candidate between a column in file A and file B.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenameCandidate {
    pub col_a: String,
    pub col_b: String,
    pub name_score: f64,
    pub jaccard_score: f64,
    pub verdict: RenameVerdict,
}

// ──────────────────────────────────────────────
// §3.1 — Schema diff (Phase 1)
// ──────────────────────────────────────────────

/// How a column maps between file A and file B.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ColumnMapping {
    /// Column exists in both files with the same name.
    Matched { name: String },
    /// Column in A was renamed to a different name in B.
    Renamed(RenameCandidate),
    /// Column exists only in A (was removed in B).
    Removed { name: String },
    /// Column exists only in B (was added in B).
    Added { name: String },
}

/// Full result of the schema diff phase.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaDiff {
    pub mappings: Vec<ColumnMapping>,
    pub type_mutations: Vec<ColumnTypeMutation>,
}

/// A detected type change for a specific column pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnTypeMutation {
    pub column_a: String,
    pub column_b: String,
    pub type_a: InferredType,
    pub type_b: InferredType,
    pub mutation: TypeMutation,
}

// ──────────────────────────────────────────────
// §3.3 — Row-level diff (Phase 2)
// ──────────────────────────────────────────────

/// Status of a row after key-based matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RowStatus {
    Added,
    Deleted,
    Modified,
    Unchanged,
}

/// A single row's diff result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RowDiff {
    pub key: String,
    pub status: RowStatus,
    /// Original row number in file A (None if added).
    pub rownum_a: Option<usize>,
    /// Original row number in file B (None if deleted).
    pub rownum_b: Option<usize>,
    /// Per-cell diffs, populated only when status == Modified.
    pub cell_diffs: Vec<CellDiff>,
}

// ──────────────────────────────────────────────
// Phase 3 — Cell-level value diff
// ──────────────────────────────────────────────

/// A single cell-level change within a modified row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellDiff {
    pub column: String,
    pub value_a: Option<String>,
    pub value_b: Option<String>,
    pub type_mutation: Option<TypeMutation>,
}

// ──────────────────────────────────────────────
// §3.7 — Statistical summary
// ──────────────────────────────────────────────

/// Descriptive statistics for a numeric column snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnStats {
    pub count: usize,
    pub mean: f64,
    pub stddev: f64,
    pub min: f64,
    pub max: f64,
    pub p5: f64,
    pub p95: f64,
    pub null_ratio: f64,
}

/// Statistical comparison between the before/after of a column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsSummary {
    pub column: String,
    pub before: ColumnStats,
    pub after: ColumnStats,
    pub anomalies: Vec<StatsAnomaly>,
}

/// Anomaly flags from §3.7.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StatsAnomaly {
    /// Mean shift > 50%.
    SignificantShift { delta_pct: f64 },
    /// New values outside previous [min, max].
    NewOutliers { count: usize },
    /// Null ratio changed > 5 percentage points.
    NullabilityChange { before_pct: f64, after_pct: f64 },
    /// Stddev increase > 100%.
    DistributionWidened { increase_pct: f64 },
}

// ──────────────────────────────────────────────
// §4 — Merge strategies
// ──────────────────────────────────────────────

/// Available merge strategies from §4.2.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    PkWinsOurs,
    PkWinsTheirs,
    Interleave,
    /// Only valid for `semantic: delta` columns.
    Sum,
    /// Use a timestamp column to pick the winner.
    LastWriteWinsBy { column: String },
}

/// Outcome of merging a single row.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MergeOutcome {
    /// Row accepted from one or both sides without conflict.
    Resolved { source: MergeSource },
    /// Conflict that requires manual resolution.
    Conflict { reason: String },
}

/// Which side a resolved row came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MergeSource {
    Ours,
    Theirs,
    Base,
    /// Both sides produced identical content.
    BothIdentical,
}

/// The full result of a three-way merge operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MergeResult {
    pub resolved_rows: Vec<MergedRow>,
    pub conflicts: Vec<MergeConflict>,
    /// Exit code: 0 = clean, 1 = conflicts, 2 = schema divergence.
    pub exit_code: i32,
}

/// A single row that was successfully resolved during merge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MergedRow {
    pub key: String,
    pub values: Vec<String>,
    pub source: MergeSource,
}

/// A single unresolvable conflict from the merge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MergeConflict {
    pub key: String,
    pub reason: String,
    pub ours: Option<Vec<String>>,
    pub theirs: Option<Vec<String>>,
}

// ──────────────────────────────────────────────
// §6 — Policy rules
// ──────────────────────────────────────────────

/// Severity level for policy violations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Warn,
    Error,
}

/// A policy rule from `.rowdiff.yml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "rule")]
pub enum PolicyRule {
    #[serde(rename = "no_pk_deletion")]
    NoPkDeletion { severity: Severity },
    #[serde(rename = "no_type_widening")]
    NoTypeWidening { severity: Severity },
    #[serde(rename = "stat_shift_threshold")]
    StatShiftThreshold {
        severity: Severity,
        column: String,
        max_mean_delta_pct: f64,
    },
    #[serde(rename = "no_nullability_expansion")]
    NoNullabilityExpansion { severity: Severity },
    #[serde(rename = "no_semantic_rename")]
    NoSemanticRename { severity: Severity },
}

/// A policy violation found during diff/merge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyViolation {
    pub rule: String,
    pub severity: Severity,
    pub message: String,
    /// The column(s) involved, if applicable.
    pub columns: Vec<String>,
}

// ──────────────────────────────────────────────
// §6 — Foreign key reference
// ──────────────────────────────────────────────

/// A foreign key relationship declared in config.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ForeignKey {
    pub column: String,
    /// Format: "path/to/file.csv:column_name"
    pub references: String,
}

// ──────────────────────────────────────────────
// §3.2 — Parser / detect types
// ──────────────────────────────────────────────

/// Detected file encoding metadata.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileMetadata {
    pub path: PathBuf,
    pub bom: BomType,
    pub line_ending: LineEnding,
    pub delimiter: Delimiter,
    pub row_count: usize,
    pub column_count: usize,
    pub headers: Vec<String>,
}

/// Byte Order Mark detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BomType {
    None,
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// Line ending style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
    Mixed,
}

/// CSV delimiter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Delimiter {
    Comma,
    Tab,
    Semicolon,
    Pipe,
    Custom(u8),
}

impl Delimiter {
    pub fn as_byte(self) -> u8 {
        match self {
            Self::Comma => b',',
            Self::Tab => b'\t',
            Self::Semicolon => b';',
            Self::Pipe => b'|',
            Self::Custom(b) => b,
        }
    }
}

// ──────────────────────────────────────────────
// Top-level diff report (all phases combined)
// ──────────────────────────────────────────────

/// The complete diff report combining all three phases + stats.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffReport {
    pub file_a: FileMetadata,
    pub file_b: FileMetadata,
    pub pk_result: PkResult,
    pub pk_warnings: Vec<PkWarning>,
    pub schema_diff: SchemaDiff,
    pub row_diffs: Vec<RowDiff>,
    pub stats: Vec<StatsSummary>,
    pub policy_violations: Vec<PolicyViolation>,
    pub summary: DiffSummary,
}

/// High-level counts for the diff.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DiffSummary {
    pub rows_added: usize,
    pub rows_deleted: usize,
    pub rows_modified: usize,
    pub rows_unchanged: usize,
    pub columns_added: usize,
    pub columns_removed: usize,
    pub columns_renamed: usize,
    pub columns_type_changed: usize,
}

// ──────────────────────────────────────────────
// CLI output format
// ──────────────────────────────────────────────

/// Output format for the reporter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Terminal,
    Json,
    Html,
}

// ──────────────────────────────────────────────
// §6 — Config file structure (.rowdiff.yml)
// ──────────────────────────────────────────────

/// Top-level `.rowdiff.yml` config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub files: HashMap<String, FileConfig>,
    #[serde(default)]
    pub policies: Vec<PolicyRule>,
    #[serde(default)]
    pub settings: GlobalSettings,
}

/// Per-file configuration block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileConfig {
    /// Explicit PK column name, or "auto" for auto-detect.
    #[serde(default)]
    pub primary_key: Option<String>,
    /// Per-file override of the PK uniqueness threshold.
    #[serde(default)]
    pub pk_uniqueness_threshold: Option<f64>,
    #[serde(default)]
    pub foreign_keys: Vec<ForeignKey>,
    #[serde(default)]
    pub type_overrides: HashMap<String, TypeOverride>,
    #[serde(default)]
    pub merge_strategy: Option<MergeStrategy>,
}

/// Global settings block in config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalSettings {
    #[serde(default = "default_pk_threshold")]
    pub pk_uniqueness_threshold: f64,
    #[serde(default = "default_rename_threshold")]
    pub rename_confidence_threshold: f64,
    #[serde(default = "default_type_inference_threshold")]
    pub type_inference_threshold: f64,
    #[serde(default)]
    pub stats_always_show: bool,
}

fn default_pk_threshold() -> f64 {
    0.98
}
fn default_rename_threshold() -> f64 {
    0.80
}
fn default_type_inference_threshold() -> f64 {
    0.90
}

impl Default for GlobalSettings {
    fn default() -> Self {
        Self {
            pk_uniqueness_threshold: default_pk_threshold(),
            rename_confidence_threshold: default_rename_threshold(),
            type_inference_threshold: default_type_inference_threshold(),
            stats_always_show: false,
        }
    }
}

// ──────────────────────────────────────────────
// Error types
// ──────────────────────────────────────────────

/// Domain-specific errors for rowdiff.
#[derive(Debug, thiserror::Error)]
pub enum RowDiffError {
    #[error("CSV parse error: {0}")]
    CsvParse(#[from] csv::Error),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("Config error: {0}")]
    Config(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Merge strategy '{strategy}' is invalid for column '{column}': {reason}")]
    InvalidMergeStrategy {
        strategy: String,
        column: String,
        reason: String,
    },

    #[error("Schema conflict: {0}")]
    SchemaConflict(String),

    #[error("PK detection failed: {0}")]
    PkDetection(String),
}
