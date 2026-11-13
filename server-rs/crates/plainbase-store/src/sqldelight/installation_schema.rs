//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/InstallationSchema.kt`.

//! Structural admission only, not row integrity. Version shapes follow schema/1.db through 18.db
//! and their migrations. Every baseline is checked below; a new schema needs explicit descriptors.

use std::ops::RangeInclusive;

use plainbase_domain::kt;
use plainbase_domain::repository::StoreError;
use rusqlite::Connection;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Table {
    versions: RangeInclusive<i64>,
    name: &'static str,
    columns: &'static str,
    unique_keys: &'static str,
}

const TABLES: &[Table] = &[
    Table {
        versions: 5..=18,
        name: "api_tokens",
        columns: concat!(
            "id:TEXT:1:1|secret_hash:BLOB:1:0|agent_label:TEXT:1:0|issuer:TEXT:1:0|external_id:TEXT:1:0|mode:TEXT:1:0|",
            "created_at:INTEGER:1:0|last_used_at:INTEGER:0:0|expires_at:INTEGER:0:0|revoked_at:INTEGER:0:0",
        ),
        unique_keys: "id",
    },
    Table {
        versions: 1..=18,
        name: "app_meta",
        columns: "key:TEXT:1:1|value:TEXT:1:0",
        unique_keys: "key",
    },
    Table {
        versions: 6..=18,
        name: "audit_log",
        columns: concat!(
            "id:TEXT:1:1|ts:INTEGER:1:0|principal_kind:TEXT:1:0|issuer:TEXT:0:0|external_id:TEXT:0:0|action:TEXT:1:0|",
            "resource:TEXT:1:0|decision:TEXT:1:0",
        ),
        unique_keys: "id",
    },
    Table {
        versions: 4..=10,
        name: "dirty_page",
        columns: "id:BLOB:1:1|path:TEXT:1:0|expected_hash:TEXT:1:0|stage:TEXT:1:0",
        unique_keys: "id",
    },
    Table {
        versions: 11..=14,
        name: "dirty_page",
        columns: "id:BLOB:1:1|root:TEXT:1:0|path:TEXT:1:0|expected_hash:TEXT:1:0|stage:TEXT:1:0",
        unique_keys: "id",
    },
    Table {
        versions: 15..=18,
        name: "dirty_page",
        columns: "id:BLOB:1:2|root:TEXT:1:1|path:TEXT:1:0|expected_hash:TEXT:1:0|stage:TEXT:1:0",
        unique_keys: "root,id",
    },
    Table {
        versions: 14..=18,
        name: "git_checkpoint",
        columns: "root:TEXT:1:1|head:TEXT:1:0",
        unique_keys: "root",
    },
    Table {
        versions: 2..=10,
        name: "id_map",
        columns: "path:TEXT:1:1|id:BLOB:1:0|materialized:INTEGER:1:0",
        unique_keys: "id|path",
    },
    Table {
        versions: 11..=16,
        name: "id_map",
        columns: "root:TEXT:1:1|path:TEXT:1:2|id:BLOB:1:0|materialized:INTEGER:1:0",
        unique_keys: "id|root,path",
    },
    Table {
        versions: 17..=18,
        name: "id_map",
        columns: "root:TEXT:1:1|path:TEXT:1:2|id:BLOB:1:0|materialized:INTEGER:1:0",
        unique_keys: "id,root|root,path",
    },
    Table {
        versions: 2..=10,
        name: "identity_issue",
        columns: "kind:TEXT:1:0|path:TEXT:1:0|other_path:TEXT:1:0|page_id:BLOB:1:0|message:TEXT:0:0",
        unique_keys: "kind,path,other_path,page_id",
    },
    Table {
        versions: 11..=18,
        name: "identity_issue",
        columns: "kind:TEXT:1:0|root:TEXT:1:0|path:TEXT:1:0|other_root:TEXT:1:0|other_path:TEXT:1:0|page_id:BLOB:1:0|message:TEXT:0:0",
        unique_keys: "kind,root,path,other_root,other_path,page_id",
    },
    Table {
        versions: 3..=10,
        name: "page_checkpoint",
        columns: "id:BLOB:1:1|url_path:TEXT:0:0",
        unique_keys: "id",
    },
    Table {
        versions: 11..=14,
        name: "page_checkpoint",
        columns: "id:BLOB:1:1|root:TEXT:1:0|url_path:TEXT:0:0",
        unique_keys: "id",
    },
    Table {
        versions: 15..=18,
        name: "page_checkpoint",
        columns: "id:BLOB:1:2|root:TEXT:1:1|url_path:TEXT:0:0",
        unique_keys: "root,id",
    },
    Table {
        versions: 1..=2,
        name: "page_search",
        columns: "title::0:0|body::0:0",
        unique_keys: "",
    },
    Table {
        versions: 1..=2,
        name: "page_search_config",
        columns: "k::1:1|v::0:0",
        unique_keys: "k",
    },
    Table {
        versions: 1..=2,
        name: "page_search_content",
        columns: "id:INTEGER:0:1|c0::0:0|c1::0:0",
        unique_keys: "",
    },
    Table {
        versions: 1..=2,
        name: "page_search_data",
        columns: "id:INTEGER:0:1|block:BLOB:0:0",
        unique_keys: "",
    },
    Table {
        versions: 1..=2,
        name: "page_search_docsize",
        columns: "id:INTEGER:0:1|sz:BLOB:0:0",
        unique_keys: "",
    },
    Table {
        versions: 1..=2,
        name: "page_search_idx",
        columns: "segid::1:1|term::1:2|pgno::0:0",
        unique_keys: "segid,term",
    },
    Table {
        versions: 8..=8,
        name: "proposals",
        columns: concat!(
            "id:BLOB:1:1|operation:TEXT:1:0|page_id:BLOB:0:0|base_hash:TEXT:0:0|target_path:TEXT:1:0|",
            "proposed_content:BLOB:1:0|rationale:TEXT:1:0|diff_artifact:TEXT:1:0|status:TEXT:1:0|",
            "author_issuer:TEXT:1:0|author_external_id:TEXT:1:0|author_label:TEXT:1:0|approver_issuer:TEXT:0:0|",
            "approver_external_id:TEXT:0:0|decision_comment:TEXT:0:0|created_at:INTEGER:1:0|decided_at:INTEGER:0:0|",
            "applied_commit:TEXT:0:0",
        ),
        unique_keys: "id",
    },
    Table {
        versions: 9..=10,
        name: "proposals",
        columns: concat!(
            "id:BLOB:1:1|operation:TEXT:1:0|page_id:BLOB:0:0|base_hash:TEXT:0:0|target_path:TEXT:1:0|",
            "proposed_content:BLOB:1:0|rationale:TEXT:1:0|diff_artifact:TEXT:1:0|status:TEXT:1:0|",
            "author_issuer:TEXT:1:0|author_external_id:TEXT:1:0|author_label:TEXT:1:0|approver_issuer:TEXT:0:0|",
            "approver_external_id:TEXT:0:0|decision_comment:TEXT:0:0|created_at:INTEGER:1:0|decided_at:INTEGER:0:0|",
            "applied_commit:TEXT:0:0|status_reason:TEXT:0:0",
        ),
        unique_keys: "id",
    },
    Table {
        versions: 11..=18,
        name: "proposals",
        columns: concat!(
            "id:BLOB:1:1|operation:TEXT:1:0|page_id:BLOB:0:0|base_hash:TEXT:0:0|target_path:TEXT:1:0|",
            "proposed_content:BLOB:1:0|rationale:TEXT:1:0|diff_artifact:TEXT:1:0|status:TEXT:1:0|",
            "author_issuer:TEXT:1:0|author_external_id:TEXT:1:0|author_label:TEXT:1:0|approver_issuer:TEXT:0:0|",
            "approver_external_id:TEXT:0:0|decision_comment:TEXT:0:0|created_at:INTEGER:1:0|decided_at:INTEGER:0:0|",
            "applied_commit:TEXT:0:0|status_reason:TEXT:0:0|root:TEXT:1:0",
        ),
        unique_keys: "id",
    },
    Table {
        versions: 12..=14,
        name: "retired_binding",
        columns: "id:BLOB:1:1|root:TEXT:1:0|path:TEXT:1:0|materialized:INTEGER:1:0|retired_at:INTEGER:1:0",
        unique_keys: "id",
    },
    Table {
        versions: 15..=18,
        name: "retired_binding",
        columns: "id:BLOB:1:2|root:TEXT:1:1|path:TEXT:1:0|materialized:INTEGER:1:0|retired_at:INTEGER:1:0",
        unique_keys: "root,id",
    },
    Table {
        versions: 12..=17,
        name: "root_observation",
        columns: "root:TEXT:1:1|observation_id:INTEGER:1:0",
        unique_keys: "root",
    },
    Table {
        versions: 18..=18,
        name: "root_observation",
        columns: "root:TEXT:1:1|observation_id:INTEGER:1:0|binding_epoch:INTEGER:1:0",
        unique_keys: "root",
    },
    Table {
        versions: 13..=18,
        name: "root_topology",
        columns: "root:TEXT:1:1|binding:TEXT:1:0|status:TEXT:1:0|at_risk:TEXT:1:0",
        unique_keys: "root",
    },
    Table {
        versions: 7..=18,
        name: "sessions",
        columns: concat!(
            "token_hash:BLOB:1:1|user_id:TEXT:1:0|csrf_token:BLOB:1:0|created_at:INTEGER:1:0|",
            "idle_expires_at:INTEGER:1:0|absolute_expires_at:INTEGER:1:0|revoked_at:INTEGER:0:0",
        ),
        unique_keys: "token_hash",
    },
    Table {
        versions: 7..=18,
        name: "setup_tokens",
        columns: "token_hash:BLOB:1:1|purpose:TEXT:1:0|user_id:TEXT:0:0|created_at:INTEGER:1:0|expires_at:INTEGER:1:0|used_at:INTEGER:0:0",
        unique_keys: "token_hash",
    },
    Table {
        versions: 6..=18,
        name: "subject_role",
        columns: "issuer:TEXT:1:1|external_id:TEXT:1:2|role:TEXT:1:0|created_at:INTEGER:1:0",
        unique_keys: "issuer,external_id",
    },
    Table {
        versions: 2..=10,
        name: "url_alias",
        columns: "path:TEXT:1:1|id:BLOB:1:0",
        unique_keys: "path",
    },
    Table {
        versions: 11..=14,
        name: "url_alias",
        columns: "root:TEXT:1:1|path:TEXT:1:2|id:BLOB:1:0",
        unique_keys: "root,path",
    },
    Table {
        versions: 15..=18,
        name: "url_alias",
        columns: "root:TEXT:1:1|path:TEXT:1:2|id:BLOB:1:0|target_root:TEXT:1:0",
        unique_keys: "root,path",
    },
    Table {
        versions: 7..=18,
        name: "users",
        columns: concat!(
            "id:TEXT:1:1|username:TEXT:1:0|password_hash:TEXT:1:0|display_name:TEXT:0:0|disabled:INTEGER:1:0|",
            "created_at:INTEGER:1:0|updated_at:INTEGER:1:0",
        ),
        unique_keys: "id|username",
    },
];

