//! Shared route helpers for authorization, request validation, and responses.

use std::{borrow::Cow, error::Error, future::ready};

use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use http::header::InvalidHeaderValue;
use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use http_body_util::BodyExt;
use plainbase_domain::{
    compat, page::PageId, principal::Principal, root::RootName, service::DenyReason,
    service::ServiceError,
};
use plainbase_protocol::{
    CANONICAL_PAGE_ID, ErrorBody, ErrorCodes, ErrorEnvelope, RequestDto, decode_rest,
    rest::{AmbiguousCandidate, AmbiguousPageIdBody, AmbiguousPageIdEnvelope},
};
use serde::Serialize;

use super::{
    CACHE_CONTROL_NO_STORE, MalformedQueryComponent, RequestBodyError, decode_query_component,
    malformed_query_message, receive_body_capped, respond_discussion_refusal,
};
use crate::{
    CSRF_HEADER, CsrfGuard, CsrfOutcome, OriginRequest, PrincipalExtraction,
    PrincipalExtractionError, Resolved, Services, Source, is_secure_context, request_cookie,
};

/// Encode before choosing the response status. The REST DTOs include nulls and defaults explicitly.
pub fn respond_rest(
    method: &Method,
    status: StatusCode,
    value: &(impl Serialize + ?Sized),
) -> Result<Response, serde_json::Error> {
    let bytes = serde_json::to_vec(value)?;
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        ),
        (header::CONTENT_LENGTH, HeaderValue::from(bytes.len())),
    ];
    Ok(respond_head_aware(
        method,
        (status, headers, bytes).into_response(),
    ))
}

/// Preserve the GET representation metadata on HEAD without sending bytes onto the connection.
pub fn respond_head_aware(method: &Method, mut response: Response) -> Response {
    if *method == Method::HEAD {
        let length = response.body().size_hint().exact();
        if let Some(length) = length {
            response
                .headers_mut()
                .entry(header::CONTENT_LENGTH)
                .or_insert_with(|| HeaderValue::from(length));
        }
        *response.body_mut() = Body::empty();
    }
    response
}

/// Answer a bodiless JSON 204 for logout and admin mutations.
pub fn respond_no_content() -> Response {
    // Hyper otherwise drops the explicit zero length of an already-ended 204 body.
    // This body has no data or trailers, and Hyper never polls it for a 204.
    let body = Body::new(Body::empty().with_trailers(ready(None)));
    (
        StatusCode::NO_CONTENT,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (header::CONTENT_LENGTH, HeaderValue::from_static("0")),
        ],
        body,
    )
        .into_response()
}

/// Auth bodies carry credentials or tokens and use the same streaming cap as a page write.
pub const MAX_AUTH_BODY_BYTES: i64 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum AuthRequestError {
    #[error("Request body too large")]
    TooLarge,
    #[error("Malformed request body")]
    Malformed,
    #[error(transparent)]
    Body(#[from] RequestBodyError),
}

impl AuthRequestError {
    /// Map the refusal at the HTTP boundary, including failures from reading the body.
    pub fn respond(self, method: &Method, uri: &Uri) -> Response {
        match self {
            Self::TooLarge | Self::Malformed => respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_AUTH_REQUEST,
                &self.to_string(),
            ),
            Self::Body(RequestBodyError::Short(error)) => {
                tracing::debug!(error = %compat::error_chain(&error), "rejected short request body {uri}");
                respond_head_aware(method, error.into_response())
            }
            Self::Body(RequestBodyError::Read(error)) => {
                respond_unhandled_route_error(method, uri, &error)
            }
        }
    }
}

/// Read and decode an auth request through the scoped REST decoder without content negotiation.
pub async fn receive_auth_request<T: RequestDto>(
    request: &mut Request,
) -> Result<T, AuthRequestError> {
    let raw = receive_body_capped(request, MAX_AUTH_BODY_BYTES)
        .await?
        .ok_or(AuthRequestError::TooLarge)?;
    strict_utf8_decode(&raw)
        .and_then(|text| decode_rest(text).ok())
        .ok_or(AuthRequestError::Malformed)
}

