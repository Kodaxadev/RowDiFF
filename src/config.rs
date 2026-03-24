// src/config.rs — .rowdiff.yml parsing and lookup.
// Step 2 of 20. Acceptance gate: cargo test config::tests passes.

use std::fs;
use std::path::Path;

use crate::types::{Config, FileConfig, PkDetectionParams};

/// Default config file name searched in the repo root.
pub const CONFIG_FILE_NAME: &str = ".rowdiff.yml";

/// Load config from a YAML file path.
/// Returns a default Config if the file does not exist.
pub fn load_config(path: &Path) -> Result<Config, String> {
    if !path.exists() {
        return Ok(Config::default());
    }
    let contents = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    parse_config(&contents)
}

/// Parse config from a YAML string.
pub fn parse_config(yaml: &str) -> Result<Config, String> {
    serde_yaml::from_str(yaml)
        .map_err(|e| format!("YAML parse error: {e}"))
}

/// Serialize config back to YAML (for round-trip testing).
pub fn serialize_config(config: &Config) -> Result<String, String> {
    serde_yaml::to_string(config)
        .map_err(|e| format!("YAML serialize error: {e}"))
}

impl Config {
    /// Look up the FileConfig for a given file path.
    /// Tries exact match first, then glob pattern match.
    /// Returns None if no matching config block exists.
    pub fn file_config(&self, file_path: &str) -> Option<&FileConfig> {
        // Exact match first.
        if let Some(cfg) = self.files.get(file_path) {
            return Some(cfg);
        }
        // Glob pattern match (e.g., "exports/*.csv").
        for (pattern, cfg) in &self.files {
            if glob_matches(pattern, file_path) {
                return Some(cfg);
            }
        }
        None
    }

    /// Build PK detection params for a specific file,
    /// merging per-file overrides with global settings.
    pub fn pk_params_for(&self, file_path: &str) -> PkDetectionParams {
        let mut params = PkDetectionParams {
            uniqueness_threshold: self.settings.pk_uniqueness_threshold,
            ..Default::default()
        };

        if let Some(fc) = self.file_config(file_path) {
            if let Some(threshold) = fc.pk_uniqueness_threshold {
                params.uniqueness_threshold = threshold;
            }
        }
        params
    }
}

/// Minimal glob matching supporting `*` (single segment) and
/// `**` (any depth). Good enough for config file patterns like
/// `"exports/*.csv"` and `"data/**/*.csv"`.
fn glob_matches(pattern: &str, path: &str) -> bool {
    // Normalize separators.
    let pattern = pattern.replace('\\', "/");
    let path = path.replace('\\', "/");
    glob_match_recursive(pattern.as_bytes(), path.as_bytes())
}

