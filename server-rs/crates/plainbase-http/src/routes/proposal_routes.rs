//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/ProposalRoutes.kt`.

use std::net::IpAddr;

use axum::Router;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use http::{HeaderMap, Method, StatusCode, Uri, header, request::Parts};
use plainbase_domain::kt;
use plainbase_domain::page::ProposalId;
use plainbase_domain::principal::Principal;
use plainbase_domain::root::ServerTopLevel;
use plainbase_domain::service::{
    ApplyOutcome, ProposalFacade, ProposeOutcome, RebaseOutcome, RejectOutcome,
};
use plainbase_protocol::rest::{
    ApplyResultResponse, ConflictedResponse, RebasedResponse, RejectChangeRequest,
};
use plainbase_protocol::{
    CANONICAL_PROPOSAL_ID, ChangeDetail, ChangeSummary, ErrorCodes, ListChangesResponse,
    ProposalStatusWire, ProposeChangeRequest, ProposeChangeResponse, ProposeCommandParse,
    RequestDto, decode_rest, jvm_utf8, kotlin_instant_text, parse_propose_command,
};
use serde::Serialize;

use super::history_routes::{matched_route_uri, routed_id};
use super::markdown_negotiation::take_media_range;
use super::page_routes::MissingAdmission;
use super::{
    AmbiguityRemedy, PrincipalRefusal, RequestBodyError, api_not_found, enforce_csrf,
    guarded_failure, id_parameter, malformed_query_message, principal_or_refuse,
    receive_body_capped, resolve_or_refuse, respond_body_too_large, respond_error, respond_rest,
    respond_unhandled_route_error, strict_utf8_decode,
};
use crate::csrf_guard::{NO_REQUEST_AUTHORITY, request_authority};
use crate::{
    Admitted, CsrfGuard, LocalAuthority, OriginRequest, RouteInputs, RouteState, Services,
};

/// Register proposal submission, reads and decisions. The guarded facade owns policy and state transitions.
/// The listener supplies the peer as `IpAddr` and the local connector address as `LocalAuthority`.
pub fn proposal_routes() -> Router<RouteState> {
    let changes = format!("/{}/v1/changes", ServerTopLevel::API);
    Router::new()
        .route(
            &changes,
            any(api_not_found)
                .get(|State(state), request| without_body(state, request, Action::List))
                .head(api_not_found)
                .post(|State(state), request| with_body(state, request, Submission::Propose)),
        )
        .route(
            &format!("{changes}/{{id}}"),
            any(api_not_found)
                .get(|State(state), request| without_body(state, request, Action::Get))
                .head(api_not_found),
        )
        .route(
            &format!("{changes}/{{id}}/reject"),
            post(|State(state), request| with_body(state, request, Submission::Reject))
                .fallback(api_not_found),
        )
        .route(
            &format!("{changes}/{{id}}/approve"),
            post(|State(state), request| without_body(state, request, Action::Approve))
                .fallback(api_not_found),
        )
        .route(
            &format!("{changes}/{{id}}/rebase"),
            post(|State(state), request| without_body(state, request, Action::Rebase))
                .fallback(api_not_found),
        )
}

#[derive(Clone, Copy)]
enum Action {
    List,
    Get,
    Approve,
    Rebase,
}

async fn without_body(state: RouteState, request: Request, action: Action) -> Response {
    let uri = matched_route_uri(&request).clone();
    let (request, _) = request.into_parts();
    let method = request.method.clone();
    let Some(admitted) = request.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let raw_uri = uri.clone();
    let blocking = state.blocking().clone();
    match blocking
        .run(&admitted, move |services| -> Result<_, Box<Response>> {
            let method = &request.method;
            let uri = &raw_uri;
            let principal = proposal_principal(
                services,
                state.inputs(),
                &request,
                uri,
                matches!(action, Action::Approve | Action::Rebase),
            )?;
            let proposals = services.proposals();
            let id = || proposal_id(&request, uri);
            Ok(match action {
                Action::List => {
                    // The wrapper permits additive pagination. Today the facade returns every visible row.
                    match proposals.list(&principal) {
                        Ok(views) => encode(
                            method,
                            uri,
                            StatusCode::OK,
                            &ListChangesResponse {
                                proposals: views.iter().map(ChangeSummary::from).collect(),
                            },
                        ),
                        Err(error) => {
                            guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error)
                        }
                    }
                }
                Action::Get => {
                    let id = id()?;
                    // The read gate runs before the missing-id response can disclose existence.
                    match proposals.get(&principal, id) {
                        Ok(Some(view)) => {
                            encode(method, uri, StatusCode::OK, &ChangeDetail::from(&view))
                        }
                        Ok(None) => not_found(method, id),
                        Err(error) => {
                            guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error)
                        }
                    }
                }
                Action::Approve => approve(method, uri, proposals, &principal, id()?),
                Action::Rebase => rebase(method, uri, proposals, &principal, id()?),
            })
        })
        .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(response)) => *response,
        Err(error) => respond_unhandled_route_error(&method, &uri, &error),
    }
}

