//! Port of `server/src/main/kotlin/com/plainbase/frameworks/net/RemoteAddress.kt`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use ipnet::IpNet;
use plainbase_domain::kt;

/// Canonical ADR-0008 predicates shared by the bind guard, secure-context test and spoof check;
/// they consume these, never a hand-rolled string compare.
/// No sockets or DNS: looking up an attacker-controlled remote can block or spoof identity, and
/// resolving a bind name before binding the original name permits DNS rebinding. Unknown names
/// fail closed. Source identity is always the socket remote, never X-Forwarded-For.
#[derive(Debug)]
pub struct RemoteAddress;

impl RemoteAddress {
    /// Accepts 127/8, ::1, mapped IPv4 loopback and unbracketed localhost/ip6-localhost aliases.
    /// The mapped form is the classic bypass a naive compare with 127.0.0.1 misses.
    /// Ports are normalized first; wildcards are never legitimate loopback remotes.
    pub fn is_loopback_address(remote_host: &str) -> bool {
        let Some(host) = strip_port(remote_host) else {
            return false;
        };
        // hazard 4: Kotlin lowercases with the JDK's root-locale mapping, including non-ASCII text.
        let host = kt::lowercase(host);
        matches!(host.as_str(), "localhost" | "ip6-localhost")
            || parse_numeric_literal(&host).is_some_and(|address| address.is_loopback())
    }

    /// Unknown bind names count as exposed: the server binds the name, not one resolved address.
    /// Wildcards and routable literals are exposed too; only proven loopback is safe without DNS.
    pub fn is_non_loopback_bind(host: &str) -> bool {
        !Self::is_loopback_address(host)
    }

    /// Invalid remotes/networks contribute no match, and address families never cross.
    pub fn is_in_any_cidr(remote_host: &str, cidrs: &[String]) -> bool {
        let Some(remote) = strip_port(remote_host).and_then(parse_numeric_literal) else {
            return false;
        };
        cidrs
            .iter()
            .any(|cidr| parse_cidr(cidr).is_some_and(|network| network.contains(&remote)))
    }

    /// Requires at least one token and every repeated/comma-joined token to equal https.
    /// Empty tokens lose too: an appended blank must never make spoofed headers secure.
    pub fn forwarded_proto_is_https(forwarded_proto_values: &[String]) -> bool {
        !forwarded_proto_values.is_empty()
            && forwarded_proto_values.iter().all(|value| {
                value.split(',').all(|token| {
                    // hazard 5: Kotlin trim includes U+001C..U+001F and excludes U+0085.
                    let token = kt::trim(token);
                    // hazard 4: JDK equals(ignoreCase) also folds long-s to ASCII s. Exhaustively
                    // checked against JDK 25 for each character of the fixed word "https".
                    let mut chars = token.chars();
                    matches!(chars.next(), Some('h' | 'H'))
                        && matches!(chars.next(), Some('t' | 'T'))
                        && matches!(chars.next(), Some('t' | 'T'))
                        && matches!(chars.next(), Some('p' | 'P'))
                        && matches!(chars.next(), Some('s' | 'S' | '\u{017F}'))
                        && chars.next().is_none()
                })
            })
    }

    /// Config-load validation uses the same literal and prefix rules as runtime matching, so a
    /// missing or malformed prefix fails fast instead of silently weakening the bind guard.
    pub fn is_parseable_cidr(cidr: &str) -> bool {
        parse_cidr(cidr).is_some()
    }
}

fn strip_port(host_port: &str) -> Option<&str> {
    // hazard 5: normalize only Kotlin whitespace, not Rust's different whitespace set.
    let host = kt::trim(host_port);
    if let Some(bracketed) = host.strip_prefix('[') {
        // hazard 1: offsets stay internal; ASCII delimiters mark UTF-8 boundaries just as UTF-16.
        let (content, suffix) = bracketed.split_once(']')?;
        if !content.split('%').next()?.contains(':') {
            return None;
        }
        if !suffix.is_empty() && !suffix.strip_prefix(':').is_some_and(is_valid_port) {
            return None;
        }
        return Some(content);
    }
    if host.bytes().filter(|&b| b == b':').count() != 1 {
        return Some(host);
    }
    let (address, port) = host.split_once(':')?;
    is_valid_port(port).then_some(address)
}

fn is_valid_port(port: &str) -> bool {
    // hazard 8: unlike prefixes, ports allow ASCII digits only before Kotlin's integer parser.
    // hazard 14: checked i32 parsing rejects overflow even for arbitrarily long input.
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && kt::to_int_or_null(port).is_some_and(|value| (0..=65535).contains(&value))
}

fn parse_numeric_literal(host: &str) -> Option<IpAddr> {
    // hazard 9: own the no-DNS acceptance set, including strict dotted quads and ignored IPv6
    // scope suffixes; generic address/hostname parsers have different acceptance and identity.
    let literal = host.split('%').next()?;
    if literal.is_empty()
        || (host.contains('%') && !literal.contains(':'))
        || !literal
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || matches!(b, b'.' | b':'))
    {
        return None;
    }
    if !literal.contains(':') {
        return parse_ipv4(literal).map(IpAddr::V4);
    }
    if literal.contains('.') {
        let (prefix, suffix) = literal.rsplit_once(':')?;
        if prefix.contains('.') {
            return None;
        }
        parse_ipv4(suffix)?;
    }
    let address = parse_ipv6(literal)?;
    // hazard 9: Java ofLiteral returns Inet4Address for mapped IPv6, including hex spellings.
    // Convert before prefix bounds/containment so mapped networks have at most 32 prefix bits.
    Some(
        address
            .to_ipv4_mapped()
            .map_or(IpAddr::V6(address), IpAddr::V4),
    )
}

