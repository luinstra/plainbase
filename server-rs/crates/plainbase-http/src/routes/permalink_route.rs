//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/PermalinkRoute.kt`.

use std::sync::LazyLock;

use axum::{extract::Request, response::Response};
use http::{HeaderValue, StatusCode, header, request::Parts};
use plainbase_domain::{
    page::PageId,
    principal::Principal,
    root::{Permalink, RootName, ServerTopLevel},
    service::{PermalinkResolution, ReadFacade, Retired, ServiceError},
};
use plainbase_protocol::{
    CANONICAL_PAGE_ID, ErrorCodes,
    rest::{AmbiguousCandidate, AmbiguousPageIdBody, AmbiguousPageIdEnvelope},
};

use super::{
    AmbiguityRemedy, CACHE_CONTROL_NO_STORE, EmbeddedFrontend, PageRepresentation,
    accept_page_representation, ambiguous_message, append_accept_vary, guarded_failure,
    markdown_cache_headers, principal_or_refuse, raw_path_after, respond_error, respond_markdown,
    respond_redirect_preserving_query, respond_rest, respond_spa_shell,
    respond_unhandled_route_error, spa_shell_route::run_browser_route,
};
use crate::{RouteState, Services};

static PERMALINK_PREFIX: LazyLock<String> =
    LazyLock::new(|| format!("/{}/", ServerTopLevel::PERMALINK));

/// Resolve a bare or rooted permalink through the guarded read facade. The target can move, so a
/// resolved URL always gets a temporary redirect. A collision loser remains readable at its permalink.
pub async fn permalink_route(
    state: RouteState,
    request: Request,
    frontend: EmbeddedFrontend,
) -> Response {
    let representation = accept_page_representation(request.headers(), PageRepresentation::Html);
    let mut response = run_browser_route(state, request, move |services, _, request, peer| {
        serve_permalink(services, request, peer, frontend, representation)
    })
    .await;
    // A credential refusal or an error is still an answer to the negotiated representation.
    append_accept_vary(response.headers_mut());
    if representation == PageRepresentation::Markdown {
        markdown_cache_headers(response.headers_mut());
    }
    response
}

fn serve_permalink(
    services: &Services,
    request: &Parts,
    peer: &str,
    frontend: EmbeddedFrontend,
    representation: PageRepresentation,
) -> Response {
    let method = &request.method;
    let uri = &request.uri;
    let principal = match principal_or_refuse(services, &request.headers, peer) {
        Ok(principal) => principal,
        Err(refusal) => return refusal.respond(method, uri),
    };

    let invalid_id = |message: &str| {
        respond_error(
            method,
            StatusCode::BAD_REQUEST,
            ErrorCodes::INVALID_PAGE_ID,
            message,
        )
    };
    let Some(raw) = raw_path_after(uri, PERMALINK_PREFIX.as_str()) else {
        return invalid_id("Not a canonical-shape UUID: ''");
    };
    // UUID characters are URL-unreserved. Decoding would allow a second id spelling or let an
    // encoded slash change the grammar. Only trailing empty segments are decorative.
    let mut segments = raw.trim_end_matches('/').split('/');
    let first = segments.next().unwrap_or_default();
    if first.is_empty() || segments.clone().any(str::is_empty) {
        return invalid_id(&format!("Not a canonical-shape permalink path: '{raw}'"));
    }

    // A lenient bare id wins even with decoration. Only the rooted spelling pins a read; any
    // query (including `root`) is carried through to the canonical URL untouched.
    let (id, root) = if let Some(id) = PageId::of(first) {
        (id, None)
    } else if let Some(second) = segments.next() {
        let Some(root) = RootName::of(first) else {
            return respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_ROOT,
                &format!("Not a valid root name: '{first}'"),
            );
        };
        let Some(id) = canonical_page_id(second) else {
            return invalid_id(&format!("Not a canonical-shape UUID: '{second}'"));
        };
        (id, Some(root))
    } else {
        return invalid_id(&format!("Not a canonical-shape UUID: '{first}'"));
    };

    // The facade checks read permission before consulting the durable bare-id claims or looking
    // in a pinned root. It also preserves unavailable and unverified pages as retryable failures.
    let read = services.read();
    let resolution = match &root {
        Some(root) => read.permalink_at(&principal, root, id),
        None => read.permalink(&principal, id),
    };
    match resolution {
        Ok(PermalinkResolution::Found { url }) => {
            respond_redirect_preserving_query(uri, &url, false)
                .unwrap_or_else(|error| respond_unhandled_route_error(method, uri, &error))
        }
        Ok(PermalinkResolution::LoserNoUrl) => {
            if representation == PageRepresentation::Markdown {
                respond_loser_markdown(request, read, &principal, id, root.as_ref())
            } else {
                respond_spa_shell(&frontend)
            }
        }
        Ok(PermalinkResolution::Retired(retired)) => respond_retired(request, id, retired),
        Ok(PermalinkResolution::Unknown) => page_not_found(request, id),
        Ok(PermalinkResolution::Ambiguous {
            candidates,
            has_retired_candidate,
        }) => {
            if root.is_some() {
                return respond_unhandled_route_error(method, uri, &UnexpectedPinnedAmbiguity);
            }
            respond_ambiguous_permalink(request, id, &candidates, has_retired_candidate)
        }
        Err(error) => guarded_failure(method, uri, AmbiguityRemedy::QueryPin, error),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("permalinkAt is root-pinned and never Ambiguous")]
