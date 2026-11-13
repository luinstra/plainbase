//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightSetupTokenRepository.kt`.

use super::sql_delight_transaction_runner::{
    epoch_milliseconds, execute, instant, named_bytes, named_text, optional_stored_instant,
    read_one, xerial_text,
};
use super::{AppDb, Bound};
use plainbase_domain::repository::{
    SetupTokenPurpose, SetupTokenRepository, SetupTokenRow, StoreError,
};
use rusqlite::named_params;
use std::sync::Arc;
use time::OffsetDateTime;

/// Primitive columns store enum names, raw hash bytes and epoch milliseconds, without SQL types in domain rows.
pub struct SqlDelightSetupTokenRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightSetupTokenRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightSetupTokenRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightSetupTokenRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

impl SetupTokenRepository for SqlDelightSetupTokenRepository {
    fn insert(&self, row: SetupTokenRow) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.insert(row))
    }
    fn find_by_token_hash(&self, hash: &[u8]) -> Result<Option<SetupTokenRow>, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.find_by_token_hash(hash))
    }
    fn mark_used(&self, hash: &[u8], now: OffsetDateTime) -> Result<bool, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.mark_used(hash, now))
    }
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.prune(now))
    }
}

impl SetupTokenRepository for Bound<'_> {
    fn insert(&self, row: SetupTokenRow) -> Result<(), StoreError> {
        execute(
            self.connection,
            "SetupTokens",
            "insert",
            named_params! {
                ":tokenHash": row.token_hash, ":purpose": row.purpose.name(), ":userId": row.user_id,
                ":createdAt": epoch_milliseconds(row.created_at), ":expiresAt": epoch_milliseconds(row.expires_at), ":usedAt": row.used_at.map(epoch_milliseconds),
            },
        )?;
        Ok(())
    }
    fn find_by_token_hash(&self, hash: &[u8]) -> Result<Option<SetupTokenRow>, StoreError> {
        read_one(
            self.connection,
            "SetupTokens",
            "selectByTokenHash",
            named_params! { ":tokenHash": hash },
            |r| {
                let name = named_text(self.connection, r, "purpose")?;
                // hazard 9: Kotlin valueOf accepts only exact enum names; do not fold case or accept aliases.
                // hazard 13: preserve the JVM enum class name in the failure text without reflection.
                // hazard 11: Kotlin valueOf throws; KtorServer.kt:605-614 contains corrupt purposes as internal_error.
                let purpose = SetupTokenPurpose::value_of(&name).ok_or_else(|| {
                    StoreError::new(format!(
                        "No enum constant com.plainbase.domain.repository.SetupTokenPurpose.{name}"
                    ))
                })?;
                Ok(SetupTokenRow {
                    token_hash: named_bytes(self.connection, r, "token_hash")?,
                    purpose,
                    user_id: xerial_text(self.connection, r, "user_id")?,
                    created_at: instant(self.connection, r, "created_at")?,
                    expires_at: instant(self.connection, r, "expires_at")?,
                    used_at: optional_stored_instant(self.connection, r, "used_at")?,
                })
            },
        )
    }
    fn mark_used(&self, hash: &[u8], now: OffsetDateTime) -> Result<bool, StoreError> {
        // Exactly one changed row proves the token was unused and unexpired when the conditional UPDATE committed.
        Ok(execute(
            self.connection,
            "SetupTokens",
            "markUsed",
            named_params! { ":tokenHash": hash, ":now": epoch_milliseconds(now) },
        )? == 1)
    }
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
        execute(
            self.connection,
            "SetupTokens",
            "pruneDead",
            named_params! { ":now": epoch_milliseconds(now) },
        )?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::sql_delight_transaction_runner::{store_error, tests::memory_db};
    use super::*;

    pub(crate) fn at(hours: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap() + time::Duration::hours(hours)
    }
    pub(crate) fn row(
        hash: u8,
        purpose: SetupTokenPurpose,
        user_id: Option<&str>,
        expires_at: OffsetDateTime,
    ) -> SetupTokenRow {
        SetupTokenRow {
            token_hash: vec![hash; 32],
            purpose,
            user_id: user_id.map(str::to_owned),
            created_at: at(0),
            expires_at,
            used_at: None,
        }
    }

    #[test]
    fn mark_used_returns_true_exactly_once_single_use() {
        let repo = SqlDelightSetupTokenRepository::new(memory_db());
        repo.insert(row(1, SetupTokenPurpose::Bootstrap, None, at(24)))
            .unwrap();
        assert!(repo.mark_used(&[1; 32], at(1)).unwrap());
        assert!(!repo.mark_used(&[1; 32], at(2)).unwrap());
    }

    #[test]
    fn mark_used_returns_false_for_an_expired_token() {
        let repo = SqlDelightSetupTokenRepository::new(memory_db());
        repo.insert(row(1, SetupTokenPurpose::Reset, Some("u1"), at(1)))
            .unwrap();
        assert!(!repo.mark_used(&[1; 32], at(2)).unwrap());
    }

    #[test]
    fn find_by_token_hash_round_trips_purpose_user_id() {
        let repo = SqlDelightSetupTokenRepository::new(memory_db());
        repo.insert(row(7, SetupTokenPurpose::Reset, Some("u9"), at(24)))
            .unwrap();
        let found = repo.find_by_token_hash(&[7; 32]).unwrap().unwrap();
        assert_eq!(found.purpose, SetupTokenPurpose::Reset);
        assert_eq!(found.user_id.as_deref(), Some("u9"));
    }

    #[test]
    fn prune_deletes_dead_rows_used_expired_and_keeps_a_live_one() {
        let repo = SqlDelightSetupTokenRepository::new(memory_db());
        repo.insert(row(1, SetupTokenPurpose::Bootstrap, None, at(24)))
            .unwrap();
        repo.insert(row(2, SetupTokenPurpose::Reset, Some("u1"), at(24)))
            .unwrap();
        assert!(repo.mark_used(&[2; 32], at(1)).unwrap());
        repo.insert(row(3, SetupTokenPurpose::Reset, Some("u2"), at(1)))
            .unwrap();
        repo.prune(at(2)).unwrap();
        assert_eq!(
            repo.find_by_token_hash(&[1; 32]).unwrap().unwrap().used_at,
            None
        );
        assert!(repo.find_by_token_hash(&[2; 32]).unwrap().is_none());
        assert!(repo.find_by_token_hash(&[3; 32]).unwrap().is_none());
    }

    #[test]
    fn equality_is_expired_unknown_is_false_and_duplicates_preserve_all_metadata() {
        let repo = SqlDelightSetupTokenRepository::new(memory_db());
        let mut first = row(1, SetupTokenPurpose::Reset, Some("u1"), at(1));
        first.used_at = Some(at(0));
        repo.insert(first).unwrap();
        assert!(
            repo.insert(row(1, SetupTokenPurpose::Bootstrap, None, at(24)))
                .is_err()
        );
        let found = repo.find_by_token_hash(&[1; 32]).unwrap().unwrap();
        assert_eq!(found.token_hash, vec![1; 32]);
        assert_eq!(found.purpose, SetupTokenPurpose::Reset);
        assert_eq!(found.user_id.as_deref(), Some("u1"));
        assert_eq!(found.created_at, at(0));
        assert_eq!(found.expires_at, at(1));
        assert_eq!(found.used_at, Some(at(0)));
        repo.insert(row(2, SetupTokenPurpose::Bootstrap, None, at(1)))
            .unwrap();
        assert!(!repo.mark_used(&[2; 32], at(1)).unwrap());
        assert!(!repo.mark_used(&[9; 32], at(0)).unwrap());
        repo.prune(at(1)).unwrap();
        assert!(repo.find_by_token_hash(&[2; 32]).unwrap().is_none());
    }

    #[test]
    fn setup_reads_coerce_blob_purpose_and_numeric_user_id_and_reject_unknown_purpose() {
        let db = memory_db();
        let repo = SqlDelightSetupTokenRepository::new(Arc::clone(&db));
        repo.insert(row(1, SetupTokenPurpose::Reset, Some("u1"), at(24)))
            .unwrap();
        db.autocommit::<_, StoreError>(|c| {
            c.execute("UPDATE setup_tokens SET purpose = CAST('RESET' AS BLOB), user_id = CAST('42' AS BLOB), used_at = CAST('123tail' AS BLOB)", []).map_err(store_error)?;
            Ok(())
        }).unwrap();
        let found = repo.find_by_token_hash(&[1; 32]).unwrap().unwrap();
        assert_eq!(found.purpose, SetupTokenPurpose::Reset);
        assert_eq!(found.user_id.as_deref(), Some("42"));
        assert_eq!(epoch_milliseconds(found.used_at.unwrap()), 123);
        db.autocommit::<_, StoreError>(|c| {
            c.execute("UPDATE setup_tokens SET purpose = 'Reset'", [])
                .map_err(store_error)?;
            Ok(())
        })
        .unwrap();
        let error = repo.find_by_token_hash(&[1; 32]).err().unwrap();
        assert_eq!(
            error.to_string(),
            "No enum constant com.plainbase.domain.repository.SetupTokenPurpose.Reset"
        );
    }
}