/// Exactly four ASCII 0..255 octets, without abbreviation or leading-zero ambiguity.
fn parse_ipv4(literal: &str) -> Option<Ipv4Addr> {
    let mut octets = [0; 4];
    let mut parts = literal.split('.');
    for octet in &mut octets {
        let part = parts.next()?;
        // hazard 1: after the ASCII guard, byte length equals Kotlin's UTF-16 octet length.
        if !part.bytes().all(|b| b.is_ascii_digit())
            || !(1..=3).contains(&part.len())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        // hazard 8: the ASCII guard makes u8 parsing equivalent to the bounded toIntOrNull.
        *octet = part.parse().ok()?;
    }
    parts.next().is_none().then_some(Ipv4Addr::from(octets))
}

fn parse_ipv6(literal: &str) -> Option<Ipv6Addr> {
    let (left, right) = match literal.split_once("::") {
        Some((left, right)) => (left, Some(right)),
        None => (literal, None),
    };
    let head = parse_ipv6_words(left)?;
    let tail = match right {
        Some(right) => Some(parse_ipv6_words(right)?),
        None => None,
    };
    let mut words = [0; 8];
    match tail {
        Some(tail) if head.len() + tail.len() < 8 => {
            words[..head.len()].copy_from_slice(&head);
            words[8 - tail.len()..].copy_from_slice(&tail);
        }
        None if head.len() == 8 => words.copy_from_slice(&head),
        _ => return None,
    }
    Some(Ipv6Addr::from(words))
}

fn parse_ipv6_words(part: &str) -> Option<Vec<u16>> {
    if part.is_empty() {
        return Some(Vec::new());
    }
    let mut words = Vec::new();
    for word in part.split(':') {
        if word.contains('.') {
            let [a, b, c, d] = parse_ipv4(word)?.octets();
            words.extend([u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]);
        } else {
            if word.is_empty() {
                return None;
            }
            // hazard 9: Java bounds the numeric hextet, not its width; 00000::1 is valid.
            words.push(u16::from_str_radix(word, 16).ok()?);
        }
        if words.len() > 8 {
            return None;
        }
    }
    Some(words)
}

