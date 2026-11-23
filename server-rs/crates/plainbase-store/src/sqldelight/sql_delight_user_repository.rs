//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightUserRepository.kt`.

use super::sql_delight_transaction_runner::{
    epoch_milliseconds, execute, instant, long, named_text, read_all, read_one, xerial_text,
};
use super::{AppDb, Bound};
use plainbase_domain::repository::{
    StoreError, UserInsertError, UserMeta, UserRepository, UserRow,
};
use rusqlite::named_params;
use std::sync::Arc;
use time::OffsetDateTime;

/// Primitive SQL columns keep Boolean and Instant mapping at the boundary, leaving domain rows independent of SQL.
pub struct SqlDelightUserRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightUserRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightUserRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightUserRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

impl UserRepository for SqlDelightUserRepository {
    fn insert(&self, row: UserRow) -> Result<(), UserInsertError> {
        self.db
            .autocommit(|connection| Bound { connection }.insert(row))
    }
    fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.find_by_username(username))
    }
    fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.find_by_id(id))
    }
    fn display_name_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.display_name_by_id(id))
    }
    fn set_password_hash(
        &self,
        id: &str,
        hash: &str,
        at: OffsetDateTime,
    ) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.set_password_hash(id, hash, at))
    }
    fn set_disabled(&self, id: &str, disabled: bool, at: OffsetDateTime) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.set_disabled(id, disabled, at))
    }
    fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
        self.db
            .autocommit(|connection| UserRepository::all(&Bound { connection }))
    }
    fn count_enabled_admins(&self) -> Result<i64, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.count_enabled_admins())
    }
}

impl UserRepository for Bound<'_> {
    fn insert(&self, row: UserRow) -> Result<(), UserInsertError> {
        let result = execute(
            self.connection,
            "Users",
            "insert",
            named_params! {
                ":id": row.id, ":username": row.username, ":passwordHash": row.password_hash,
                ":displayName": row.display_name, ":disabled": i64::from(row.disabled),
                ":createdAt": epoch_milliseconds(row.created_at), ":updatedAt": epoch_milliseconds(row.updated_at),
            },
        );
        // Only a UNIQUE failure on users.username is a taken name. An accepted database may carry other unique
        // indexes (a partial one, for example), and those stay store errors, as do primary-key failures.
        match result {
            Err(error)
                if std::error::Error::source(&error)
                    .and_then(|e| e.downcast_ref::<rusqlite::Error>())
                    .is_some_and(|e| {
                        matches!(e, rusqlite::Error::SqliteFailure(code, Some(message))
                    if code.code == rusqlite::ErrorCode::ConstraintViolation
                        && code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                        && message.contains("users.username"))
                    }) =>
            {
                Err(UserInsertError::DuplicateUsername {
                    username: row.username,
                })
            }
            Err(error) => Err(error.into()),
            Ok(_) => Ok(()),
        }
    }

    fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError> {
        read_one(
            self.connection,
            "Users",
            "selectByUsername",
            named_params! { ":username": username },
            |r| self.user_row(r),
        )
    }
    fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError> {
        read_one(
            self.connection,
            "Users",
            "selectById",
            named_params! { ":id": id },
            |r| self.user_row(r),
        )
    }
    fn display_name_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
        // A NULL label and an absent user both select the labeler's external-id fallback, so ambiguity is harmless.
        Ok(read_one(
            self.connection,
            "Users",
            "displayNameById",
            named_params! { ":id": id },
            |r| xerial_text(self.connection, r, "display_name"),
        )?
        .flatten())
    }
    fn set_password_hash(
        &self,
        id: &str,
        hash: &str,
        at: OffsetDateTime,
    ) -> Result<(), StoreError> {
        execute(
            self.connection,
            "Users",
            "setPasswordHash",
            named_params! { ":id": id, ":passwordHash": hash, ":updatedAt": epoch_milliseconds(at) },
        )?;
        Ok(())
    }
    fn set_disabled(&self, id: &str, disabled: bool, at: OffsetDateTime) -> Result<(), StoreError> {
        execute(
            self.connection,
            "Users",
            "setDisabled",
            named_params! { ":id": id, ":disabled": i64::from(disabled), ":updatedAt": epoch_milliseconds(at) },
        )?;
        Ok(())
    }
    fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
        read_all(self.connection, "Users", "selectAllMeta", [], |r| {
            Ok(UserMeta {
                id: named_text(self.connection, r, "id")?,
                username: named_text(self.connection, r, "username")?,
                display_name: xerial_text(self.connection, r, "display_name")?,
                disabled: long(self.connection, r, "disabled")? != 0,
                created_at: instant(self.connection, r, "created_at")?,
                updated_at: instant(self.connection, r, "updated_at")?,
            })
        })
    }
    fn count_enabled_admins(&self) -> Result<i64, StoreError> {
        // The compiled-in query is COUNT(*) with no GROUP BY, so SQLite returns exactly one row whatever the tables hold.
        Ok(
            read_one(self.connection, "Users", "countEnabledAdmins", [], |r| {
                long(self.connection, r, "COUNT(*)")
            })?
            .expect("COUNT returns one row"),
        )
    }
}

