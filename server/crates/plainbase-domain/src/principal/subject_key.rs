//! The non-blank `(issuer, id)` key that identifies a subject.

use thiserror::Error;

use super::{Agent, Human, Principal};
use crate::compat;

/// Why a `SubjectKey` could not be built. The messages keep Plainbase 0.7's wording.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SubjectKeyError {
    #[error("issuer must not be blank")]
    BlankIssuer,
    #[error("id must not be blank")]
    BlankId,
}

/// The `(issuer, id)` key that identifies a subject. Both parts are non-blank.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SubjectKey {
    issuer: String,
    id: String,
}

impl SubjectKey {
    /// Refuses a blank issuer or id.
    pub fn new(issuer: &str, id: &str) -> Result<Self, SubjectKeyError> {
        // The `compat` whitespace set: U+001C to U+001F count as blank, U+0085 does not.
        if compat::is_blank(issuer) {
            return Err(SubjectKeyError::BlankIssuer);
        }
        if compat::is_blank(id) {
            return Err(SubjectKeyError::BlankId);
        }
        Ok(Self {
            issuer: issuer.to_owned(),
            id: id.to_owned(),
        })
    }

    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The key for `principal`. A blank external id or token id makes it fail, as [`SubjectKey::new`] does.
    // PolicyService and the guarded discussion facade propagate failures to the HTTP 500 `internal_error`
    // or MCP `internal` tool-error handler, which also logs the failure.
    pub fn of(principal: &Principal) -> Result<Self, SubjectKeyError> {
        match principal {
            Principal::Human(Human {
                issuer,
                external_id,
            }) => Self::new(issuer, external_id),
            Principal::Agent(Agent { token_id }) => Self::new("agent", token_id),
            Principal::Anonymous => Ok(Self {
                issuer: "anonymous".to_owned(),
                id: "local".to_owned(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_key_rejects_blank_issuer_and_id() {
        assert_eq!(
            SubjectKey::new(" ", "user-1"),
            Err(SubjectKeyError::BlankIssuer)
        );
        assert_eq!(SubjectKey::new("issuer", ""), Err(SubjectKeyError::BlankId));
    }

    #[test]
    fn subject_conversion_matches_persisted_discussion_digests() {
        let owner = Principal::Human(Human {
            issuer: "builtin".to_owned(),
            external_id: "owner".to_owned(),
        });
        assert_eq!(
            SubjectKey::of(&owner).unwrap(),
            SubjectKey::new("builtin", "owner").unwrap()
        );
        let token = Principal::Agent(Agent {
            token_id: "token".to_owned(),
        });
        assert_eq!(
            SubjectKey::of(&token).unwrap(),
            SubjectKey::new("agent", "token").unwrap()
        );
        assert_eq!(
            SubjectKey::of(&Principal::Anonymous).unwrap(),
            SubjectKey::new("anonymous", "local").unwrap()
        );
    }

    #[test]
    fn principal_keys_match_persisted_identity_digests() {
        // The `IdentityDigest` assertion lives in discussion/identity_digest.rs with these same cases.
        let cases = [
            (
                Principal::Human(Human {
                    issuer: "builtin".to_owned(),
                    external_id: "u-1".to_owned(),
                }),
                SubjectKey::new("builtin", "u-1").unwrap(),
            ),
            (
                Principal::Agent(Agent {
                    token_id: "token-1".to_owned(),
                }),
                SubjectKey::new("agent", "token-1").unwrap(),
            ),
            (
                Principal::Anonymous,
                SubjectKey::new("anonymous", "local").unwrap(),
            ),
        ];
        for (principal, persisted) in &cases {
            assert_eq!(*persisted, SubjectKey::of(principal).unwrap());
        }
    }

    #[test]
    fn of_rejects_blank_human_issuer_and_blank_agent_token_id() {
        let blank_issuer = Principal::Human(Human {
            issuer: " ".to_owned(),
            external_id: "u1".to_owned(),
        });
        assert_eq!(
            SubjectKey::of(&blank_issuer),
            Err(SubjectKeyError::BlankIssuer)
        );
        let blank_agent = Principal::Agent(Agent {
            token_id: " ".to_owned(),
        });
        assert_eq!(SubjectKey::of(&blank_agent), Err(SubjectKeyError::BlankId));
    }
}
