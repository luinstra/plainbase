//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/dto/AuthDtos.kt`.
//!
//! The auth wire shapes (login, session, setup, reset, change, admin user CRUD, and the admin token, audit and role
//! management shapes). Requests decode through the shared field-table decoder and responses encode through the
//! `RestJson` convention, like every REST DTO, never through a framework's content negotiation. List and read
//! responses never carry a plaintext password, hash or token: the only secret on the wire is a one-time minted token
//! that a create or reset response returns once.

use serde::Serialize;

use crate::{DecodedFields, JsonText, RequestDto, RequestField};

/// `POST /api/v1/login` request. The route copies `password` into a zeroable buffer and clears it best-effort after.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LoginRequest {
    pub username: JsonText,
    pub password: JsonText,
}

impl RequestDto for LoginRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("username"),
        RequestField::required("password"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            username: fields.text("username"),
            password: fields.text("password"),
        }
    }
}

/// `POST /api/v1/login` success response: the CSRF token (base64url). The session itself rides the `pb_session` cookie.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct LoginResponse {
    pub csrf_token: String,
}

/// `GET /api/v1/session` response: the current auth state and a fresh CSRF token (the cookie-mode session synchronizer
/// token, or the proxy double-submit token). `auth_mode` (`"builtin"`, `"proxy"` or `"off"`) lets the SPA hide
/// builtin-only panels (user CRUD) in proxy mode. The server stays authoritative and still refuses the builtin-only
/// routes; this only drives the UI hint.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct SessionResponse {
    pub authenticated: bool,
    pub username: Option<String>,
    pub csrf_token: Option<String>,
    pub auth_mode: String,
}

/// `POST /api/v1/setup/consume` request: a bootstrap token and the first admin's chosen credentials.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SetupConsumeRequest {
    pub token: JsonText,
    pub username: JsonText,
    pub password: JsonText,
}

impl RequestDto for SetupConsumeRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("token"),
        RequestField::required("username"),
        RequestField::required("password"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            token: fields.text("token"),
            username: fields.text("username"),
            password: fields.text("password"),
        }
    }
}

/// `POST /api/v1/password/reset/consume` request: a reset token and the new password (the token comes from the body
/// only).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResetConsumeRequest {
    pub token: JsonText,
    pub new_password: JsonText,
}

impl RequestDto for ResetConsumeRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("token"),
        RequestField::required("new_password"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            token: fields.text("token"),
            new_password: fields.text("new_password"),
        }
    }
}

/// `POST /api/v1/password/change` request (cookie auth, CSRF-protected): the current and the new password.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangePasswordRequest {
    pub current_password: JsonText,
    pub new_password: JsonText,
}

impl RequestDto for ChangePasswordRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("current_password"),
        RequestField::required("new_password"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            current_password: fields.text("current_password"),
            new_password: fields.text("new_password"),
        }
    }
}

/// `POST /api/v1/admin/users` request. There is no password: the server mints a reset token, conveyed out-of-band.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CreateUserRequest {
    pub username: JsonText,
    pub display_name: Option<JsonText>,
    pub role: JsonText,
}

impl RequestDto for CreateUserRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("username"),
        RequestField::nullable("display_name"),
        RequestField::required("role"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            username: fields.text("username"),
            display_name: fields.nullable("display_name"),
            role: fields.text("role"),
        }
    }
}

/// `POST /api/v1/admin/users` and `.../reset` response: the created or target user id and the one-time reset token the
/// admin conveys out-of-band (returned once, never re-readable). This is the only response carrying a token.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CreatedUserResponse {
    pub id: String,
    pub username: String,
    pub reset_token: String,
}

/// One admin-list user: never a `password_hash` or other secret field (the metadata-only list discipline).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct UserResponse {
    pub id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub disabled: bool,
}

/// `GET /api/v1/admin/users` response.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct UserListResponse {
    pub users: Vec<UserResponse>,
}

/// `POST /api/v1/admin/sessions/revoke` request: revoke all of a target user's sessions (the admin-revoke hook).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionRevokeRequest {
    pub user_id: JsonText,
}

impl RequestDto for SessionRevokeRequest {
    const FIELDS: &'static [RequestField] = &[RequestField::required("user_id")];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            user_id: fields.text("user_id"),
        }
    }
}

