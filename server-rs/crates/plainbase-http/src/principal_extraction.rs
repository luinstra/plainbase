//! Principal extraction from HTTP credentials and trusted proxy headers.

use std::fmt;
use std::sync::LazyLock;

use http::{HeaderMap, header};
use plainbase_config::net::RemoteAddress;
use plainbase_domain::compat;
use plainbase_domain::principal::{Human, Principal, TOKEN_PREFIX, TokenSecretHasher};
use plainbase_domain::repository::StoreError;
use plainbase_domain::service::{ApiTokenService, Authenticated, SessionService};
use plainbase_security::TokenHasher;
use regex::Regex;

use crate::is_secure_context;

/// The secret header's name is fixed. Only the proxy identity header's name is configurable.
/// Keep every value so a client-appended duplicate cannot win a first- or last-value selection.
pub const PROXY_SECRET_HEADER: &str = "X-Plainbase-Proxy-Secret";
/// The role-key issuer for a proxy-asserted human.
pub const PROXY_ISSUER: &str = "proxy";
/// Shared by session extraction and the routes that set or clear the cookie.
pub const SESSION_COOKIE_NAME: &str = "pb_session";

const MAX_PROXY_IDENTITY_LENGTH: usize = 256;
const BEARER_PREFIX: &str = "Bearer ";

/// Credential-free extraction for callers without an identity source.
pub fn extract_anonymous_principal() -> Principal {
    Principal::Anonymous
}

/// A refusal is distinct from an anonymous caller so the HTTP layer can report the right status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrincipalExtraction {
    Resolved(Resolved),
    /// A credential arrived over an insecure transport and was never authenticated.
    InsecureTransportRefused,
    /// A trusted proxy supplied a malformed subject after its transport and secret were verified.
    ProxyIdentityRejected(ProxyRejectReason),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Resolved {
    pub principal: Principal,
    /// The expected synchronizer token for a cookie session. Proxy double-submit validation
    /// checks its own token. Bearer and anonymous callers have no token here.
    pub csrf_token: Option<Vec<u8>>,
    pub source: Option<Source>,
}

impl fmt::Debug for Resolved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resolved")
            .field("principal", &self.principal)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl Resolved {
    /// A bearer or anonymous principal has no cookie or proxy CSRF mechanism.
    pub fn without_source(principal: Principal) -> Self {
        Self {
            principal,
            csrf_token: None,
            source: None,
        }
    }
}

/// The CSRF guard uses the source to select the appropriate validation mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Cookie,
    Proxy,
}

/// Why a trusted proxy's subject was refused as `invalid_proxy_identity`.
/// The rejection carries no header value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyRejectReason {
    MultiValue,
    Blank,
    ControlChars,
    Oversized,
    InvalidUtf8,
}

pub struct PrincipalExtractionInput<'a> {
    pub bearer: Option<&'a str>,
    pub cookie: Option<&'a str>,
    /// The actual TCP peer's host, independent of forwarding headers.
    pub remote_host: &'a str,
    pub forwarded_proto_values: &'a [&'a [u8]],
    pub trusted_proxy_cidrs: &'a [String],
    pub builtin_auth_enabled: bool,
    pub proxy_auth_enabled: bool,
    pub proxy_identity_values: &'a [&'a [u8]],
    pub presented_proxy_secrets: &'a [&'a [u8]],
    pub configured_proxy_secret: Option<&'a str>,
}

impl fmt::Debug for PrincipalExtractionInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrincipalExtractionInput")
            .field("remote_host", &self.remote_host)
            .field("builtin_auth_enabled", &self.builtin_auth_enabled)
            .field("proxy_auth_enabled", &self.proxy_auth_enabled)
            .finish_non_exhaustive()
    }
}

/// Resolve a credential only after checking its transport. Store failures reach the HTTP error
/// handler as errors so an unavailable credential store cannot be mistaken for an anonymous caller.
/// The proxy resolver runs only after the transport gate and after bearer and session resolution.
pub fn decide_principal_extraction(
    input: PrincipalExtractionInput<'_>,
    authenticate_bearer: impl FnOnce(&str) -> Result<Principal, StoreError>,
    authenticate_cookie: impl FnOnce(&str) -> Result<Option<Authenticated>, StoreError>,
) -> Result<PrincipalExtraction, StoreError> {
    let bearer = input.bearer.filter(|value| value.starts_with(TOKEN_PREFIX));
    // A leftover session cookie must never authenticate a human after a switch away from builtin auth.
    let cookie = input.cookie.filter(|_| input.builtin_auth_enabled);
    // Even an empty identity header counts as a presented credential when proxy auth is enabled.
    let proxy_identity_present =
        input.proxy_auth_enabled && !input.proxy_identity_values.is_empty();
    if bearer.is_none() && cookie.is_none() && !proxy_identity_present {
        return Ok(PrincipalExtraction::Resolved(Resolved::without_source(
            extract_anonymous_principal(),
        )));
    }

    // Decode every proto value as UTF-8 with replacement. A replacement character cannot match HTTPS.
    let forwarded_proto_values: Vec<_> = input
        .forwarded_proto_values
        .iter()
        .map(|value| compat::decode_to_string(value))
        .collect();
    if !is_secure_context(
        input.remote_host,
        &forwarded_proto_values,
        input.trusted_proxy_cidrs,
    ) {
        if proxy_identity_present {
            log_proxy_gate_failure(input.remote_host, input.trusted_proxy_cidrs);
        }
        return Ok(PrincipalExtraction::InsecureTransportRefused);
    }

    resolve_secure_principal(
        bearer,
        cookie,
        proxy_identity_present,
        authenticate_bearer,
        authenticate_cookie,
        || {
            resolve_proxy_identity(
                input.proxy_identity_values,
                input.presented_proxy_secrets,
                input.configured_proxy_secret,
                input.remote_host,
            )
        },
    )
}

