//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/RestJson.kt`.

//! The shared DTO serializer convention keeps nullable fields present and encodes defaults.
//! Use serde derives without `skip_serializing_if` except where Kotlin explicitly overrides encoding.
//! Use `deny_unknown_fields` for the default strict decoding; request JSON trees belong to `json_tree`.
//! No serializer wrapper is needed: serde_json's compact struct encoding provides these settings.

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Defaults {
        #[serde(default)]
        nullable: Option<String>,
        #[serde(default)]
        enabled: bool,
    }

    #[test]
    fn explicit_nulls_and_encoded_defaults_match_rest_json() {
        #[derive(Serialize, Deserialize)]
        struct NullableDefault {
            #[serde(default)]
            comment: Option<String>,
        }
        // JVM RestJson decodes an omitted nullable default and re-encodes it as a present null.
        let nullable_default: NullableDefault = serde_json::from_str("{}").unwrap();
        assert_eq!(
            serde_json::to_string(&nullable_default).unwrap(),
            r#"{"comment":null}"#
        );
        let value: Defaults = serde_json::from_str("{}").unwrap();
        assert_eq!(
            value,
            Defaults {
                nullable: None,
                enabled: false
            }
        );
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            r#"{"nullable":null,"enabled":false}"#
        );
        assert_eq!(
            serde_json::from_str::<Defaults>(r#"{"nullable":null,"enabled":false}"#).unwrap(),
            value
        );
        assert!(serde_json::from_str::<Defaults>(r#"{"unknown":false}"#).is_err());
    }
}