/// Reject malformed wire bytes before parsing JSON. Replacement characters would alter content.
#[must_use]
pub fn strict_utf8_decode(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok()
}

/// Set the strong entity tag a client can send back verbatim as `If-Match`.
pub fn set_content_hash_etag(
    headers: &mut HeaderMap,
    content_hash: &str,
) -> Result<(), InvalidHeaderValue> {
    headers.append(
        header::ETAG,
        HeaderValue::try_from(format!("\"{content_hash}\""))?,
    );
    Ok(())
}

/// Merged route parameters prefer the first query id value over the decoded path id.
pub fn id_parameter<'a>(
    uri: &'a Uri,
    path_id: Option<&'a str>,
) -> Result<Option<Cow<'a, str>>, MalformedQueryComponent> {
    let mut id_groups: Vec<(&str, Option<Cow<'_, str>>)> = Vec::new();
    for field in uri.query().unwrap_or_default().split('&').take(1000) {
        let (raw_key, raw_value) = match field.split_once('=') {
            Some((key, value)) => (key, Some(value)),
            None => (field, None),
        };
        let raw_key = compat::trim(raw_key);
        if raw_key.is_empty() {
            continue;
        }
        let key = decode_query_component(raw_key, false)?;
        let value = raw_value
            .map(|value| decode_query_component(compat::trim(value), true))
            .transpose()?;
        if !key.eq_ignore_ascii_case("id") {
            continue;
        }
        // CIO groups names before decoding them. Even a bare key establishes a group's position.
        if let Some((_, first_value)) = id_groups
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(raw_key))
        {
            if first_value.is_none() {
                *first_value = value;
            }
        } else {
            id_groups.push((raw_key, value));
        }
    }
    Ok(id_groups
        .into_iter()
        .find_map(|(_, value)| value)
        .or_else(|| path_id.map(Cow::Borrowed)))
}

/// Share the canonical page-id gate across reads and writes.
pub fn page_id(method: &Method, uri: &Uri, path_id: Option<&str>) -> Result<PageId, Box<Response>> {
    let raw = id_parameter(uri, path_id)
        .map_err(|_| {
            Box::new(respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_QUERY,
                &malformed_query_message(uri.query().unwrap_or_default()),
            ))
        })?
        .unwrap_or_default();
    // The domain parser accepts compact UUIDs too. The route requires the hyphenated shape.
    if CANONICAL_PAGE_ID.matches(&raw)
        && let Some(id) = PageId::of(&raw)
    {
        return Ok(id);
    }
    Err(Box::new(respond_error(
        method,
        StatusCode::BAD_REQUEST,
        ErrorCodes::INVALID_PAGE_ID,
        &format!("Not a canonical-shape UUID: '{raw}'"),
    )))
}

/// Redirect with the untouched query so a canonical URL keeps SPA state such as edit mode.
pub fn respond_redirect_preserving_query(
    uri: &Uri,
    target: &str,
    permanent: bool,
) -> Result<Response, InvalidHeaderValue> {
    let location = match uri.query().filter(|query| !query.is_empty()) {
        Some(query) => HeaderValue::try_from(format!("{target}?{query}"))?,
        None => HeaderValue::from_str(target)?,
    };
    let status = if permanent {
        StatusCode::MOVED_PERMANENTLY
    } else {
        StatusCode::FOUND
    };
    let mut response = (status, [(header::LOCATION, location)], Body::empty()).into_response();
    if permanent {
        // Browsers must not keep it: a new page can reclaim the old URL.
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(CACHE_CONTROL_NO_STORE),
        );
    }
    Ok(response)
}

