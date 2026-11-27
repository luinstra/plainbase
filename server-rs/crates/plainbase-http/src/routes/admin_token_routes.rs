//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/AdminTokenRoutes.kt`.

use axum::{Router, extract::State, middleware, response::Response, routing::any};
use http::{Method, StatusCode, Uri};
use plainbase_domain::kt;
use plainbase_domain::repository::{AgentMode, ApiTokenMeta, AuditEntry, Role, SubjectRoleRow};
use plainbase_domain::root::ServerTopLevel;
use plainbase_protocol::rest::{
    AuditEntryResponse, AuditListResponse, CreatedTokenResponse, GrantRoleRequest,
    MintTokenRequest, RoleListResponse, RoleResponse, TokenListResponse, TokenMetaResponse,
};
use plainbase_protocol::{ErrorCodes, JsonText, kotlin_instant_text};

use super::admin_route::{
    admin_id, guarded_admin, invalid_admin_query, mutation_principal, restore_admin_uri,
};
use super::auth_routes::{
    AuthCall, AuthResult, AuthRouteError, credential_text, require_non_blank,
};
use super::{
    MalformedQueryComponent, api_not_found, decode_query_component, principal_or_refuse,
    respond_error, respond_no_content, respond_rest,
};
use crate::RouteState;

const DEFAULT_AUDIT_LIMIT: i32 = 100;
const MAX_AUDIT_LIMIT: i32 = 1000;

/// Proxy administrators need the same token, audit and role management as builtin administrators.
/// Mutations require the proxy double-submit token for an ambient proxy identity. The admin facade
/// owns the manage check and audit, and only mint returns token plaintext.
pub fn admin_token_routes() -> Router<RouteState> {
    let api = ServerTopLevel::API;
    Router::new()
        .route(
            &format!("/{api}/v1/admin/tokens"),
            any(api_not_found)
                .get(list_tokens)
                .head(api_not_found)
                .post(mint_token),
        )
        .route(
            &format!("/{api}/v1/admin/tokens/{{id}}/revoke"),
            any(api_not_found).post(revoke_token),
        )
        .route(
            &format!("/{api}/v1/admin/audit"),
            any(api_not_found).get(recent_audit).head(api_not_found),
        )
        .route(
            &format!("/{api}/v1/admin/roles"),
            any(api_not_found)
                .get(list_roles)
                .head(api_not_found)
                .post(grant_role),
        )
        .route_layer(middleware::from_fn(restore_admin_uri))
}

async fn list_tokens(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let headers = call.headers().clone();
    let peer = call.socket_peer();
    call.run(&state, move |services| {
        let principal = principal_or_refuse(services, &headers, &peer)?;
        let result = services.admin().list_tokens(&principal);
        let tokens = guarded_admin(&Method::GET, &uri, result)?;
        Ok(respond_rest(
            &Method::GET,
            StatusCode::OK,
            &TokenListResponse {
                tokens: tokens.into_iter().map(token_dto).collect(),
            },
        )?)
    })
    .await
}

async fn mint_token(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    // Resolve transport and ambient credentials before reading the request body.
    let principal = mutation_principal(&mut call, &state).await?;
    let MintTokenRequest { label, mode } = call.receive().await?;
    call.run(&state, move |services| {
        require_non_blank(&[("label", &label.0)])?;
        let raw_mode = credential_text(&mode.0);
        let Some(mode) = parse_mode(&raw_mode) else {
            return Ok(respond_error(
                &Method::POST,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_AUTH_REQUEST,
                &format!("Unknown token mode: '{raw_mode}'"),
            ));
        };
        let result = services
            .admin()
            .mint_token(&principal, &credential_text(&label.0), mode);
        let created = guarded_admin(&Method::POST, &uri, result)?;
        Ok(respond_rest(
            &Method::POST,
            StatusCode::CREATED,
            &CreatedTokenResponse {
                id: created.id,
                plaintext: created.plaintext,
            },
        )?)
    })
    .await
}

async fn revoke_token(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let origin = call.origin_inputs(&state);
    call.run(&state, move |services| {
        let principal = origin.resolve_mutation(services)?.principal;
        let id = admin_id(&uri)?;
        guarded_admin(
            &Method::POST,
            &uri,
            services.admin().revoke_token(&principal, &id),
        )?;
        Ok(respond_no_content())
    })
    .await
}

