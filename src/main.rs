// src/main.rs — CLI skeleton with clap v4 derive macros.
// Step 13 of 20. Acceptance gate: `rowdiff --help` prints. All flags parse.
//
// This wires together the module tree and defines the CLI interface.
// Full orchestration logic will be fleshed out in later steps;
// for now each subcommand prints a confirmation and exits.

use std::path::PathBuf;
use std::process;

use clap::{Parser, Subcommand, ValueEnum};

use rowdiff::{git, types};

// ──────────────────────────────────────────────
// Top-level CLI
// ──────────────────────────────────────────────

/// rowdiff — semantic CSV diff & merge tool with Git integration.
#[derive(Debug, Parser)]
#[command(name = "rowdiff", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// First CSV file (file A / base).
    #[arg(global = false)]
    pub file_a: Option<PathBuf>,

    /// Second CSV file (file B / changed).
    #[arg(global = false)]
    pub file_b: Option<PathBuf>,

    /// Output format.
    #[arg(long, short = 'f', default_value = "terminal", value_enum)]
    pub format: Format,

    /// Path to .rowdiff.yml config file.
    #[arg(long, short = 'c')]
    pub config: Option<PathBuf>,

    /// Explicit primary key column(s), comma-separated.
    /// Overrides auto-detection and config file.
    #[arg(long, short = 'k')]
    pub primary_key: Option<String>,

    /// Show only the summary (no row-level detail).
    #[arg(long, default_value_t = false)]
    pub summary_only: bool,

    /// Maximum number of row diffs to display (0 = unlimited).
    #[arg(long, default_value_t = 50)]
    pub max_rows: usize,

    /// Suppress colored output.
    #[arg(long, default_value_t = false)]
    pub no_color: bool,
}

// ──────────────────────────────────────────────
// Subcommands for Git integration
// ──────────────────────────────────────────────

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Git external diff driver (§5.1).
    /// Receives: path old-file old-hex old-mode new-file new-hex new-mode
    #[command(name = "git-diff")]
    GitDiff(GitDiffArgs),

    /// Git merge driver (§5.2).
    /// Receives: %O %A %B %L %P
    #[command(name = "git-merge")]
    GitMerge(GitMergeArgs),
}

/// Arguments for `rowdiff git-diff` (Git external diff driver).
/// Git passes exactly 7 positional arguments.
#[derive(Debug, Parser)]
pub struct GitDiffArgs {
    /// Path of the file being diffed.
    pub path: String,

    /// Temporary file containing the old version.
    pub old_file: PathBuf,

    /// Old file's hex hash (from Git).
    pub old_hex: String,

    /// Old file mode.
    pub old_mode: String,

    /// Temporary file containing the new version.
    pub new_file: PathBuf,

    /// New file's hex hash (from Git).
    pub new_hex: String,

    /// New file mode.
    pub new_mode: String,

    /// Output format override.
    #[arg(long, short = 'f', default_value = "terminal", value_enum)]
    pub format: Format,

    /// Path to .rowdiff.yml config file.
    #[arg(long, short = 'c')]
    pub config: Option<PathBuf>,
}

/// Arguments for `rowdiff git-merge` (Git merge driver).
/// Git passes: %O %A %B %L %P
#[derive(Debug, Parser)]
pub struct GitMergeArgs {
    /// Common ancestor (base) file.
    pub ancestor: PathBuf,

    /// "Ours" file (current branch). Will be overwritten with result.
    pub ours: PathBuf,

    /// "Theirs" file (incoming branch).
    pub theirs: PathBuf,

    /// Conflict marker length (default 7).
    #[arg(default_value_t = 7)]
    pub marker_length: usize,

    /// Path of the file being merged (for config lookup).
    #[arg(default_value = "")]
    pub path_hint: String,

    /// Merge strategy override.
    #[arg(long, short = 's')]
    pub strategy: Option<MergeStrategyArg>,

    /// Path to .rowdiff.yml config file.
    #[arg(long, short = 'c')]
    pub config: Option<PathBuf>,
}

