//! Rust-only SQL queries for the app database.

use std::collections::HashMap;
use std::sync::LazyLock;

use plainbase_domain::repository::StoreError;

/// The SQLDelight sources are authoritative until Kotlin is removed. File names omit the .sq extension.
/// Queries have no SQLDelight type annotations; SQLite accepts their named parameters unchanged.
pub const SQL_SOURCES: &[(&str, &str)] = &[
    (
        "ApiTokens",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/ApiTokens.sq"
        )),
    ),
    (
        "AppMeta",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/AppMeta.sq"
        )),
    ),
    (
        "AuditLog",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/AuditLog.sq"
        )),
    ),
    (
        "DirtyPage",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/DirtyPage.sq"
        )),
    ),
    (
        "GitCheckpoint",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/GitCheckpoint.sq"
        )),
    ),
    (
        "IdMap",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/IdMap.sq"
        )),
    ),
    (
        "PageCheckpoint",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/PageCheckpoint.sq"
        )),
    ),
    (
        "Proposals",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/Proposals.sq"
        )),
    ),
    (
        "RootObservation",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/RootObservation.sq"
        )),
    ),
    (
        "RootTopology",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/RootTopology.sq"
        )),
    ),
    (
        "Sessions",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/Sessions.sq"
        )),
    ),
    (
        "SetupTokens",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/SetupTokens.sq"
        )),
    ),
    (
        "SubjectRole",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/SubjectRole.sq"
        )),
    ),
    (
        "Users",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/Users.sq"
        )),
    ),
];

static QUERIES: LazyLock<HashMap<&'static str, HashMap<&'static str, &'static str>>> =
    LazyLock::new(|| {
        SQL_SOURCES
            .iter()
            .map(|(source, sql)| (*source, labeled_queries(sql).collect()))
            .collect()
    });

/// Looks up one labeled statement, including its terminating semicolon, without copying its SQL.
pub fn query(source: &str, label: &str) -> Result<&'static str, StoreError> {
    QUERIES
        .get(source)
        .ok_or_else(|| StoreError::new(format!("unknown SQL source: {source}")))?
        .get(label)
        .copied()
        .ok_or_else(|| StoreError::new(format!("unknown SQL query: {source}.{label}")))
}

fn labeled_queries(sql: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut offset = 0;
    // These are checked-in LF-delimited ASCII labels, not Kotlin String offsets or user SQL.
    sql.split_inclusive('\n').filter_map(move |line| {
        offset += line.len();
        let label = line.strip_suffix('\n').unwrap_or(line).strip_suffix(':')?;
        if label.is_empty()
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return None;
        }
        let rest = &sql[offset..];
        // shortcut: the checked-in labeled statements contain no semicolons inside literals/comments;
        // use a SQL lexer here if a future query needs one. The prepare-all test checks every source.
        let end = rest.find(';')?;
        Some((label, &rest[..=end]))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::*;

    #[test]
    fn pooled_connection_keeps_all_app_statements_cached() {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let db = super::super::AppDb::new(
            move || rusqlite::Connection::open(&path),
            std::time::Duration::from_millis(3000),
        );
        let casts = [
            "SELECT CAST(?1 AS BLOB)",
            "SELECT CAST(?1 AS INTEGER)",
            "SELECT CAST(?1 AS TEXT)",
            "SELECT CAST(?1 AS BLOB) AS value",
            "SELECT CAST(?1 AS INTEGER) AS value",
        ];
        db.read::<_, StoreError>(|c| {
            for sql in casts {
                c.prepare_cached(sql)
                    .unwrap()
                    .query_row([1], |_| Ok(()))
                    .unwrap();
            }
            for (source, sql) in SQL_SOURCES {
                for (label, _) in labeled_queries(sql) {
                    c.prepare_cached(query(source, label)?).unwrap();
                }
            }
            Ok(())
        })
        .unwrap();
        db.read::<_, StoreError>(|c| {
            for sql in casts {
                assert_eq!(
                    c.prepare_cached(sql)
                        .unwrap()
                        .get_status(rusqlite::StatementStatus::Run),
                    1,
                    "cached {sql}"
                );
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn all_91_labeled_queries_prepare_on_a_copy_of_schema_18() {
        let file = DatabaseFile::copy_of_schema();
        let connection = rusqlite::Connection::open(&file.path).unwrap();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        let mut count = 0;
        for (source, sql) in SQL_SOURCES {
            let mut labels = HashSet::new();
            for (label, statement) in labeled_queries(sql) {
                assert!(labels.insert(label), "duplicate label: {source}.{label}");
                assert_eq!(query(source, label).unwrap(), statement);
                connection
                    .prepare(statement)
                    .unwrap_or_else(|e| panic!("{source}.{label}: {e}"));
                count += 1;
            }
        }
        assert_eq!(count, 91);
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            version
        );
    }

    #[test]
    fn lookup_reports_missing_source_and_label_without_selecting_another_file() {
        assert_eq!(
            query("Absent", "insert").unwrap_err().to_string(),
            "unknown SQL source: Absent"
        );
        assert_eq!(
            query("Users", "absent").unwrap_err().to_string(),
            "unknown SQL query: Users.absent"
        );
        assert!(
            query("Users", "insert")
                .unwrap()
                .contains("INSERT INTO users")
        );
        assert!(
            query("Sessions", "insert")
                .unwrap()
                .contains("INSERT INTO sessions")
        );
    }
}