/// Disallow directional controls that can disguise a filename's extension or a folder name.
#[must_use]
pub fn is_bidi_control(character: char) -> bool {
    matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Answer with the uniform REST error envelope, including for all-method refusals.
pub fn respond_error(method: &Method, status: StatusCode, code: &str, message: &str) -> Response {
    let envelope = ErrorEnvelope {
        error: ErrorBody {
            code: code.to_owned(),
            message: message.to_owned(),
        },
    };
    // Both fields are strings and the JSON writer targets memory.
    respond_rest(method, status, &envelope)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Debug, thiserror::Error)]
pub enum PrincipalRefusal {
    #[error("Insecure credential transport")]
    InsecureTransport,
    #[error("Malformed proxy identity header")]
    ProxyIdentityRejected,
    #[error("Missing or invalid X-CSRF-Token")]
    TokenMismatch,
    #[error("Cross-origin request rejected")]
    CrossOrigin,
    #[error("Cookie principal has no CSRF token")]
    MissingCsrfToken,
    #[error(transparent)]
    Extraction(#[from] PrincipalExtractionError),
}

impl PrincipalRefusal {
    /// Turn a principal resolution or mutation refusal into its wire response.
    pub fn respond(self, method: &Method, uri: &Uri) -> Response {
        match self {
            Self::InsecureTransport => respond_transport_insecure(method),
            Self::ProxyIdentityRejected => respond_proxy_identity_rejected(method),
            Self::TokenMismatch => respond_error(
                method,
                StatusCode::FORBIDDEN,
                ErrorCodes::CSRF_FAILED,
                "Missing or invalid X-CSRF-Token",
            ),
            Self::CrossOrigin => respond_error(
                method,
                StatusCode::FORBIDDEN,
                ErrorCodes::CROSS_ORIGIN,
                "Cross-origin request rejected",
            ),
            Self::Extraction(PrincipalExtractionError::SessionCookie(_)) => {
                respond_malformed_session_cookie(method, uri)
            }
            Self::MissingCsrfToken | Self::Extraction(_) => {
                respond_unhandled_route_error(method, uri, &self)
            }
        }
    }
}

/// The session cookie is decoded eagerly, so a bad escape is answered like an undecodable query.
pub(super) fn respond_malformed_session_cookie(method: &Method, uri: &Uri) -> Response {
    respond_error(
        method,
        StatusCode::BAD_REQUEST,
        ErrorCodes::INVALID_QUERY,
        &malformed_query_message(uri.query().unwrap_or_default()),
    )
}

/// Resolve the principal for a gated route inside the caller's admitted blocking hop.
pub fn principal_or_refuse(
    services: &Services,
    headers: &HeaderMap,
    socket_peer: &str,
) -> Result<Principal, PrincipalRefusal> {
    Ok(resolve_or_refuse(services, headers, socket_peer)?.principal)
}

/// Retain the credential source and CSRF token for handlers that need session metadata.
pub fn resolve_or_refuse(
    services: &Services,
    headers: &HeaderMap,
    socket_peer: &str,
) -> Result<Resolved, PrincipalRefusal> {
    match services.extract(headers, socket_peer)? {
        PrincipalExtraction::Resolved(resolved) => Ok(resolved),
        PrincipalExtraction::InsecureTransportRefused => Err(PrincipalRefusal::InsecureTransport),
        PrincipalExtraction::ProxyIdentityRejected(_) => {
            Err(PrincipalRefusal::ProxyIdentityRejected)
        }
    }
}

/// Resolve the credential before enforcing CSRF, before the caller reads a mutation body.
pub fn mutating_principal_or_refuse(
    services: &Services,
    request: &OriginRequest<'_>,
) -> Result<Principal, PrincipalRefusal> {
    let resolved = resolve_or_refuse(services, request.headers, request.socket_peer)?;
    enforce_csrf(services, request, &resolved)?;
    Ok(resolved.principal)
}

/// Guard ambient human credentials. Anonymous callers reach the facade's authentication check.
pub fn enforce_csrf(
    services: &Services,
    request: &OriginRequest<'_>,
    resolved: &Resolved,
) -> Result<(), PrincipalRefusal> {
    if !CsrfGuard::requires_csrf(&resolved.principal) {
        return Ok(());
    }
    let outcome = match resolved.source {
        Some(Source::Cookie) => {
            let token = resolved
                .csrf_token
                .as_deref()
                .ok_or(PrincipalRefusal::MissingCsrfToken)?;
            CsrfGuard::validate(request, token)
        }
        Some(Source::Proxy) => {
            let cookie = request_cookie(request.headers, "pb_proxy_csrf");
            let header = request
                .headers
                .get(CSRF_HEADER)
                .and_then(|value| strict_utf8_decode(value.as_bytes()));
            // The signed double-submit token is primary. The shared origin check handles
            // the external authority when the request passed through a trusted proxy.
            if services.proxy_csrf().validate(cookie.as_deref(), header) {
                CsrfGuard::validate_origin(request)
            } else {
                CsrfOutcome::TokenMismatch
            }
        }
        // Fixed principals in tests have no ambient credential.
        None => return Ok(()),
    };
    match outcome {
        CsrfOutcome::Ok => Ok(()),
        CsrfOutcome::TokenMismatch => Err(PrincipalRefusal::TokenMismatch),
        CsrfOutcome::CrossOrigin => Err(PrincipalRefusal::CrossOrigin),
    }
}

/// Refuse plaintext credentials even in routes that normally fall through to a public shell.
pub fn respond_transport_insecure(method: &Method) -> Response {
    respond_error(
        method,
        StatusCode::MISDIRECTED_REQUEST,
        ErrorCodes::TRANSPORT_INSECURE,
        "A credential was presented over a non-secure transport; it was refused before being honored",
    )
}

/// Gate public routes that carry credentials in the body before the caller reads any bytes.
#[must_use]
pub fn refuse_if_insecure_context(
    method: &Method,
    headers: &HeaderMap,
    socket_peer: &str,
    trusted_proxy_cidrs: &[String],
) -> Option<Response> {
    // Body credentials have no header or cookie to trigger the extraction gate. Use the same
    // socket peer and inspect every forwarded proto, including malformed values that must fail.
    let forwarded_proto_values: Vec<_> = headers
        .get_all("x-forwarded-proto")
        .iter()
        .map(|value| compat::decode_to_string(value.as_bytes()))
        .collect();
    (!is_secure_context(socket_peer, &forwarded_proto_values, trusted_proxy_cidrs))
        .then(|| respond_transport_insecure(method))
}

/// Refuse the first required blank field that the auth DTO decoder accepts as a string.
#[must_use]
pub fn refuse_if_blank(method: &Method, fields: &[(&str, &str)]) -> Option<Response> {
    let (field, _) = fields.iter().find(|(_, value)| compat::is_blank(value))?;
    Some(respond_error(
        method,
        StatusCode::BAD_REQUEST,
        ErrorCodes::INVALID_AUTH_REQUEST,
        &format!("{field} must not be blank"),
    ))
}

/// Shell routes may fall through after a normal access denial, but return an extraction refusal
/// immediately, even when their anonymous arm would serve a public shell.
#[derive(Debug)]
pub enum ExtractedPrincipal {
    Resolved(Principal),
    Refused(Response),
}

/// Resolve a credential for a route with a public shell fallback.
pub fn principal_or_refuse_to_shell(
    services: &Services,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    socket_peer: &str,
) -> ExtractedPrincipal {
    match principal_or_refuse(services, headers, socket_peer) {
        Ok(principal) => ExtractedPrincipal::Resolved(principal),
        Err(refusal) => ExtractedPrincipal::Refused(refusal.respond(method, uri)),
    }
}

fn respond_proxy_identity_rejected(method: &Method) -> Response {
    // The trusted proxy passed transport and secret checks. The wire message never echoes
    // the rejected subject, and the extraction layer records the reason for operators.
    respond_error(
        method,
        StatusCode::BAD_REQUEST,
        ErrorCodes::INVALID_PROXY_IDENTITY,
        "Proxy identity header is malformed; check the reverse-proxy configuration",
    )
}

pub(super) fn respond_unhandled_route_error(
    method: &Method,
    uri: &Uri,
    error: &dyn Error,
) -> Response {
    tracing::error!(error = %compat::error_chain(error), "unhandled error serving {uri}");
    respond_error(
        method,
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCodes::INTERNAL_ERROR,
        "Internal server error",
    )
}

/// Recovery requires an operator to restore the root and restart the server.
pub const ROOT_UNAVAILABLE_RETRY_AFTER_SECONDS: u32 = 300;

/// A page in limbo can serve again as soon as a rebuild witnesses it.
pub const ABSENCE_UNVERIFIED_RETRY_AFTER_SECONDS: u32 = 30;

/// How this endpoint accepts a root pin when a bare id is ambiguous.
#[derive(Debug, Clone, Copy, Default)]
pub enum AmbiguityRemedy<'a> {
    #[default]
    QueryPin,
    BodyPin {
        field: &'a str,
    },
}