fn resolve_secure_principal(
    bearer: Option<&str>,
    cookie: Option<&str>,
    proxy_identity_present: bool,
    authenticate_bearer: impl FnOnce(&str) -> Result<Principal, StoreError>,
    authenticate_cookie: impl FnOnce(&str) -> Result<Option<Authenticated>, StoreError>,
    resolve_proxy: impl FnOnce() -> PrincipalExtraction,
) -> Result<PrincipalExtraction, StoreError> {
    // A stray cookie or proxy header must not change the identity of a bearer-authenticated agent.
    if let Some(bearer) = bearer {
        let principal = authenticate_bearer(bearer)?;
        if principal != Principal::Anonymous {
            return Ok(PrincipalExtraction::Resolved(Resolved::without_source(
                principal,
            )));
        }
    }
    if let Some(cookie) = cookie
        && let Some(session) = authenticate_cookie(cookie)?
    {
        return Ok(PrincipalExtraction::Resolved(Resolved {
            principal: Principal::Human(session.principal),
            csrf_token: Some(session.csrf_token),
            source: Some(Source::Cookie),
        }));
    }
    if proxy_identity_present {
        return Ok(resolve_proxy());
    }
    Ok(PrincipalExtraction::Resolved(Resolved::without_source(
        extract_anonymous_principal(),
    )))
}

fn log_proxy_gate_failure(remote_host: &str, trusted_proxy_cidrs: &[String]) {
    // Keep the client refusal identical. The socket peer is the only request value in the diagnostic.
    if RemoteAddress::is_in_any_cidr(remote_host, trusted_proxy_cidrs) {
        tracing::info!(
            "proxy auth: proto mismatch \u{2014} peer {remote_host} in-CIDR but X-Forwarded-Proto not all-https; refused (transport insecure)"
        );
    } else {
        tracing::info!(
            "proxy auth: CIDR miss \u{2014} socket peer {remote_host} not in trustedProxyCidrs; refused (transport insecure)"
        );
    }
}

fn resolve_proxy_identity(
    identities: &[&[u8]],
    presented_secrets: &[&[u8]],
    configured_secret: Option<&str>,
    remote_host: &str,
) -> PrincipalExtraction {
    // A bad secret always looks anonymous. Only a trusted proxy can surface an invalid-identity refusal.
    if !secret_matches(presented_secrets, configured_secret) {
        tracing::info!(
            "proxy auth: secret mismatch from {remote_host} (transport trusted, secret absent/wrong/duplicate) \u{2014} not authenticated"
        );
        return PrincipalExtraction::Resolved(Resolved::without_source(Principal::Anonymous));
    }

    use ProxyRejectReason::{Blank, ControlChars, InvalidUtf8, MultiValue, Oversized};
    let reject = PrincipalExtraction::ProxyIdentityRejected;
    let [raw] = identities else {
        return reject(MultiValue);
    };
    let Ok(value) = std::str::from_utf8(raw) else {
        return reject(InvalidUtf8);
    };
    let value = compat::trim(value);
    if value.is_empty() {
        return reject(Blank);
    }
    if value.chars().any(char::is_control) {
        return reject(ControlChars);
    }
    // The role-key limit counts UTF-16 code units, so a supplementary character counts twice.
    if value.encode_utf16().count() > MAX_PROXY_IDENTITY_LENGTH {
        return reject(Oversized);
    }
    PrincipalExtraction::Resolved(Resolved {
        principal: Principal::Human(Human {
            issuer: PROXY_ISSUER.to_owned(),
            external_id: value.to_owned(),
        }),
        csrf_token: None,
        source: Some(Source::Proxy),
    })
}

fn secret_matches(presented_secrets: &[&[u8]], configured_secret: Option<&str>) -> bool {
    let presented = match presented_secrets {
        [] => &[][..],
        [value] => value,
        _ => return false,
    };
    let Some(configured) = configured_secret else {
        return false;
    };
    // The empty substitute keeps missing and wrong secrets on the same fixed-digest compare path.
    let presented = compat::decode_to_string(presented);
    TokenHasher.verify(
        presented.as_bytes(),
        Some(&TokenHasher.hash(configured.as_bytes())),
    )
}

