//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ProposalAuthorLabeler.kt`.

use std::sync::Arc;

use crate::principal::Principal;
use crate::repository::{ApiTokenRepository, UserRepository};
use crate::service::{ProposalAuthor, ServiceError};

const AGENT_ISSUER: &str = "agent";
const BUILTIN_ISSUER: &str = "builtin";
const ANONYMOUS_ISSUER: &str = "anonymous";
const ANONYMOUS_EXTERNAL_ID: &str = "local";
const ANONYMOUS_LABEL: &str = "anonymous";

/// Resolves the snapshot author attribution `(issuer, external id, label)` for a [`Principal`] at propose time.
///
/// `Principal` carries no display label, so the label is resolved here from the token or user row and snapshotted into
/// the proposal. Authorship then survives a later token or user deletion: a read-time resolve would lose it.
///
/// - Agent: `(agent, token id, the token's agent label, or the token id)`.
/// - Builtin human: `(issuer, external id, the user's display name, or the external id)`.
/// - Proxy human: `(issuer, external id, external id)`. There is no local users row.
/// - Anonymous: `("anonymous", "local", "anonymous")`, the off-mode arm (`auth.mode=off` only). Its NOT NULL columns get
///   a synthetic value, consistent with the audit row's `kind="anonymous"`, never a real NULL.
pub struct ProposalAuthorLabeler {
    tokens: Arc<dyn ApiTokenRepository>,
    users: Arc<dyn UserRepository + Send + Sync>,
}

impl std::fmt::Debug for ProposalAuthorLabeler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProposalAuthorLabeler")
            .finish_non_exhaustive()
    }
}

impl ProposalAuthorLabeler {
    pub fn new(
        tokens: Arc<dyn ApiTokenRepository>,
        users: Arc<dyn UserRepository + Send + Sync>,
    ) -> Self {
        Self { tokens, users }
    }

