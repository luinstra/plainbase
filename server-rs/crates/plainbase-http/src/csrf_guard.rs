//! Origin and CSRF token checks for browser requests.

use std::{fmt, net::SocketAddr};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::{HeaderMap, header};
use plainbase_config::net::RemoteAddress;
use plainbase_domain::{compat, principal::Principal};
use sha2::Sha256;
use sha2::digest::{CtOutput, Output};

use crate::principal_extraction::hex_digit;

pub const CSRF_HEADER: &str = "X-CSRF-Token";

/// The accepted connection's local address, supplied by the listener for requests without Host.
#[derive(Debug, Clone, Copy)]
pub struct LocalAuthority(pub SocketAddr);

// A NUL cannot appear in a Host header or socket address.
pub(super) const NO_REQUEST_AUTHORITY: (&str, i32) = ("\0", 0);

#[derive(Debug, thiserror::Error)]
#[error("invalid port \"{0}\" in the request authority")]
pub(super) struct InvalidHostPort(String);

pub(super) fn request_authority(
    headers: &HeaderMap,
    local: Option<LocalAuthority>,
) -> Result<Option<(String, i32)>, InvalidHostPort> {
    if let Some(value) = headers.get(header::HOST) {
        let raw = compat::decode_to_string(value.as_bytes());
        // CIO separates an explicit port at the last colon and otherwise uses the HTTP default.
        let (host, port) = match raw.rsplit_once(':') {
            Some((host, port)) => (
                host,
                compat::to_int_or_null(port).ok_or_else(|| InvalidHostPort(port.to_owned()))?,
            ),
            None => (raw.as_str(), 80),
        };
        return Ok(Some((host.to_owned(), port)));
    }
    Ok(local.map(|LocalAuthority(address)| {
        let host = match address {
            SocketAddr::V4(address) => address.ip().to_string(),
            SocketAddr::V6(address) => format!("[{}]", address.ip()),
        };
        (host, i32::from(address.port()))
    }))
}

pub struct OriginRequest<'a> {
    pub headers: &'a HeaderMap,
    pub socket_peer: &'a str,
    /// The request authority as seen by the HTTP connection, including the connector fallback.
    pub request_host: &'a str,
    pub request_port: i32,
    pub trusted_proxy_cidrs: &'a [String],
}

impl fmt::Debug for OriginRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OriginRequest")
            .field("socket_peer", &self.socket_peer)
            .field("request_host", &self.request_host)
            .field("request_port", &self.request_port)
            .finish_non_exhaustive()
    }
}

/// The route maps token and origin failures to distinct 403 error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum CsrfOutcome {
    Ok,
    TokenMismatch,
    CrossOrigin,
}

/// Synchronizer-token and secondary Origin checks for authenticated human mutations.
#[derive(Debug)]
pub struct CsrfGuard;

impl CsrfGuard {
    #[must_use]
    pub fn requires_csrf(principal: &Principal) -> bool {
        // An agent's bearer is explicit, and an anonymous caller has no session.
        matches!(principal, Principal::Human(_))
    }

    pub fn validate(request: &OriginRequest<'_>, expected_csrf: &[u8]) -> CsrfOutcome {
        let presented = request
            .headers
            .get(CSRF_HEADER)
            .and_then(|value| URL_SAFE_NO_PAD.decode(value.as_bytes()).ok());
        if !presented.is_some_and(|value| token_matches(&value, expected_csrf)) {
            return CsrfOutcome::TokenMismatch;
        }
        Self::validate_origin(request)
    }