async fn recent_audit(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let headers = call.headers().clone();
    let peer = call.socket_peer();
    call.run(&state, move |services| {
        let principal = principal_or_refuse(services, &headers, &peer)?;
        let limit = audit_limit(&uri).map_err(|_| invalid_admin_query(&Method::GET, &uri))?;
        let result = services.admin().recent_audit(&principal, limit);
        let entries = guarded_admin(&Method::GET, &uri, result)?;
        Ok(respond_rest(
            &Method::GET,
            StatusCode::OK,
            &AuditListResponse {
                entries: entries.into_iter().map(audit_dto).collect(),
            },
        )?)
    })
    .await
}

async fn list_roles(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let headers = call.headers().clone();
    let peer = call.socket_peer();
    call.run(&state, move |services| {
        let principal = principal_or_refuse(services, &headers, &peer)?;
        let result = services.admin().list_roles(&principal);
        let roles = guarded_admin(&Method::GET, &uri, result)?;
        Ok(respond_rest(
            &Method::GET,
            StatusCode::OK,
            &RoleListResponse {
                roles: roles.into_iter().map(role_dto).collect(),
            },
        )?)
    })
    .await
}

async fn grant_role(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let principal = mutation_principal(&mut call, &state).await?;
    let GrantRoleRequest {
        issuer,
        external_id,
        role,
    } = call.receive().await?;
    call.run(&state, move |services| {
        require_non_blank(&[("issuer", &issuer.0), ("external_id", &external_id.0)])?;
        let role = role_argument(&role)?;
        let result = services.admin().grant_role(
            &principal,
            &credential_text(&issuer.0),
            &credential_text(&external_id.0),
            role,
        );
        guarded_admin(&Method::POST, &uri, result)?;
        Ok(respond_no_content())
    })
    .await
}

fn audit_limit(uri: &Uri) -> Result<i32, MalformedQueryComponent> {
    let mut groups: Vec<(&str, Option<&str>)> = Vec::new();
    for field in uri.query().unwrap_or_default().split('&').take(1000) {
        let (key, value) = match field.split_once('=') {
            Some((key, value)) => (key, Some(kt::trim(value))),
            None => (field, None),
        };
        let key = kt::trim(key);
        if !decode_query_component(key, false)?.eq_ignore_ascii_case("limit") {
            continue;
        }
        // A bare key establishes the query group's order without supplying a value.
        if let Some((_, first)) = groups
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
        {
            *first = first.or(value);
        } else {
            groups.push((key, value));
        }
    }
    let first = groups.into_iter().find_map(|(_, value)| value);
    let first = first
        .map(|raw| decode_query_component(raw, true))
        .transpose()?;
    Ok(first
        .as_deref()
        .and_then(kt::to_int_or_null)
        .map_or(DEFAULT_AUDIT_LIMIT, |limit| limit.clamp(1, MAX_AUDIT_LIMIT)))
}

fn token_dto(row: ApiTokenMeta) -> TokenMetaResponse {
    TokenMetaResponse {
        id: row.id,
        label: row.agent_label,
        mode: row.mode.name().to_ascii_lowercase(),
        created_at: kotlin_instant_text(row.created_at),
        last_used_at: row.last_used_at.map(kotlin_instant_text),
        expires_at: row.expires_at.map(kotlin_instant_text),
        revoked_at: row.revoked_at.map(kotlin_instant_text),
    }
}

fn audit_dto(row: AuditEntry) -> AuditEntryResponse {
    AuditEntryResponse {
        id: row.id,
        ts: kotlin_instant_text(row.ts),
        principal_kind: row.principal_kind,
        issuer: row.issuer,
        external_id: row.external_id,
        action: row.action,
        resource: row.resource,
        decision: row.decision,
    }
}

fn role_dto(row: SubjectRoleRow) -> RoleResponse {
    RoleResponse {
        issuer: row.issuer,
        external_id: row.external_id,
        role: row.role.name().to_ascii_lowercase(),
        created_at: kotlin_instant_text(row.created_at),
    }
}

fn parse_mode(raw: &str) -> Option<AgentMode> {
    AgentMode::value_of(&kt::uppercase(kt::trim(raw)).replace('-', "_"))
}

fn parse_role(raw: &str) -> Option<Role> {
    let trimmed = kt::trim(raw);
    // The per-character comparison admits both dotted and dotless I. Expansions cannot match.
    let folded = kt::uppercase(trimmed).replace('İ', "I");
    Role::value_of(&folded).filter(|role| trimmed.chars().count() == role.name().len())
}

pub(super) fn role_argument(role: &JsonText) -> Result<Role, AuthRouteError> {
    let raw = credential_text(&role.0);
    parse_role(&raw).ok_or_else(|| {
        AuthRouteError::Refused(Box::new(respond_error(
            &Method::POST,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_AUTH_REQUEST,
            &format!("Unknown role: '{raw}'"),
        )))
    })
}
