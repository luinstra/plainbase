//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightSessionRepository.kt`.

use super::sql_delight_transaction_runner::{
    epoch_milliseconds, execute, instant, named_bytes, named_text, optional_stored_instant,
    read_one,
};
use super::{AppDb, Bound};
use plainbase_domain::repository::{SessionRepository, SessionRow, StoreError};
use rusqlite::named_params;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Raw hash/CSRF bytes and epoch milliseconds are mapped at the boundary, without custom domain column types.
pub struct SqlDelightSessionRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightSessionRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightSessionRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightSessionRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

impl SessionRepository for SqlDelightSessionRepository {
    fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.insert(row))
    }
    fn find_by_token_hash(&self, hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.find_by_token_hash(hash))
    }
    fn touch_if_active(
        &self,
        hash: &[u8],
        now: OffsetDateTime,
        idle_ttl: Duration,
    ) -> Result<bool, StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.touch_if_active(hash, now, idle_ttl))
    }
    fn revoke_by_token_hash(&self, hash: &[u8], at: OffsetDateTime) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.revoke_by_token_hash(hash, at))
    }
    fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.revoke_all_for_user(user_id, at))
    }
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
        self.db
            .autocommit(|connection| Bound { connection }.prune(now))
    }
}

impl SessionRepository for Bound<'_> {
    fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
        execute(
            self.connection,
            "Sessions",
            "insert",
            named_params! {
                ":tokenHash": row.token_hash, ":userId": row.user_id, ":csrfToken": row.csrf_token,
                ":createdAt": epoch_milliseconds(row.created_at), ":idleExpiresAt": epoch_milliseconds(row.idle_expires_at),
                ":absoluteExpiresAt": epoch_milliseconds(row.absolute_expires_at), ":revokedAt": row.revoked_at.map(epoch_milliseconds),
            },
        )?;
        Ok(())
    }
    fn find_by_token_hash(&self, hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
        read_one(
            self.connection,
            "Sessions",
            "selectByTokenHash",
            named_params! { ":tokenHash": hash },
            |r| {
                Ok(SessionRow {
                    token_hash: named_bytes(self.connection, r, "token_hash")?,
                    user_id: named_text(self.connection, r, "user_id")?,
                    csrf_token: named_bytes(self.connection, r, "csrf_token")?,
                    created_at: instant(self.connection, r, "created_at")?,
                    idle_expires_at: instant(self.connection, r, "idle_expires_at")?,
                    absolute_expires_at: instant(self.connection, r, "absolute_expires_at")?,
                    revoked_at: optional_stored_instant(self.connection, r, "revoked_at")?,
                })
            },
        )
    }
    fn touch_if_active(
        &self,
        hash: &[u8],
        now: OffsetDateTime,
        idle_ttl: Duration,
    ) -> Result<bool, StoreError> {
        // Exactly one affected row means the session was still valid when the conditional UPDATE committed: the
        // atomic gate, with no skip window.
        // hazard 14: add the full duration before reducing to milliseconds, preserving submillisecond carries.
        // Kotlin clamps an out-of-range sum to its Instant bounds; here it is a StoreError. The idle TTL is the
        // fixed 7-day default (SessionService.kt:92), so no configured value reaches year 9999.
        let expires = now
            .checked_add(
                time::Duration::try_from(idle_ttl)
                    .map_err(|e| StoreError::caused_by(e.to_string(), e))?,
            )
            .ok_or_else(|| StoreError::new("session idle expiry is out of range"))?;
        Ok(execute(
            self.connection,
            "Sessions",
            "touchIfActive",
            named_params! {
                ":tokenHash": hash, ":now": epoch_milliseconds(now), ":idleExpiresAt": epoch_milliseconds(expires),
            },
        )? == 1)
    }
    fn revoke_by_token_hash(&self, hash: &[u8], at: OffsetDateTime) -> Result<(), StoreError> {
        execute(
            self.connection,
            "Sessions",
            "revokeByTokenHash",
            named_params! { ":tokenHash": hash, ":revokedAt": epoch_milliseconds(at) },
        )?;
        Ok(())
    }
    fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
        execute(
            self.connection,
            "Sessions",
            "revokeAllForUser",
            named_params! { ":userId": user_id, ":revokedAt": epoch_milliseconds(at) },
        )?;
        Ok(())
    }
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
        execute(
            self.connection,
            "Sessions",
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

    const IDLE: Duration = Duration::from_secs(7 * 86400);
    pub(crate) fn at(hours: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap() + time::Duration::hours(hours)
    }
    pub(crate) fn row(hash: u8, user_id: &str, created_at: OffsetDateTime) -> SessionRow {
        SessionRow {
            token_hash: vec![hash; 32],
            user_id: user_id.into(),
            csrf_token: vec![hash.wrapping_add(1); 32],
            created_at,
            idle_expires_at: created_at + time::Duration::days(7),
            absolute_expires_at: created_at + time::Duration::days(30),
            revoked_at: None,
        }
    }

    #[test]
    fn insert_then_find_by_token_hash_returns_the_row_an_unknown_hash_is_null() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        let found = repo.find_by_token_hash(&[1; 32]).unwrap().unwrap();
        assert_eq!(found.user_id, "u1");
        assert_eq!(found.csrf_token, vec![2; 32]);
        assert!(repo.find_by_token_hash(&[9; 32]).unwrap().is_none());
    }

    #[test]
    fn touch_if_active_grants_an_active_session_and_slides_idle_expires_at() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        assert!(repo.touch_if_active(&[1; 32], at(1), IDLE).unwrap());
        assert_eq!(
            repo.find_by_token_hash(&[1; 32])
                .unwrap()
                .unwrap()
                .idle_expires_at,
            at(1) + IDLE
        );
    }

    #[test]
    fn touch_if_active_is_a_no_op_false_once_the_session_is_revoked() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        repo.revoke_by_token_hash(&[1; 32], at(1)).unwrap();
        assert!(!repo.touch_if_active(&[1; 32], at(2), IDLE).unwrap());
    }

    #[test]
    fn touch_if_active_is_a_no_op_false_once_idle_expired() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        assert!(!repo.touch_if_active(&[1; 32], at(8 * 24), IDLE).unwrap());
    }

    #[test]
    fn touch_if_active_is_a_no_op_false_once_absolute_expired_even_within_the_idle_window() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        for day in 1..=40 {
            repo.touch_if_active(&[1; 32], at(day * 24), IDLE).unwrap();
        }
        assert!(!repo.touch_if_active(&[1; 32], at(31 * 24), IDLE).unwrap());
    }

    #[test]
    fn revoke_all_for_user_revokes_every_active_session_for_the_user_and_none_for_others() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        repo.insert(row(2, "u1", at(0))).unwrap();
        repo.insert(row(3, "u2", at(0))).unwrap();
        repo.revoke_all_for_user("u1", at(1)).unwrap();
        assert!(!repo.touch_if_active(&[1; 32], at(2), IDLE).unwrap());
        assert!(!repo.touch_if_active(&[2; 32], at(2), IDLE).unwrap());
        assert!(repo.touch_if_active(&[3; 32], at(2), IDLE).unwrap());
    }

    #[test]
    fn prune_deletes_dead_rows_revoked_absolute_expired_idle_expired_and_keeps_a_live_one() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        repo.insert(row(2, "u1", at(0))).unwrap();
        repo.revoke_by_token_hash(&[2; 32], at(1)).unwrap();
        repo.insert(row(3, "u2", at(-40 * 24))).unwrap();
        repo.prune(at(1)).unwrap();
        assert!(repo.find_by_token_hash(&[1; 32]).unwrap().is_some());
        assert!(repo.find_by_token_hash(&[2; 32]).unwrap().is_none());
        assert!(repo.find_by_token_hash(&[3; 32]).unwrap().is_none());
        assert!(repo.touch_if_active(&[1; 32], at(2), IDLE).unwrap());
    }

    #[test]
    fn prune_deletes_an_idle_expired_but_not_absolute_row_provably_dead_and_keeps_a_still_idle_valid_one()
     {
        let repo = SqlDelightSessionRepository::new(memory_db());
        // Omitting idle expiry would keep this provably unusable row until its absolute cap.
        repo.insert(row(4, "u1", at(-8 * 24))).unwrap();
        repo.insert(row(5, "u2", at(-24))).unwrap();
        repo.prune(at(0)).unwrap();
        assert!(repo.find_by_token_hash(&[4; 32]).unwrap().is_none());
        assert!(repo.find_by_token_hash(&[5; 32]).unwrap().is_some());
        assert!(repo.touch_if_active(&[5; 32], at(0), IDLE).unwrap());
    }

    #[test]
    fn expiry_equality_is_dead_and_idle_updates_are_not_clamped_to_the_absolute_cap() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        repo.insert(row(1, "u1", at(0))).unwrap();
        assert!(!repo.touch_if_active(&[1; 32], at(7 * 24), IDLE).unwrap());
        repo.prune(at(7 * 24)).unwrap();
        assert!(repo.find_by_token_hash(&[1; 32]).unwrap().is_none());
        let mut second = row(2, "u1", at(0));
        second.absolute_expires_at = at(2);
        repo.insert(second).unwrap();
        assert!(repo.touch_if_active(&[2; 32], at(1), IDLE).unwrap());
        let found = repo.find_by_token_hash(&[2; 32]).unwrap().unwrap();
        assert_eq!(found.idle_expires_at, at(1) + IDLE);
        assert_eq!(found.absolute_expires_at, at(2));
        assert!(!repo.touch_if_active(&[2; 32], at(2), IDLE).unwrap());
        repo.prune(at(2)).unwrap();
        assert!(repo.find_by_token_hash(&[2; 32]).unwrap().is_none());
        assert!(!repo.touch_if_active(&[9; 32], at(0), IDLE).unwrap());
    }

    #[test]
    fn revocation_overwrites_one_but_preserves_prior_revocations_in_bulk_including_expired_rows() {
        let repo = SqlDelightSessionRepository::new(memory_db());
        let mut first = row(1, "u1", at(0));
        first.revoked_at = Some(at(0));
        repo.insert(first).unwrap();
        assert!(repo.insert(row(1, "other", at(0))).is_err());
        assert_eq!(
            repo.find_by_token_hash(&[1; 32])
                .unwrap()
                .unwrap()
                .revoked_at,
            Some(at(0))
        );
        repo.revoke_by_token_hash(&[1; 32], at(1)).unwrap();
        repo.insert(row(2, "u1", at(-40 * 24))).unwrap();
        repo.revoke_all_for_user("u1", at(2)).unwrap();
        assert_eq!(
            repo.find_by_token_hash(&[1; 32])
                .unwrap()
                .unwrap()
                .revoked_at,
            Some(at(1))
        );
        assert_eq!(
            repo.find_by_token_hash(&[2; 32])
                .unwrap()
                .unwrap()
                .revoked_at,
            Some(at(2))
        );
        repo.revoke_by_token_hash(&[9; 32], at(1)).unwrap();
    }

    #[test]
    fn session_reads_coerce_text_csrf_and_blob_identity_and_touch_keeps_fractional_millisecond_carry()
     {
        let db = memory_db();
        let repo = SqlDelightSessionRepository::new(Arc::clone(&db));
        repo.insert(row(1, "u1", at(0))).unwrap();
        db.autocommit::<_, StoreError>(|c| {
            c.execute(
                "UPDATE sessions SET csrf_token = 'csrf', user_id = CAST('u9' AS BLOB)",
                [],
            )
            .map_err(store_error)?;
            Ok(())
        })
        .unwrap();
        let now = at(0) + time::Duration::microseconds(900);
        assert!(
            repo.touch_if_active(&[1; 32], now, Duration::from_micros(200))
                .unwrap()
        );
        let found = repo.find_by_token_hash(&[1; 32]).unwrap().unwrap();
        assert_eq!(found.csrf_token, b"csrf");
        assert_eq!(found.user_id, "u9");
        assert_eq!(
            found.idle_expires_at,
            at(0) + time::Duration::milliseconds(1)
        );
        assert_eq!(found.created_at, at(0));
    }
}