// ──────────────────────────────────────────────
// Value enums for clap
// ──────────────────────────────────────────────

/// Output format selection (maps to types::OutputFormat).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Terminal,
    Json,
    Html,
}

impl From<Format> for types::OutputFormat {
    fn from(f: Format) -> Self {
        match f {
            Format::Terminal => types::OutputFormat::Terminal,
            Format::Json => types::OutputFormat::Json,
            Format::Html => types::OutputFormat::Html,
        }
    }
}

/// Merge strategy selection for CLI (maps to types::MergeStrategy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum MergeStrategyArg {
    PkWinsOurs,
    PkWinsTheirs,
    Interleave,
}

impl From<MergeStrategyArg> for types::MergeStrategy {
    fn from(s: MergeStrategyArg) -> Self {
        match s {
            MergeStrategyArg::PkWinsOurs => types::MergeStrategy::PkWinsOurs,
            MergeStrategyArg::PkWinsTheirs => types::MergeStrategy::PkWinsTheirs,
            MergeStrategyArg::Interleave => types::MergeStrategy::Interleave,
        }
    }
}

// ──────────────────────────────────────────────
// Entry point
// ──────────────────────────────────────────────

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::GitDiff(args)) => run_git_diff(args),
        Some(Commands::GitMerge(args)) => run_git_merge(args),
        None => run_diff(cli),
    }
}

/// Run the standard two-file diff.
fn run_diff(cli: Cli) {
    let (file_a, file_b) = match (cli.file_a, cli.file_b) {
        (Some(a), Some(b)) => (a, b),
        _ => {
            eprintln!("error: two CSV files required for diff mode");
            eprintln!("usage: rowdiff <FILE_A> <FILE_B> [OPTIONS]");
            eprintln!("       rowdiff --help for more information");
            process::exit(2);
        }
    };

    if !file_a.exists() {
        eprintln!("error: file not found: {}", file_a.display());
        process::exit(2);
    }
    if !file_b.exists() {
        eprintln!("error: file not found: {}", file_b.display());
        process::exit(2);
    }

    let opts = git::diff_driver::DiffOptions {
        format: cli.format.into(),
        config_path: cli.config,
        primary_key: cli.primary_key,
        summary_only: cli.summary_only,
        max_rows: cli.max_rows,
        no_color: cli.no_color,
    };

    match git::diff_driver::run_diff_pipeline(&file_a, &file_b, &opts) {
        Ok(result) => {
            if let Err(e) = git::diff_driver::write_report(
                &result.report,
                opts.format,
            ) {
                eprintln!("error writing report: {e}");
                process::exit(2);
            }
            process::exit(result.exit_code);
        }
        Err(e) => {
            eprintln!("error: {e}");
            process::exit(2);
        }
    }
}

/// Run the Git external diff driver.
fn run_git_diff(args: GitDiffArgs) {
    if !args.old_file.exists() {
        eprintln!(
            "error: git-diff old file not found: {}",
            args.old_file.display()
        );
        process::exit(2);
    }
    if !args.new_file.exists() {
        eprintln!(
            "error: git-diff new file not found: {}",
            args.new_file.display()
        );
        process::exit(2);
    }

    let opts = git::diff_driver::DiffOptions {
        format: args.format.into(),
        config_path: args.config,
        primary_key: None,
        summary_only: false,
        max_rows: 50,
        no_color: false,
    };

    match git::diff_driver::run_diff_pipeline(
        &args.old_file,
        &args.new_file,
        &opts,
    ) {
        Ok(result) => {
            if let Err(e) = git::diff_driver::write_report(
                &result.report,
                opts.format,
            ) {
                eprintln!("error writing report: {e}");
                process::exit(2);
            }
            process::exit(result.exit_code);
        }
        Err(e) => {
            eprintln!("error: {e}");
            process::exit(2);
        }
    }
}