impl Bound<'_> {
    fn user_row(&self, r: &rusqlite::Row<'_>) -> Result<UserRow, StoreError> {
        Ok(UserRow {
            id: named_text(self.connection, r, "id")?,
            username: named_text(self.connection, r, "username")?,
            password_hash: named_text(self.connection, r, "password_hash")?,
            display_name: xerial_text(self.connection, r, "display_name")?,
            disabled: long(self.connection, r, "disabled")? != 0,
            created_at: instant(self.connection, r, "created_at")?,
            updated_at: instant(self.connection, r, "updated_at")?,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::sql_delight_transaction_runner::store_error;
    use super::super::sql_delight_transaction_runner::tests::memory_db;
    use super::*;

    pub(crate) fn row(id: &str, username: &str) -> UserRow {
        let at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        UserRow {
            id: id.into(),
            username: username.into(),
            password_hash: "$argon2id$x".into(),
            display_name: None,
            disabled: false,
            created_at: at,
            updated_at: at,
        }
    }

    #[test]
    fn inserting_a_duplicate_username_throws_duplicate_username_exception_the_driver_constraint_is_translated()
     {
        let repo = SqlDelightUserRepository::new(memory_db());
        repo.insert(row("u1", "alice")).unwrap();
        assert!(
            matches!(repo.insert(row("u2", "alice")), Err(UserInsertError::DuplicateUsername { username }) if username == "alice")
        );
        assert_eq!(repo.find_by_username("alice").unwrap().unwrap().id, "u1");
    }

    #[test]
    fn inserting_a_distinct_username_succeeds() {
        let repo = SqlDelightUserRepository::new(memory_db());
        repo.insert(row("u1", "alice")).unwrap();
        repo.insert(row("u2", "bob")).unwrap();
        assert_eq!(repo.find_by_username("bob").unwrap().unwrap().id, "u2");
    }

    #[test]
    fn a_unique_violation_on_another_column_is_a_store_error_not_a_duplicate_username() {
        let db = memory_db();
        db.autocommit::<_, StoreError>(|c| {
            c.execute_batch("CREATE UNIQUE INDEX fixture ON users(display_name) WHERE disabled = 0")
                .map_err(|e| StoreError::new(e.to_string()))
        })
        .unwrap();
        let repo = SqlDelightUserRepository::new(db);
        let mut first = row("u1", "alice");
        first.display_name = Some("X".into());
        repo.insert(first).unwrap();
        let mut second = row("u2", "bob");
        second.display_name = Some("X".into());
        assert!(matches!(
            repo.insert(second),
            Err(UserInsertError::Store(_))
        ));
    }

    #[test]
    fn primary_key_conflicts_are_store_errors_and_leave_the_row_intact() {
        let repo = SqlDelightUserRepository::new(memory_db());
        repo.insert(row("u1", "alice")).unwrap();
        assert!(matches!(
            repo.insert(row("u1", "bob")),
            Err(UserInsertError::Store(_))
        ));
        assert_eq!(repo.find_by_id("u1").unwrap().unwrap().username, "alice");
    }

    #[test]
    fn metadata_updates_labels_and_enabled_admin_count_preserve_other_columns() {
        use plainbase_domain::repository::{Role, RoleRepository};
        let db = memory_db();
        let repo = SqlDelightUserRepository::new(Arc::clone(&db));
        let roles = super::super::SqlDelightRoleRepository::new(db);
        let first = row("u1", "alice");
        let at = first.created_at;
        repo.insert(first.clone()).unwrap();
        let mut second = row("u2", "bob");
        second.created_at += time::Duration::seconds(1);
        second.display_name = Some("Bob".into());
        repo.insert(second).unwrap();
        roles.upsert("builtin", "u1", Role::Admin, at).unwrap();
        roles.upsert("proxy", "u2", Role::Admin, at).unwrap();
        assert_eq!(repo.count_enabled_admins().unwrap(), 1);
        assert_eq!(repo.display_name_by_id("u1").unwrap(), None);
        assert_eq!(repo.display_name_by_id("absent").unwrap(), None);
        assert_eq!(
            repo.display_name_by_id("u2").unwrap().as_deref(),
            Some("Bob")
        );
        assert_eq!(repo.find_by_id("absent").unwrap(), None);
        assert_eq!(repo.find_by_username("ALICE").unwrap(), None);
        let changed = at + time::Duration::seconds(2);
        repo.set_password_hash("u1", "new hash", changed).unwrap();
        repo.set_disabled("u1", true, changed).unwrap();
        repo.set_password_hash("absent", "ignored", changed)
            .unwrap();
        repo.set_disabled("absent", true, changed).unwrap();
        let found = repo.find_by_id("u1").unwrap().unwrap();
        assert_eq!(found.password_hash, "new hash");
        assert!(found.disabled);
        assert_eq!(found.created_at, first.created_at);
        assert_eq!(found.updated_at, changed);
        assert_eq!(repo.count_enabled_admins().unwrap(), 0);
        let meta = repo.all().unwrap();
        assert_eq!(meta.len(), 2);
        assert_eq!(meta[0].id, "u1");
        assert_eq!(meta[1].id, "u2");
        assert!(meta[0].disabled);
        assert_eq!(meta[0].updated_at, changed);
    }

    #[test]
    fn user_reads_coerce_wrong_storage_classes_like_xerial() {
        let db = memory_db();
        let repo = SqlDelightUserRepository::new(Arc::clone(&db));
        repo.insert(row("u1", "alice")).unwrap();
        db.autocommit::<_, StoreError>(|c| {
            c.execute("UPDATE users SET password_hash = CAST('hash' AS BLOB), display_name = CAST('Alice' AS BLOB), disabled = CAST('2tail' AS BLOB), created_at = CAST('-1' AS BLOB), updated_at = CAST('bogus' AS BLOB)", []).map_err(store_error)?;
            Ok(())
        }).unwrap();
        let found = repo.find_by_id("u1").unwrap().unwrap();
        assert_eq!(found, repo.find_by_username("alice").unwrap().unwrap());
        assert_eq!(found.password_hash, "hash");
        assert!(found.disabled);
        assert_eq!(epoch_milliseconds(found.created_at), -1);
        assert_eq!(epoch_milliseconds(found.updated_at), 0);
        assert_eq!(
            repo.display_name_by_id("u1").unwrap().as_deref(),
            Some("Alice")
        );
        assert_eq!(repo.all().unwrap()[0].created_at, found.created_at);
    }
}
