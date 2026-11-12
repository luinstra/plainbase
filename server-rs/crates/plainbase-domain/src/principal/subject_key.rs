//! Port of `server/src/main/kotlin/com/plainbase/domain/principal/SubjectKey.kt`.

use thiserror::Error;

use super::{Agent, Human, Principal};
use crate::kt;

/// The two `require` failures of `SubjectKey`, with the Kotlin messages.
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
    /// Kotlin throws `IllegalArgumentException` from `init`; this returns the error instead.
    // hazard 11: Kotlin throws; domain/discussion/DiscussionCodec.kt:529 contains it as a null actor, returned for a
    // blank part before the call at :530, which therefore cannot throw. The other callers go through `of` below.
    pub fn new(issuer: &str, id: &str) -> Result<Self, SubjectKeyError> {
        // hazard 5: `isBlank` uses the Kotlin whitespace set (U+001C to U+001F count, U+0085 does not).
        if kt::is_blank(issuer) {
            return Err(SubjectKeyError::BlankIssuer);
        }
        if kt::is_blank(id) {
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

    /// Kotlin `SubjectKey.of`. A blank external id or token id makes it fail, as the Kotlin constructor does.
    // hazard 11: Kotlin throws; frameworks/ktor/KtorServer.kt:605-614 contains it as a 500 `internal_error` (REST),
    // and frameworks/mcp/PlainbaseMcpServer.kt:219-226 as an `internal` tool error (MCP, logged at :353). Neither
    // caller, domain/service/PolicyService.kt:151 or frameworks/ktor/GuardedDiscussionFacade.kt:375, catches it.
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
        // hazard 11: the Kotlin test expects a thrown IllegalArgumentException; here the error is a value.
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
        // The `IdentityDigest` assertion is ported in discussion/identity_digest.rs with these same cases.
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
        // No Kotlin test covers these two: Kotlin's `of` throws for both, and this asserts the Err values.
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