/// Run the Git merge driver.
fn run_git_merge(args: GitMergeArgs) {
    for (label, path) in [
        ("ancestor", &args.ancestor),
        ("ours", &args.ours),
        ("theirs", &args.theirs),
    ] {
        if !path.exists() {
            eprintln!(
                "error: git-merge {} file not found: {}",
                label,
                path.display()
            );
            process::exit(2);
        }
    }

    let strategy_override = args.strategy.map(|s| s.into());

    let opts = git::merge_driver::MergeOptions {
        config_path: args.config,
        strategy_override,
        path_hint: args.path_hint,
    };

    match git::merge_driver::run_merge_pipeline(
        &args.ancestor,
        &args.ours,
        &args.theirs,
        &opts,
    ) {
        Ok(pipeline_result) => {
            if let Some(ref msg) = pipeline_result.error_message {
                eprintln!("{msg}");
            }

            if pipeline_result.result.exit_code == 0 {
                // Clean merge — write result to ours path.
                if let Err(e) = git::merge_driver::write_merge_output(
                    &args.ours,
                    &pipeline_result.merged_csv,
                ) {
                    eprintln!("error writing merge output: {e}");
                    process::exit(2);
                }
            }

            // Report conflicts to stderr.
            for c in &pipeline_result.result.conflicts {
                eprintln!("{}", c.reason);
            }

            process::exit(pipeline_result.result.exit_code);
        }
        Err(e) => {
            eprintln!("error: {e}");
            process::exit(2);
        }
    }
}

