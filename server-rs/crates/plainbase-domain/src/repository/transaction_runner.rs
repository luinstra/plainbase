//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/TransactionRunner.kt`.
//!
//! [`UnitOfWork`] and [`StoreError`] have no Kotlin counterpart. Kotlin repositories join an open transaction through
//! the driver's thread-local connection; here the runner hands its body repositories bound to the transaction.

use std::error::Error;

use crate::principal::CredentialError;
use crate::repository::{RoleRepository, SessionRepository, SetupTokenRepository, UserRepository};

/// The repositories a transaction body may use, each bound to the one open transaction. The list is fixed: these four
/// are the only repositories any transaction body calls, and adding one is a deliberate change to this trait and every
/// implementation of it.
///
/// A view over a rusqlite connection is not `Sync` (the connection is only `Send`), so the four joinable traits have no
/// `Send + Sync` supertraits and a long-lived holder writes `Arc<dyn UserRepository + Send + Sync>`. A
/// `&dyn UnitOfWork` is not `Send`, so a transaction cannot leave the thread that opened it, and a body cannot keep a
/// bound repository past its own return.
// Unlike the JVM driver's thread-local connection, which joins every statement on the thread, only the
// repositories this scope hands out join the transaction; a bare repository called inside a body does not.
pub trait UnitOfWork {
    fn users(&self) -> &dyn UserRepository;
    fn roles(&self) -> &dyn RoleRepository;
    fn setup_tokens(&self) -> &dyn SetupTokenRepository;
    fn sessions(&self) -> &dyn SessionRepository;
}

/// A transaction body as [`TransactionRunner::run`] receives it: returns true to commit.
pub type TransactionBody<'a> = Box<dyn FnOnce(&dyn UnitOfWork) -> bool + 'a>;

/// Port for running several repository writes in ONE atomic database transaction. The first-admin bootstrap must mark
/// the token used, insert the user and grant ADMIN as a single unit (a user inserted while the token stays unmarked is
/// impossible), which a framework-free service expresses only through a port.
///
/// The store opens every transaction with `BEGIN IMMEDIATE`, so the write lock is held from the first statement. Keep
/// password hashing, file IO, git and network calls outside the body.
pub trait TransactionRunner: Send + Sync {
    /// Opens a transaction, calls `body` once with repositories bound to it, then commits if `body` returned true and
    /// rolls back otherwise. A panicking body rolls back during unwinding and the panic continues. Same-thread nesting
    /// or reentry through a captured bare repository or self-transacting port returns `Err`, rather than joining.
    /// The store clears its same-thread guard on every exit, including unwind. `Err` means reentry was refused or
    /// begin, commit or rollback failed. Callers use `in_transaction` on `dyn TransactionRunner`.
    fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError>;
}

impl dyn TransactionRunner + '_ {
    /// Runs `body` inside one transaction and returns its result. `Ok` commits, early outcome returns included. `Err`
    /// rolls the whole transaction back and is returned unchanged. A begin, commit or rollback failure becomes `E`
    /// through `From<StoreError>`, and a failed rollback replaces the body's error. A runner that reports success
    /// without calling the body also returns a store error.
    pub fn in_transaction<T, E: From<StoreError>>(
        &self,
        body: impl FnOnce(&dyn UnitOfWork) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut outcome = None;
        let ended = self.run(Box::new(|uow| {
            let result = body(uow);
            let commit = result.is_ok();
            outcome = Some(result);
            commit
        }));
        match (outcome, ended) {
            (Some(Ok(value)), Ok(())) => Ok(value),
            (Some(Err(failure)), Ok(())) => Err(failure),
            // SQLDelight 2.3.2 `transactionWithWrapper` lets a throwing ROLLBACK escape and replace the
            // body's throwable (seen in its bytecode), so when the rollback also fails, a duplicate username reaches
            // the caller as the store failure (a 500), not as `DuplicateUsername`. This arm keeps that.
            (_, Err(failure)) => Err(failure.into()),
            (None, Ok(())) => Err(StoreError::new(
                "TransactionRunner::run returned without calling its body",
            )
            .into()),
        }
    }
}

