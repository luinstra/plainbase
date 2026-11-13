//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/RootNameColumnAdapter.kt`.

use plainbase_domain::root::{RootName, RootNameError};

/// Repository TEXT stores the validated RootName slug. Decoding reruns slug validation so a corrupt
/// row cannot leak an invalid root name into the domain. No reflection is needed.
pub struct RootNameColumnAdapter;

impl RootNameColumnAdapter {
    // RootName retains the slug and page-id exclusion rules instead of accepting raw TEXT.
    // The checkpoint repository handles corrupt slugs with a warning and empty checkpoint.
    // An uncaught request-path decode failure becomes REST internal_error or MCP internal;
    // keep the typed error for callers to handle. Other callers' handling has not been verified.
    pub fn decode(database_value: &str) -> Result<RootName, RootNameError> {
        RootName::require(database_value)
    }

    pub fn encode(value: &RootName) -> &str {
        value.value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_names_round_trip_as_validated_slugs_and_refuse_corrupt_rows() {
        let root = RootNameColumnAdapter::decode("notes-2").unwrap();
        assert_eq!(RootNameColumnAdapter::encode(&root), "notes-2");
        assert_eq!(
            RootNameColumnAdapter::decode(RootNameColumnAdapter::encode(&root)).unwrap(),
            root,
        );
        for invalid in [
            "",
            "p",
            "INVALID/",
            "notes ",
            "a--b",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert_eq!(
                RootNameColumnAdapter::decode(invalid),
                Err(RootNameError::Invalid {
                    raw: invalid.to_owned()
                }),
            );
        }
    }
}