pub struct InstallationSchema;

impl InstallationSchema {
    // hazard 11: Kotlin throws SQL failures; InstallationOrigin.kt:56-85 contains them as
    // Indeterminate for origin inspection or null for topology. Keep the app-DB capability error.
    pub fn matches(connection: &Connection, version: i64) -> Result<bool, StoreError> {
        inspect(connection, version)
            .map_err(|failure| StoreError::caused_by(failure.to_string(), failure))
    }
}

fn inspect(connection: &Connection, version: i64) -> rusqlite::Result<bool> {
    if !(1..=18).contains(&version) {
        return Ok(false);
    }
    for table in TABLES
        .iter()
        .filter(|table| table.versions.contains(&version))
    {
        let mut statement = connection.prepare(&format!("PRAGMA table_info({})", table.name))?;
        let columns = statement
            .query_map([], |row| {
                Ok(format!(
                    "{}:{}:{}:{}",
                    row.get::<_, String>("name")?,
                    row.get::<_, String>("type")?,
                    row.get::<_, i64>("notnull")?,
                    row.get::<_, i64>("pk")?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join("|");

        let mut statement = connection.prepare(&format!("PRAGMA index_list({})", table.name))?;
        let mut rows = statement.query([])?;
        let mut indexes = Vec::new();
        while let Some(row) = rows.next()? {
            if row.get::<_, i64>("unique")? == 1 && row.get::<_, i64>("partial")? == 0 {
                indexes.push(row.get::<_, String>("name")?);
            }
        }

        let mut keys = Vec::new();
        for index in indexes {
            let mut statement = connection.prepare(&format!(
                "PRAGMA index_xinfo('{}')",
                index.replace('\'', "''"),
            ))?;
            let mut rows = statement.query([])?;
            let mut names = Vec::new();
            while let Some(row) = rows.next()? {
                // Kotlin reads `index_info`: key column names only, with no direction or collation.
                // `index_xinfo` adds auxiliary storage columns; `key == 1` keeps exactly those rows.
                if row.get::<_, i64>("key")? == 1 {
                    names.push(
                        row.get::<_, Option<String>>("name")?
                            .unwrap_or_else(|| "null".into()),
                    );
                }
            }
            keys.push(names.join(","));
        }
        // hazard 2: Kotlin sorts key strings by UTF-16 units, including unexpected stored identifiers.
        keys.sort_by(|left, right| kt::cmp_utf16(left, right));
        if columns != table.columns || keys.join("|") != table.unique_keys {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rusqlite::OpenFlags;

    use super::*;

    struct SchemaCopy {
        directory: PathBuf,
    }

    impl SchemaCopy {
        fn new(version: i64) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let parent = manifest.join("../../target/st-adapters-tests");
            fs::create_dir_all(&parent).unwrap();
            let directory = parent.join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&directory).unwrap();
            let copy = Self { directory };
            fs::copy(
                manifest.join(format!(
                    "../../../server/src/main/sqldelight/schema/{version}.db"
                )),
                copy.path(),
            )
            .unwrap();
            copy
        }

        fn path(&self) -> PathBuf {
            self.directory.join("plainbase.db")
        }

        fn open(&self) -> Connection {
            Connection::open_with_flags(self.path(), OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap()
        }
    }

    impl Drop for SchemaCopy {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn every_committed_schema_copy_matches_its_descriptor_and_only_current_matches_18() {
        for version in 1..=18 {
            let copy = SchemaCopy::new(version);
            let before = fs::read(copy.path()).unwrap();
            let connection = copy.open();
            assert!(
                InstallationSchema::matches(&connection, version).unwrap(),
                "schema {version}"
            );
            assert_eq!(
                InstallationSchema::matches(&connection, 18).unwrap(),
                version == 18,
                "schema {version} against descriptor 18",
            );
            assert_eq!(
                fs::read(copy.path()).unwrap(),
                before,
                "schema {version} changed"
            );
        }
    }

    #[test]
    fn schema_17_stamped_18_is_refused() {
        let copy = SchemaCopy::new(17);
        let connection = copy.open();
        connection.pragma_update(None, "user_version", 18).unwrap();
        let stamped = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert!(!InstallationSchema::matches(&connection, stamped).unwrap());
        assert!(InstallationSchema::matches(&connection, 17).unwrap());
    }

    #[test]
    fn unsupported_versions_are_refused_without_querying_the_schema() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE VIEW api_tokens AS SELECT * FROM missing")
            .unwrap();
        for version in [i64::MIN, -1, 0, 19, i64::MAX] {
            assert!(!InstallationSchema::matches(&connection, version).unwrap());
        }
    }

    #[test]
    fn every_current_table_and_the_version_specific_unique_identity_key_are_required() {
        for table in TABLES.iter().filter(|table| table.versions.contains(&18)) {
            let copy = SchemaCopy::new(18);
            let connection = copy.open();
            connection
                .execute_batch(&format!("DROP TABLE {}", table.name))
                .unwrap();
            assert!(
                !InstallationSchema::matches(&connection, 18).unwrap(),
                "missing {}",
                table.name
            );
        }
        let copy = SchemaCopy::new(18);
        let connection = copy.open();
        connection.execute_batch(concat!(
            "DROP TABLE id_map;",
            "CREATE TABLE id_map(root TEXT NOT NULL,path TEXT NOT NULL,id BLOB NOT NULL UNIQUE,",
            "materialized INTEGER NOT NULL,PRIMARY KEY(root,path));",
        )).unwrap();
        assert!(!InstallationSchema::matches(&connection, 18).unwrap());
    }

    #[test]
    fn required_username_uniqueness_is_global_and_quoted_index_names_are_supported() {
        for partial in [false, true] {
            let copy = SchemaCopy::new(18);
            let connection = copy.open();
            let sql: String = connection
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE name='users'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(sql.contains("username TEXT NOT NULL UNIQUE"));
            connection.execute_batch("DROP TABLE users").unwrap();
            connection
                .execute_batch(
                    &sql.replace("username TEXT NOT NULL UNIQUE", "username TEXT NOT NULL"),
                )
                .unwrap();
            connection
                .execute_batch(&format!(
                    "CREATE UNIQUE INDEX \"fixture'username\" ON users(username){}",
                    if partial { " WHERE disabled=0" } else { "" },
                ))
                .unwrap();
            assert_eq!(
                InstallationSchema::matches(&connection, 18).unwrap(),
                !partial
            );
        }
    }

    #[test]
    fn extra_unique_keys_and_expression_keys_are_refused_but_partial_keys_are_ignored() {
        for (index, expected) in [
            ("CREATE UNIQUE INDEX fixture ON users(display_name)", false),
            (
                "CREATE UNIQUE INDEX fixture ON users(lower(username))",
                false,
            ),
            (
                "CREATE UNIQUE INDEX fixture ON users(display_name) WHERE disabled=0",
                true,
            ),
        ] {
            let copy = SchemaCopy::new(18);
            let connection = copy.open();
            connection.execute_batch(index).unwrap();
            assert_eq!(
                InstallationSchema::matches(&connection, 18).unwrap(),
                expected,
                "{index}"
            );
        }
    }

    #[test]
    fn admission_checks_column_order_type_nullability_and_primary_key_position() {
        for columns in [
            "value TEXT NOT NULL,key TEXT NOT NULL PRIMARY KEY",
            "key BLOB NOT NULL PRIMARY KEY,value TEXT NOT NULL",
            "key TEXT PRIMARY KEY,value TEXT NOT NULL",
            "key TEXT NOT NULL,value TEXT NOT NULL PRIMARY KEY",
            "key TEXT NOT NULL PRIMARY KEY,value TEXT NOT NULL,extra TEXT",
        ] {
            let copy = SchemaCopy::new(18);
            let connection = copy.open();
            connection
                .execute_batch(&format!(
                    "DROP TABLE app_meta; CREATE TABLE app_meta({columns})"
                ))
                .unwrap();
            assert!(
                !InstallationSchema::matches(&connection, 18).unwrap(),
                "{columns}"
            );
        }
    }

    #[test]
    fn admission_ignores_row_integrity_extra_tables_and_nonunique_indexes() {
        let copy = SchemaCopy::new(18);
        let connection = copy.open();
        connection
            .execute_batch(concat!(
                "INSERT INTO app_meta VALUES ('local.installation-id','invalid');",
                "CREATE TABLE unrelated (value);",
                "CREATE INDEX unrelated_index ON users(display_name);",
            ))
            .unwrap();
        assert!(InstallationSchema::matches(&connection, 18).unwrap());
    }

    #[test]
    fn index_direction_and_collation_are_not_admission_requirements() {
        let copy = SchemaCopy::new(18);
        let connection = copy.open();
        connection
            .execute_batch(concat!(
                "DROP INDEX proposals_created_at;",
                "CREATE INDEX proposals_created_at ON proposals(created_at, id DESC);",
            ))
            .unwrap();
        assert!(InstallationSchema::matches(&connection, 18).unwrap());

        let sql: String = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name='users'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        connection.execute_batch("DROP TABLE users").unwrap();
        connection
            .execute_batch(&sql.replace("username TEXT NOT NULL UNIQUE", "username TEXT NOT NULL"))
            .unwrap();
        connection
            .execute_batch("CREATE UNIQUE INDEX fixture ON users(username COLLATE NOCASE DESC)")
            .unwrap();
        assert!(InstallationSchema::matches(&connection, 18).unwrap());
    }

    #[test]
    fn schema_query_failures_keep_the_sql_source_in_a_store_error() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE VIEW api_tokens AS SELECT * FROM missing")
            .unwrap();
        let failure = InstallationSchema::matches(&connection, 18).unwrap_err();
        assert!(failure.to_string().contains("missing"));
        assert!(failure.source().unwrap().is::<rusqlite::Error>());
    }
}