    // hazard 11: Kotlin throws a repository failure out of `resolve`. Its callers have no catch around it:
    // GuardedProposalFacade.kt:145, :191, :199 and :224 call it directly, GuardedDiscussionFacade.kt:369 through
    // `author` (:192, :257, :284), and GuardedMutatingFacade.kt:317 through `agentCommitIdentity` (:208, :428). So it
    // reaches the edge's catch-all 500 as `Internal`.
    pub fn resolve(&self, principal: &Principal) -> Result<ProposalAuthor, ServiceError> {
        Ok(match principal {
            Principal::Agent(agent) => ProposalAuthor {
                issuer: AGENT_ISSUER.to_owned(),
                external_id: agent.token_id.clone(),
                // A narrow label-only lookup: this non-auth attribution path never loads the token's at-rest secret hash.
                label: self
                    .tokens
                    .agent_label_by_id(&agent.token_id)?
                    .unwrap_or_else(|| agent.token_id.clone()),
            },
            Principal::Human(human) => ProposalAuthor {
                issuer: human.issuer.clone(),
                external_id: human.external_id.clone(),
                label: if human.issuer == BUILTIN_ISSUER {
                    // A narrow label-only lookup: never loads the user's at-rest password hash.
                    self.users
                        .display_name_by_id(&human.external_id)?
                        .unwrap_or_else(|| human.external_id.clone())
                } else {
                    human.external_id.clone()
                },
            },
            Principal::Anonymous => ProposalAuthor {
                issuer: ANONYMOUS_ISSUER.to_owned(),
                external_id: ANONYMOUS_EXTERNAL_ID.to_owned(),
                label: ANONYMOUS_LABEL.to_owned(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use time::OffsetDateTime;

    use super::*;
    use crate::principal::{Agent, Human};
    use crate::repository::{
        AgentMode, ApiTokenMeta, ApiTokenRow, StoreError, UserInsertError, UserMeta, UserRow,
    };

    /// Records every call, as a strict mock does. An unscripted method answers `None`, and the test asserts on the log.
    #[derive(Default)]
    struct FakeTokens {
        label: Option<String>,
        calls: Mutex<Vec<(&'static str, String)>>,
    }

    impl ApiTokenRepository for FakeTokens {
        fn insert(&self, _row: ApiTokenRow) -> Result<(), StoreError> {
            panic!("unexpected call: insert")
        }

        fn find_by_id(&self, _id: &str) -> Result<Option<ApiTokenRow>, StoreError> {
            self.calls
                .lock()
                .unwrap()
                .push(("find_by_id", _id.to_owned()));
            Ok(None)
        }

        fn mode_of(
            &self,
            _id: &str,
            _now: OffsetDateTime,
        ) -> Result<Option<AgentMode>, StoreError> {
            panic!("unexpected call: mode_of")
        }

        fn agent_label_by_id(&self, _id: &str) -> Result<Option<String>, StoreError> {
            self.calls
                .lock()
                .unwrap()
                .push(("agent_label_by_id", _id.to_owned()));
            Ok(self.label.clone())
        }

        fn touch_if_active(&self, _id: &str, _at: OffsetDateTime) -> Result<bool, StoreError> {
            panic!("unexpected call: touch_if_active")
        }

        fn revoke(&self, _id: &str, _at: OffsetDateTime) -> Result<(), StoreError> {
            panic!("unexpected call: revoke")
        }

        fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
            panic!("unexpected call: all")
        }
    }

    #[derive(Default)]
    struct FakeUsers {
        display_name: Option<String>,
        calls: Mutex<Vec<(&'static str, String)>>,
    }

    impl UserRepository for FakeUsers {
        fn insert(&self, _row: UserRow) -> Result<(), UserInsertError> {
            panic!("unexpected call: insert")
        }

        fn find_by_username(&self, _username: &str) -> Result<Option<UserRow>, StoreError> {
            panic!("unexpected call: find_by_username")
        }

        fn find_by_id(&self, _id: &str) -> Result<Option<UserRow>, StoreError> {
            self.calls
                .lock()
                .unwrap()
                .push(("find_by_id", _id.to_owned()));
            Ok(None)
        }

        fn display_name_by_id(&self, _id: &str) -> Result<Option<String>, StoreError> {
            self.calls
                .lock()
                .unwrap()
                .push(("display_name_by_id", _id.to_owned()));
            Ok(self.display_name.clone())
        }

        fn set_password_hash(
            &self,
            _id: &str,
            _hash: &str,
            _at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            panic!("unexpected call: set_password_hash")
        }

        fn set_disabled(
            &self,
            _id: &str,
            _disabled: bool,
            _at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            panic!("unexpected call: set_disabled")
        }

        fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
            panic!("unexpected call: all")
        }

        fn count_enabled_admins(&self) -> Result<i64, StoreError> {
            panic!("unexpected call: count_enabled_admins")
        }
    }

    fn labeler(tokens: &Arc<FakeTokens>, users: &Arc<FakeUsers>) -> ProposalAuthorLabeler {
        ProposalAuthorLabeler::new(tokens.clone(), users.clone())
    }

    #[test]
    fn builtin_human_label_resolves_via_the_narrow_display_name_by_id_never_find_by_id_no_credential_hash_load()
     {
        let tokens = Arc::new(FakeTokens::default());
        let users = Arc::new(FakeUsers {
            display_name: Some("Alice".to_owned()),
            ..FakeUsers::default()
        });

        let author = labeler(&tokens, &users)
            .resolve(&Principal::Human(Human {
                issuer: "builtin".to_owned(),
                external_id: "u1".to_owned(),
            }))
            .expect("the fake answers");

        assert_eq!(
            author,
            ProposalAuthor {
                issuer: "builtin".to_owned(),
                external_id: "u1".to_owned(),
                label: "Alice".to_owned(),
            }
        );
        assert_eq!(
            *users.calls.lock().unwrap(),
            [("display_name_by_id", "u1".to_owned())]
        );
        assert!(tokens.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn builtin_human_with_no_display_name_falls_back_to_external_id() {
        let tokens = Arc::new(FakeTokens::default());
        let users = Arc::new(FakeUsers::default());

        let author = labeler(&tokens, &users)
            .resolve(&Principal::Human(Human {
                issuer: "builtin".to_owned(),
                external_id: "u2".to_owned(),
            }))
            .expect("the fake answers");

        assert_eq!(author.label, "u2");
        assert_eq!(
            *users.calls.lock().unwrap(),
            [("display_name_by_id", "u2".to_owned())]
        );
    }

    #[test]
    fn proxy_human_non_builtin_issuer_labels_with_external_id_and_touches_no_repository() {
        let tokens = Arc::new(FakeTokens::default());
        let users = Arc::new(FakeUsers::default());

        let author = labeler(&tokens, &users)
            .resolve(&Principal::Human(Human {
                issuer: "proxy".to_owned(),
                external_id: "ext@example.com".to_owned(),
            }))
            .expect("the fake answers");

        assert_eq!(author.label, "ext@example.com");
        assert!(users.calls.lock().unwrap().is_empty());
        assert!(tokens.calls.lock().unwrap().is_empty());
    }

    // Not in the Kotlin suite: the agent and anonymous arms have no Kotlin test of their own.
    #[test]
    fn agent_label_comes_from_the_token_or_its_id_and_anonymous_is_the_synthetic_triple() {
        let users = Arc::new(FakeUsers::default());
        let labelled = Arc::new(FakeTokens {
            label: Some("ci-bot".to_owned()),
            ..FakeTokens::default()
        });
        let agent = Principal::Agent(Agent {
            token_id: "pb_abc".to_owned(),
        });

        let author = labeler(&labelled, &users)
            .resolve(&agent)
            .expect("the fake answers");
        assert_eq!(
            author,
            ProposalAuthor {
                issuer: "agent".to_owned(),
                external_id: "pb_abc".to_owned(),
                label: "ci-bot".to_owned(),
            }
        );

        assert_eq!(
            *labelled.calls.lock().unwrap(),
            [("agent_label_by_id", "pb_abc".to_owned())]
        );

        let unlabelled = Arc::new(FakeTokens::default());
        let author = labeler(&unlabelled, &users)
            .resolve(&agent)
            .expect("the fake answers");
        assert_eq!(author.label, "pb_abc");

        let author = labeler(&unlabelled, &users)
            .resolve(&Principal::Anonymous)
            .expect("the fake answers");
        assert_eq!(
            author,
            ProposalAuthor {
                issuer: "anonymous".to_owned(),
                external_id: "local".to_owned(),
                label: "anonymous".to_owned(),
            }
        );
        assert!(users.calls.lock().unwrap().is_empty());
    }
}
