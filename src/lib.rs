// src/lib.rs — Library root for rowdiff.
//
// Re-exports all modules so that integration tests and benchmarks
// can access the diff pipeline directly without going through the CLI.

pub mod config;
pub mod differ;
pub mod git;
pub mod indexer;
pub mod merger;
pub mod parser;
pub mod reporter;
pub mod stats;
pub mod types;