    /// The proxy double-submit mechanism reuses this check after validating its own token.
    pub fn validate_origin(request: &OriginRequest<'_>) -> CsrfOutcome {
        // Route callers with neither Host nor a usable connector address cannot establish authority.
        if (request.request_host, request.request_port) == NO_REQUEST_AUTHORITY {
            return CsrfOutcome::CrossOrigin;
        }
        let headers = request.headers;
        let origin = headers
            .get(header::ORIGIN)
            .or_else(|| headers.get(header::REFERER))
            .map(|value| compat::decode_to_string(value.as_bytes()));
        let forwarded_host = headers
            .get("x-forwarded-host")
            .map(|value| compat::decode_to_string(value.as_bytes()));
        let forwarded_proto_values: Vec<_> = headers
            .get_all("x-forwarded-proto")
            .iter()
            .map(|value| compat::decode_to_string(value.as_bytes()))
            .collect();
        if Self::origin_verdict(
            origin.as_deref(),
            forwarded_host.as_deref(),
            &forwarded_proto_values,
            request.socket_peer,
            request.request_host,
            request.request_port,
            request.trusted_proxy_cidrs,
        ) {
            CsrfOutcome::Ok
        } else {
            CsrfOutcome::CrossOrigin
        }
    }

    #[must_use]
    pub fn origin_verdict(
        origin_or_referer: Option<&str>,
        forwarded_host: Option<&str>,
        forwarded_proto_values: &[String],
        socket_peer: &str,
        request_host: &str,
        request_port: i32,
        trusted_proxy_cidrs: &[String],
    ) -> bool {
        // The token is load-bearing. An intermediary may strip the secondary Origin signal.
        let Some(raw) = origin_or_referer else {
            return true;
        };
        let Some(origin) = parse_origin(raw) else {
            return false;
        };
        if let Some(forwarded_host) = forwarded_host
            && RemoteAddress::is_in_any_cidr(socket_peer, trusted_proxy_cidrs)
        {
            // TLS termination can rewrite the port. Only an allowlisted peer can name the external host.
            let host = forwarded_host.split(':').next().unwrap_or_default();
            let scheme_ok = forwarded_proto_values.is_empty()
                || RemoteAddress::forwarded_proto_is_https(forwarded_proto_values) == origin.https;
            return origin.host == compat::trim(host) && scheme_ok;
        }
        // A proxy that omits its forwarded host still gets the strict direct check.
        origin.host == request_host && origin.port == request_port
    }
}

fn token_matches(presented: &[u8], expected: &[u8]) -> bool {
    let same_length = presented.len() == expected.len();
    let expected = if expected.is_empty() { &[0] } else { expected };
    // Like MessageDigest.isEqual, use the first stored byte wherever the presented input extends past it.
    let bytes_match = presented
        .chunks(32)
        .enumerate()
        .fold(true, |matches, (block, presented)| {
            let mut left = Output::<Sha256>::default();
            let mut right = Output::<Sha256>::default();
            left[..presented.len()].copy_from_slice(presented);
            for (offset, byte) in right[..presented.len()].iter_mut().enumerate() {
                let index = block * 32 + offset;
                let stored_index = index * usize::from(index < expected.len());
                *byte = expected[stored_index];
            }
            matches & (CtOutput::<Sha256>::new(left) == CtOutput::new(right))
        });
    same_length & bytes_match
}

struct Origin<'a> {
    host: &'a str,
    port: i32,
    https: bool,
}