// ──────────────────────────────────────────────
// Tests
// ──────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_help_does_not_panic() {
        // Verify the CLI definition is valid and help can be generated.
        let cmd = Cli::command();
        let mut buf = Vec::new();
        cmd.clone()
            .write_help(&mut buf)
            .expect("help should render");
        let help_text = String::from_utf8(buf).unwrap();
        assert!(help_text.contains("rowdiff"));
        assert!(help_text.contains("--format"));
        assert!(help_text.contains("--config"));
        assert!(help_text.contains("--primary-key"));
    }

    #[test]
    fn cli_parses_two_files() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv",
        ])
        .unwrap();
        assert_eq!(cli.file_a.unwrap().to_str().unwrap(), "a.csv");
        assert_eq!(cli.file_b.unwrap().to_str().unwrap(), "b.csv");
        assert!(cli.command.is_none());
    }

    #[test]
    fn cli_parses_format_flag() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "--format", "json",
        ])
        .unwrap();
        assert_eq!(cli.format, Format::Json);
    }

    #[test]
    fn cli_parses_short_format_flag() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "-f", "html",
        ])
        .unwrap();
        assert_eq!(cli.format, Format::Html);
    }

    #[test]
    fn cli_default_format_is_terminal() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv",
        ])
        .unwrap();
        assert_eq!(cli.format, Format::Terminal);
    }

    #[test]
    fn cli_parses_config_flag() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "--config", "my.yml",
        ])
        .unwrap();
        assert_eq!(
            cli.config.unwrap().to_str().unwrap(),
            "my.yml"
        );
    }

    #[test]
    fn cli_parses_primary_key_flag() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "--primary-key", "id,name",
        ])
        .unwrap();
        assert_eq!(cli.primary_key.unwrap(), "id,name");
    }

    #[test]
    fn cli_parses_summary_only() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "--summary-only",
        ])
        .unwrap();
        assert!(cli.summary_only);
    }

    #[test]
    fn cli_parses_max_rows() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "--max-rows", "100",
        ])
        .unwrap();
        assert_eq!(cli.max_rows, 100);
    }

    #[test]
    fn cli_default_max_rows_is_50() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv",
        ])
        .unwrap();
        assert_eq!(cli.max_rows, 50);
    }

    #[test]
    fn cli_parses_no_color() {
        let cli = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "--no-color",
        ])
        .unwrap();
        assert!(cli.no_color);
    }

    #[test]
    fn cli_git_diff_subcommand() {
        let cli = Cli::try_parse_from([
            "rowdiff", "git-diff",
            "data.csv", "/tmp/old", "abc123", "100644",
            "/tmp/new", "def456", "100644",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::GitDiff(args)) => {
                assert_eq!(args.path, "data.csv");
                assert_eq!(args.old_file.to_str().unwrap(), "/tmp/old");
                assert_eq!(args.old_hex, "abc123");
                assert_eq!(args.old_mode, "100644");
                assert_eq!(args.new_file.to_str().unwrap(), "/tmp/new");
                assert_eq!(args.new_hex, "def456");
                assert_eq!(args.new_mode, "100644");
            }
            _ => panic!("Expected GitDiff subcommand"),
        }
    }

    #[test]
    fn cli_git_merge_subcommand() {
        let cli = Cli::try_parse_from([
            "rowdiff", "git-merge",
            "/tmp/base", "/tmp/ours", "/tmp/theirs", "7", "data.csv",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::GitMerge(args)) => {
                assert_eq!(args.ancestor.to_str().unwrap(), "/tmp/base");
                assert_eq!(args.ours.to_str().unwrap(), "/tmp/ours");
                assert_eq!(args.theirs.to_str().unwrap(), "/tmp/theirs");
                assert_eq!(args.marker_length, 7);
                assert_eq!(args.path_hint, "data.csv");
            }
            _ => panic!("Expected GitMerge subcommand"),
        }
    }

    #[test]
    fn cli_git_merge_with_strategy() {
        let cli = Cli::try_parse_from([
            "rowdiff", "git-merge",
            "/tmp/base", "/tmp/ours", "/tmp/theirs",
            "--strategy", "pk-wins-ours",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::GitMerge(args)) => {
                assert_eq!(args.strategy.unwrap(), MergeStrategyArg::PkWinsOurs);
            }
            _ => panic!("Expected GitMerge subcommand"),
        }
    }

    #[test]
    fn format_converts_to_output_format() {
        assert_eq!(
            types::OutputFormat::from(Format::Terminal),
            types::OutputFormat::Terminal
        );
        assert_eq!(
            types::OutputFormat::from(Format::Json),
            types::OutputFormat::Json
        );
        assert_eq!(
            types::OutputFormat::from(Format::Html),
            types::OutputFormat::Html
        );
    }

    #[test]
    fn merge_strategy_arg_converts() {
        assert_eq!(
            types::MergeStrategy::from(MergeStrategyArg::PkWinsOurs),
            types::MergeStrategy::PkWinsOurs
        );
        assert_eq!(
            types::MergeStrategy::from(MergeStrategyArg::PkWinsTheirs),
            types::MergeStrategy::PkWinsTheirs
        );
        assert_eq!(
            types::MergeStrategy::from(MergeStrategyArg::Interleave),
            types::MergeStrategy::Interleave
        );
    }

    #[test]
    fn cli_rejects_invalid_format() {
        let result = Cli::try_parse_from([
            "rowdiff", "a.csv", "b.csv", "--format", "xml",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn cli_no_args_still_parses() {
        // No args is valid — run_diff will catch missing files at runtime.
        let cli = Cli::try_parse_from(["rowdiff"]).unwrap();
        assert!(cli.file_a.is_none());
        assert!(cli.file_b.is_none());
        assert!(cli.command.is_none());
    }

    #[test]
    fn git_diff_help_renders() {
        let cmd = Cli::command();
        let git_diff = cmd
            .get_subcommands()
            .find(|c| c.get_name() == "git-diff")
            .expect("git-diff subcommand should exist");
        let mut buf = Vec::new();
        git_diff
            .clone()
            .write_help(&mut buf)
            .expect("git-diff help should render");
        let help = String::from_utf8(buf).unwrap();
        assert!(help.contains("old-file") || help.contains("OLD_FILE"));
    }

    #[test]
    fn git_merge_help_renders() {
        let cmd = Cli::command();
        let git_merge = cmd
            .get_subcommands()
            .find(|c| c.get_name() == "git-merge")
            .expect("git-merge subcommand should exist");
        let mut buf = Vec::new();
        git_merge
            .clone()
            .write_help(&mut buf)
            .expect("git-merge help should render");
        let help = String::from_utf8(buf).unwrap();
        assert!(help.contains("ancestor") || help.contains("ANCESTOR"));
    }
}