/// One API-token row: metadata only, never a `secret_hash` or plaintext (the list discipline). These shapes are
/// manage-gated and the same in every auth mode.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TokenMetaResponse {
    pub id: String,
    pub label: String,
    pub mode: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
}

/// `GET /api/v1/admin/tokens` response.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TokenListResponse {
    pub tokens: Vec<TokenMetaResponse>,
}

/// `POST /api/v1/admin/tokens` request: the label and the agent mode (read-only, propose or commit).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MintTokenRequest {
    pub label: JsonText,
    pub mode: JsonText,
}

impl RequestDto for MintTokenRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("label"),
        RequestField::required("mode"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            label: fields.text("label"),
            mode: fields.text("mode"),
        }
    }
}

/// `POST /api/v1/admin/tokens` response: the minted token's id and the one-time plaintext (returned once).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CreatedTokenResponse {
    pub id: String,
    pub plaintext: String,
}

/// One audit decision row: who, what and the decision (no secret fields).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct AuditEntryResponse {
    pub id: String,
    pub ts: String,
    pub principal_kind: String,
    pub issuer: Option<String>,
    pub external_id: Option<String>,
    pub action: String,
    pub resource: String,
    pub decision: String,
}

/// `GET /api/v1/admin/audit` response.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct AuditListResponse {
    pub entries: Vec<AuditEntryResponse>,
}

/// One subject-to-role row.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct RoleResponse {
    pub issuer: String,
    pub external_id: String,
    pub role: String,
    pub created_at: String,
}

/// `GET /api/v1/admin/roles` response.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct RoleListResponse {
    pub roles: Vec<RoleResponse>,
}

/// `POST /api/v1/admin/roles` request: grant or regrant a role to an `(issuer, external_id)` identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GrantRoleRequest {
    pub issuer: JsonText,
    pub external_id: JsonText,
    pub role: JsonText,
}