#[derive(Clone, Copy)]
enum Submission {
    Propose,
    Reject,
}

enum PendingBody {
    Propose,
    Reject(ProposalId),
}

async fn with_body(state: RouteState, request: Request, submission: Submission) -> Response {
    let uri = matched_route_uri(&request).clone();
    let (parts, body) = request.into_parts();
    let method = parts.method.clone();
    let Some(admitted) = parts.extensions.get::<Admitted>().cloned() else {
        return respond_unhandled_route_error(&method, &uri, &MissingAdmission);
    };
    let raw_uri = uri.clone();
    let blocking = state.blocking().clone();
    let inputs = state.inputs().clone();
    let (parts, principal, pending) = match blocking
        .run(&admitted, move |services| -> Result<_, Box<Response>> {
            let principal = proposal_principal(services, &inputs, &parts, &raw_uri, true)?;
            // Reject checks media type even when the supplied proposal ID is invalid.
            require_json(&parts, &raw_uri)?;
            let pending = match submission {
                Submission::Propose => PendingBody::Propose,
                Submission::Reject => PendingBody::Reject(proposal_id(&parts, &raw_uri)?),
            };
            Ok((parts, principal, pending))
        })
        .await
    {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(response)) => return *response,
        Err(error) => return respond_unhandled_route_error(&method, &uri, &error),
    };

    let mut request = Request::from_parts(parts, body);
    let cap = state.inputs().transport.max_write_body_bytes;
    let bytes = match receive_body_capped(&mut request, cap).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return respond_body_too_large(cap),
        Err(RequestBodyError::Short(error)) => {
            tracing::debug!(error = %kt::error_chain(&error), "rejected short request body {uri}");
            return error.into_response();
        }
        Err(RequestBodyError::Read(error)) => {
            return respond_unhandled_route_error(&method, &uri, &error);
        }
    };

    let (work_method, work_uri) = (method.clone(), uri.clone());
    blocking
        .run(&admitted, move |services| {
            let method = &work_method;
            let uri = &work_uri;
            let proposals = services.proposals();
            match pending {
                PendingBody::Propose => {
                    propose(method, uri, state.inputs(), proposals, &principal, &bytes)
                }
                PendingBody::Reject(id) => reject(method, uri, proposals, &principal, id, &bytes),
            }
        })
        .await
        .unwrap_or_else(|error| respond_unhandled_route_error(&method, &uri, &error))
}

fn proposal_principal(
    services: &Services,
    inputs: &RouteInputs,
    request: &Parts,
    uri: &Uri,
    mutating: bool,
) -> Result<Principal, Box<Response>> {
    let peer = request.extensions.get::<IpAddr>().map(ToString::to_string);
    let socket_peer = peer.as_deref().unwrap_or_default();
    let refuse = |error: PrincipalRefusal| Box::new(error.respond(&request.method, uri));
    if !mutating {
        return principal_or_refuse(services, &request.headers, socket_peer).map_err(refuse);
    }
    let resolved = resolve_or_refuse(services, &request.headers, socket_peer).map_err(refuse)?;
    if resolved.source.is_some() && CsrfGuard::requires_csrf(&resolved.principal) {
        let local = request.extensions.get::<LocalAuthority>().copied();
        let authority = request_authority(&request.headers, local);
        let (request_host, request_port) = authority
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map_or(NO_REQUEST_AUTHORITY, |(host, port)| (host.as_str(), *port));
        let csrf = enforce_csrf(
            services,
            &OriginRequest {
                headers: &request.headers,
                socket_peer,
                request_host,
                request_port,
                trusted_proxy_cidrs: inputs.trusted_proxy_cidrs(),
            },
            &resolved,
        );
        // A malformed explicit port only reaches the HTTP error boundary if the token passed.
        if let (Err(PrincipalRefusal::CrossOrigin), Err(error)) = (&csrf, authority) {
            return Err(Box::new(respond_unhandled_route_error(
                &request.method,
                uri,
                &error,
            )));
        }
        csrf.map_err(refuse)?;
    }
    Ok(resolved.principal)
}