/// Map facade failures at the HTTP boundary. Routes with their own outcome may handle that
/// variant first, such as the permalink's multiple-choice response.
pub fn guarded_failure(
    method: &Method,
    uri: &Uri,
    remedy: AmbiguityRemedy<'_>,
    error: ServiceError,
) -> Response {
    match error {
        ServiceError::Denied(denied) => {
            // Topology denials already passed authentication. Auth-off can legitimately produce
            // one for Anonymous, while enforced mode denies Anonymous with Policy first.
            let (status, code, message) = match denied.reason {
                DenyReason::RootNotEditable => (
                    StatusCode::FORBIDDEN,
                    ErrorCodes::ROOT_NOT_EDITABLE,
                    "This root is configured read-only (editable = false); page writes are not accepted here",
                ),
                DenyReason::DiscussionsUnsupported => (
                    StatusCode::FORBIDDEN,
                    ErrorCodes::DISCUSSIONS_UNSUPPORTED,
                    "Discussions are unavailable for object-backed roots",
                ),
                DenyReason::DiscussionsDisabled => (
                    StatusCode::FORBIDDEN,
                    ErrorCodes::DISCUSSIONS_DISABLED,
                    "Discussions are disabled for this root",
                ),
                DenyReason::Policy if denied.principal == Principal::Anonymous => (
                    StatusCode::UNAUTHORIZED,
                    ErrorCodes::UNAUTHORIZED,
                    "Authentication required",
                ),
                DenyReason::Policy => (
                    StatusCode::FORBIDDEN,
                    ErrorCodes::FORBIDDEN,
                    "You do not have permission for this action",
                ),
            };
            respond_error(method, status, code, message)
        }
        ServiceError::RootUnavailable(unavailable) => {
            // Keep the cause in the message so operators can distinguish a detached root from a lost disk.
            let mut response = respond_error(
                method,
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCodes::ROOT_UNAVAILABLE,
                &format!(
                    "Root '{}' is not serving ({}). Nothing was written. The page still exists - do not discard it. \
                     Restore the root and restart the server.",
                    unavailable.root.value(),
                    unavailable.reason.name().to_ascii_lowercase(),
                ),
            );
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from(ROOT_UNAVAILABLE_RETRY_AFTER_SECONDS),
            );
            response
        }
        ServiceError::AbsenceUnverified(unverified) => {
            let mut response = respond_error(
                method,
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCodes::ABSENCE_UNVERIFIED,
                &format!(
                    "The page '{}' is still bound in root '{}' and its content cannot be read right now. It is NOT \
                     deleted - nothing here has proven that, and nothing was written. Do not discard the page or its \
                     citations; retry shortly. If its file really is gone for good, the page converges once an \
                     absence proof arrives (a git commit, a completed observation, or `plainbase root reconcile`).",
                    unverified.subject,
                    unverified.root.value(),
                ),
            );
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from(ABSENCE_UNVERIFIED_RETRY_AFTER_SECONDS),
            );
            response
        }
        ServiceError::AmbiguousPageId(ambiguous) => {
            let envelope = AmbiguousPageIdEnvelope {
                error: AmbiguousPageIdBody {
                    code: ErrorCodes::AMBIGUOUS_PAGE_ID.to_owned(),
                    message: ambiguous_message(
                        ambiguous.id,
                        remedy,
                        ambiguous.has_retired_candidate,
                    ),
                    // Keep the resolver's rank and offer URLs only on endpoints with query pins.
                    candidates: ambiguous
                        .candidates
                        .iter()
                        .map(|root| AmbiguousCandidate {
                            root: root.value().to_owned(),
                            url: match remedy {
                                AmbiguityRemedy::QueryPin => Some(retry_url_pinned_to(uri, root)),
                                AmbiguityRemedy::BodyPin { .. } => None,
                            },
                        })
                        .collect(),
                },
            };
            match respond_rest(method, StatusCode::CONFLICT, &envelope) {
                Ok(mut response) => {
                    // Ambiguity can end as soon as a duplicate is resolved.
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    response
                }
                Err(error) => respond_unhandled_route_error(method, uri, &error),
            }
        }
        ServiceError::DiscussionRefused(refusal) => {
            respond_discussion_refusal(method, uri, refusal.status, &refusal.code)
        }
        ServiceError::DiscussionReadFailed(_) => respond_discussion_refusal(
            method,
            uri,
            StatusCode::SERVICE_UNAVAILABLE.as_u16().into(),
            ErrorCodes::CONTENT_UNREADABLE,
        ),
        ServiceError::Internal(error) => respond_unhandled_route_error(method, uri, error.as_ref()),
    }
}

