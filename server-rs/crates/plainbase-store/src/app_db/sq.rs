//! The app database's labeled SQL queries, loaded from the checked-in `.sq` sources.

use std::collections::HashMap;
use std::sync::LazyLock;

use plainbase_domain::repository::StoreError;

/// The `.sq` sources, named by file without the extension. Their labeled queries carry no `AS <Type>`
/// annotations, so SQLite accepts them and their named parameters unchanged.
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
    let mut consumed = 0;
    // These are checked-in LF-delimited ASCII labels, not UTF-16 offsets or user SQL.
    sql.split_inclusive('\n').filter_map(move |line| {
        let start = offset;
        offset += line.len();
        if start < consumed {
            return None;
        }
        let label = line.strip_suffix('\n').unwrap_or(line).strip_suffix(':')?;
        if label.is_empty()
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return None;
        }
        let rest = &sql[offset..];
        let end = statement_end(rest)?;
        consumed = offset + end + 1;
        Some((label, &rest[..=end]))
    })
}

pub(super) fn statement_end(sql: &str) -> Option<usize> {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut has_sql = false;
    while i < bytes.len() {
        match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b';' => return has_sql.then_some(i),
            quote @ (b'\'' | b'"' | b'`' | b'[') => {
                has_sql = true;
                let end = if quote == b'[' { b']' } else { quote };
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == end {
                        i += 1;
                        if quote == b'[' || bytes.get(i) != Some(&end) {
                            break;
                        }
                    }
                    i += 1;
                }
            }
            byte => {
                has_sql |= !byte.is_ascii_whitespace();
                i += 1;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::DatabaseFactory;
    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::*;

    #[test]
    fn statement_boundaries_ignore_comments_and_quoted_semicolons() {
        let sql = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/sq/comments.sq"
        ));
        let statements: Vec<_> = labeled_queries(sql).collect();
        assert_eq!(statements.len(), 6);
        let c = rusqlite::Connection::open_in_memory().unwrap();
        for (label, sql) in statements {
            let mut statement = c.prepare(sql).unwrap_or_else(|e| panic!("{label}: {e}"));
            assert_eq!(statement.column_count(), 1, "{label}: {sql}");
            assert!(statement.query([]).unwrap().next().unwrap().is_some());
        }
    }

    #[test]
    fn pooled_connection_keeps_all_app_statements_cached() {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let db = super::super::AppDb::new(
            move || rusqlite::Connection::open(&path),
            std::time::Duration::from_millis(3000),
        );
        let casts = ["SELECT CAST(?1 AS BLOB)", "SELECT CAST(?1 AS INTEGER)"];
        db.autocommit::<_, StoreError>(|c| {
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
        db.autocommit::<_, StoreError>(|c| {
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
        assert_all_91_labeled_queries_prepare(&connection);
    }

    #[test]
    fn all_91_labeled_queries_prepare_on_a_factory_created_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = DatabaseFactory::create_driver(&dir.path().join("plainbase.db")).unwrap();
        db.autocommit::<_, StoreError>(|connection| {
            assert_all_91_labeled_queries_prepare(connection);
            Ok(())
        })
        .unwrap();
        db.close().unwrap();
    }

    fn assert_all_91_labeled_queries_prepare(connection: &rusqlite::Connection) {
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