struct UnexpectedPinnedAmbiguity;

// The route has no `{id}` parameter. Apply the same canonical gate without reading the query.
fn canonical_page_id(segment: &str) -> Option<PageId> {
    if CANONICAL_PAGE_ID.matches(segment) {
        PageId::of(segment)
    } else {
        None
    }
}

fn respond_loser_markdown(
    request: &Parts,
    read: &dyn ReadFacade,
    principal: &Principal,
    id: PageId,
    root: Option<&RootName>,
) -> Response {
    match read.page_by_id(principal, id, root) {
        Ok(Some(payload)) => respond_markdown(payload.page.markdown.clone()),
        Ok(None) => page_not_found(request, id),
        // A claimant can appear between resolution and the Markdown re-read. It still needs the
        // permalink's alternate links and multiple-choice body.
        Err(ServiceError::AmbiguousPageId(ambiguous)) => respond_ambiguous_permalink(
            request,
            ambiguous.id,
            &ambiguous.candidates,
            ambiguous.has_retired_candidate,
        ),
        Err(error) => guarded_failure(
            &request.method,
            &request.uri,
            AmbiguityRemedy::QueryPin,
            error,
        ),
    }
}

fn page_not_found(request: &Parts, id: PageId) -> Response {
    respond_error(
        &request.method,
        StatusCode::NOT_FOUND,
        ErrorCodes::PAGE_NOT_FOUND,
        &format!("No page with id {}", id.value()),
    )
}

fn respond_retired(request: &Parts, id: PageId, retired: Retired) -> Response {
    let mut message = format!(
        "Page {} was deleted from root '{}'; it last lived at {} there.",
        id.value(),
        retired.last_known_path.root,
        retired.last_known_path.path.value(),
    );
    if !retired.live_elsewhere.is_empty() {
        message.push_str(" It may still name a live page in another root; see the Link: rel=\"alternate\" header(s).");
    }
    let response = respond_error(
        &request.method,
        StatusCode::GONE,
        ErrorCodes::PAGE_RETIRED,
        &message,
    );
    // A cached retirement could hide the page if its old root and path reclaim the id.
    with_alternate_links(
        request,
        response,
        retired
            .live_elsewhere
            .iter()
            .map(|root| Permalink::of(root, id)),
    )
}

fn respond_ambiguous_permalink(
    request: &Parts,
    id: PageId,
    candidates: &[RootName],
    has_retired_candidate: bool,
) -> Response {
    let envelope = AmbiguousPageIdEnvelope {
        error: AmbiguousPageIdBody {
            code: ErrorCodes::AMBIGUOUS_PAGE_ID.to_owned(),
            message: ambiguous_message(id, AmbiguityRemedy::QueryPin, has_retired_candidate),
            candidates: candidates
                .iter()
                .map(|root| AmbiguousCandidate {
                    root: root.value().to_owned(),
                    url: Some(Permalink::of(root, id)),
                })
                .collect(),
        },
    };
    let response = match respond_rest(&request.method, StatusCode::MULTIPLE_CHOICES, &envelope) {
        Ok(response) => response,
        Err(error) => return respond_unhandled_route_error(&request.method, &request.uri, &error),
    };
    // A 300 is cacheable by default, but resolving a duplicate can end the ambiguity immediately.
    with_alternate_links(
        request,
        response,
        envelope
            .error
            .candidates
            .iter()
            .filter_map(|candidate| candidate.url.as_deref()),
    )
}

fn with_alternate_links(
    request: &Parts,
    mut response: Response,
    urls: impl Iterator<Item = impl AsRef<str>>,
) -> Response {
    // Separate Link fields keep the resolver's rank order, including for retired candidates.
    for url in urls {
        let value = match HeaderValue::try_from(format!("<{}>; rel=\"alternate\"", url.as_ref())) {
            Ok(value) => value,
            Err(error) => {
                return respond_unhandled_route_error(&request.method, &request.uri, &error);
            }
        };
        response.headers_mut().append(header::LINK, value);
    }
    response.headers_mut().append(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL_NO_STORE),
    );
    response
}