/// Derive the retry target from the requesting endpoint. A pinned resolution cannot be ambiguous,
/// and a validated root slug needs no escaping.
pub fn retry_url_pinned_to(uri: &Uri, root: &RootName) -> String {
    let path = uri.path();
    let root = root.value();
    // Leave the raw encodings intact. Decoding and re-encoding can change which endpoint is called.
    match uri.query().filter(|query| !query.is_empty()) {
        Some(query) => format!("{path}?{query}&root={root}"),
        None => format!("{path}?root={root}"),
    }
}

/// The REST conflict and the permalink multiple-choice response share this message.
pub fn ambiguous_message(
    id: PageId,
    remedy: AmbiguityRemedy<'_>,
    has_retired_candidate: bool,
) -> String {
    let retry = match remedy {
        AmbiguityRemedy::QueryPin => {
            Cow::Borrowed("retry against one of the candidate roots below.")
        }
        AmbiguityRemedy::BodyPin { field } => Cow::Owned(format!(
            "retry with the \"{field}\" field in your request body naming one of the candidate roots below."
        )),
    };
    // A tombstone is worth flagging without promising a 410 on every surface.
    let retired = if has_retired_candidate {
        " (some candidate roots have retired this id)"
    } else {
        ""
    };
    format!(
        "The id {} exists in more than one root, so the server cannot pick one; {retry}{retired}",
        id.value(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use plainbase_domain::{
        principal::Human,
        service::{AccessDenied, Action, AmbiguousPageId},
    };
    use serde::Deserialize;

    const PATH_ID: &str = "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01";
    const QUERY_ID: &str = "11111111-1111-4111-8111-111111111111";

    #[test]
    fn id_parameter_prefers_the_first_valued_query_group() {
        for (query, expected) in [
            ("", PATH_ID),
            ("?id", PATH_ID),
            ("?ID=first&id=second", "first"),
            ("?ID&%69d=second&id=first", "first"),
            (
                "?id&%69d=&id=11111111-1111-4111-8111-111111111111",
                QUERY_ID,
            ),
        ] {
            let uri = format!("/pages/{PATH_ID}{query}").parse().unwrap();
            assert_eq!(
                id_parameter(&uri, Some(PATH_ID)).unwrap().as_deref(),
                Some(expected),
                "{query}"
            );
        }
    }

    #[test]
    fn id_parameter_matches_ascii_case_only() {
        for (query, expected) in [("?%C4%B1d=", PATH_ID), ("?%C4%B0d=", PATH_ID), ("?ID=", "")] {
            let uri = format!("/pages/{PATH_ID}{query}").parse().unwrap();
            assert_eq!(
                id_parameter(&uri, Some(PATH_ID)).unwrap().as_deref(),
                Some(expected),
                "{query}"
            );
        }
    }

    #[tokio::test]
    async fn id_parameter_validates_fields_after_a_valid_id() {
        assert_page_id_error(
            "id=11111111-1111-4111-8111-111111111111&x=%ZZ",
            "invalid_query",
            "query string contains malformed percent-encoding",
        )
        .await;
    }

    async fn assert_page_id_error(query: &str, code: &str, message: &str) {
        let uri = format!("/pages/{PATH_ID}?{query}").parse().unwrap();
        let response = page_id(&Method::GET, &uri, Some(PATH_ID)).unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            serde_json::json!({"error": {"code": code, "message": message}}),
        );
    }

    #[tokio::test]
    async fn head_keeps_status_type_and_length_with_an_empty_body() {
        let bytes = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/route-boundary/head-body.txt"
        ));
        assert_eq!(bytes.lines().count(), 1);
        let get = (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")],
            bytes,
        )
            .into_response();
        let head = respond_head_aware(&Method::HEAD, get);
        assert_eq!(head.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            head.headers()[header::CONTENT_TYPE],
            "text/plain; charset=UTF-8"
        );
        assert_eq!(head.headers()[header::CONTENT_LENGTH], "18");
        assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());
    }

    #[derive(Deserialize)]
    struct DenialCase {
        reason: String,
        authenticated: bool,
        status: u16,
        code: String,
        message: String,
    }

    #[tokio::test]
    async fn funnel_checks_denial_reason_before_principal_type() {
        let cases: Vec<DenialCase> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/route-support/denials.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 5);
        let uri = Uri::from_static("/api/v1/pages");
        for case in cases {
            let reason = match case.reason.as_str() {
                "policy" => DenyReason::Policy,
                "root_not_editable" => DenyReason::RootNotEditable,
                "discussions_unsupported" => DenyReason::DiscussionsUnsupported,
                "discussions_disabled" => DenyReason::DiscussionsDisabled,
                reason => panic!("unknown denial fixture: {reason}"),
            };
            let principal = if case.authenticated {
                Principal::Human(Human {
                    issuer: "builtin".into(),
                    external_id: "fixture-user".into(),
                })
            } else {
                Principal::Anonymous
            };
            let denied = AccessDenied {
                action: Action::Edit,
                resource: "fixture-page".into(),
                principal,
                reason,
            };
            let response =
                guarded_failure(&Method::PUT, &uri, AmbiguityRemedy::QueryPin, denied.into());
            assert_eq!(response.status(), case.status, "{:?}", reason);
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({"error": {"code": case.code, "message": case.message}}),
            );
        }
    }

    #[derive(Deserialize)]
    struct ConflictCase {
        uri: String,
        candidate_urls: Vec<String>,
    }

    #[tokio::test]
    async fn conflict_retry_urls_keep_the_raw_query() {
        let case: ConflictCase = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/route-support/conflicts.json"
        )))
        .unwrap();
        let ambiguous = AmbiguousPageId {
            id: PageId::require(PATH_ID).unwrap(),
            candidates: vec![RootName::require("notes").unwrap(), RootName::PRIMARY],
            has_retired_candidate: true,
        };
        let response = guarded_failure(
            &Method::POST,
            &case.uri.parse().unwrap(),
            AmbiguityRemedy::QueryPin,
            ambiguous.into(),
        );
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let urls: Vec<_> = body["error"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["url"].as_str().unwrap())
            .collect();
        assert_eq!(urls, case.candidate_urls);
    }
}
