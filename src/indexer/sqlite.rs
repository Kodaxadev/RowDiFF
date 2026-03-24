// src/indexer/sqlite.rs — B-tree indexed SQLite tables for row matching (§3.3).
// Step 6 of 20. Acceptance gate: load fixture, query join result.
//
// Schema per file:
//   CREATE TEMP TABLE file_X (
//       "__rowdiff_key" TEXT NOT NULL,
//       "__rowdiff_hash" TEXT NOT NULL,
//       "__rowdiff_rownum" INTEGER,
//       ...original columns as TEXT...
//       PRIMARY KEY ("__rowdiff_key")
//   ) WITHOUT ROWID;
//
// All column names are double-quoted in SQL (§11.3).

use std::path::Path;

use rusqlite::{params, Connection};
use xxhash_rust::xxh3::xxh3_64;

use crate::indexer::pk::{resolve_pk_indices, serialize_pk, COMPOSITE_KEY_SEP};
use crate::parser::csv::{CsvStream, CsvStreamError, DEFAULT_BATCH_SIZE};
use crate::types::{PkResult, RowStatus};

/// Internal column names used by rowdiff (prefixed to avoid collision).
const COL_KEY: &str = "__rowdiff_key";
const COL_HASH: &str = "__rowdiff_hash";
const COL_ROWNUM: &str = "__rowdiff_rownum";

/// Batch size for SQLite inserts (§3.3: 10,000 rows per transaction).
const INSERT_BATCH_SIZE: usize = DEFAULT_BATCH_SIZE;

/// An in-memory SQLite database holding two indexed tables for diffing.
pub struct DiffIndex {
    conn: Connection,
    pub headers_a: Vec<String>,
    pub headers_b: Vec<String>,
}

/// A row from the diff join query.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinedRow {
    pub key: String,
    pub status: RowStatus,
    pub rownum_a: Option<i64>,
    pub rownum_b: Option<i64>,
    pub hash_a: Option<String>,
    pub hash_b: Option<String>,
}