impl RequestDto for GrantRoleRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("issuer"),
        RequestField::required("external_id"),
        RequestField::required("role"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            issuer: fields.text("issuer"),
            external_id: fields.text("external_id"),
            role: fields.text("role"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_rest;
    use crate::rest_json::tests::{encoded_tree, jvm_response, wire_golden};

    fn text(value: &str) -> JsonText {
        JsonText::from(value)
    }

    fn encoded(value: &impl Serialize) -> String {
        serde_json::to_string(value).unwrap()
    }

    // Request DTOs have no encoder, so the Kotlin encode half is the JVM's encoding of the same value.
    #[test]
    fn login_request_round_trips_through_rest_json() {
        assert_eq!(
            decode_rest::<LoginRequest>(jvm_response("request.login")).unwrap(),
            LoginRequest {
                username: text("alice"),
                password: text("pw"),
            }
        );
    }

    // Response DTOs have no decoder; the decode half is replaced by the JVM's exact bytes.
    #[test]
    fn login_response_session_response_use_snake_case_csrf_token_and_round_trip() {
        let response = encoded(&LoginResponse {
            csrf_token: "abc".to_owned(),
        });
        assert!(response.contains("csrf_token"));
        assert_eq!(response, jvm_response("loginResponse"));
        let session = encoded(&SessionResponse {
            authenticated: true,
            username: Some("alice".to_owned()),
            csrf_token: Some("abc".to_owned()),
            auth_mode: "builtin".to_owned(),
        });
        assert!(session.contains("auth_mode"));
        assert_eq!(session, jvm_response("sessionResponse.authenticated"));
    }

    #[test]
    fn the_setup_reset_change_admin_dtos_round_trip_with_their_snake_case_wire_fields() {
        assert_eq!(
            decode_rest::<SetupConsumeRequest>(jvm_response("request.setup")).unwrap(),
            SetupConsumeRequest {
                token: text("tok"),
                username: text("alice"),
                password: text("pw"),
            }
        );
        let reset = jvm_response("request.reset");
        assert!(reset.contains("new_password"));
        assert_eq!(
            decode_rest::<ResetConsumeRequest>(reset).unwrap(),
            ResetConsumeRequest {
                token: text("tok"),
                new_password: text("new"),
            }
        );
        let change = jvm_response("request.change");
        assert!(change.contains("current_password") && change.contains("new_password"));
        assert_eq!(
            decode_rest::<ChangePasswordRequest>(change).unwrap(),
            ChangePasswordRequest {
                current_password: text("old"),
                new_password: text("new"),
            }
        );
        assert_eq!(
            decode_rest::<CreateUserRequest>(jvm_response("request.createUser")).unwrap(),
            CreateUserRequest {
                username: text("bob"),
                display_name: Some(text("Bob")),
                role: text("editor"),
            }
        );
    }

    #[test]
    fn the_user_list_create_responses_never_carry_a_password_hash_field() {
        let created = encoded(&CreatedUserResponse {
            id: "u1".to_owned(),
            username: "bob".to_owned(),
            reset_token: "tok".to_owned(),
        });
        assert!(!(created.contains("password") || created.contains("hash")));
        assert_eq!(created, jvm_response("createdUserResponse"));
        let list = encoded(&UserListResponse {
            users: vec![UserResponse {
                id: "u1".to_owned(),
                username: "bob".to_owned(),
                display_name: None,
                disabled: false,
            }],
        });
        assert!(!(list.contains("password") || list.contains("hash")));
        assert_eq!(list, jvm_response("userListResponse.one"));
    }

    #[test]
    fn a_malformed_login_request_body_throws_serialization_exception_the_routes_400_never_500() {
        assert!(decode_rest::<LoginRequest>(r#"{"username":"alice"}"#).is_err());
    }

    const TIME: &str = "2026-06-01T12:00:00Z";
    const TOKEN_ID: &str = "01970000-0000-7000-8000-0000000000b1";

    #[test]
    fn session_response_matches_the_shared_wire_golden() {
        let value = SessionResponse {
            authenticated: false,
            username: None,
            csrf_token: None,
            auth_mode: "builtin".to_owned(),
        };
        assert_eq!(encoded_tree(&value), wire_golden("sessionResponse"));
    }

    #[test]
    fn token_list_response_matches_the_shared_wire_golden() {
        let value = TokenListResponse {
            tokens: vec![TokenMetaResponse {
                id: TOKEN_ID.to_owned(),
                label: "ci-bot".to_owned(),
                mode: "propose".to_owned(),
                created_at: TIME.to_owned(),
                last_used_at: None,
                expires_at: None,
                revoked_at: None,
            }],
        };
        assert_eq!(encoded_tree(&value), wire_golden("tokenListResponse"));
    }

    #[test]
    fn created_token_response_matches_the_shared_wire_golden() {
        let value = CreatedTokenResponse {
            id: TOKEN_ID.to_owned(),
            plaintext: "pb_c2VjcmV0LXRva2Vu".to_owned(),
        };
        assert_eq!(encoded_tree(&value), wire_golden("createdTokenResponse"));
    }

    #[test]
    fn audit_list_response_matches_the_shared_wire_golden() {
        let value = AuditListResponse {
            entries: vec![AuditEntryResponse {
                id: "01970000-0000-7000-8000-0000000000c1".to_owned(),
                ts: TIME.to_owned(),
                principal_kind: "human".to_owned(),
                issuer: None,
                external_id: None,
                action: "page.write".to_owned(),
                resource: "guides/deploy-guide.md".to_owned(),
                decision: "allow".to_owned(),
            }],
        };
        assert_eq!(encoded_tree(&value), wire_golden("auditListResponse"));
    }

    #[test]
    fn role_list_response_matches_the_shared_wire_golden() {
        let value = RoleListResponse {
            roles: vec![RoleResponse {
                issuer: "proxy".to_owned(),
                external_id: "ada@example.com".to_owned(),
                role: "admin".to_owned(),
                created_at: TIME.to_owned(),
            }],
        };
        assert_eq!(encoded_tree(&value), wire_golden("roleListResponse"));
    }

    #[test]
    fn user_list_response_matches_the_shared_wire_golden() {
        let value = UserListResponse {
            users: vec![UserResponse {
                id: "01970000-0000-7000-8000-0000000000d1".to_owned(),
                username: "ada".to_owned(),
                display_name: None,
                disabled: false,
            }],
        };
        assert_eq!(encoded_tree(&value), wire_golden("userListResponse"));
    }
}
