//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ApiTokenService.kt`.

use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;

use crate::kt::Clock;
use crate::principal::{
    Agent, MintedToken, Principal, TokenMinter, TokenSecretHasher, parse_token,
};
use crate::repository::{AgentMode, ApiTokenMeta, ApiTokenRepository, ApiTokenRow, StoreError};

const AGENT_ISSUER: &str = "agent";

/// The single mint, authenticate and revoke path shared by the bearer-extraction seam and the `admin` CLI. It composes
/// the token minter (CSPRNG), the secret hasher (SHA-256 plus a constant-time verify), the token repository and an
/// injected time source, so expiry and last-used are deterministic in tests.
///
/// Transport-agnostic: the secure-context refusal is an HTTP-level decision (it needs the socket peer and headers) and
/// lives at the extraction point, before [`ApiTokenService::authenticate`] is called. This service stays pure.
pub struct ApiTokenService {
    minter: Arc<dyn TokenMinter>,
    hasher: Arc<dyn TokenSecretHasher>,
    tokens: Arc<dyn ApiTokenRepository>,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for ApiTokenService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiTokenService").finish_non_exhaustive()
    }
}

impl ApiTokenService {
    pub fn new(
        minter: Arc<dyn TokenMinter>,
        hasher: Arc<dyn TokenSecretHasher>,
        tokens: Arc<dyn ApiTokenRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            minter,
            hasher,
            tokens,
            clock,
        }
    }

    /// Mints and persists a token, returning the plaintext ONCE in [`MintedToken`]. The plaintext is never stored and
    /// never re-derivable. Agent tokens use `issuer = "agent"` and `external_id = id` for their SubjectKey; agent role
    /// resolution reads only the token's mode through `ApiTokenRepository::mode_of`, not the role table.
    pub fn mint(
        &self,
        label: &str,
        mode: AgentMode,
        ttl: Option<Duration>,
    ) -> Result<MintedToken, StoreError> {
        let minted = self.minter.mint();
        let now = self.clock.now();
        // hazard 11: Kotlin lets a repository exception escape `mint`, `revoke` and `list`. AdminCommand.kt:86-97
        // contains it as `admin: unexpected failure` (CLI), and KtorServer.kt:605-614 as a 500 `internal_error`
        // (the admin routes through GuardedAdminFacade).
        self.tokens.insert(ApiTokenRow {
            id: minted.id.clone(),
            secret_hash: minted.secret_hash.to_vec(),
            agent_label: label.to_owned(),
            issuer: AGENT_ISSUER.to_owned(),
            external_id: minted.id.clone(),
            mode,
            created_at: now,
            last_used_at: None,
            // hazard 14: Kotlin `Instant + Duration` does not throw here: a sum past year 9999 is still an `Instant`,
            // and `Duration.INFINITE` clamps to `Instant.MAX` (kotlin-stdlib 2.4.20 on the JVM). This sum panics past
            // year 9999, so it does not match. No production caller passes a TTL (GuardedAdminFacade.kt:127,
            // AdminCommand.kt:165, NativeSpike.kt:530). A negative Kotlin `Duration` cannot be a std `Duration`.
            expires_at: ttl.map(|ttl| now + ttl),
            revoked_at: None,
        })?;
        Ok(minted)
    }

    /// Resolves a presented bearer to a [`Principal`]. Anti-enumeration: an unknown id and a wrong secret are
    /// indistinguishable. Both return `Anonymous` and run the constant-time compare exactly once. The verifier compares
    /// against a dummy hash when the row is absent, so the unknown-id path never exits early and the existence of a
    /// prefix is not observable. A revoked or expired token is also `Anonymous`.
    ///
    /// Success is linearized through one conditional write ([`ApiTokenRepository::touch_if_active`]). The revoked or
    /// expiry check and the last-used stamp are a single atomic update that fires only while the token is still active,
    /// so a revoke committing between the read and the stamp cannot grant an agent (TOCTOU-safe). The hash never changes
    /// on revoke, so the constant-time verify still runs against the row that was read. The agent is granted only when
    /// the secret verified AND that conditional write affected exactly one row.
    pub fn authenticate(&self, raw_bearer: &str) -> Result<Principal, StoreError> {
        let Some(parsed) = parse_token(raw_bearer) else {
            return Ok(Principal::Anonymous);
        };
        // hazard 11: Kotlin lets a repository exception escape `authenticate`. The bearer seam does not catch it
        // (PrincipalExtraction.kt:201), and KtorServer.kt:605-614 contains it as a 500 `internal_error`, so the
        // seam's port must not turn this `Err` into `Anonymous`.
        let row = self.tokens.find_by_id(&parsed.id)?;
        // Always compare, with a dummy hash when the row is absent, so unknown-id and wrong-secret do equal work.
        let secret_matches = self.hasher.verify(
            &parsed.secret,
            row.as_ref().map(|row| row.secret_hash.as_slice()),
        );
        let row = match row {
            Some(row) if secret_matches => row,
            _ => return Ok(Principal::Anonymous),
        };
        // One atomic write decides revoked or expired and stamps last-used: there is no read-then-touch window.
        if !self.tokens.touch_if_active(&row.id, self.clock.now())? {
            return Ok(Principal::Anonymous);
        }
        Ok(Principal::Agent(Agent { token_id: row.id }))
    }

    /// Revokes a token by its public `id`. An unknown id changes nothing.
    pub fn revoke(&self, id: &str) -> Result<(), StoreError> {
        self.tokens.revoke(id, self.clock.now())
    }

    /// Every token's metadata, without the secret hash: the list and CLI surface.
    // hazard 2: no sort here. The order is the store's `ORDER BY created_at` (`ApiTokens.sq`). Rows with equal
    // `created_at` have no defined order in that query, so the store unit must keep the query as written.
    pub fn list(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
        self.tokens.all()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sha2::{Digest, Sha256};

    use super::*;
    use crate::principal::{encode_token_id, encode_token_secret};

    const HOUR: Duration = Duration::from_secs(3600);
    const UNKNOWN_WELL_FORMED: &str =
        "pb_00112233445566ff_AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

    fn sha256(secret: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(secret);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }

    /// The fixed-id, fixed-secret minter. Its secret is bytes 0 to 31, whose encoding ends in `8`.
    struct FixedMinter;

    impl TokenMinter for FixedMinter {
        fn mint(&self) -> MintedToken {
            let secret: Vec<u8> = (0..32).collect();
            let id = encode_token_id(&[0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0xff]);
            MintedToken {
                plaintext: format!("pb_{id}_{}", encode_token_secret(&secret)),
                id,
                secret_hash: sha256(&secret),
            }
        }
    }

    /// Plain SHA-256 with a non-constant-time compare. The production verifier is constant time.
    #[derive(Default)]
    struct Sha256Hasher {
        verify_calls: AtomicUsize,
    }

    impl TokenSecretHasher for Sha256Hasher {
        fn hash(&self, secret: &[u8]) -> [u8; 32] {
            sha256(secret)
        }

        fn verify(&self, secret: &[u8], stored_hash: Option<&[u8]>) -> bool {
            self.verify_calls.fetch_add(1, Ordering::SeqCst);
            stored_hash.is_some_and(|stored| stored == sha256(secret))
        }
    }

    /// The in-memory token table. Each method mirrors the matching query in `ApiTokens.sq`.
    #[derive(Default)]
    struct FakeTokens {
        rows: Mutex<Vec<ApiTokenRow>>,
    }

    fn copy_row(row: &ApiTokenRow) -> ApiTokenRow {
        ApiTokenRow {
            id: row.id.clone(),
            secret_hash: row.secret_hash.clone(),
            agent_label: row.agent_label.clone(),
            issuer: row.issuer.clone(),
            external_id: row.external_id.clone(),
            mode: row.mode,
            created_at: row.created_at,
            last_used_at: row.last_used_at,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
        }
    }

    /// `revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now)`, the predicate `modeOf` and `touchIfActive`
    /// share. Expiry is exclusive.
    fn is_active(row: &ApiTokenRow, now: OffsetDateTime) -> bool {
        row.revoked_at.is_none() && row.expires_at.is_none_or(|expires| expires > now)
    }

    impl ApiTokenRepository for FakeTokens {
        fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError> {
            self.rows.lock().unwrap().push(row);
            Ok(())
        }

        fn find_by_id(&self, id: &str) -> Result<Option<ApiTokenRow>, StoreError> {
            let rows = self.rows.lock().unwrap();
            Ok(rows.iter().find(|row| row.id == id).map(copy_row))
        }

        fn mode_of(&self, id: &str, now: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
            let rows = self.rows.lock().unwrap();
            Ok(rows
                .iter()
                .find(|row| row.id == id && is_active(row, now))
                .map(|row| row.mode))
        }

        fn agent_label_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
            let rows = self.rows.lock().unwrap();
            Ok(rows
                .iter()
                .find(|row| row.id == id)
                .map(|row| row.agent_label.clone()))
        }

        fn touch_if_active(&self, id: &str, at: OffsetDateTime) -> Result<bool, StoreError> {
            let mut rows = self.rows.lock().unwrap();
            match rows
                .iter_mut()
                .find(|row| row.id == id && is_active(row, at))
            {
                Some(row) => {
                    row.last_used_at = Some(at);
                    Ok(true)
                }
                None => Ok(false),
            }
        }

        fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
            for row in self
                .rows
                .lock()
                .unwrap()
                .iter_mut()
                .filter(|row| row.id == id)
            {
                row.revoked_at = Some(at);
            }
            Ok(())
        }

        fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
            let rows = self.rows.lock().unwrap();
            let mut sorted: Vec<&ApiTokenRow> = rows.iter().collect();
            sorted.sort_by_key(|row| row.created_at);
            Ok(sorted
                .into_iter()
                .map(|row| ApiTokenMeta {
                    id: row.id.clone(),
                    agent_label: row.agent_label.clone(),
                    issuer: row.issuer.clone(),
                    external_id: row.external_id.clone(),
                    mode: row.mode,
                    created_at: row.created_at,
                    last_used_at: row.last_used_at,
                    expires_at: row.expires_at,
                    revoked_at: row.revoked_at,
                })
                .collect())
        }
    }

    /// Reads see the active row, but the conditional touch reports that a revoke or expiry committed first.
    struct RaceLosingRepo {
        delegate: Arc<FakeTokens>,
        touch_calls: AtomicUsize,
    }

    impl ApiTokenRepository for RaceLosingRepo {
        fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError> {
            self.delegate.insert(row)
        }

        fn find_by_id(&self, id: &str) -> Result<Option<ApiTokenRow>, StoreError> {
            self.delegate.find_by_id(id)
        }

        fn mode_of(&self, id: &str, now: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
            self.delegate.mode_of(id, now)
        }

        fn agent_label_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
            self.delegate.agent_label_by_id(id)
        }

        fn touch_if_active(&self, _id: &str, _at: OffsetDateTime) -> Result<bool, StoreError> {
            self.touch_calls.fetch_add(1, Ordering::SeqCst);
            Ok(false)
        }

        fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
            self.delegate.revoke(id, at)
        }

        fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
            self.delegate.all()
        }
    }

    struct MovableClock(Arc<Mutex<OffsetDateTime>>);

    impl Clock for MovableClock {
        fn now(&self) -> OffsetDateTime {
            *self.0.lock().unwrap()
        }
    }

    /// A clock the test moves forward by writing through the returned handle.
    fn movable_clock(start: OffsetDateTime) -> (Arc<Mutex<OffsetDateTime>>, Arc<dyn Clock>) {
        let now = Arc::new(Mutex::new(start));
        (Arc::clone(&now), Arc::new(MovableClock(now)))
    }

    fn start() -> OffsetDateTime {
        // Kotlin `Instant.fromEpochMilliseconds(1_700_000_000_000)`.
        OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap()
    }

    fn service_over(
        tokens: Arc<dyn ApiTokenRepository>,
        hasher: Arc<Sha256Hasher>,
        clock: Arc<dyn Clock>,
    ) -> ApiTokenService {
        ApiTokenService::new(Arc::new(FixedMinter), hasher, tokens, clock)
    }

    #[test]
    fn mint_then_authenticate_resolves_to_agent_and_stamps_last_used_to_the_clock()
    -> Result<(), StoreError> {
        let t0 = start();
        let (now, clock) = movable_clock(t0);
        let tokens = Arc::new(FakeTokens::default());
        let service = service_over(tokens, Arc::new(Sha256Hasher::default()), clock);
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        *now.lock().unwrap() = t0 + HOUR;
        let principal = service.authenticate(&minted.plaintext)?;
        assert_eq!(
            principal,
            Principal::Agent(Agent {
                token_id: minted.id.clone()
            })
        );
        let listed = service.list()?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].last_used_at, Some(t0 + HOUR));
        Ok(())
    }

    #[test]
    fn a_wrong_secret_resolves_to_anonymous() -> Result<(), StoreError> {
        let (_now, clock) = movable_clock(start());
        let service = service_over(
            Arc::new(FakeTokens::default()),
            Arc::new(Sha256Hasher::default()),
            clock,
        );
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        let last = minted.plaintext.chars().last();
        let kept = &minted.plaintext[..minted.plaintext.len() - 2];
        let wrong = format!("{kept}{}", if last == Some('A') { "BB" } else { "AA" });
        assert_eq!(service.authenticate(&wrong)?, Principal::Anonymous);
        Ok(())
    }

    #[test]
    fn an_unknown_but_well_formed_prefix_resolves_to_anonymous() -> Result<(), StoreError> {
        let (_now, clock) = movable_clock(start());
        let service = service_over(
            Arc::new(FakeTokens::default()),
            Arc::new(Sha256Hasher::default()),
            clock,
        );
        assert_eq!(
            service.authenticate(UNKNOWN_WELL_FORMED)?,
            Principal::Anonymous
        );
        Ok(())
    }

    #[test]
    fn a_revoked_token_resolves_to_anonymous() -> Result<(), StoreError> {
        let (_now, clock) = movable_clock(start());
        let service = service_over(
            Arc::new(FakeTokens::default()),
            Arc::new(Sha256Hasher::default()),
            clock,
        );
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        service.revoke(&minted.id)?;
        assert_eq!(
            service.authenticate(&minted.plaintext)?,
            Principal::Anonymous
        );
        Ok(())
    }

    #[test]
    fn an_expired_token_resolves_to_anonymous_once_the_clock_passes_expires_at()
    -> Result<(), StoreError> {
        let t0 = start();
        let (now, clock) = movable_clock(t0);
        let service = service_over(
            Arc::new(FakeTokens::default()),
            Arc::new(Sha256Hasher::default()),
            clock,
        );
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, Some(HOUR))?;
        assert!(matches!(
            service.authenticate(&minted.plaintext)?,
            Principal::Agent(_)
        ));
        *now.lock().unwrap() = t0 + HOUR * 2;
        assert_eq!(
            service.authenticate(&minted.plaintext)?,
            Principal::Anonymous
        );
        Ok(())
    }

    #[test]
    fn authenticate_routes_success_through_the_conditional_update_a_lost_toctou_race_yields_anonymous()
    -> Result<(), StoreError> {
        let real = Arc::new(FakeTokens::default());
        let racing = Arc::new(RaceLosingRepo {
            delegate: Arc::clone(&real),
            touch_calls: AtomicUsize::new(0),
        });
        let (_now, clock) = movable_clock(start());
        let service = service_over(racing.clone(), Arc::new(Sha256Hasher::default()), clock);

        // The secret verifies and a stale read sees an active row...
        let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
        let stale = real.find_by_id(&minted.id)?.expect("the minted row exists");
        assert_eq!(stale.revoked_at, None);

        // ...but the conditional touch, the linearization point, reports the row was no longer active.
        assert_eq!(
            service.authenticate(&minted.plaintext)?,
            Principal::Anonymous
        );
        assert_eq!(racing.touch_calls.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[test]
    fn verify_runs_exactly_once_for_an_unknown_id() -> Result<(), StoreError> {
        let (_now, clock) = movable_clock(start());
        let hasher = Arc::new(Sha256Hasher::default());
        let service = service_over(Arc::new(FakeTokens::default()), hasher.clone(), clock);
        assert_eq!(
            service.authenticate(UNKNOWN_WELL_FORMED)?,
            Principal::Anonymous
        );
        assert_eq!(hasher.verify_calls.load(Ordering::SeqCst), 1);
        Ok(())
    }
}