/// Extract the host, effective port and HTTPS flag for the origin check. Compare the host in its
/// original spelling. Resolve relative URLs against the localhost origin.
fn parse_origin(raw: &str) -> Option<Origin<'_>> {
    // At character zero, a query or fragment delimiter is part of the path for escape validation.
    if raw.starts_with(['?', '#']) && !valid_url_escapes(raw) {
        return None;
    }
    let raw = compat::trim(raw);
    let (scheme, rest) = match raw.find([':', '/', '?', '#']) {
        Some(i) if raw.as_bytes()[i] == b':' => {
            let scheme = &raw[..i];
            let mut chars = scheme.bytes();
            if !chars.next()?.is_ascii_alphabetic()
                || !chars.all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
            {
                return None;
            }
            (scheme.to_ascii_lowercase(), &raw[i + 1..])
        }
        _ => ("http".to_owned(), raw),
    };
    let tail = rest.trim_start_matches('/');
    let slashes = rest.len() - tail.len();
    let (host, specified_port) = match scheme.as_str() {
        "data" => (rest, 0),
        "about" | "tel" if slashes == 0 => (rest, 0),
        "mailto" if slashes == 0 => {
            let (user, host) = rest.split_once('@')?;
            valid_url_escapes(user).then_some((host, 0))?
        }
        "file" => {
            let (host, path) = match slashes {
                1 | 3 => ("", tail),
                2 => tail.split_once('/').unwrap_or((tail, "")),
                _ => return None,
            };
            valid_url_escapes(path).then_some((host, 0))?
        }
        "about" | "tel" | "mailto" => return None,
        _ => parse_hierarchical_origin(rest, tail, slashes)?,
    };
    let port = if specified_port == 0 {
        match scheme.as_str() {
            "http" | "ws" => 80,
            "https" | "wss" => 443,
            "socks" => 1080,
            _ => 0,
        }
    } else {
        specified_port
    };
    let host = if host.is_empty() && scheme != "file" {
        "localhost"
    } else {
        host
    };
    Some(Origin {
        host,
        port,
        https: scheme == "https",
    })
}

fn parse_hierarchical_origin<'a>(
    rest: &'a str,
    tail: &'a str,
    slashes: usize,
) -> Option<(&'a str, i32)> {
    let mut host = "";
    let mut port = 0;
    let mut suffix = rest;
    if slashes >= 2 {
        let authority_end = tail.find(['/', '\\', '?', '#']).unwrap_or(tail.len());
        let (authority, after_authority) = tail.split_at(authority_end);
        suffix = after_authority;
        let mut password = "";
        let mut user = "";
        let mut parts = authority.split('@').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                (host, port) = parse_origin_host(part)?;
            } else if let Some(colon) = port_colon(part) {
                user = &part[..colon];
                password = &part[colon + 1..];
            } else {
                user = part;
            }
        }
        if !valid_url_escapes(user) || !valid_url_escapes(password) {
            return None;
        }
    }

    // The builder decodes path, query and fragment even though the verdict only reads the authority.
    let (path_and_query, fragment) = suffix.split_once('#').unwrap_or((suffix, ""));
    let (path, query) = path_and_query
        .split_once('?')
        .unwrap_or((path_and_query, ""));
    let query_valid = query.split('&').take(1000).all(|parameter| {
        let name = parameter
            .split_once('=')
            .map_or(parameter, |(name, _)| name);
        compat::is_blank(name) || valid_url_escapes(parameter)
    });
    (valid_url_escapes(path) && query_valid && valid_url_escapes(fragment)).then_some((host, port))
}

fn parse_origin_host(authority: &str) -> Option<(&str, i32)> {
    let (host, port) = match port_colon(authority) {
        Some(colon) => (&authority[..colon], &authority[colon + 1..]),
        None => (authority, ""),
    };
    let port = if port.is_empty() {
        0
    } else {
        compat::to_int_or_null(port)?
    };
    (!host.chars().any(compat::is_whitespace) && (0..=65535).contains(&port))
        .then_some((host, port))
}

fn port_colon(authority: &str) -> Option<usize> {
    let mut bracketed = false;
    for (i, byte) in authority.bytes().enumerate() {
        match byte {
            b'[' => bracketed = true,
            b']' => bracketed = false,
            b':' if !bracketed => return Some(i),
            _ => {}
        }
    }
    None
}

fn valid_url_escapes(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    while bytes.any(|byte| byte == b'%') {
        if bytes.next().and_then(hex_digit).is_none() || bytes.next().and_then(hex_digit).is_none()
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::token_matches;

    #[test]
    fn csrf_token_compares_multiple_blocks_and_rejects_different_lengths() {
        let presented = [0; 65];
        let mut expected = presented;
        assert!(token_matches(&presented, &expected));
        expected[64] = 1;
        assert!(!token_matches(&presented, &expected));
        assert!(!token_matches(&presented, &expected[..64]));
        assert!(!token_matches(&presented, &[0; 66]));
        assert!(!token_matches(&presented, &[]));
    }
}