/// An app-database failure that no caller handles as an outcome: a lock still busy after the busy budget, an IO error,
/// an unreadable row. Kotlin lets these escape as unchecked SQL exceptions. The credential services also return a
/// [`CredentialError`] through it, which reaches the same catch-all.
// The HTTP layer answers with 500 `internal_error`, MCP with an `internal` tool error, and the admin CLI
// with `admin: unexpected failure`, matching the JVM server's handling of unchecked SQL exceptions.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct StoreError {
    message: String,
    #[source]
    source: Option<Box<dyn Error + Send + Sync>>,
}

impl StoreError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source: None,
        }
    }

    pub fn caused_by(
        message: impl Into<String>,
        source: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            message: message.into(),
            source: Some(Box::new(source)),
        }
    }

    // Not a `From` impl: a second conversion into `StoreError` leaves the store's `?` closures with an
    // ambiguous error type.
    pub fn credential(failure: CredentialError) -> Self {
        Self::caused_by("a credential primitive failed", failure)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use time::OffsetDateTime;

    use super::*;
    use crate::repository::SessionRow;

    /// A session repository that records whose sessions were revoked. Held as a long-lived repository is, behind
    /// `Arc<dyn SessionRepository + Send + Sync>`.
    #[derive(Default)]
    struct RecordingSessions {
        revoked: Mutex<Vec<String>>,
    }

    impl SessionRepository for RecordingSessions {
        fn insert(&self, _: SessionRow) -> Result<(), StoreError> {
            Ok(())
        }
        fn find_by_token_hash(&self, _: &[u8]) -> Result<Option<SessionRow>, StoreError> {
            Ok(None)
        }
        fn touch_if_active(
            &self,
            _: &[u8],
            _: OffsetDateTime,
            _: Duration,
        ) -> Result<bool, StoreError> {
            Ok(false)
        }
        fn revoke_by_token_hash(&self, _: &[u8], _: OffsetDateTime) -> Result<(), StoreError> {
            Ok(())
        }
        fn revoke_all_for_user(&self, user_id: &str, _: OffsetDateTime) -> Result<(), StoreError> {
            self.revoked.lock().unwrap().push(user_id.into());
            Ok(())
        }
        fn prune(&self, _: OffsetDateTime) -> Result<(), StoreError> {
            Ok(())
        }
    }

    /// A scope whose only live repository is `sessions`.
    struct StubScope(Arc<dyn SessionRepository + Send + Sync>);

    impl UnitOfWork for StubScope {
        fn users(&self) -> &dyn UserRepository {
            panic!("the runner tests touch only sessions")
        }
        fn roles(&self) -> &dyn RoleRepository {
            panic!("the runner tests touch only sessions")
        }
        fn setup_tokens(&self) -> &dyn SetupTokenRepository {
            panic!("the runner tests touch only sessions")
        }
        fn sessions(&self) -> &dyn SessionRepository {
            &*self.0
        }
    }

    /// Records each commit decision; `fail` makes BEGIN or the end of the transaction fail.
    struct StubRunner {
        fail: Option<&'static str>,
        scope: StubScope,
        decisions: Mutex<Vec<bool>>,
    }

    impl TransactionRunner for StubRunner {
        fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
            if self.fail == Some("begin") {
                return Err(StoreError::new("database is locked"));
            }
            if self.fail == Some("missing body") {
                return Ok(());
            }
            let commit = body(&self.scope);
            self.decisions.lock().unwrap().push(commit);
            match self.fail {
                Some("end") => Err(StoreError::new("disk I/O error")),
                _ => Ok(()),
            }
        }
    }

    #[derive(Debug, PartialEq)]
    enum Failure {
        Outcome,
        Store(String),
    }

    impl From<StoreError> for Failure {
        fn from(failure: StoreError) -> Self {
            Failure::Store(failure.to_string())
        }
    }

    fn runner(fail: Option<&'static str>, sessions: Arc<RecordingSessions>) -> StubRunner {
        StubRunner {
            fail,
            scope: StubScope(sessions),
            decisions: Mutex::default(),
        }
    }

    #[test]
    fn ok_commits_and_err_rolls_back_with_the_error_unchanged() {
        let stub = runner(None, Arc::default());
        let tx: &dyn TransactionRunner = &stub;
        assert_eq!(tx.in_transaction(|_| Ok::<_, Failure>(7)), Ok(7));
        assert_eq!(
            tx.in_transaction(|_| Err::<(), _>(Failure::Outcome)),
            Err(Failure::Outcome)
        );
        assert_eq!(*stub.decisions.lock().unwrap(), [true, false]);
    }

    #[test]
    fn a_failed_begin_skips_the_body_and_converts_the_store_error() {
        let stub = runner(Some("begin"), Arc::default());
        let tx: &dyn TransactionRunner = &stub;
        let mut called = false;
        let result = tx.in_transaction(|_| {
            called = true;
            Ok::<_, Failure>(())
        });
        assert_eq!(result, Err(Failure::Store("database is locked".into())));
        assert!(!called);
    }

    #[test]
    fn a_runner_that_skips_its_body_returns_a_store_error() {
        let stub = runner(Some("missing body"), Arc::default());
        let tx: &dyn TransactionRunner = &stub;
        assert_eq!(
            tx.in_transaction(|_| Ok::<_, Failure>(7)),
            Err(Failure::Store(
                "TransactionRunner::run returned without calling its body".into()
            ))
        );
    }

    #[test]
    fn a_failed_end_of_transaction_replaces_both_the_value_and_the_body_error() {
        let stub = runner(Some("end"), Arc::default());
        let tx: &dyn TransactionRunner = &stub;
        assert_eq!(
            tx.in_transaction(|_| Ok::<_, Failure>(7)),
            Err(Failure::Store("disk I/O error".into()))
        );
        assert_eq!(
            tx.in_transaction(|_| Err::<(), _>(Failure::Outcome)),
            Err(Failure::Store("disk I/O error".into()))
        );
    }

    /// Fault injection under a unit of work: wraps any runner and hands the body a scope whose session revoke fails.
    struct FailingRevoke<'r>(&'r dyn TransactionRunner);

    impl TransactionRunner for FailingRevoke<'_> {
        fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
            self.0.run(Box::new(|uow| body(&FailingRevokeScope(uow))))
        }
    }

    struct FailingRevokeScope<'a>(&'a dyn UnitOfWork);

    impl UnitOfWork for FailingRevokeScope<'_> {
        fn users(&self) -> &dyn UserRepository {
            self.0.users()
        }
        fn roles(&self) -> &dyn RoleRepository {
            self.0.roles()
        }
        fn setup_tokens(&self) -> &dyn SetupTokenRepository {
            self.0.setup_tokens()
        }
        fn sessions(&self) -> &dyn SessionRepository {
            self
        }
    }

    impl SessionRepository for FailingRevokeScope<'_> {
        fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
            self.0.sessions().insert(row)
        }
        fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
            self.0.sessions().find_by_token_hash(token_hash)
        }
        fn touch_if_active(
            &self,
            token_hash: &[u8],
            now: OffsetDateTime,
            idle_ttl: Duration,
        ) -> Result<bool, StoreError> {
            self.0.sessions().touch_if_active(token_hash, now, idle_ttl)
        }
        fn revoke_by_token_hash(
            &self,
            token_hash: &[u8],
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.0.sessions().revoke_by_token_hash(token_hash, at)
        }
        fn revoke_all_for_user(&self, _: &str, _: OffsetDateTime) -> Result<(), StoreError> {
            Err(StoreError::new("injected revoke failure"))
        }
        fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
            self.0.sessions().prune(now)
        }
    }

    #[test]
    fn a_body_writes_through_the_scope_and_a_decorating_runner_can_fail_it() {
        let sessions = Arc::new(RecordingSessions::default());
        let stub = runner(None, Arc::clone(&sessions));
        let at = OffsetDateTime::UNIX_EPOCH;
        let plain: &dyn TransactionRunner = &stub;
        plain
            .in_transaction(|uow| uow.sessions().revoke_all_for_user("u1", at))
            .unwrap();

        let failing = FailingRevoke(&stub);
        let decorated: &dyn TransactionRunner = &failing;
        let result = decorated.in_transaction(|uow| uow.sessions().revoke_all_for_user("u2", at));
        assert_eq!(result.unwrap_err().to_string(), "injected revoke failure");
        assert_eq!(*sessions.revoked.lock().unwrap(), ["u1"]);
        assert_eq!(*stub.decisions.lock().unwrap(), [true, false]);
    }

    #[test]
    fn store_error_displays_its_message_and_keeps_its_source() {
        let failure = StoreError::caused_by("insert failed", std::fmt::Error);
        assert_eq!(failure.to_string(), "insert failed");
        assert!(failure.source().is_some());
        assert!(StoreError::new("x").source().is_none());
    }
}
