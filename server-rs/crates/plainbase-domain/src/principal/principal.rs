//! Port of `server/src/main/kotlin/com/plainbase/domain/principal/Principal.kt`.

/// Who is making a request. Identity only: human privilege comes from the role table keyed on `(issuer, external_id)`,
/// agent privilege from token mode. Neither is carried here, so a frontmatter or header claim is never a permission input.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Principal {
    Human(Human),
    Agent(Agent),
    /// No credential presented. Makes the authorization check total without a null branch.
    Anonymous,
}

/// A built-in or proxy-asserted human. `issuer` and `external_id` name the source and the user (for example
/// `builtin` and a user id, or `proxy` and an SSO subject), the key the role table uses.
///
/// The `(issuer, externalId)` pair rides from day one so SSO is an addition, not a migration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Human {
    pub issuer: String,
    pub external_id: String,
}

/// An app-issued agent token. `token_id` is the public `pb_<id>_` prefix, never the secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Agent {
    pub token_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sealed_hierarchy_exhausts_human_agent_anonymous_a_when_needs_no_else() {
        let principals = [
            Principal::Human(Human {
                issuer: "builtin".to_owned(),
                external_id: "u1".to_owned(),
            }),
            Principal::Agent(Agent {
                token_id: "pb_abc".to_owned(),
            }),
            Principal::Anonymous,
        ];
        // No wildcard arm: adding a variant must fail to compile here.
        let labels: Vec<String> = principals
            .iter()
            .map(|p| match p {
                Principal::Human(h) => format!("human:{}/{}", h.issuer, h.external_id),
                Principal::Agent(a) => format!("agent:{}", a.token_id),
                Principal::Anonymous => "anonymous".to_owned(),
            })
            .collect();
        assert_eq!(labels, ["human:builtin/u1", "agent:pb_abc", "anonymous"]);
    }

    #[test]
    fn human_carries_non_null_issuer_external_id_and_has_value_equality() {
        let human = |issuer: &str| Human {
            issuer: issuer.to_owned(),
            external_id: "u1".to_owned(),
        };
        assert_eq!(human("builtin"), human("builtin"));
        assert_ne!(human("builtin"), human("proxy"));
    }
}