fn require_json(request: &Parts, uri: &Uri) -> Result<(), Box<Response>> {
    match is_json_content_type(&request.headers) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Box::new(respond_error(
            &request.method,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCodes::UNSUPPORTED_MEDIA_TYPE,
            "POST requires Content-Type: application/json",
        ))),
        Err(error) => Err(Box::new(respond_unhandled_route_error(
            &request.method,
            uri,
            &error,
        ))),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Bad Content-Type format: {0}")]
struct BadContentType(String);

fn is_json_content_type(headers: &HeaderMap) -> Result<bool, BadContentType> {
    let Some(header) = headers.get(header::CONTENT_TYPE) else {
        return Ok(false);
    };
    let raw = kt::decode_to_string(header.as_bytes());
    let mut rest = raw.as_str();
    let mut media = "";
    // The content-type parser selects the last range in the first header line and ignores its parameters here.
    while !rest.is_empty() {
        media = kt::trim(take_media_range(&mut rest, |_, _| {}));
    }
    if kt::is_blank(&raw) || media == "*" {
        return Ok(false);
    }
    if let Some((kind, subtype)) = media.split_once('/') {
        let (kind, subtype) = (kt::trim(kind), kt::trim(subtype));
        if !kind.is_empty()
            && !subtype.is_empty()
            && !kind.contains(' ')
            && !subtype.contains([' ', '/'])
        {
            return Ok(
                kind.eq_ignore_ascii_case("application") && subtype.eq_ignore_ascii_case("json")
            );
        }
    }
    Err(BadContentType(raw))
}

fn proposal_id(request: &Parts, uri: &Uri) -> Result<ProposalId, Box<Response>> {
    let method = &request.method;
    let path_id = routed_id(&request.uri);
    let raw = id_parameter(uri, path_id.as_deref())
        .map_err(|_| {
            Box::new(respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_QUERY,
                &malformed_query_message(uri.query().unwrap_or_default()),
            ))
        })?
        .unwrap_or_default();
    // The domain accepts compact UUIDs too. The HTTP contract requires the whole hyphenated shape.
    if CANONICAL_PROPOSAL_ID.matches(&raw)
        && let Some(id) = ProposalId::of(&raw)
    {
        return Ok(id);
    }
    Err(Box::new(invalid_propose_request(
        method,
        &format!("Not a canonical-shape UUID: '{raw}'"),
    )))
}

pub fn invalid_propose_request(method: &Method, message: &str) -> Response {
    respond_error(
        method,
        StatusCode::BAD_REQUEST,
        ErrorCodes::INVALID_PROPOSE_REQUEST,
        message,
    )
}

fn parse_request<T: RequestDto>(bytes: &[u8]) -> Option<T> {
    // Wire UTF-8 is validated before the scoped parser sees the JSON. The command parser owns text conversion.
    strict_utf8_decode(bytes).and_then(|text| decode_rest(text).ok())
}

fn propose(
    method: &Method,
    uri: &Uri,
    inputs: &RouteInputs,
    proposals: &dyn ProposalFacade,
    principal: &Principal,
    bytes: &[u8],
) -> Response {
    let Some(request) = parse_request::<ProposeChangeRequest>(bytes) else {
        return invalid_propose_request(
            method,
            "Request body must be JSON: {operation, page_id?, base_hash?, target_path?, proposed_content, rationale}",
        );
    };
    // Reject contradictory fields before reaching the facade. Nothing is stored for an invalid request.
    let command = match parse_propose_command(&request, &inputs.roots().cloned().collect()) {
        ProposeCommandParse::Ok { command } => command,
        ProposeCommandParse::Invalid { code, message } => {
            return respond_error(method, StatusCode::BAD_REQUEST, code, &message);
        }
    };
    match proposals.propose(principal, command) {
        Ok(ProposeOutcome::Created { id, unified_diff }) => encode(
            method,
            uri,
            StatusCode::CREATED,
            &ProposeChangeResponse {
                id: id.value(),
                status: ProposalStatusWire::PENDING.to_owned(),
                unified_diff,
            },
        ),
        Ok(ProposeOutcome::StaleBase) => respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::STALE_BASE,
            "The base you proposed against is no longer current; re-read the page and re-propose.",
        ),
        Ok(ProposeOutcome::InvalidRequest { message }) => invalid_propose_request(method, &message),
        Ok(ProposeOutcome::InvalidCreateContent { message }) => respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_CREATE_CONTENT,
            &message,
        ),
        Err(error) => guarded_failure(
            method,
            uri,
            AmbiguityRemedy::BodyPin { field: "root" },
            error,
        ),
    }
}

