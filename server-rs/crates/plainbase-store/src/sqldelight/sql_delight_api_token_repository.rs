//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightApiTokenRepository.kt`.

use std::sync::Arc;

use plainbase_domain::kt;
use plainbase_domain::repository::{
    AgentMode, ApiTokenMeta, ApiTokenRepository, ApiTokenRow, StoreError,
};
use rusqlite::{
    Connection, Row, named_params,
    types::{ToSqlOutput, ValueRef},
};
use time::OffsetDateTime;

use crate::sqldelight::{AppDb, query};

/// Primitive SQL columns need no custom domain adapters. Enum names and epoch milliseconds are mapped
/// only at this SQL boundary so domain rows retain their enum and Instant types.
pub struct SqlDelightApiTokenRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightApiTokenRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightApiTokenRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightApiTokenRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

// hazard 11: Kotlin throws SQL/decode failures; KtorServer.kt:605-614 contains them as REST internal_error,
// PlainbaseMcpServer.kt:346-356 as MCP internal, and AdminCommand.kt:86-97 as unexpected failure.
impl ApiTokenRepository for SqlDelightApiTokenRepository {
    fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError> {
        self.db.read(|c| {
            c.prepare_cached(query("ApiTokens", "insert")?)
                .map_err(sqlite_store_error)?
                .execute(named_params! {
                    ":id": row.id, ":secretHash": row.secret_hash, ":agentLabel": row.agent_label,
                    ":issuer": row.issuer, ":externalId": row.external_id, ":mode": row.mode.name(),
                    ":createdAt": epoch_milliseconds(row.created_at),
                    ":lastUsedAt": row.last_used_at.map(epoch_milliseconds),
                    ":expiresAt": row.expires_at.map(epoch_milliseconds),
                    ":revokedAt": row.revoked_at.map(epoch_milliseconds),
                })
                .map_err(sqlite_store_error)?;
            Ok(())
        })
    }

    fn find_by_id(&self, id: &str) -> Result<Option<ApiTokenRow>, StoreError> {
        self.db.read(|c| {
            let mut statement = c
                .prepare_cached(query("ApiTokens", "selectById")?)
                .map_err(sqlite_store_error)?;
            let mut rows = statement
                .query(named_params! {":id": id})
                .map_err(sqlite_store_error)?;
            rows.next()
                .map_err(sqlite_store_error)?
                .map(|row| {
                    Ok(ApiTokenRow {
                        id: xerial_required_text(c, row, "id")?,
                        secret_hash: xerial_required_bytes(c, row, "secret_hash")?,
                        agent_label: xerial_required_text(c, row, "agent_label")?,
                        issuer: xerial_required_text(c, row, "issuer")?,
                        external_id: xerial_required_text(c, row, "external_id")?,
                        mode: stored_agent_mode(&xerial_required_text(c, row, "mode")?)?,
                        created_at: required_stored_instant(c, row, "created_at")?,
                        last_used_at: optional_stored_instant(c, row, "last_used_at")?,
                        expires_at: optional_stored_instant(c, row, "expires_at")?,
                        revoked_at: optional_stored_instant(c, row, "revoked_at")?,
                    })
                })
                .transpose()
        })
    }

    fn mode_of(&self, id: &str, now: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
        self.db.read(|c| {
            let mut statement = c
                .prepare_cached(query("ApiTokens", "modeOf")?)
                .map_err(sqlite_store_error)?;
            let mut rows = statement
                .query(named_params! {":id": id, ":now": epoch_milliseconds(now)})
                .map_err(sqlite_store_error)?;
            rows.next()
                .map_err(sqlite_store_error)?
                .map(|row| stored_agent_mode(&xerial_required_text(c, row, "mode")?))
                .transpose()
        })
    }

