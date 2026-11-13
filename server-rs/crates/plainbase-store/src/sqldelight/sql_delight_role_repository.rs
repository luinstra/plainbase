//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightRoleRepository.kt`.

use super::sql_delight_transaction_runner::{
    epoch_milliseconds, execute, instant, named_text, read_all, read_one,
};
use super::{AppDb, Bound};
use plainbase_domain::repository::{Role, RoleRepository, StoreError, SubjectRoleRow};
use rusqlite::named_params;
use std::sync::Arc;
use time::OffsetDateTime;

/// Enum names and epoch milliseconds are mapped here so the domain row keeps Role and Instant types.
pub struct SqlDelightRoleRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightRoleRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightRoleRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightRoleRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

impl RoleRepository for SqlDelightRoleRepository {
    fn role_of(&self, issuer: &str, external_id: &str) -> Result<Option<Role>, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.role_of(issuer, external_id))
    }
    fn upsert(
        &self,
        issuer: &str,
        external_id: &str,
        role: Role,
        at: OffsetDateTime,
    ) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.upsert(issuer, external_id, role, at))
    }
    fn all(&self) -> Result<Vec<SubjectRoleRow>, StoreError> {
        self.db
            .autocommit(|connection| RoleRepository::all(&Bound { connection }))
    }
}

impl RoleRepository for Bound<'_> {
    fn role_of(&self, issuer: &str, external_id: &str) -> Result<Option<Role>, StoreError> {
        read_one(
            self.connection,
            "SubjectRole",
            "selectByIdentity",
            named_params! { ":issuer": issuer, ":externalId": external_id },
            |r| role_value(&named_text(self.connection, r, "role")?),
        )
    }
    fn upsert(
        &self,
        issuer: &str,
        external_id: &str,
        role: Role,
        at: OffsetDateTime,
    ) -> Result<(), StoreError> {
        execute(
            self.connection,
            "SubjectRole",
            "upsert",
            named_params! { ":issuer": issuer, ":externalId": external_id, ":role": role.name(), ":createdAt": epoch_milliseconds(at) },
        )?;
        Ok(())
    }
    fn all(&self) -> Result<Vec<SubjectRoleRow>, StoreError> {
        read_all(self.connection, "SubjectRole", "selectAll", [], |r| {
            Ok(SubjectRoleRow {
                issuer: named_text(self.connection, r, "issuer")?,
                external_id: named_text(self.connection, r, "external_id")?,
                role: role_value(&named_text(self.connection, r, "role")?)?,
                created_at: instant(self.connection, r, "created_at")?,
            })
        })
    }
}

fn role_value(name: &str) -> Result<Role, StoreError> {
    // hazard 9: Kotlin valueOf accepts only exact enum names; the domain parser keeps that acceptance set.
    // hazard 13: retain the JVM enum class name in the failure text without Rust type-name reflection.
    // hazard 11: Kotlin valueOf throws; KtorServer.kt:605-614, PlainbaseMcpServer.kt:346-356 and
    // AdminCommand.kt:86-97 contain it as an internal failure, not an absent identity.
    Role::value_of(name).ok_or_else(|| {
        StoreError::new(format!(
            "No enum constant com.plainbase.domain.repository.Role.{name}"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::super::sql_delight_transaction_runner::{store_error, tests::memory_db};
    use super::*;

    fn at() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap()
    }

    #[test]
    fn upsert_then_role_of_returns_the_role_an_unknown_identity_is_null() {
        let repo = SqlDelightRoleRepository::new(memory_db());
        repo.upsert("builtin", "alice", Role::Editor, at()).unwrap();
        assert_eq!(
            repo.role_of("builtin", "alice").unwrap(),
            Some(Role::Editor)
        );
        assert_eq!(repo.role_of("builtin", "unknown").unwrap(), None);
        assert_eq!(repo.role_of("proxy", "alice").unwrap(), None);
    }

    #[test]
    fn upsert_is_insert_or_replace_a_re_grant_updates_the_role_for_the_same_identity() {
        let repo = SqlDelightRoleRepository::new(memory_db());
        repo.upsert("builtin", "bob", Role::Viewer, at()).unwrap();
        repo.upsert("builtin", "bob", Role::Admin, at()).unwrap();
        assert_eq!(repo.role_of("builtin", "bob").unwrap(), Some(Role::Admin));
        assert_eq!(repo.all().unwrap().len(), 1);
    }

    #[test]
    fn all_returns_every_subject_role_row_with_no_loss() {
        let repo = SqlDelightRoleRepository::new(memory_db());
        repo.upsert("builtin", "alice", Role::Editor, at()).unwrap();
        repo.upsert("agent", "pb_xyz", Role::Viewer, at()).unwrap();
        let rows = repo.all().unwrap();
        assert_eq!(rows.len(), 2);
        let alice = rows
            .iter()
            .find(|r| r.issuer == "builtin" && r.external_id == "alice")
            .unwrap();
        assert_eq!(alice.role, Role::Editor);
        assert_eq!(alice.created_at, at());
        assert_eq!(
            rows.iter()
                .find(|r| r.issuer == "agent" && r.external_id == "pb_xyz")
                .unwrap()
                .role,
            Role::Viewer
        );
    }

    #[test]
    fn regrant_keeps_the_creation_time_and_all_keeps_sql_order() {
        let repo = SqlDelightRoleRepository::new(memory_db());
        repo.upsert(
            "builtin",
            "later",
            Role::Viewer,
            at() + time::Duration::seconds(1),
        )
        .unwrap();
        repo.upsert("builtin", "first", Role::Editor, at()).unwrap();
        repo.upsert(
            "builtin",
            "first",
            Role::Admin,
            at() + time::Duration::seconds(2),
        )
        .unwrap();
        let rows = repo.all().unwrap();
        assert_eq!(rows[0].external_id, "first");
        assert_eq!(rows[0].created_at, at());
        assert_eq!(rows[1].external_id, "later");
    }

    #[test]
    fn role_reads_coerce_blob_text_and_reject_unknown_enum_names() {
        let db = memory_db();
        let repo = SqlDelightRoleRepository::new(Arc::clone(&db));
        repo.upsert("builtin", "alice", Role::Admin, at()).unwrap();
        db.autocommit::<_, StoreError>(|c| {
            c.execute("UPDATE subject_role SET role = CAST('EDITOR' AS BLOB)", [])
                .map_err(store_error)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            repo.role_of("builtin", "alice").unwrap(),
            Some(Role::Editor)
        );
        assert_eq!(repo.all().unwrap()[0].role, Role::Editor);
        db.autocommit::<_, StoreError>(|c| {
            c.execute("UPDATE subject_role SET role = 'editor'", [])
                .map_err(store_error)?;
            Ok(())
        })
        .unwrap();
        let message = "No enum constant com.plainbase.domain.repository.Role.editor";
        assert_eq!(
            repo.role_of("builtin", "alice").unwrap_err().to_string(),
            message
        );
        assert_eq!(repo.all().unwrap_err().to_string(), message);
    }
}
