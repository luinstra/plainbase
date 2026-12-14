//! Login and logout endpoints and shared authentication request handling.

use std::{fmt::Write as _, net::IpAddr, time::Duration};

use axum::Router;
use axum::extract::{FromRequest, Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use plainbase_domain::compat::{self, Clock};
use plainbase_domain::principal::{CredentialError, MintedSession, encode_token_secret};
use plainbase_domain::repository::StoreError;
use plainbase_domain::{root::ServerTopLevel, service::LoginOutcome};
use plainbase_protocol::rest::{LoginRequest, LoginResponse};
use plainbase_protocol::{ErrorCodes, RequestDto};
use zeroize::Zeroizing;

use super::{
    MissingAdmission, PrincipalRefusal, api_not_found, enforce_csrf, receive_auth_request,
    refuse_if_insecure_context, resolve_or_refuse, respond_error, respond_malformed_session_cookie,
    respond_no_content, respond_rest, respond_unhandled_route_error, take_media_range,
};
use crate::csrf_guard::{InvalidHostPort, NO_REQUEST_AUTHORITY, request_authority};
use crate::login_rate_limiter::Decision;
use crate::{
    Admitted, LocalAuthority, OriginRequest, Resolved, RouteState, SESSION_COOKIE_NAME, Services,
    SessionCookieError, session_cookie,
};

const SESSION_COOKIE_MAX_AGE: u64 = 7 * 24 * 60 * 60;

/// Register the builtin login and logout routes. Login is public so an enforced anonymous request
/// can establish its first session. Logout checks CSRF before revoking an ambient session.
pub fn auth_routes() -> Router<RouteState> {
    let api = ServerTopLevel::API;
    Router::new()
        .route(&format!("/{api}/v1/login"), any(api_not_found).post(login))
        .route(
            &format!("/{api}/v1/logout"),
            any(api_not_found).post(logout),
        )
}

async fn login(State(state): State<RouteState>, mut call: AuthCall) -> AuthResult<Response> {
    call.credential_preflight(&state, "Login requires Content-Type: application/json")
        .await?;
    // Rate limits use the actual TCP peer, never a client-supplied address.
    let peer = call.socket_peer();
    let LoginRequest { username, password } = call.receive().await?;
    // Keep the original UTF-16 code units and zero the owned buffer on every exit.
    let password = Zeroizing::new(password.0);
    let secure = state.inputs().transport.secure_cookie;
    let outcome = call
        .run(&state, move |services| {
            require_non_blank(&[("username", &username.0), ("password", &password)])?;
            // Four hex digits per code unit preserve the exact UTF-16 username in the limiter key.
            let mut username_key = String::with_capacity(username.0.len() * 4);
            for unit in &username.0 {
                write!(username_key, "{unit:04x}")?;
            }
            let decision = services.rate_limiter().check(&peer, &username_key);
            if let Decision::Throttle { backoff } = decision {
                return Ok(LoginAttempt::Throttled(backoff));
            }
            // There is no suspension point between an allowed decision and verifying the password.
            let outcome = services
                .login()
                .login(&credential_text(&username.0), &password)?;
            drop(password);
            let response = match outcome {
                LoginOutcome::Success(session) => {
                    respond_with_session(StatusCode::OK, &session, secure)?
                }
                // Disabled accounts give the same answer as a wrong password to avoid an account oracle.
                LoginOutcome::InvalidCredentials | LoginOutcome::Disabled => {
                    services.rate_limiter().record_failure(&peer, &username_key);
                    respond_error(
                        &Method::POST,
                        StatusCode::UNAUTHORIZED,
                        ErrorCodes::INVALID_CREDENTIALS,
                        "Invalid username or password",
                    )
                }
            };
            Ok(LoginAttempt::Finished(response))
        })
        .await?;
    match outcome {
        LoginAttempt::Finished(response) => Ok(response),
        LoginAttempt::Throttled(backoff) => {
            // Waiting on the async timer leaves both the runtime worker and blocking pool available.
            tokio::time::sleep(backoff).await;
            Ok(respond_error(
                &Method::POST,
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCodes::RATE_LIMITED,
                "Too many login attempts; retry later",
            ))
        }
    }
}

enum LoginAttempt {
    Finished(Response),
    Throttled(Duration),
}

async fn logout(State(state): State<RouteState>, mut call: AuthCall) -> AuthResult<Response> {
    let authority = call.origin_inputs(&state);
    let secure = state.inputs().transport.secure_cookie;
    call.run(&state, move |services| {
        authority.resolve_mutation(services)?;
        let mut response = respond_no_content();
        if let Some(cookie) = current_session_cookie(&authority.headers)? {
            // Revocation is idempotent for a stale or unknown cookie. Only a presented cookie
            // needs a clearing header.
            services.session().revoke(&cookie)?;
            response
                .headers_mut()
                .append(header::SET_COOKIE, session_set_cookie(None, secure)?);
        }
        Ok(response)
    })
    .await
}

/// Accept exactly one JSON media type. Split the header before comparing so an alternative
/// cannot hide behind the last value, while quoted parameter values can contain delimiters.
#[must_use]
pub fn has_auth_json_content_type(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).into_iter();
    let Some(raw) = values.next().filter(|_| values.next().is_none()) else {
        return false;
    };
    let raw = compat::decode_to_string(raw.as_bytes());
    let mut remainder = raw.as_str();
    let media = take_media_range(&mut remainder, |_, _| {});
    remainder.is_empty()
        && media.split_once('/').is_some_and(|(kind, subtype)| {
            compat::trim(kind).eq_ignore_ascii_case("application")
                && compat::trim(subtype).eq_ignore_ascii_case("json")
        })
}