fn glob_match_recursive(pattern: &[u8], path: &[u8]) -> bool {
    match (pattern.first(), path.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            // Check for "**" (match across separators).
            if pattern.get(1) == Some(&b'*') {
                // "**" — skip the ** and optional trailing slash.
                let rest = if pattern.get(2) == Some(&b'/') {
                    &pattern[3..]
                } else {
                    &pattern[2..]
                };
                // Try matching rest at every position in path.
                for i in 0..=path.len() {
                    if glob_match_recursive(rest, &path[i..]) {
                        return true;
                    }
                }
                false
            } else {
                // Single "*" — match within one segment (no `/`).
                // Try consuming 0..N non-slash chars from path.
                for i in 0..=path.len() {
                    if i > 0 && path[i - 1] == b'/' {
                        break;
                    }
                    if glob_match_recursive(&pattern[1..], &path[i..]) {
                        return true;
                    }
                }
                false
            }
        }
        (Some(b'?'), Some(c)) if *c != b'/' => {
            glob_match_recursive(&pattern[1..], &path[1..])
        }
        (Some(a), Some(b)) if a == b => {
            glob_match_recursive(&pattern[1..], &path[1..])
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::*;
    use std::collections::HashMap;

    /// Full round-trip: parse YAML → Config → YAML → Config,
    /// verify structural equality.
    #[test]
    fn round_trip_full_config() {
        let yaml = r#"
files:
  "data/customers.csv":
    primary_key: customer_id
    pk_uniqueness_threshold: 0.99
    foreign_keys:
      - column: region_id
        references: "data/regions.csv:id"
    type_overrides:
      created_at:
        type: iso8601
        semantic: cumulative
      revenue:
        type: currency_usd
        semantic: cumulative
      units_delta:
        type: integer
        semantic: delta

policies:
  - rule: no_pk_deletion
    severity: error
  - rule: no_type_widening
    severity: warn
  - rule: stat_shift_threshold
    severity: error
    column: revenue
    max_mean_delta_pct: 50.0
  - rule: no_nullability_expansion
    severity: warn
  - rule: no_semantic_rename
    severity: warn

settings:
  pk_uniqueness_threshold: 0.98
  rename_confidence_threshold: 0.80
  type_inference_threshold: 0.90
  stats_always_show: true
"#;

        let config = parse_config(yaml).expect("parse failed");

        // Verify file config.
        let fc = config.files.get("data/customers.csv")
            .expect("missing file config");
        assert_eq!(fc.primary_key.as_deref(), Some("customer_id"));
        assert_eq!(fc.pk_uniqueness_threshold, Some(0.99));
        assert_eq!(fc.foreign_keys.len(), 1);
        assert_eq!(fc.foreign_keys[0].column, "region_id");
        assert_eq!(fc.foreign_keys[0].references, "data/regions.csv:id");

        // Verify type overrides.
        let rev = fc.type_overrides.get("revenue").expect("missing revenue");
        assert_eq!(rev.type_name, "currency_usd");
        assert_eq!(rev.semantic, SemanticKind::Cumulative);

        let delta = fc.type_overrides.get("units_delta").expect("missing delta");
        assert_eq!(delta.type_name, "integer");
        assert_eq!(delta.semantic, SemanticKind::Delta);

        // Verify policies.
        assert_eq!(config.policies.len(), 5);

        // Verify settings.
        assert_eq!(config.settings.pk_uniqueness_threshold, 0.98);
        assert_eq!(config.settings.rename_confidence_threshold, 0.80);
        assert_eq!(config.settings.type_inference_threshold, 0.90);
        assert!(config.settings.stats_always_show);

        // Round-trip: serialize and re-parse.
        let yaml2 = serialize_config(&config).expect("serialize failed");
        let config2 = parse_config(&yaml2).expect("re-parse failed");
        assert_eq!(config.settings, config2.settings);
        assert_eq!(config.policies.len(), config2.policies.len());
        assert_eq!(
            config.files.get("data/customers.csv"),
            config2.files.get("data/customers.csv"),
        );
    }

    /// Missing file returns default config.
    #[test]
    fn missing_file_returns_default() {
        let config = load_config(Path::new("/nonexistent/.rowdiff.yml"))
            .expect("should return default");
        assert!(config.files.is_empty());
        assert!(config.policies.is_empty());
        assert_eq!(
            config.settings.pk_uniqueness_threshold,
            0.98,
        );
    }

    /// Default GlobalSettings match spec values.
    #[test]
    fn default_settings_match_spec() {
        let s = GlobalSettings::default();
        assert_eq!(s.pk_uniqueness_threshold, 0.98);
        assert_eq!(s.rename_confidence_threshold, 0.80);
        assert_eq!(s.type_inference_threshold, 0.90);
        assert!(!s.stats_always_show);
    }

    /// PK params merge: per-file overrides global.
    #[test]
    fn pk_params_per_file_override() {
        let mut files = HashMap::new();
        files.insert(
            "data/orders.csv".to_string(),
            FileConfig {
                primary_key: Some("order_id".into()),
                pk_uniqueness_threshold: Some(0.95),
                foreign_keys: Vec::new(),
                type_overrides: HashMap::new(),
                merge_strategy: None,
            },
        );
        let config = Config {
            files,
            policies: Vec::new(),
            settings: GlobalSettings::default(),
        };
        let params = config.pk_params_for("data/orders.csv");
        assert_eq!(params.uniqueness_threshold, 0.95);

        // Non-matching file gets global default.
        let params2 = config.pk_params_for("other.csv");
        assert_eq!(params2.uniqueness_threshold, 0.98);
    }

    /// Glob pattern matching for file config lookup.
    #[test]
    fn glob_pattern_file_lookup() {
        let mut files = HashMap::new();
        files.insert(
            "exports/*.csv".to_string(),
            FileConfig {
                primary_key: Some("auto".into()),
                pk_uniqueness_threshold: None,
                foreign_keys: Vec::new(),
                type_overrides: HashMap::new(),
                merge_strategy: None,
            },
        );
        let config = Config {
            files,
            policies: Vec::new(),
            settings: GlobalSettings::default(),
        };

        let fc = config.file_config("exports/data.csv");
        assert!(fc.is_some());
        assert_eq!(fc.unwrap().primary_key.as_deref(), Some("auto"));

        // Subdirectory should NOT match single *.
        assert!(config.file_config("exports/sub/data.csv").is_none());

        // Unrelated path should not match.
        assert!(config.file_config("data/other.csv").is_none());
    }

    /// SemanticKind defaults to Cumulative.
    #[test]
    fn semantic_kind_default_is_cumulative() {
        let yaml = r#"
type: integer
"#;
        let to: TypeOverride = serde_yaml::from_str(yaml)
            .expect("parse TypeOverride");
        assert_eq!(to.semantic, SemanticKind::Cumulative);
    }

    /// Empty YAML produces default config.
    #[test]
    fn empty_yaml_is_default() {
        let config = parse_config("{}").expect("parse empty");
        assert!(config.files.is_empty());
        assert!(config.policies.is_empty());
    }

    /// Glob helper: basic patterns.
    #[test]
    fn glob_matching_basics() {
        assert!(super::glob_matches("*.csv", "data.csv"));
        assert!(!super::glob_matches("*.csv", "dir/data.csv"));
        assert!(super::glob_matches("**/*.csv", "dir/data.csv"));
        assert!(super::glob_matches("**/*.csv", "a/b/c/data.csv"));
        assert!(super::glob_matches("data/*.csv", "data/foo.csv"));
        assert!(!super::glob_matches("data/*.csv", "data/sub/foo.csv"));
        assert!(super::glob_matches("data/**/*.csv", "data/sub/foo.csv"));
    }

    /// Policy rule tagged deserialization.
    #[test]
    fn policy_rules_deserialize() {
        let yaml = r#"
- rule: no_pk_deletion
  severity: error
- rule: stat_shift_threshold
  severity: warn
  column: revenue
  max_mean_delta_pct: 25.0
"#;
        let rules: Vec<PolicyRule> = serde_yaml::from_str(yaml)
            .expect("parse policies");
        assert_eq!(rules.len(), 2);
        match &rules[0] {
            PolicyRule::NoPkDeletion { severity } => {
                assert_eq!(*severity, Severity::Error);
            }
            _ => panic!("expected NoPkDeletion"),
        }
        match &rules[1] {
            PolicyRule::StatShiftThreshold {
                severity,
                column,
                max_mean_delta_pct,
            } => {
                assert_eq!(*severity, Severity::Warn);
                assert_eq!(column, "revenue");
                assert!((max_mean_delta_pct - 25.0).abs() < f64::EPSILON);
            }
            _ => panic!("expected StatShiftThreshold"),
        }
    }
}
