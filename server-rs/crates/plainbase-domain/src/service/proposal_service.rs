//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ProposalService.kt`.
//! Only `synthetic_email` is here so far; the rest of `ProposalService` is a later unit.

/// A deterministic, non-routable synthetic git email for an issuer and externalId pair. Git requires an email, and
/// there is no real one for an agent token or a proxy subject. The pinned form `<externalId>@<issuer>.plainbase.local`
/// lets the git-attribution test assert it. The builtin human externalId is the GENERATED user id, not the username.
pub fn synthetic_email(issuer: &str, external_id: &str) -> String {
    format!("{external_id}@{issuer}.plainbase.local")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite. The template has no branch: an empty part stays empty, and non-ASCII text is copied
    // unchanged.
    #[test]
    fn synthetic_email_is_the_pinned_template_for_empty_and_non_ascii_parts() {
        assert_eq!(synthetic_email("", ""), "@.plainbase.local");
        assert_eq!(
            synthetic_email("builtin", "\u{00E9}"),
            "\u{00E9}@builtin.plainbase.local"
        );
    }
}