/// The decoded opaque `pb_session` cookie the current request carries.
pub fn current_session_cookie(headers: &HeaderMap) -> Result<Option<String>, SessionCookieError> {
    session_cookie(headers)
}

pub(super) fn respond_with_session(
    status: StatusCode,
    session: &MintedSession,
    secure: bool,
) -> Result<Response, AuthRouteError> {
    let mut response = respond_rest(
        &Method::POST,
        status,
        &LoginResponse {
            csrf_token: encode_token_secret(&session.csrf_token),
        },
    )?;
    response.headers_mut().append(
        header::SET_COOKIE,
        session_set_cookie(Some(&session.plaintext), secure)?,
    );
    Ok(response)
}

fn session_set_cookie(value: Option<&str>, secure: bool) -> Result<HeaderValue, AuthRouteError> {
    let mut cookie = format!("{SESSION_COOKIE_NAME}=");
    if let Some(value) = value {
        for byte in value.bytes() {
            match byte {
                b' ' => cookie.push('+'),
                byte if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) => {
                    cookie.push(char::from(byte));
                }
                byte => write!(cookie, "%{byte:02X}")?,
            }
        }
        // Cookie expiry is a browser lifetime, independent of the session row's idle and absolute TTLs.
        let max_age = Duration::from_secs(SESSION_COOKIE_MAX_AGE)
            .try_into()
            .map_err(|_| AuthRouteError::CookieExpiry)?;
        let expires = compat::SystemClock
            .now()
            .checked_add(max_age)
            .ok_or(AuthRouteError::CookieExpiry)?;
        let weekday = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            [usize::from(expires.weekday().number_days_from_monday())];
        let month = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ][usize::from(u8::from(expires.month()) - 1)];
        let (hour, minute, second) = expires.to_hms();
        write!(
            cookie,
            "; Max-Age={SESSION_COOKIE_MAX_AGE}; Expires={weekday}, {:02} {month} {:04} {hour:02}:{minute:02}:{second:02} GMT",
            expires.day(),
            expires.year(),
        )?;
    } else {
        cookie.push_str("; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
    }
    cookie.push_str("; Path=/");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie.push_str("; HttpOnly; SameSite=Lax; $x-enc=URI_ENCODING");
    let mut value = HeaderValue::from_str(&cookie)?;
    value.set_sensitive(true);
    Ok(value)
}

/// Convert UTF-16 to UTF-8, replacing each unpaired surrogate with an ASCII question mark
/// when binding a username to SQLite or hashing a setup token.
pub(super) fn credential_text(value: &[u16]) -> String {
    char::decode_utf16(value.iter().copied())
        .map(|unit| unit.unwrap_or('?'))
        .collect()
}

pub(super) fn require_non_blank(fields: &[(&'static str, &[u16])]) -> Result<(), AuthRouteError> {
    for &(field, value) in fields {
        if char::decode_utf16(value.iter().copied())
            .all(|unit| unit.is_ok_and(compat::is_whitespace))
        {
            return Err(AuthRouteError::Blank(field));
        }
    }
    Ok(())
}

pub(super) struct AuthCall {
    request: Request,
    admitted: Admitted,
}

pub(super) type AuthResult<T> = Result<T, AuthRejection>;

pub(super) struct AuthRejection(Box<Response>);

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        *self.0
    }
}

impl<S: Send + Sync> FromRequest<S> for AuthCall {
    type Rejection = AuthRejection;

    async fn from_request(request: Request, _state: &S) -> AuthResult<Self> {
        let admitted = request
            .extensions()
            .get::<Admitted>()
            .cloned()
            .ok_or_else(|| {
                AuthRejection(Box::new(respond_unhandled_route_error(
                    request.method(),
                    request.uri(),
                    &MissingAdmission,
                )))
            })?;
        Ok(Self { request, admitted })
    }
}

impl AuthCall {
    pub(super) fn headers(&self) -> &HeaderMap {
        self.request.headers()
    }

    pub(super) fn socket_peer(&self) -> String {
        self.request
            .extensions()
            .get::<IpAddr>()
            .map_or_else(String::new, ToString::to_string)
    }