    fn agent_label_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
        self.db.read(|c| {
            let mut statement = c
                .prepare_cached(query("ApiTokens", "agentLabelById")?)
                .map_err(sqlite_store_error)?;
            let mut rows = statement
                .query(named_params! {":id": id})
                .map_err(sqlite_store_error)?;
            rows.next()
                .map_err(sqlite_store_error)?
                .map(|row| xerial_required_text(c, row, "agent_label"))
                .transpose()
        })
    }

    fn touch_if_active(&self, id: &str, at: OffsetDateTime) -> Result<bool, StoreError> {
        self.db.read(|c| {
            // The affected-row count is the atomic active-token decision: exactly one means the token
            // was still active when the conditional UPDATE committed, closing the read/write race.
            Ok(c.prepare_cached(query("ApiTokens", "touchIfActive")?)
                .map_err(sqlite_store_error)?
                .execute(named_params! {":now": epoch_milliseconds(at), ":id": id})
                .map_err(sqlite_store_error)?
                == 1)
        })
    }

    fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
        self.db.read(|c| {
            c.prepare_cached(query("ApiTokens", "revoke")?)
                .map_err(sqlite_store_error)?
                .execute(named_params! {":revokedAt": epoch_milliseconds(at), ":id": id})
                .map_err(sqlite_store_error)?;
            Ok(())
        })
    }

    fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
        self.db.read(|c| {
            // hazard 2: SQLite owns created_at ordering, with no added tie-break. This projection never reads secrets.
            let mut statement = c
                .prepare_cached(query("ApiTokens", "selectAllMeta")?)
                .map_err(sqlite_store_error)?;
            let mut rows = statement.query([]).map_err(sqlite_store_error)?;
            let mut result = Vec::new();
            while let Some(row) = rows.next().map_err(sqlite_store_error)? {
                result.push(ApiTokenMeta {
                    id: xerial_required_text(c, row, "id")?,
                    agent_label: xerial_required_text(c, row, "agent_label")?,
                    issuer: xerial_required_text(c, row, "issuer")?,
                    external_id: xerial_required_text(c, row, "external_id")?,
                    mode: stored_agent_mode(&xerial_required_text(c, row, "mode")?)?,
                    created_at: required_stored_instant(c, row, "created_at")?,
                    last_used_at: optional_stored_instant(c, row, "last_used_at")?,
                    expires_at: optional_stored_instant(c, row, "expires_at")?,
                    revoked_at: optional_stored_instant(c, row, "revoked_at")?,
                });
            }
            Ok(result)
        })
    }
}

fn stored_agent_mode(name: &str) -> Result<AgentMode, StoreError> {
    AgentMode::value_of(name).ok_or_else(|| {
        StoreError::new(format!(
            "No enum constant com.plainbase.domain.repository.AgentMode.{name}"
        ))
    })
}

pub fn sqlite_store_error(error: rusqlite::Error) -> StoreError {
    StoreError::caused_by(error.to_string(), error)
}

/// Kotlin floors fractional negative epoch milliseconds, rather than truncating toward zero.
pub fn epoch_milliseconds(at: OffsetDateTime) -> i64 {
    // hazard 14: use i128 before division, so nanosecond arithmetic cannot overflow; all time dates fit i64 millis.
    i64::try_from(at.unix_timestamp_nanos().div_euclid(1_000_000))
        .expect("time dates fit epoch milliseconds")
}

pub fn instant_from_epoch_milliseconds(millis: i64) -> Result<OffsetDateTime, StoreError> {
    // hazard 14: Kotlin Instant spans more years than time; refuse unsupported stored dates rather than wrapping.
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
        .map_err(|error| StoreError::caused_by(error.to_string(), error))
}