pub struct PrincipalRequest<'a> {
    pub headers: &'a HeaderMap,
    /// Use the accept loop's socket peer. Forwarding headers only describe the transport protocol.
    pub socket_peer: &'a str,
    pub trusted_proxy_cidrs: &'a [String],
    pub builtin_auth_enabled: bool,
    pub proxy_auth_enabled: bool,
    pub proxy_identity_header: &'a str,
    pub configured_proxy_secret: Option<&'a str>,
}

impl fmt::Debug for PrincipalRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrincipalRequest")
            .field("socket_peer", &self.socket_peer)
            .field("builtin_auth_enabled", &self.builtin_auth_enabled)
            .field("proxy_auth_enabled", &self.proxy_auth_enabled)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PrincipalExtractionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    SessionCookie(#[from] SessionCookieError),
}

/// Read the ordinary HTTP request at the credential seam. The caller owns error response mapping.
pub fn extract_principal(
    request: PrincipalRequest<'_>,
    tokens: &ApiTokenService,
    sessions: Option<&SessionService>,
) -> Result<PrincipalExtraction, PrincipalExtractionError> {
    let bearer = bearer_token(request.headers);
    let cookie = sessions
        .map(|_| session_cookie(request.headers))
        .transpose()?
        .flatten();
    let forwarded_proto_values = header_values(request.headers, "x-forwarded-proto");
    let proxy_identity_values = header_values(request.headers, request.proxy_identity_header);
    let presented_proxy_secrets = header_values(request.headers, PROXY_SECRET_HEADER);
    Ok(decide_principal_extraction(
        PrincipalExtractionInput {
            bearer: bearer.as_deref(),
            cookie: cookie.as_deref(),
            remote_host: request.socket_peer,
            forwarded_proto_values: &forwarded_proto_values,
            trusted_proxy_cidrs: request.trusted_proxy_cidrs,
            builtin_auth_enabled: request.builtin_auth_enabled,
            proxy_auth_enabled: request.proxy_auth_enabled,
            proxy_identity_values: &proxy_identity_values,
            presented_proxy_secrets: &presented_proxy_secrets,
            configured_proxy_secret: request.configured_proxy_secret,
        },
        |raw| tokens.authenticate(raw),
        |raw| match sessions {
            Some(service) => service.authenticate(raw),
            None => Ok(None),
        },
    )?)
}

fn header_values<'a>(headers: &'a HeaderMap, name: &str) -> Vec<&'a [u8]> {
    headers
        .get_all(name)
        .iter()
        .map(|value| value.as_bytes())
        .collect()
}

/// Read the first Authorization value and recognize the Bearer scheme independently of token type.
#[must_use]
pub fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let authorization = compat::decode_to_string(headers.get(header::AUTHORIZATION)?.as_bytes());
    let authorization = compat::trim(&authorization);
    let (prefix, token) = authorization.split_at_checked(BEARER_PREFIX.len())?;
    let token = compat::trim(token);
    (prefix.eq_ignore_ascii_case(BEARER_PREFIX) && !token.is_empty()).then(|| token.to_owned())
}

/// Read the raw client cookie using the last matching name across all Cookie fields.
#[must_use]
pub fn request_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    static COOKIE_PAIR: LazyLock<Regex> = LazyLock::new(|| {
        // The cookie grammar uses ASCII whitespace and allows semicolons inside quotes.
        Regex::new(r#"(^|;)[\x09-\x0d ]*([^;={}\x09-\x0d ]+)[\x09-\x0d ]*(=[\x09-\x0d ]*("[^"]*"|[^;]*))?"#)
            .expect("static client-cookie pattern")
    });
    let mut cookie = None;
    for header in headers.get_all(header::COOKIE) {
        let value = compat::decode_to_string(header.as_bytes());
        for matching in COOKIE_PAIR
            .captures_iter(&value)
            .filter(|pair| &pair[2] == name)
        {
            let value = matching.get(4).map_or("", |part| part.as_str());
            let unquoted = value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'));
            cookie = Some(unquoted.unwrap_or(value).to_owned());
        }
    }
    cookie
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("malformed percent escape in session cookie")]
pub struct SessionCookieError;

/// Session transport uses URI encoding even though minted session tokens need no escapes.
pub fn session_cookie(headers: &HeaderMap) -> Result<Option<String>, SessionCookieError> {
    let Some(value) = request_cookie(headers, SESSION_COOKIE_NAME) else {
        return Ok(None);
    };
    let mut raw = value.bytes();
    let mut decoded = Vec::with_capacity(value.len());
    while let Some(byte) = raw.next() {
        decoded.push(match byte {
            b'+' => b' ',
            b'%' => {
                let high = raw.next().and_then(hex_digit).ok_or(SessionCookieError)?;
                let low = raw.next().and_then(hex_digit).ok_or(SessionCookieError)?;
                high * 16 + low
            }
            byte => byte,
        });
    }
    Ok(Some(compat::decode_to_string(&decoded)))
}

pub(crate) fn hex_digit(byte: u8) -> Option<u8> {
    u8::try_from(char::from(byte).to_digit(16)?).ok()
}