impl DiffIndex {
    /// Create a new in-memory SQLite database.
    pub fn new() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        // Performance tuning for bulk inserts.
        conn.execute_batch(
            "PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA cache_size = -64000;
             PRAGMA temp_store = MEMORY;",
        )?;
        Ok(Self {
            conn,
            headers_a: Vec::new(),
            headers_b: Vec::new(),
        })
    }

    /// Load a CSV file into a named table ("file_a" or "file_b").
    /// Creates the table with B-tree PK index and inserts all rows.
    pub fn load_file(
        &mut self,
        table_name: &str,
        csv_path: &Path,
        pk_result: &PkResult,
    ) -> Result<usize, IndexerError> {
        let mut stream = CsvStream::open(csv_path, None)?;
        let headers = stream.headers().to_vec();
        let pk_indices = resolve_pk_indices(&headers, pk_result);
        let use_content_hash = pk_indices.is_empty();

        // Store headers for later retrieval.
        match table_name {
            "file_a" => self.headers_a = headers.clone(),
            "file_b" => self.headers_b = headers.clone(),
            _ => {}
        }

        // Create table with all original columns stored as TEXT.
        self.create_table(table_name, &headers)?;

        // Insert rows in batches.
        let mut total_rows = 0usize;
        stream.for_each_batch(INSERT_BATCH_SIZE, |_, batch| {
            self.insert_batch(
                table_name,
                &headers,
                batch,
                &pk_indices,
                use_content_hash,
                total_rows,
            )
            .map_err(|e| CsvStreamError::Custom(e.to_string()))?;
            total_rows += batch.len();
            Ok(())
        })?;

        Ok(total_rows)
    }

    /// Run the diff join query from §3.3.
    /// Returns rows categorized as added/deleted/modified/unchanged.
    pub fn diff_join(&self) -> Result<Vec<JoinedRow>, rusqlite::Error> {
        let sql = format!(
            r#"SELECT
                COALESCE(a."{key}", b."{key}") AS "key",
                CASE
                    WHEN a."{key}" IS NULL THEN 'added'
                    WHEN b."{key}" IS NULL THEN 'deleted'
                    WHEN a."{hash}" != b."{hash}" THEN 'modified'
                    ELSE 'unchanged'
                END AS "status",
                a."{rownum}" AS "rownum_a",
                b."{rownum}" AS "rownum_b",
                a."{hash}" AS "hash_a",
                b."{hash}" AS "hash_b"
            FROM "file_a" a
            FULL OUTER JOIN "file_b" b ON a."{key}" = b."{key}"
            ORDER BY COALESCE(a."{rownum}", b."{rownum}")"#,
            key = COL_KEY,
            hash = COL_HASH,
            rownum = COL_ROWNUM,
        );

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            let key: String = row.get(0)?;
            let status_str: String = row.get(1)?;
            let rownum_a: Option<i64> = row.get(2)?;
            let rownum_b: Option<i64> = row.get(3)?;
            let hash_a: Option<String> = row.get(4)?;
            let hash_b: Option<String> = row.get(5)?;

            let status = match status_str.as_str() {
                "added" => RowStatus::Added,
                "deleted" => RowStatus::Deleted,
                "modified" => RowStatus::Modified,
                _ => RowStatus::Unchanged,
            };

            Ok(JoinedRow {
                key,
                status,
                rownum_a,
                rownum_b,
                hash_a,
                hash_b,
            })
        })?;

        rows.collect()
    }

    /// Count rows by status from the diff join.
    pub fn diff_counts(&self) -> Result<DiffCounts, rusqlite::Error> {
        let joined = self.diff_join()?;
        let mut counts = DiffCounts::default();
        for row in &joined {
            match row.status {
                RowStatus::Added => counts.added += 1,
                RowStatus::Deleted => counts.deleted += 1,
                RowStatus::Modified => counts.modified += 1,
                RowStatus::Unchanged => counts.unchanged += 1,
            }
        }
        Ok(counts)
    }

    /// Retrieve original column values for a row by key and table.
    pub fn get_row_values(
        &self,
        table_name: &str,
        key: &str,
        headers: &[String],
    ) -> Result<Option<Vec<String>>, rusqlite::Error> {
        let col_list: String = headers
            .iter()
            .map(|h| format!("\"{}\"", h))
            .collect::<Vec<_>>()
            .join(", ");

        let sql = format!(
            "SELECT {col_list} FROM \"{table}\" WHERE \"{key_col}\" = ?1",
            table = table_name,
            key_col = COL_KEY,
        );

        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![key])?;

        if let Some(row) = rows.next()? {
            let mut values = Vec::with_capacity(headers.len());
            for i in 0..headers.len() {
                let val: Option<String> = row.get(i)?;
                values.push(val.unwrap_or_default());
            }
            Ok(Some(values))
        } else {
            Ok(None)
        }
    }

    /// Get a reference to the underlying connection (for advanced queries).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    // ── Private helpers ────────────────────────

    fn create_table(
        &self,
        table_name: &str,
        headers: &[String],
    ) -> Result<(), rusqlite::Error> {
        let mut col_defs = vec![
            format!("\"{}\" TEXT NOT NULL", COL_KEY),
            format!("\"{}\" TEXT NOT NULL", COL_HASH),
            format!("\"{}\" INTEGER", COL_ROWNUM),
        ];

        for h in headers {
            col_defs.push(format!("\"{}\" TEXT", h));
        }

        let sql = format!(
            "CREATE TABLE \"{table}\" ({cols}, PRIMARY KEY (\"{pk}\")) WITHOUT ROWID",
            table = table_name,
            cols = col_defs.join(", "),
            pk = COL_KEY,
        );

        self.conn.execute(&sql, [])?;
        Ok(())
    }

    fn insert_batch(
        &self,
        table_name: &str,
        headers: &[String],
        batch: &[Vec<String>],
        pk_indices: &[usize],
        use_content_hash: bool,
        row_offset: usize,
    ) -> Result<(), IndexerError> {
        // Build parameterized INSERT statement.
        // Columns: __rowdiff_key, __rowdiff_hash, __rowdiff_rownum, ...headers
        let total_cols = 3 + headers.len();
        let placeholders: String = (1..=total_cols)
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");

        let col_names = std::iter::once(format!("\"{}\"", COL_KEY))
            .chain(std::iter::once(format!("\"{}\"", COL_HASH)))
            .chain(std::iter::once(format!("\"{}\"", COL_ROWNUM)))
            .chain(headers.iter().map(|h| format!("\"{}\"", h)))
            .collect::<Vec<_>>()
            .join(", ");

        let sql = format!(
            "INSERT OR REPLACE INTO \"{table}\" ({col_names}) VALUES ({placeholders})",
            table = table_name,
        );

        // Use a savepoint for batch transaction.
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare_cached(&sql)?;

            for (i, row) in batch.iter().enumerate() {
                let key = if use_content_hash {
                    content_hash(row)
                } else {
                    serialize_pk(row, pk_indices)
                };
                let hash = content_hash(row);
                let rownum = (row_offset + i) as i64;

                // Build dynamic params.
                let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> =
                    Vec::with_capacity(total_cols);
                param_values.push(Box::new(key));
                param_values.push(Box::new(hash));
                param_values.push(Box::new(rownum));
                for field in row.iter() {
                    param_values.push(Box::new(field.clone()));
                }

                let params_ref: Vec<&dyn rusqlite::types::ToSql> =
                    param_values.iter().map(|p| p.as_ref()).collect();

                stmt.execute(params_ref.as_slice())?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

/// Compute xxhash of a row's content for change detection.
pub fn content_hash(row: &[String]) -> String {
    let combined = row.join(COMPOSITE_KEY_SEP);
    let hash = xxh3_64(combined.as_bytes());
    format!("{:016x}", hash)
}

/// Summary counts from a diff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffCounts {
    pub added: usize,
    pub deleted: usize,
    pub modified: usize,
    pub unchanged: usize,
}

/// Errors from the indexer layer.
#[derive(Debug)]
pub enum IndexerError {
    Sqlite(rusqlite::Error),
    Csv(CsvStreamError),
    Custom(String),
}

impl std::fmt::Display for IndexerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "SQLite error: {e}"),
            Self::Csv(e) => write!(f, "CSV error: {e}"),
            Self::Custom(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for IndexerError {}

impl From<rusqlite::Error> for IndexerError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<CsvStreamError> for IndexerError {
    fn from(e: CsvStreamError) -> Self {
        Self::Csv(e)
    }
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

    fn pk_user_id() -> PkResult {
        PkResult::SingleColumn {
            column: "user_id".to_string(),
            cardinality_ratio: 1.0,
            score: 1.03,
        }
    }

    // ── Integration: load + join ───────────────

    #[test]
    fn load_base_and_adds() {
        let mut idx = DiffIndex::new().unwrap();
        let a_count = idx
            .load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();
        let b_count = idx
            .load_file("file_b", &fixture_path("b_adds.csv"), &pk_user_id())
            .unwrap();

        assert_eq!(a_count, 10);
        assert_eq!(b_count, 13);

        let counts = idx.diff_counts().unwrap();
        assert_eq!(counts.added, 3);     // rows 11, 12, 13
        assert_eq!(counts.deleted, 0);
        assert_eq!(counts.modified, 0);
        assert_eq!(counts.unchanged, 10);
    }

    #[test]
    fn load_base_and_removes() {
        let mut idx = DiffIndex::new().unwrap();
        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();
        idx.load_file("file_b", &fixture_path("b_removes.csv"), &pk_user_id())
            .unwrap();

        let counts = idx.diff_counts().unwrap();
        assert_eq!(counts.added, 0);
        assert_eq!(counts.deleted, 2);   // rows 3 (Carol) and 9 (Ivy)
        assert_eq!(counts.modified, 0);
        assert_eq!(counts.unchanged, 8);
    }

    #[test]
    fn load_base_and_modified() {
        let mut idx = DiffIndex::new().unwrap();
        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();
        idx.load_file("file_b", &fixture_path("b_modified.csv"), &pk_user_id())
            .unwrap();

        let counts = idx.diff_counts().unwrap();
        assert_eq!(counts.added, 0);
        assert_eq!(counts.deleted, 0);
        // Modified: Bob(email), Carol(age), Dave(score), Hank(age), Jack(score)
        assert_eq!(counts.modified, 5);
        assert_eq!(counts.unchanged, 5);
    }

    #[test]
    fn join_returns_correct_keys() {
        let mut idx = DiffIndex::new().unwrap();
        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();
        idx.load_file("file_b", &fixture_path("b_adds.csv"), &pk_user_id())
            .unwrap();

        let joined = idx.diff_join().unwrap();

        // Check that added rows have correct keys.
        let added_keys: Vec<&str> = joined
            .iter()
            .filter(|r| r.status == RowStatus::Added)
            .map(|r| r.key.as_str())
            .collect();
        assert!(added_keys.contains(&"11"));
        assert!(added_keys.contains(&"12"));
        assert!(added_keys.contains(&"13"));
    }

    #[test]
    fn join_deleted_rows_have_correct_keys() {
        let mut idx = DiffIndex::new().unwrap();
        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();
        idx.load_file("file_b", &fixture_path("b_removes.csv"), &pk_user_id())
            .unwrap();

        let joined = idx.diff_join().unwrap();
        let deleted_keys: Vec<&str> = joined
            .iter()
            .filter(|r| r.status == RowStatus::Deleted)
            .map(|r| r.key.as_str())
            .collect();
        assert!(deleted_keys.contains(&"3"));  // Carol
        assert!(deleted_keys.contains(&"9"));  // Ivy
    }

    #[test]
    fn get_row_values_retrieves_data() {
        let mut idx = DiffIndex::new().unwrap();
        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();

        let headers = &idx.headers_a.clone();
        let vals = idx
            .get_row_values("file_a", "1", headers)
            .unwrap()
            .expect("row should exist");

        assert_eq!(vals[0], "1");       // user_id
        assert_eq!(vals[1], "Alice");   // name
        assert_eq!(vals[2], "alice@example.com"); // email
    }

    #[test]
    fn get_row_values_missing_key() {
        let mut idx = DiffIndex::new().unwrap();
        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();

        let headers = &idx.headers_a.clone();
        let result = idx.get_row_values("file_a", "999", headers).unwrap();
        assert!(result.is_none());
    }

    // ── Content hash fallback ──────────────────

    #[test]
    fn content_hash_fallback_works() {
        let mut idx = DiffIndex::new().unwrap();
        let pk = PkResult::ContentHashFallback;

        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk)
            .unwrap();
        idx.load_file("file_b", &fixture_path("b_adds.csv"), &pk)
            .unwrap();

        let counts = idx.diff_counts().unwrap();
        // With content hash as key, identical rows match.
        assert_eq!(counts.unchanged, 10);
        assert_eq!(counts.added, 3);
    }

    // ── SQL column quoting (§11.3) ─────────────

    #[test]
    fn handles_columns_with_sql_reserved_words() {
        // Create a CSV with columns named "group" and "order id"
        // (SQL reserved words / spaces).
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reserved.csv");
        std::fs::write(
            &path,
            "id,group,order id,select\n1,A,100,yes\n2,B,200,no\n",
        )
        .unwrap();

        let pk = PkResult::SingleColumn {
            column: "id".to_string(),
            cardinality_ratio: 1.0,
            score: 1.03,
        };

        let mut idx = DiffIndex::new().unwrap();
        let count = idx.load_file("file_a", &path, &pk).unwrap();
        assert_eq!(count, 2);

        // Verify we can query the data back.
        let headers = idx.headers_a.clone();
        let vals = idx
            .get_row_values("file_a", "1", &headers)
            .unwrap()
            .expect("row should exist");
        assert_eq!(vals[0], "1");
        assert_eq!(vals[1], "A");
        assert_eq!(vals[2], "100");
        assert_eq!(vals[3], "yes");
    }

    // ── Hash determinism ───────────────────────

    #[test]
    fn content_hash_is_deterministic() {
        let row = vec!["1".to_string(), "Alice".to_string(), "30".to_string()];
        let h1 = content_hash(&row);
        let h2 = content_hash(&row);
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 16); // 64-bit hex
    }

    #[test]
    fn content_hash_differs_for_different_rows() {
        let r1 = vec!["1".to_string(), "Alice".to_string()];
        let r2 = vec!["1".to_string(), "Bob".to_string()];
        assert_ne!(content_hash(&r1), content_hash(&r2));
    }

    // ── Modified rows have different hashes ────

    #[test]
    fn modified_rows_have_correct_rownums() {
        let mut idx = DiffIndex::new().unwrap();
        idx.load_file("file_a", &fixture_path("a_base.csv"), &pk_user_id())
            .unwrap();
        idx.load_file("file_b", &fixture_path("b_modified.csv"), &pk_user_id())
            .unwrap();

        let joined = idx.diff_join().unwrap();
        let modified: Vec<&JoinedRow> = joined
            .iter()
            .filter(|r| r.status == RowStatus::Modified)
            .collect();

        // All modified rows should have both rownums.
        for row in &modified {
            assert!(row.rownum_a.is_some(), "Modified row {} missing rownum_a", row.key);
            assert!(row.rownum_b.is_some(), "Modified row {} missing rownum_b", row.key);
        }
    }
}