fn reject(
    method: &Method,
    uri: &Uri,
    proposals: &dyn ProposalFacade,
    principal: &Principal,
    id: ProposalId,
    bytes: &[u8],
) -> Response {
    let Some(request) = parse_request::<RejectChangeRequest>(bytes) else {
        return invalid_propose_request(method, "Request body must be JSON: {comment?}");
    };
    let comment = request.comment.as_ref().map(jvm_utf8);
    match proposals.reject(principal, id, comment.as_deref()) {
        Ok(RejectOutcome::Rejected { view }) => encode(
            method,
            uri,
            StatusCode::OK,
            &ChangeDetail::from(view.as_ref()),
        ),
        Ok(RejectOutcome::NotPending) => not_pending(method, id),
        Ok(RejectOutcome::NotFound) => not_found(method, id),
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

#[derive(Debug, thiserror::Error)]
enum IncompleteDecision {
    #[error("Applied proposal {0} has no decided_at")]
    Applied(ProposalId),
    #[error("Rebased proposal {0} has no base_hash")]
    Rebased(ProposalId),
}

fn approve(
    method: &Method,
    uri: &Uri,
    proposals: &dyn ProposalFacade,
    principal: &Principal,
    id: ProposalId,
) -> Response {
    match proposals.approve(principal, id) {
        Ok(ApplyOutcome::Applied {
            view,
            new_hash,
            commit,
            reindex_deferred,
        }) => {
            let Some(decided_at) = view.row.decided_at else {
                return respond_unhandled_route_error(
                    method,
                    uri,
                    &IncompleteDecision::Applied(id),
                );
            };
            encode(
                method,
                uri,
                StatusCode::OK,
                &ApplyResultResponse {
                    new_hash,
                    commit_sha: commit,
                    applied_at: kotlin_instant_text(decided_at),
                    warnings: reindex_deferred.then(|| vec!["reindex_deferred".to_owned()]),
                },
            )
        }
        Ok(ApplyOutcome::Conflicted {
            current_hash,
            current_path,
            ..
        }) => encode(
            method,
            uri,
            StatusCode::CONFLICT,
            &ConflictedResponse::new(current_hash, current_path.map(|path| path.value())),
        ),
        Ok(ApplyOutcome::Failed { reason, .. }) => respond_error(
            method,
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCodes::APPLY_FAILED,
            &reason,
        ),
        Ok(ApplyOutcome::NotPending) => not_pending(method, id),
        Ok(ApplyOutcome::NotFound) => not_found(method, id),
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

fn rebase(
    method: &Method,
    uri: &Uri,
    proposals: &dyn ProposalFacade,
    principal: &Principal,
    id: ProposalId,
) -> Response {
    match proposals.rebase(principal, id) {
        Ok(RebaseOutcome::Rebased { view }) => {
            let Some(base_hash) = view.row.base_hash else {
                return respond_unhandled_route_error(
                    method,
                    uri,
                    &IncompleteDecision::Rebased(id),
                );
            };
            encode(
                method,
                uri,
                StatusCode::OK,
                &RebasedResponse::new(base_hash, view.row.diff_artifact),
            )
        }
        Ok(RebaseOutcome::NotConflicted) => respond_error(
            method,
            StatusCode::CONFLICT,
            ErrorCodes::NOT_CONFLICTED,
            &format!("Change {id} is not in a conflicted state"),
        ),
        Ok(RebaseOutcome::Gone) => respond_error(
            method,
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCodes::APPLY_FAILED,
            "target page was deleted; rebase is impossible",
        ),
        Ok(RebaseOutcome::NotFound) => not_found(method, id),
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

fn not_found(method: &Method, id: ProposalId) -> Response {
    respond_error(
        method,
        StatusCode::NOT_FOUND,
        ErrorCodes::NOT_FOUND,
        &format!("No change with id {id}"),
    )
}

fn not_pending(method: &Method, id: ProposalId) -> Response {
    respond_error(
        method,
        StatusCode::CONFLICT,
        ErrorCodes::NOT_PENDING,
        &format!("Change {id} is no longer pending"),
    )
}

fn encode(method: &Method, uri: &Uri, status: StatusCode, dto: &impl Serialize) -> Response {
    respond_rest(method, status, dto)
        .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error))
}