    pub(super) fn origin_inputs(&self, state: &RouteState) -> MutationOrigin {
        MutationOrigin {
            headers: self.headers().clone(),
            socket_peer: self.socket_peer(),
            local: self.request.extensions().get::<LocalAuthority>().copied(),
            state: state.clone(),
        }
    }

    pub(super) async fn run<T: Send + 'static>(
        &mut self,
        state: &RouteState,
        hop: impl FnOnce(&Services) -> Result<T, AuthRouteError> + Send + 'static,
    ) -> AuthResult<T> {
        let failure = match state.blocking().run(&self.admitted, hop).await {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(error)) => error,
            Err(error) => {
                return Err(AuthRejection(Box::new(respond_unhandled_route_error(
                    self.request.method(),
                    self.request.uri(),
                    &error,
                ))));
            }
        };
        Err(AuthRejection(Box::new(
            failure.respond(self.request.method(), self.request.uri()),
        )))
    }

    pub(super) async fn credential_preflight(
        &mut self,
        state: &RouteState,
        media_refusal: &'static str,
    ) -> AuthResult<()> {
        let headers = self.headers().clone();
        let peer = self.socket_peer();
        let inputs = state.clone();
        self.run(state, move |services| {
            // A stale cookie can ride this public request. The second transport check protects
            // credentials that are only in the body, before the handler reads any of it.
            resolve_or_refuse(services, &headers, &peer)?;
            if let Some(response) = refuse_if_insecure_context(
                &Method::POST,
                &headers,
                &peer,
                inputs.inputs().trusted_proxy_cidrs(),
            ) {
                return Err(AuthRouteError::Refused(Box::new(response)));
            }
            if !has_auth_json_content_type(&headers) {
                return Err(AuthRouteError::UnsupportedMedia(media_refusal));
            }
            Ok(())
        })
        .await
    }

    pub(super) async fn receive<T: RequestDto>(&mut self) -> AuthResult<T> {
        receive_auth_request(&mut self.request)
            .await
            .map_err(|error| {
                AuthRejection(Box::new(
                    error.respond(self.request.method(), self.request.uri()),
                ))
            })
    }
}

pub(super) struct MutationOrigin {
    headers: HeaderMap,
    socket_peer: String,
    local: Option<LocalAuthority>,
    state: RouteState,
}

impl MutationOrigin {
    pub(super) fn resolve_mutation(&self, services: &Services) -> Result<Resolved, AuthRouteError> {
        let resolved = resolve_or_refuse(services, &self.headers, &self.socket_peer)?;
        let authority = request_authority(&self.headers, self.local);
        let (request_host, request_port) = authority
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map_or(NO_REQUEST_AUTHORITY, |(host, port)| (host.as_str(), *port));
        let csrf = enforce_csrf(
            services,
            &OriginRequest {
                headers: &self.headers,
                socket_peer: &self.socket_peer,
                request_host,
                request_port,
                trusted_proxy_cidrs: self.state.inputs().trusted_proxy_cidrs(),
            },
            &resolved,
        );
        // A malformed explicit port only reaches the HTTP error boundary if the token passed.
        if let (Err(PrincipalRefusal::CrossOrigin), Err(error)) = (&csrf, authority) {
            return Err(error.into());
        }
        csrf?;
        Ok(resolved)
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum AuthRouteError {
    #[error(transparent)]
    Principal(#[from] PrincipalRefusal),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error(transparent)]
    Cookie(#[from] SessionCookieError),
    #[error(transparent)]
    HostPort(#[from] InvalidHostPort),
    #[error(transparent)]
    Header(#[from] http::header::InvalidHeaderValue),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Format(#[from] std::fmt::Error),
    #[error("Session cookie expiry is out of range")]
    CookieExpiry,
    #[error("{0}")]
    UnsupportedMedia(&'static str),
    #[error("{0} must not be blank")]
    Blank(&'static str),
    #[error("Authentication required")]
    Unauthorized,
    #[error("Request refused")]
    Refused(Box<Response>),
}

impl AuthRouteError {
    fn respond(self, method: &Method, uri: &Uri) -> Response {
        match self {
            Self::Principal(error) => error.respond(method, uri),
            Self::UnsupportedMedia(message) => respond_error(
                method,
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ErrorCodes::UNSUPPORTED_MEDIA_TYPE,
                message,
            ),
            Self::Blank(_) => respond_error(
                method,
                StatusCode::BAD_REQUEST,
                ErrorCodes::INVALID_AUTH_REQUEST,
                &self.to_string(),
            ),
            Self::Unauthorized => respond_error(
                method,
                StatusCode::UNAUTHORIZED,
                ErrorCodes::UNAUTHORIZED,
                &self.to_string(),
            ),
            Self::Cookie(_) => respond_malformed_session_cookie(method, uri),
            Self::Refused(response) => *response,
            error => respond_unhandled_route_error(method, uri, &error),
        }
    }
}