fn parse_cidr(cidr: &str) -> Option<IpNet> {
    let (network, prefix) = cidr.split_once('/')?;
    // hazard 5: trim network and prefix independently with Kotlin's whitespace predicate.
    let network = parse_numeric_literal(kt::trim(network))?;
    // hazard 8: Kotlin prefixes accept a sign and BMP decimal digits, unlike generic CIDR parsers.
    // hazard 14: i32 overflow, negative prefixes and family-specific upper bounds all reject.
    let prefix = u8::try_from(kt::to_int_or_null(kt::trim(prefix))?).ok()?;
    IpNet::new(network, prefix).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The tables are the security spec: when a review finds a missed form, widen the table, not
    // just the code.
    macro_rules! address_case {
        ($name:ident, $method:ident, $input:expr, $expected:expr) => {
            #[test]
            fn $name() {
                let expected = $expected;
                assert_eq!(
                    RemoteAddress::$method($input),
                    expected,
                    "{}",
                    stringify!($input)
                );
            }
        };
    }
    address_case!(
        case_127_0_0_1_loopback_true,
        is_loopback_address,
        "127.0.0.1",
        true
    );
    address_case!(
        case_127_0_0_2_loopback_true,
        is_loopback_address,
        "127.0.0.2",
        true
    );
    address_case!(
        case_127_255_255_255_loopback_true,
        is_loopback_address,
        "127.255.255.255",
        true
    );
    address_case!(case_1_loopback_true, is_loopback_address, "::1", true);
    // IPv4-mapped loopback: the classic bypass.
    address_case!(
        ffff_127_0_0_1_loopback_true,
        is_loopback_address,
        "::ffff:127.0.0.1",
        true
    );
    address_case!(
        localhost_loopback_true,
        is_loopback_address,
        "localhost",
        true
    );
    address_case!(
        ip6_localhost_loopback_true,
        is_loopback_address,
        "ip6-localhost",
        true
    );
    address_case!(
        case_127_0_0_1_8080_loopback_true,
        is_loopback_address,
        "127.0.0.1:8080",
        true
    );
    address_case!(
        case_1_8080_loopback_true,
        is_loopback_address,
        "[::1]:8080",
        true
    );
    address_case!(
        case_127_0_0_1_0_loopback_true,
        is_loopback_address,
        "127.0.0.1:0",
        true
    );
    address_case!(
        case_127_0_0_1_65535_loopback_true,
        is_loopback_address,
        "127.0.0.1:65535",
        true
    );
    address_case!(
        case_1_8080_loopback_true_2,
        is_loopback_address,
        " [::1]:8080 ",
        true
    );
    address_case!(
        case_1_65535_loopback_true,
        is_loopback_address,
        "[::1]:65535",
        true
    );
    address_case!(
        ffff_127_0_0_1_8080_loopback_true,
        is_loopback_address,
        "[::ffff:127.0.0.1]:8080",
        true
    );
    address_case!(
        case_10_0_0_5_loopback_false,
        is_loopback_address,
        "10.0.0.5",
        false
    );
    address_case!(
        case_203_0_113_7_loopback_false,
        is_loopback_address,
        "203.0.113.7",
        false
    );
    address_case!(
        case_2001_db8_1_loopback_false,
        is_loopback_address,
        "2001:db8::1",
        false
    );
    // A wildcard is never a legitimate remote.
    address_case!(
        case_0_0_0_0_loopback_false,
        is_loopback_address,
        "0.0.0.0",
        false
    );
    address_case!(loopback_false, is_loopback_address, "::", false);
    // An arbitrary hostname remote is non-loopback: fail closed, no DNS.
    address_case!(
        example_com_loopback_false,
        is_loopback_address,
        "example.com",
        false
    );
    // Only the exact literal localhost is loopback, never a name containing it.
    address_case!(
        localhost_example_com_loopback_false,
        is_loopback_address,
        "localhost.example.com",
        false
    );
    // A name that classically resolves to 127.0.0.1 is still non-loopback: no DNS.
    address_case!(
        localhost_localdomain_loopback_false,
        is_loopback_address,
        "localhost.localdomain",
        false
    );
    // An unterminated bracket or a garbage suffix after it is unparseable, so fail closed.
    address_case!(case_1_loopback_false, is_loopback_address, "[::1", false);
    address_case!(
        case_1_junk_loopback_false,
        is_loopback_address,
        "[::1]junk",
        false
    );
    // A zone id is stripped before classification, so this is the same as ::1.
    address_case!(
        case_1_lo0_loopback_true,
        is_loopback_address,
        "::1%lo0",
        true
    );
    // IPv4 zone suffixes are rejected before zone stripping.
    address_case!(
        case_127_0_0_1_lo0_loopback_false,
        is_loopback_address,
        "127.0.0.1%lo0",
        false
    );
    address_case!(
        fe80_1_eth0_loopback_false,
        is_loopback_address,
        "fe80::1%eth0",
        false
    );
    // A bare zone with no literal, or garbage bearing a zone, is unparseable, so fail closed.
    address_case!(eth0_loopback_false, is_loopback_address, "%eth0", false);
    address_case!(
        garbage_eth0_loopback_false,
        is_loopback_address,
        "garbage%eth0",
        false
    );
    // Dotted hex must not reach hostname resolution.
    address_case!(
        dead_beef_loopback_false,
        is_loopback_address,
        "dead.beef",
        false
    );
    address_case!(
        case_127_1_loopback_false,
        is_loopback_address,
        "127.1",
        false
    );
    address_case!(
        case_010_0_0_1_loopback_false,
        is_loopback_address,
        "010.0.0.1",
        false
    );
    address_case!(
        case_127_000_0_1_loopback_false,
        is_loopback_address,
        "127.000.0.1",
        false
    );
    address_case!(
        case_127_0_0_1_loopback_false,
        is_loopback_address,
        "127.+0.0.1",
        false
    );
    address_case!(
        case_127_0_0_1_loopback_false_2,
        is_loopback_address,
        "127.-0.0.1",
        false
    );
    address_case!(
        case_١٢٧_0_0_1_loopback_false,
        is_loopback_address,
        "١٢٧.0.0.1",
        false
    );
    address_case!(
        case_127_0_0_1_abc_loopback_false,
        is_loopback_address,
        "127.0.0.1:abc",
        false
    );
    address_case!(
        case_1_٨٠_loopback_false,
        is_loopback_address,
        "[::1]:٨٠",
        false
    );
    address_case!(
        case_127_0_0_1_loopback_false_3,
        is_loopback_address,
        "127.0.0.1:",
        false
    );
    address_case!(
        case_127_0_0_1_٨٠_loopback_false,
        is_loopback_address,
        "127.0.0.1:٨٠",
        false
    );
    address_case!(
        case_127_0_0_1_80_loopback_false,
        is_loopback_address,
        "127.0.0.1:+80",
        false
    );
    address_case!(
        case_127_0_0_1_1_loopback_false,
        is_loopback_address,
        "127.0.0.1:-1",
        false
    );
    address_case!(
        case_127_0_0_1_8_0_loopback_false,
        is_loopback_address,
        "127.0.0.1:8 0",
        false
    );
    address_case!(
        case_127_0_0_1_65536_loopback_false,
        is_loopback_address,
        "127.0.0.1:65536",
        false
    );
    address_case!(
        case_127_0_0_1_999999999999999999999999_loopback_false,
        is_loopback_address,
        "127.0.0.1:999999999999999999999999",
        false
    );
    address_case!(
        case_1_loopback_false_3,
        is_loopback_address,
        "[::1]:",
        false
    );
    address_case!(
        case_1_abc_loopback_false,
        is_loopback_address,
        "[::1]:abc",
        false
    );
    address_case!(
        case_1_80_loopback_false,
        is_loopback_address,
        "[::1]:+80",
        false
    );
    address_case!(
        case_1_1_loopback_false,
        is_loopback_address,
        "[::1]:-1",
        false
    );
    address_case!(
        case_1_8_0_loopback_false,
        is_loopback_address,
        "[::1]:8 0",
        false
    );
    address_case!(
        case_1_65536_loopback_false,
        is_loopback_address,
        "[::1]:65536",
        false
    );
    address_case!(
        case_1_999999999999999999999999_loopback_false,
        is_loopback_address,
        "[::1]:999999999999999999999999",
        false
    );
    address_case!(
        localhost_loopback_false,
        is_loopback_address,
        "[localhost]",
        false
    );
    address_case!(
        case_127_0_0_1_zone_loopback_false,
        is_loopback_address,
        "[127.0.0.1%:zone]",
        false
    );
    address_case!(case_1_loopback_false_4, is_loopback_address, ".::1", false);
    address_case!(case_1_loopback_false_5, is_loopback_address, ":::1", false);
    address_case!(
        ffff_127_1_loopback_false,
        is_loopback_address,
        "::ffff:127.1",
        false
    );
    address_case!(
        ffff_١٢٧_0_0_1_loopback_false,
        is_loopback_address,
        "[::ffff:١٢٧.0.0.1]",
        false
    );
    address_case!(loopback_false_2, is_loopback_address, "", false);
    // The wildcard is the guard's primary target: it is the default host.
    address_case!(
        case_0_0_0_0_non_loopback_bind_true,
        is_non_loopback_bind,
        "0.0.0.0",
        true
    );
    address_case!(non_loopback_bind_true, is_non_loopback_bind, "::", true);
    address_case!(non_loopback_bind_true_2, is_non_loopback_bind, "[::]", true);
    address_case!(
        case_10_0_0_5_non_loopback_bind_true,
        is_non_loopback_bind,
        "10.0.0.5",
        true
    );
    address_case!(
        case_203_0_113_7_non_loopback_bind_true,
        is_non_loopback_bind,
        "203.0.113.7",
        true
    );
    address_case!(
        case_2001_db8_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "2001:db8::1",
        true
    );
    address_case!(
        case_127_0_0_1_non_loopback_bind_false,
        is_non_loopback_bind,
        "127.0.0.1",
        false
    );
    address_case!(
        case_1_non_loopback_bind_false,
        is_non_loopback_bind,
        "::1",
        false
    );
    address_case!(
        case_1_non_loopback_bind_false_2,
        is_non_loopback_bind,
        "[::1]",
        false
    );
    address_case!(
        ffff_127_0_0_1_non_loopback_bind_false,
        is_non_loopback_bind,
        "::ffff:127.0.0.1",
        false
    );
    address_case!(
        localhost_non_loopback_bind_false,
        is_non_loopback_bind,
        "localhost",
        false
    );
    address_case!(
        ip6_localhost_non_loopback_bind_false,
        is_non_loopback_bind,
        "ip6-localhost",
        false
    );
    // A non-literal bind hostname is never DNS-resolved (a TOCTOU and DNS-rebinding bypass): even a
    // name that would resolve to 127.0.0.1 classifies as non-loopback, because the server binds the
    // name, not the one resolved result that happened to be read.
    address_case!(
        example_com_non_loopback_bind_true,
        is_non_loopback_bind,
        "example.com",
        true
    );
    address_case!(
        localhost_localdomain_non_loopback_bind_true,
        is_non_loopback_bind,
        "localhost.localdomain",
        true
    );
    address_case!(
        dead_beef_non_loopback_bind_true,
        is_non_loopback_bind,
        "dead.beef",
        true
    );
    address_case!(
        case_١٢٧_0_0_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "١٢٧.0.0.1",
        true
    );
    address_case!(
        localhost_non_loopback_bind_true,
        is_non_loopback_bind,
        "[localhost]",
        true
    );
    address_case!(
        case_127_0_0_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "[127.0.0.1]",
        true
    );
    address_case!(
        case_127_0_0_1_zone_non_loopback_bind_true,
        is_non_loopback_bind,
        "[127.0.0.1%:zone]",
        true
    );
    address_case!(
        case_1_non_loopback_bind_true,
        is_non_loopback_bind,
        ".::1",
        true
    );
    address_case!(
        case_1_non_loopback_bind_true_2,
        is_non_loopback_bind,
        ":::1",
        true
    );
    address_case!(
        ffff_127_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "::ffff:127.1",
        true
    );
    address_case!(
        ffff_١٢٧_0_0_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "[::ffff:١٢٧.0.0.1]",
        true
    );
    address_case!(
        case_127_0_0_1_lo0_non_loopback_bind_true,
        is_non_loopback_bind,
        "127.0.0.1%lo0",
        true
    );
    address_case!(
        case_127_0_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "127.0.1",
        true
    );
    address_case!(
        case_127_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "127.1",
        true
    );
    address_case!(
        case_127_0_1_non_loopback_bind_true_2,
        is_non_loopback_bind,
        "127..0.1",
        true
    );
    address_case!(
        case_2130706433_non_loopback_bind_true,
        is_non_loopback_bind,
        "2130706433",
        true
    );
    address_case!(
        case_010_0_0_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "010.0.0.1",
        true
    );
    address_case!(
        case_127_000_0_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "127.000.0.1",
        true
    );
    address_case!(
        case_256_0_0_1_non_loopback_bind_true,
        is_non_loopback_bind,
        "256.0.0.1",
        true
    );
    address_case!(
        case_127_0_0_1_non_loopback_bind_true_2,
        is_non_loopback_bind,
        "127.+0.0.1",
        true
    );
    address_case!(
        case_127_0_0_1_non_loopback_bind_true_3,
        is_non_loopback_bind,
        "127.-0.0.1",
        true
    );
    address_case!(
        case_127_0_0_1_abc_non_loopback_bind_true,
        is_non_loopback_bind,
        "127.0.0.1:abc",
        true
    );
    // An unterminated bracket, a garbage suffix or an empty bind host is unparseable, so it fails
    // closed as exposed.
    address_case!(
        case_1_non_loopback_bind_true_3,
        is_non_loopback_bind,
        "[::1",
        true
    );
    address_case!(
        case_1_junk_non_loopback_bind_true,
        is_non_loopback_bind,
        "[::1]junk",
        true
    );
    address_case!(non_loopback_bind_true_3, is_non_loopback_bind, "", true);
    address_case!(
        case_10_0_0_0_8_parseable_cidr_true,
        is_parseable_cidr,
        "10.0.0.0/8",
        true
    );
    address_case!(
        case_192_168_0_0_16_parseable_cidr_true,
        is_parseable_cidr,
        "192.168.0.0/16",
        true
    );
    address_case!(
        case_10_1_2_3_32_parseable_cidr_true,
        is_parseable_cidr,
        "10.1.2.3/32",
        true
    );
    address_case!(
        case_2001_db8_32_parseable_cidr_true,
        is_parseable_cidr,
        "2001:db8::/32",
        true
    );
    address_case!(case_0_parseable_cidr_true, is_parseable_cidr, "::/0", true);
    address_case!(
        case_2001_db8_128_parseable_cidr_true,
        is_parseable_cidr,
        "2001:db8::/128",
        true
    );
    // A bare address with no prefix is not a CIDR.
    address_case!(
        case_10_0_0_0_parseable_cidr_false,
        is_parseable_cidr,
        "10.0.0.0",
        false
    );
    address_case!(
        not_a_cidr_parseable_cidr_false,
        is_parseable_cidr,
        "not-a-cidr",
        false
    );
    address_case!(
        case_10_0_0_0_33_parseable_cidr_false,
        is_parseable_cidr,
        "10.0.0.0/33",
        false
    );
    // Abbreviated IPv4 must not mask a typo.
    address_case!(
        case_10_0_8_parseable_cidr_false,
        is_parseable_cidr,
        "10.0/8",
        false
    );
    // A dropped octet must fail fast, not silently expand.
    address_case!(
        case_192_168_1_24_parseable_cidr_false,
        is_parseable_cidr,
        "192.168.1/24",
        false
    );
    address_case!(
        case_10_8_parseable_cidr_false,
        is_parseable_cidr,
        "10/8",
        false
    );
    // A leading-zero octet is rejected for its octal ambiguity.
    address_case!(
        case_010_0_0_0_8_parseable_cidr_false,
        is_parseable_cidr,
        "010.0.0.0/8",
        false
    );
    address_case!(
        case_10_0_0_256_8_parseable_cidr_false,
        is_parseable_cidr,
        "10.0.0.256/8",
        false
    );
    address_case!(
        case_2001_db8_129_parseable_cidr_false,
        is_parseable_cidr,
        "2001:db8::/129",
        false
    );
    address_case!(
        case_10_0_0_0_1_parseable_cidr_false,
        is_parseable_cidr,
        "10.0.0.0/-1",
        false
    );
    address_case!(
        case_10_0_0_0_abc_parseable_cidr_false,
        is_parseable_cidr,
        "10.0.0.0/abc",
        false
    );
    address_case!(
        dead_beef_8_parseable_cidr_false,
        is_parseable_cidr,
        "dead.beef/8",
        false
    );
    address_case!(
        case_١٢٧_0_0_0_8_parseable_cidr_false,
        is_parseable_cidr,
        "١٢٧.0.0.0/8",
        false
    );
    address_case!(
        ffff_010_0_0_0_8_parseable_cidr_false,
        is_parseable_cidr,
        "::ffff:010.0.0.0/8",
        false
    );
    address_case!(
        ffff_127_1_8_parseable_cidr_false,
        is_parseable_cidr,
        "::ffff:127.1/8",
        false
    );
    address_case!(
        case_1_128_parseable_cidr_false,
        is_parseable_cidr,
        ".::1/128",
        false
    );
    address_case!(
        case_1_128_parseable_cidr_false_2,
        is_parseable_cidr,
        ":::1/128",
        false
    );
    address_case!(
        ffff_١٢٧_0_0_1_128_parseable_cidr_false,
        is_parseable_cidr,
        "[::ffff:١٢٧.0.0.1]/128",
        false
    );
    address_case!(
        case_127_0_0_1_zone_8_parseable_cidr_false,
        is_parseable_cidr,
        "[127.0.0.1%:zone]/8",
        false
    );
    address_case!(
        case_127_0_0_0_lo0_8_parseable_cidr_false,
        is_parseable_cidr,
        "127.0.0.0%lo0/8",
        false
    );
    address_case!(
        case_127_0_1_8_parseable_cidr_false,
        is_parseable_cidr,
        "127.0.1/8",
        false
    );
    address_case!(
        case_127_0_1_8_parseable_cidr_false_2,
        is_parseable_cidr,
        "127..0.1/8",
        false
    );
    address_case!(
        case_2130706433_8_parseable_cidr_false,
        is_parseable_cidr,
        "2130706433/8",
        false
    );
    address_case!(
        case_256_0_0_1_8_parseable_cidr_false,
        is_parseable_cidr,
        "256.0.0.1/8",
        false
    );
    address_case!(
        case_127_000_0_1_8_parseable_cidr_false,
        is_parseable_cidr,
        "127.000.0.1/8",
        false
    );
    address_case!(parseable_cidr_false, is_parseable_cidr, "", false);
    address_case!(
        https_https_true,
        forwarded_proto_is_https,
        &["https".into()],
        true
    );
    address_case!(
        https_https_https_true,
        forwarded_proto_is_https,
        &["https".into(), "https".into()],
        true
    );
    address_case!(
        https_https_true_2,
        forwarded_proto_is_https,
        &["HTTPS".into()],
        true
    );
    address_case!(
        https_https_https_true_2,
        forwarded_proto_is_https,
        &["https,https".into()],
        true
    );
    address_case!(https_false, forwarded_proto_is_https, &[], false);
    address_case!(
        http_https_false,
        forwarded_proto_is_https,
        &["http".into()],
        false
    );
    address_case!(
        https_http_https_false,
        forwarded_proto_is_https,
        &["https".into(), "http".into()],
        false
    );
    // A mixed comma list loses: a spoofer appends http.
    address_case!(
        https_http_https_false_2,
        forwarded_proto_is_https,
        &["https,http".into()],
        false
    );
    address_case!(
        http_https_https_false,
        forwarded_proto_is_https,
        &["http,https".into()],
        false
    );
    address_case!(https_false_2, forwarded_proto_is_https, &["".into()], false);
    // A trailing empty token is a spoofer-appended blank and must not be filtered away.
    address_case!(
        https_https_false,
        forwarded_proto_is_https,
        &["https,".into()],
        false
    );
    address_case!(
        https_https_false_2,
        forwarded_proto_is_https,
        &["https".into(), "".into()],
        false
    );
    address_case!(
        https_https_false_3,
        forwarded_proto_is_https,
        &[",https".into()],
        false
    );
    address_case!(
        https_https_https_false,
        forwarded_proto_is_https,
        &["https,,https".into()],
        false
    );

    #[test]
    fn an_ipv4_remote_inside_a_24_matches_outside_does_not() {
        assert!(RemoteAddress::is_in_any_cidr(
            "192.168.1.50",
            &["192.168.1.0/24".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "192.168.2.50",
            &["192.168.1.0/24".into()]
        ));
    }

    #[test]
    fn an_ipv6_remote_inside_a_64_matches_outside_does_not() {
        assert!(RemoteAddress::is_in_any_cidr(
            "2001:db8:0:1::5",
            &["2001:db8:0:1::/64".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "2001:db8:0:2::5",
            &["2001:db8:0:1::/64".into()]
        ));
    }

    #[test]
    fn families_never_cross_an_ipv4_remote_is_never_inside_an_ipv6_cidr() {
        assert!(!RemoteAddress::is_in_any_cidr(
            "10.0.0.5",
            &["2001:db8::/32".into()]
        ));
    }

    #[test]
    fn any_of_a_remote_inside_one_of_several_cidrs_matches() {
        assert!(RemoteAddress::is_in_any_cidr(
            "172.16.0.9",
            &["10.0.0.0/8".into(), "172.16.0.0/12".into()]
        ));
    }

    #[test]
    fn a_malformed_cidr_contributes_no_match_fail_closed() {
        assert!(!RemoteAddress::is_in_any_cidr(
            "10.0.0.5",
            &["not-a-cidr".into(), "10.0.0.0".into()]
        ));
    }

    #[test]
    fn an_empty_allowlist_never_matches() {
        assert!(!RemoteAddress::is_in_any_cidr("10.0.0.5", &[]));
    }

    #[test]
    fn a_32_host_match_is_exact() {
        assert!(RemoteAddress::is_in_any_cidr(
            "10.1.2.3",
            &["10.1.2.3/32".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "10.1.2.4",
            &["10.1.2.3/32".into()]
        ));
    }

    #[test]
    fn a_remote_bearing_a_zone_classifies_the_same_as_its_zoneless_form_the_zone_is_stripped() {
        assert!(RemoteAddress::is_in_any_cidr(
            "fe80::1%eth0",
            &["fe80::/16".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "fe80::1%eth0",
            &["2001:db8::/32".into()]
        ));
    }

    #[test]
    fn strict_ipv4_parsing_applies_to_runtime_cidr_matching_including_embedded_ipv4() {
        assert!(!RemoteAddress::is_in_any_cidr(
            "127.1",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "010.0.0.1",
            &["10.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "::ffff:010.0.0.1",
            &["10.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "dead.beef",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "[127.0.0.1%:zone]",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(".::1", &["::/0".into()]));
        assert!(!RemoteAddress::is_in_any_cidr(":::1", &["::/0".into()]));
        assert!(!RemoteAddress::is_in_any_cidr(
            "::ffff:127.1",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "[::ffff:١٢٧.0.0.1]",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "127.0.0.1%lo0",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "127.0.1",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "127..0.1",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "2130706433",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "256.0.0.1",
            &["127.0.0.0/8".into()]
        ));
    }

    #[test]
    fn a_mapped_ipv4_literal_still_matches_an_ipv4_cidr() {
        assert!(RemoteAddress::is_in_any_cidr(
            "::ffff:127.0.0.1",
            &["127.0.0.0/8".into()]
        ));
    }

    #[test]
    fn a_spoofed_x_forwarded_for_is_never_consulted_there_is_no_xff_input_to_flip_a_verdict() {
        // The helper exposes no X-Forwarded-For path at all. A non-loopback socket remote stays
        // non-loopback regardless of any header a client could forge: the loopback verdict is a
        // pure function of the socket remote, and a routable remote is never loopback.
        assert!(!RemoteAddress::is_loopback_address("203.0.113.7"));
    }

    #[test]
    fn literal_parsing_preserves_canonical_mapped_and_zoned_addresses() {
        assert!(RemoteAddress::is_loopback_address("127.0.0.1"));
        assert!(RemoteAddress::is_loopback_address("::1%lo0"));
        assert!(RemoteAddress::is_loopback_address("::ffff:127.0.0.1"));
        assert!(RemoteAddress::is_loopback_address(
            "[::ffff:127.0.0.1]:8080"
        ));
        assert!(!RemoteAddress::is_loopback_address("2001:db8::1"));
        assert!(RemoteAddress::is_in_any_cidr(
            "::ffff:127.0.0.1",
            &["127.0.0.0/8".into()]
        ));
        assert!(RemoteAddress::is_in_any_cidr(
            "[::ffff:127.0.0.1]:8080",
            &["127.0.0.0/8".into()]
        ));
        assert!(RemoteAddress::is_in_any_cidr(
            "fe80::1%eth0",
            &["fe80::/16".into()]
        ));
        assert!(RemoteAddress::is_non_loopback_bind("127.1"));
        assert!(!RemoteAddress::is_loopback_address("127.0.0.1%lo0"));
        assert!(!RemoteAddress::is_in_any_cidr(
            "127.0.0.1%lo0",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "10.0.0.5",
            &["2001:db8::/32".into()]
        ));
    }

    #[test]
    fn literal_parsing_rejects_abbreviated_unicode_and_mapped_malformed_ipv4() {
        for input in [
            "127.1",
            "010.0.0.1",
            "127.000.0.1",
            "256.0.0.1",
            "::ffff:010.0.0.1",
            "::ffff:127.1",
            "::ffff:127.000.0.1",
            "١٢٧.0.0.1",
            "127.0.0.1%lo0",
            "127.0.1",
            "127..0.1",
            "2130706433",
            "127.+0.0.1",
            "127.-0.0.1",
            "dead.beef",
            ".::1",
            ":::1",
            "[::ffff:١٢٧.0.0.1]",
        ] {
            assert!(!RemoteAddress::is_loopback_address(input), "{input:?}");
        }
        assert!(!RemoteAddress::is_parseable_cidr("١٢٧.0.0.0/8"));
        assert!(!RemoteAddress::is_parseable_cidr("127.0.0.0%lo0/8"));
        assert!(!RemoteAddress::is_parseable_cidr("::ffff:127.1/8"));
        assert!(!RemoteAddress::is_in_any_cidr(
            "dead.beef",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "[127.0.0.1%:zone]",
            &["127.0.0.0/8".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "[::ffff:١٢٧.0.0.1]",
            &["127.0.0.0/8".into()]
        ));
        assert!(RemoteAddress::is_non_loopback_bind("[127.0.0.1%:zone]"));
        assert!(RemoteAddress::is_non_loopback_bind("127.0.0.1%lo0"));
    }

    #[test]
    fn literal_parsing_validates_ports_and_preserves_aliases() {
        for input in [
            "127.0.0.1:0",
            "127.0.0.1:8080",
            "127.0.0.1:65535",
            "[::1]",
            "[::1]:0",
            "[::1]:8080",
            "[::1]:65535",
            "[::ffff:127.0.0.1]:8080",
        ] {
            assert!(RemoteAddress::is_loopback_address(input), "{input:?}");
        }
        for input in [
            "127.0.0.1:abc",
            "127.0.0.1:",
            "127.0.0.1:٨٠",
            "127.0.0.1:+80",
            "127.0.0.1:-1",
            "127.0.0.1:8 0",
            "127.0.0.1:65536",
            "127.0.0.1:999999999999999999999999",
            "[127.0.0.1%:zone]",
            "[::1]:",
            "[::1]:abc",
            "[::1]:٨٠",
            "[::1]:+80",
            "[::1]:-1",
            "[::1]:8 0",
            "[::1]:65536",
            "[::1]:999999999999999999999999",
            "[::1]junk",
            "[::1",
            "[localhost]",
            "[127.0.0.1]",
        ] {
            assert!(!RemoteAddress::is_loopback_address(input), "{input:?}");
        }
        assert!(RemoteAddress::is_loopback_address("LOCALHOST:8080"));
        assert!(RemoteAddress::is_loopback_address("ip6-localhost"));
        assert!(!RemoteAddress::is_loopback_address("::1:8080"));
    }

    #[test]
    fn mapped_networks_use_ipv4_prefix_bounds_even_for_hex_spelling() {
        for network in ["::ffff:127.0.0.0", "::ffff:7f00:0", "0:0:0:0:0:ffff:7f00:0"] {
            assert!(RemoteAddress::is_parseable_cidr(&format!("{network}/32")));
            assert!(!RemoteAddress::is_parseable_cidr(&format!("{network}/33")));
            assert!(RemoteAddress::is_in_any_cidr(
                "::ffff:7f00:1",
                &[format!("{network}/8")]
            ));
            assert!(!RemoteAddress::is_in_any_cidr(
                "::1",
                &[format!("{network}/0")]
            ));
        }
        // IPv4-compatible IPv6 is not the mapped form and retains its IPv6 identity.
        assert!(!RemoteAddress::is_loopback_address("::127.0.0.1"));
        assert!(RemoteAddress::is_parseable_cidr("::127.0.0.1/128"));
    }

    #[test]
    fn zero_extended_ipv6_words_are_bounded_by_value_not_width() {
        for zeroes in [5, 10, 40, 100, 1000] {
            let padding = "0".repeat(zeroes);
            assert!(RemoteAddress::is_loopback_address(&format!("{padding}::1")));
            assert!(RemoteAddress::is_loopback_address(&format!(
                "{padding}::ffff:127.0.0.1"
            )));
            assert!(RemoteAddress::is_parseable_cidr(&format!(
                "{padding}::ffff/128"
            )));
            assert!(!RemoteAddress::is_parseable_cidr(&format!(
                "{padding}::10000/128"
            )));
        }
    }

    #[test]
    fn cidr_prefixes_preserve_signed_unicode_and_overflow_behavior() {
        for prefix in [
            "+8",
            "٨",
            "８",
            "0000000000000000000000000000000008",
            "-0",
            "+0",
        ] {
            let cidr = format!("127.0.0.0/{prefix}");
            assert!(RemoteAddress::is_parseable_cidr(&cidr), "{cidr:?}");
            assert!(RemoteAddress::is_in_any_cidr("127.1.2.3", &[cidr]));
        }
        for prefix in [
            "2147483647",
            "2147483648",
            "-2147483648",
            "-2147483649",
            "𝟠",
            "1/2",
            "+",
            "-1",
        ] {
            assert!(!RemoteAddress::is_parseable_cidr(&format!(
                "127.0.0.0/{prefix}"
            )));
        }
        // A run of leading zeroes is accepted even when it exceeds a machine integer's width.
        assert!(RemoteAddress::is_loopback_address(
            "127.0.0.1:00000000000000000000000000000000080"
        ));
        assert!(!RemoteAddress::is_loopback_address("127.0.0.1:٨٠"));
    }

    #[test]
    fn scope_suffixes_are_ignored_only_after_an_ipv6_literal() {
        for suffix in ["", "lo0", "%", "unknown:scope%name", "garbage]"] {
            assert!(RemoteAddress::is_loopback_address(&format!("::1%{suffix}")));
            assert!(RemoteAddress::is_in_any_cidr(
                &format!("fe80::1%{suffix}"),
                &["fe80::/16".into()]
            ));
            assert!(RemoteAddress::is_parseable_cidr(&format!(
                "fe80::%{suffix}/16"
            )));
            assert!(!RemoteAddress::is_loopback_address(&format!(
                "127.0.0.1%{suffix}"
            )));
        }
        assert!(!RemoteAddress::is_loopback_address("[127.0.0.1%:scope]"));
        assert!(!RemoteAddress::is_in_any_cidr(
            "[::1]",
            &["[::1]/128".into()]
        ));
    }

    #[test]
    fn kotlin_whitespace_and_simple_case_mapping_remain_distinct() {
        assert!(RemoteAddress::is_loopback_address(
            "\u{1c}LOCALHOST:80\u{1f}"
        ));
        assert!(!RemoteAddress::is_loopback_address("\u{85}localhost\u{85}"));
        assert!(RemoteAddress::is_parseable_cidr(
            "\u{a0}127.0.0.0\u{1c}/\u{1f}+8\u{a0}"
        ));
        assert!(RemoteAddress::forwarded_proto_is_https(&[
            "\u{1c}HTTPſ\u{1f}, HttPs".into()
        ]));
        assert!(!RemoteAddress::forwarded_proto_is_https(&[
            "\u{85}https\u{85}".into()
        ]));
        assert!(!RemoteAddress::is_loopback_address("localhoſt"));
    }

    #[test]
    fn cidr_prefix_containment_checks_partial_bytes_and_family_zero() {
        assert!(RemoteAddress::is_in_any_cidr(
            "10.1.127.255",
            &["10.1.0.1/17".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "10.1.128.0",
            &["10.1.0.1/17".into()]
        ));
        assert!(RemoteAddress::is_in_any_cidr(
            "2001:db8:0:1::1",
            &["2001:db8::/63".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr(
            "2001:db8:0:2::1",
            &["2001:db8::/63".into()]
        ));
        assert!(!RemoteAddress::is_in_any_cidr("::1", &["0.0.0.0/0".into()]));
        assert!(!RemoteAddress::is_in_any_cidr(
            "127.0.0.1",
            &["::/0".into()]
        ));
    }

    #[test]
    fn classifications_match_jvm_oracle() {
        // Produced from this checkout's unchanged RemoteAddress.kt, compiled directly with Kotlin
        // 2.4.20, on JDK 25.0.2. Hex-encoded UTF-8 keeps empty and control-bearing inputs intact.
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/net/remote_address_oracle.tsv"
        ));
        let mut count = 0;
        for row in fixture.split('\n').filter(|row| !row.is_empty()) {
            let mut columns: Vec<_> = row.split('\t').collect();
            let expected = columns.pop().unwrap().parse::<bool>().unwrap();
            let mode = columns[0];
            let inputs: Vec<_> = columns[1..]
                .iter()
                .map(|hex| {
                    let bytes = hex
                        .as_bytes()
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| {
                            u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()
                        })
                        .collect();
                    String::from_utf8(bytes).unwrap()
                })
                .collect();
            let actual = match mode {
                "loopback" => RemoteAddress::is_loopback_address(&inputs[0]),
                "bind" => RemoteAddress::is_non_loopback_bind(&inputs[0]),
                "parse" => RemoteAddress::is_parseable_cidr(&inputs[0]),
                "cidr" => RemoteAddress::is_in_any_cidr(&inputs[0], &inputs[1..]),
                "proto" => RemoteAddress::forwarded_proto_is_https(&inputs),
                _ => panic!("unknown oracle mode {mode}"),
            };
            assert_eq!(actual, expected, "{mode}: {inputs:?}");
            count += 1;
        }
        assert_eq!(count, 924);
    }

    #[test]
    fn numeric_parsing_has_no_dns_or_async_operations() {
        let production = include_str!("remote_address.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for forbidden in [
            "ToSocketAddrs",
            "lookup_host",
            "tokio",
            "std::fs",
            "TcpStream",
            "UdpSocket",
            "parse::<IpAddr>",
            "parse::<Ipv6Addr>",
        ] {
            assert!(
                !production.contains(forbidden),
                "forbidden operation: {forbidden}"
            );
        }
    }
}