pub fn optional_stored_instant(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Option<OffsetDateTime>, StoreError> {
    let value = row.get_ref(name).map_err(sqlite_store_error)?;
    if value == ValueRef::Null {
        return Ok(None);
    }
    // hazard 8: xerial getLong uses SQLite's numeric coercion, including TEXT/BLOB prefixes, not Rust integer parsing.
    let millis = match value {
        ValueRef::Integer(millis) => millis,
        _ => c
            .prepare_cached("SELECT CAST(?1 AS INTEGER)")
            .map_err(sqlite_store_error)?
            .query_row([ToSqlOutput::Borrowed(value)], |row| row.get(0))
            .map_err(sqlite_store_error)?,
    };
    instant_from_epoch_milliseconds(millis).map(Some)
}

pub fn required_stored_instant(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<OffsetDateTime, StoreError> {
    optional_stored_instant(c, row, name)?
        .ok_or_else(|| StoreError::new("Required value was null."))
}

/// Read storage classes as xerial getString does, including BLOB bytes and SQLite's numeric formatting.
pub fn xerial_text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Option<String>, StoreError> {
    match row.get_ref(name).map_err(sqlite_store_error)? {
        ValueRef::Null => Ok(None),
        // JDBC decodes UTF-8 with Java replacement semantics, including malformed stored BLOB/TEXT bytes.
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Ok(Some(kt::decode_to_string(bytes))),
        value => c
            .prepare_cached("SELECT CAST(?1 AS TEXT)")
            .map_err(sqlite_store_error)?
            .query_row([ToSqlOutput::Borrowed(value)], |row| row.get(0))
            .map_err(sqlite_store_error),
    }
}

pub fn xerial_required_text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<String, StoreError> {
    xerial_text(c, row, name)?.ok_or_else(|| StoreError::new("Required value was null."))
}

pub fn xerial_required_bytes(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Vec<u8>, StoreError> {
    match row.get_ref(name).map_err(sqlite_store_error)? {
        ValueRef::Null => Err(StoreError::new("Required value was null.")),
        // xerial getBytes accepts TEXT too; a typed Vec<u8> read would incorrectly refuse this storage class.
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Ok(bytes.to_vec()),
        value => c
            .prepare_cached("SELECT CAST(?1 AS BLOB)")
            .map_err(sqlite_store_error)?
            .query_row([ToSqlOutput::Borrowed(value)], |row| row.get(0))
            .map_err(sqlite_store_error),
    }
}

#[cfg(test)]
pub fn tokens_audit_test_db() -> Arc<AppDb> {
    use crate::sqldelight::SQL_SOURCES;

    Arc::new(AppDb::new(
        || {
            let c = Connection::open_in_memory()?;
            for (name, source) in SQL_SOURCES {
                let label = match *name {
                    "ApiTokens" | "AuditLog" => "\ninsert:\n",
                    "AppMeta" => "\nupsert:\n",
                    _ => continue,
                };
                c.execute_batch(source.split_once(label).unwrap().0)?;
            }
            Ok(c)
        },
        std::time::Duration::from_millis(3000),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn instant(millis: i64) -> OffsetDateTime {
        instant_from_epoch_milliseconds(millis).unwrap()
    }

    fn row(id: &str) -> ApiTokenRow {
        ApiTokenRow {
            id: id.into(),
            secret_hash: (0..32).collect(),
            agent_label: "ci-bot".into(),
            issuer: "agent".into(),
            external_id: id.into(),
            mode: AgentMode::ReadOnly,
            created_at: instant(1_700_000_000_000),
            last_used_at: None,
            expires_at: None,
            revoked_at: None,
        }
    }

    fn repo() -> SqlDelightApiTokenRepository {
        SqlDelightApiTokenRepository::new(tokens_audit_test_db())
    }

    #[test]
    fn insert_then_find_by_id_returns_the_row_an_unknown_id_is_null() {
        let repo = repo();
        repo.insert(row("abc")).unwrap();
        let found = repo.find_by_id("abc").unwrap().unwrap();
        assert_eq!(found.agent_label, "ci-bot");
        assert_eq!(found.mode, AgentMode::ReadOnly);
        assert_eq!(found.created_at, instant(1_700_000_000_000));
        assert_eq!(found.secret_hash, (0..32).collect::<Vec<u8>>());
        assert!(repo.find_by_id("nope").unwrap().is_none());
    }

    #[test]
    fn touch_if_active_stamps_last_used_and_reports_a_row_was_updated_revoke_sets_revoked_at() {
        let repo = repo();
        let later = instant(1_700_000_500_000);
        repo.insert(row("abc")).unwrap();
        assert!(repo.touch_if_active("abc", later).unwrap());
        assert_eq!(
            repo.find_by_id("abc").unwrap().unwrap().last_used_at,
            Some(later)
        );
        assert!(
            repo.find_by_id("abc")
                .unwrap()
                .unwrap()
                .revoked_at
                .is_none()
        );
        repo.revoke("abc", later).unwrap();
        assert_eq!(
            repo.find_by_id("abc").unwrap().unwrap().revoked_at,
            Some(later)
        );
    }

    #[test]
    fn touch_if_active_is_a_no_op_false_no_stamp_once_the_row_is_revoked_the_toctou_safe_conditional()
     {
        let repo = repo();
        let later = instant(1_700_000_500_000);
        repo.insert(row("abc")).unwrap();
        repo.revoke("abc", later).unwrap();
        assert!(!repo.touch_if_active("abc", later).unwrap());
        assert!(
            repo.find_by_id("abc")
                .unwrap()
                .unwrap()
                .last_used_at
                .is_none()
        );
    }

    #[test]
    fn touch_if_active_is_a_no_op_false_once_the_row_is_expired_at_the_stamp_instant() {
        let repo = repo();
        repo.insert(ApiTokenRow {
            expires_at: Some(instant(1_700_000_000_000)),
            ..row("abc")
        })
        .unwrap();
        // Expiry precedes the stamp: the exclusive expires_at > now guard must fail.
        assert!(
            !repo
                .touch_if_active("abc", instant(1_700_000_500_000))
                .unwrap()
        );
        assert!(
            repo.find_by_id("abc")
                .unwrap()
                .unwrap()
                .last_used_at
                .is_none()
        );
    }

    #[test]
    fn touch_if_active_on_an_unknown_id_reports_false() {
        assert!(
            !repo()
                .touch_if_active("nope", instant(1_700_000_500_000))
                .unwrap()
        );
    }

    #[test]
    fn mode_of_returns_null_once_the_row_is_expired_at_the_query_instant_the_live_active_predicate()
    {
        let repo = repo();
        repo.insert(ApiTokenRow {
            expires_at: Some(instant(1_700_000_000_000)),
            ..row("abc")
        })
        .unwrap();
        // The live mode recheck must also reject expired tokens in an already-authenticated session.
        assert_eq!(
            repo.mode_of("abc", instant(1_700_000_500_000)).unwrap(),
            None
        );
    }

    #[test]
    fn all_returns_the_inserted_rows_metadata_ordered_by_created_at() {
        let repo = repo();
        repo.insert(row("a")).unwrap();
        repo.insert(ApiTokenRow {
            created_at: instant(1_700_000_500_000),
            ..row("b")
        })
        .unwrap();
        let rows = repo.all().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "a");
        assert_eq!(rows[1].id, "b");
    }

    #[test]
    fn every_mode_and_optional_timestamp_round_trips_at_millisecond_precision() {
        let repo = repo();
        for mode in AgentMode::ENTRIES {
            let submillisecond = OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap();
            repo.insert(ApiTokenRow {
                mode,
                created_at: submillisecond,
                last_used_at: Some(submillisecond),
                expires_at: Some(instant(12)),
                revoked_at: Some(instant(0)),
                ..row(mode.name())
            })
            .unwrap();
            let found = repo.find_by_id(mode.name()).unwrap().unwrap();
            assert_eq!(found.mode, mode);
            assert_eq!(found.created_at, instant(-1));
            assert_eq!(found.last_used_at, Some(instant(-1)));
            assert_eq!(found.expires_at, Some(instant(12)));
            assert_eq!(found.revoked_at, Some(instant(0)));
            let meta = repo
                .all()
                .unwrap()
                .into_iter()
                .find(|r| r.id == mode.name())
                .unwrap();
            assert_eq!(meta.created_at, found.created_at);
            assert_eq!(meta.last_used_at, found.last_used_at);
            assert_eq!(meta.expires_at, found.expires_at);
            assert_eq!(meta.revoked_at, found.revoked_at);
            assert_eq!(meta.agent_label, found.agent_label);
            assert_eq!(meta.issuer, found.issuer);
            assert_eq!(meta.external_id, found.external_id);
            assert_eq!(meta.mode, mode);
        }
    }

    #[test]
    fn active_boundary_label_projection_and_repeated_revocation_match_sql() {
        let repo = repo();
        repo.insert(ApiTokenRow {
            expires_at: Some(instant(1_700_000_500_000)),
            ..row("abc")
        })
        .unwrap();
        assert_eq!(
            repo.mode_of("abc", instant(1_700_000_499_999)).unwrap(),
            Some(AgentMode::ReadOnly)
        );
        assert_eq!(
            repo.mode_of("abc", instant(1_700_000_500_000)).unwrap(),
            None
        );
        assert!(
            !repo
                .touch_if_active("abc", instant(1_700_000_500_000))
                .unwrap()
        );
        assert_eq!(repo.mode_of("missing", instant(0)).unwrap(), None);
        assert_eq!(repo.agent_label_by_id("missing").unwrap(), None);
        assert_eq!(
            repo.agent_label_by_id("abc").unwrap().as_deref(),
            Some("ci-bot")
        );
        repo.revoke("abc", instant(2)).unwrap();
        repo.revoke("abc", instant(3)).unwrap();
        repo.revoke("missing", instant(3)).unwrap();
        assert_eq!(repo.mode_of("abc", instant(0)).unwrap(), None);
        assert_eq!(
            repo.agent_label_by_id("abc").unwrap().as_deref(),
            Some("ci-bot")
        );
        assert_eq!(
            repo.find_by_id("abc").unwrap().unwrap().revoked_at,
            Some(instant(3))
        );
    }

    #[test]
    fn duplicate_ids_and_invalid_stored_modes_return_store_errors() {
        let db = tokens_audit_test_db();
        let repo = SqlDelightApiTokenRepository::new(Arc::clone(&db));
        repo.insert(row("abc")).unwrap();
        assert!(repo.insert(row("abc")).is_err());
        db.read::<_, StoreError>(|c| {
            c.execute("UPDATE api_tokens SET mode = 'read_only'", [])
                .map_err(sqlite_store_error)?;
            Ok(())
        })
        .unwrap();
        assert!(repo.find_by_id("abc").is_err());
        assert!(repo.mode_of("abc", instant(0)).is_err());
        assert!(repo.all().is_err());
        // The label projection must not decode an unrelated invalid mode or secret hash.
        assert_eq!(
            repo.agent_label_by_id("abc").unwrap().as_deref(),
            Some("ci-bot")
        );
    }

    #[test]
    fn wrong_storage_classes_are_coerced_like_xerial_at_every_token_read_site() {
        let db = tokens_audit_test_db();
        db.read::<_, StoreError>(|c| {
            c.execute_batch(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/tokens-audit/coercions.sql"
            )))
            .map_err(sqlite_store_error)
        })
        .unwrap();
        let repo = SqlDelightApiTokenRepository::new(db);
        let found = repo.find_by_id("coerced").unwrap().unwrap();
        assert_eq!(found.secret_hash, b"01234567890123456789012345678901");
        assert_eq!(found.agent_label, "ci-bot");
        assert_eq!(found.issuer, "ag\u{fffd}ent");
        assert_eq!(found.external_id, "id");
        assert_eq!(found.created_at, instant(-12));
        assert_eq!(found.last_used_at, Some(instant(-1)));
        assert_eq!(found.expires_at, Some(instant(9)));
        assert_eq!(
            repo.mode_of("coerced", instant(0)).unwrap(),
            Some(AgentMode::ReadOnly)
        );
        assert_eq!(
            repo.agent_label_by_id("coerced").unwrap().as_deref(),
            Some("ci-bot")
        );
        let meta = repo.all().unwrap();
        assert_eq!(meta.len(), 1);
        assert_eq!(meta[0].issuer, found.issuer);
        assert_eq!(meta[0].created_at, found.created_at);
        assert_eq!(meta[0].expires_at, found.expires_at);
    }
}
