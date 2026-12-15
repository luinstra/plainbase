//! Config diagnostics and URL predicates derived from an already-loaded configuration.

use plainbase_domain::compat;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{CommitGlob, CommitGlobError};

use crate::{ConfigSource, PlainbaseConfig, StorageBackend, ThemeRejectionReason};

/// Pure normalized-value derivations shared by config loading and runtime consumers.
#[derive(Debug)]
pub struct ConfigValuePolicy;

impl ConfigValuePolicy {
    /// Pure theme diagnostics retain the key and rejection category, never the rejected value.
    pub fn theme_warnings(config: &PlainbaseConfig) -> Vec<String> {
        config
            .theme
            .rejections
            .iter()
            .map(|rejection| {
                // A rejection without a value type renders it as "null".
                let found = rejection.value_type.as_deref().unwrap_or("null");
                let segments: Vec<&str> = rejection.key.split('.').collect();
                let named_or_roots = matches!(segments.as_slice(), ["theme", "named" | "roots", ..]);
                let reason = match rejection.reason {
                    ThemeRejectionReason::NotABlock if named_or_roots => format!("must be a table (found {found})"),
                    ThemeRejectionReason::NotABlock => {
                        format!("must be a block such as [theme] with light = \"<name>.css\" (found {found})")
                    }
                    ThemeRejectionReason::Null => "is null (remove the key to use the bundled theme)".to_owned(),
                    ThemeRejectionReason::NotAString => format!("is not a string (found {found})"),
                    ThemeRejectionReason::Blank => "is blank".to_owned(),
                    ThemeRejectionReason::NotALeaf => concat!(
                        "is not a DATA_DIR theme name: optionally themes/, then 1 to 64 ASCII letters, digits, '_' or '-' ",
                        "starting with a letter or digit, then .css, .yaml or .yml"
                    )
                    .to_owned(),
                    ThemeRejectionReason::OverrideName => {
                        "uses a name reserved for the fixed DATA_DIR/custom.css override and cannot be selected".to_owned()
                    }
                    ThemeRejectionReason::NotAName => concat!(
                        "key is not a theme name: a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)* of 2 to 32 characters, ",
                        "other than default, light and dark"
                    )
                    .to_owned(),
                    ThemeRejectionReason::UnknownTheme => "names no theme listed under theme.named".to_owned(),
                    ThemeRejectionReason::UnknownRoot => "key is not a configured root".to_owned(),
                };
                let fallback = match segments.as_slice() {
                    ["theme"] => "light and dark themes",
                    ["theme", "light"] => "light theme",
                    ["theme", "named", _, "light"] => "light theme",
                    ["theme", "named", _, "dark"] => "dark theme",
                    // Any other rejected entry is dropped, so no bundled theme stands in for it.
                    _ if named_or_roots => return format!("{} {reason}; ignoring it", rejection.key),
                    _ => "dark theme",
                };
                format!("{} {reason}; serving the bundled {fallback}", rejection.key)
            })
            .collect()
    }

    /// Parses the already-validated direct-commit glob strings with their declaring root.
    // Config decoding rejects malformed globs, but public fields let a hand-built config reach this.
    // Route-context wiring calls this during resource construction; a failure rolls construction
    // back and propagates the same error, aborting startup.
    pub fn agent_direct_commit_globs(
        config: &PlainbaseConfig,
    ) -> Result<Vec<CommitGlob>, CommitGlobError> {
        let primary = config
            .auth
            .agent_direct_commit_globs
            .iter()
            .map(|raw| CommitGlob::parse(raw, RootName::PRIMARY));
        // Keep the declared root order.
        let by_root = config
            .auth
            .agent_direct_commit_globs_by_root
            .iter()
            .flat_map(|(root, globs)| {
                globs
                    .iter()
                    .map(move |raw| CommitGlob::parse(raw, root.clone()))
            });
        primary.chain(by_root).collect()
    }

    /// Pure storage diagnostics; filesystem inspection and logging stay with their consumers.
    pub fn storage_warnings(config: &PlainbaseConfig) -> Vec<String> {
        let mut warnings = Vec::new();
        if config.storage.backend == StorageBackend::Local
            && !config.storage.ignored_object_keys.is_empty()
        {
            warnings.push(format!(
                "storage.backend=local ignores the configured object-storage key(s): {} (set storage.backend=object to use them)",
                config.storage.ignored_object_keys.join(", ")
            ));
        }
        if config.storage.backend == StorageBackend::Object
            && config.content_dir_source != ConfigSource::Default
        {
            warnings.push(format!(
                "storage.backend=object ignores CONTENT_DIR (explicitly set via {}): \
                 the bucket is the authority and the local mirror lives inside DATA_DIR",
                lowercase_name(config.content_dir_source)
            ));
        }
        warnings
    }

    /// Managed extras alone retain CONTENT_DIR as primary; only a declared primary makes that value ignored.
    pub fn ignored_content_dir_warning(config: &PlainbaseConfig) -> Option<String> {
        (config.roots.primary_declared && config.content_dir_source != ConfigSource::Default).then(|| {
            format!(
                "[roots] is configured: the explicitly set CONTENT_DIR/contentDir (via {}) is ignored - \
                 primary's path comes from roots.docs.path",
                lowercase_name(config.content_dir_source)
            )
        })
    }

    /// Pure warnings for direct-commit globs attached to roots that deny page writes. Walk from `roots.list` because
    /// primary globs live outside the by-root map, so this includes them.
    pub fn editable_glob_warnings(config: &PlainbaseConfig) -> Vec<String> {
        let auth = &config.auth;
        let globbed = |root: &RootName| {
            (*root == RootName::PRIMARY && !auth.agent_direct_commit_globs.is_empty())
                || auth
                    .agent_direct_commit_globs_by_root
                    .get(root)
                    .is_some_and(|globs| !globs.is_empty())
        };
        config
            .roots
            .list()
            .iter()
            .filter(|root| !root.editable && globbed(&root.name))
            .map(|root| {
                let name = root.name.value();
                format!(
                    "auth.agentDirectCommit declares direct-commit globs for root '{name}', but roots.{name} is editable = false \
                     - the globs can never authorize anything there, because the root refuses page writes outright. \
                     Set editable = true, or drop the globs."
                )
            })
            .collect()
    }

    /// True iff `value` is an absolute HTTP(S) URL with a host.
    pub fn is_absolute_http_url(value: &str) -> bool {
        Uri::parse(value).is_some_and(|uri| {
            matches!(uri.scheme.as_deref(), Some("http" | "https")) && uri.host.is_some()
        })
    }

    /// True iff `value` has an HTTPS scheme.
    pub fn is_https_url(value: &str) -> bool {
        Uri::parse(value).is_some_and(|uri| uri.scheme.as_deref() == Some("https"))
    }
}

/// The source's name in lowercase, as warnings spell it.
fn lowercase_name(source: ConfigSource) -> &'static str {
    match source {
        ConfigSource::Env => "env",
        ConfigSource::File => "file",
        ConfigSource::Default => "default",
    }
}

/// What the two URL predicates read from a URI reference: whether it parses, its scheme and its host.
// A hand-written RFC 2396 parser, not a URL crate, with deliberate departures from strict RFC 2396: unescaped
// visible non-ASCII is accepted (`scan_escape`), a port must fit an i32 but has no range check, an IPv6 literal may
// carry a `%` scope id (`parse_server`), plus those noted on other `UriParser` methods. The differential corpus
// test is the contract, not RFC 2396: the accepted set, registry-versus-server authority and a missing host stay
// exactly what existing configs were checked against. A URL crate follows the WHATWG rules: it accepts an underscore
// in a host, which RFC 2396 reads as a registry authority without a host.
struct Uri {
    scheme: Option<String>,
    host: Option<String>,
}

impl Uri {
    /// `None` when `value` is not a URI reference under this grammar.
    fn parse(value: &str) -> Option<Uri> {
        // The grammar runs over UTF-16 units: a supplementary character is two surrogate units, each accepted
        // where unescaped visible non-ASCII is.
        let input: Vec<u16> = value.encode_utf16().collect();
        let mut parser = UriParser {
            input: &input,
            scheme: None,
            host: None,
            ipv6_byte_count: 0,
        };
        parser.parse().ok()?;
        let text = |(start, end): (usize, usize)| {
            // A successful parse records scheme and host ranges only over ASCII grammar.
            String::from_utf16(&input[start..end]).expect("a URI scheme or host is ASCII")
        };
        Some(Uri {
            scheme: parser.scheme.map(text),
            host: parser.host.map(text),
        })
    }
}

/// A parse failure. Only the failure itself is observable, so it carries no reason or position.
struct UriSyntaxError;

type Parsed<T> = Result<T, UriSyntaxError>;

// Character-class masks for the RFC 2396 productions: bit `c` of the low mask admits char `c` below 64, bit `c - 64`
// of the high mask admits char `c` from 64 to 127. Bit 0 of a low mask (`L_ESCAPED`) makes `UriParser::scan` also
// admit `%XX` escapes and visible non-ASCII.
const L_DIGIT: u64 = 0x3FF000000000000;
const H_DIGIT: u64 = 0;
const L_ALPHA: u64 = 0;
const H_ALPHA: u64 = 0x7FFFFFE07FFFFFE;
const L_ALPHANUM: u64 = L_DIGIT | L_ALPHA;
const H_ALPHANUM: u64 = H_DIGIT | H_ALPHA;
const L_HEX: u64 = L_DIGIT;
const H_HEX: u64 = 0x7E0000007E;
const L_MARK: u64 = 0x678200000000;
const H_MARK: u64 = 0x4000000080000000;
const L_UNRESERVED: u64 = L_ALPHANUM | L_MARK;
const H_UNRESERVED: u64 = H_ALPHANUM | H_MARK;
const L_RESERVED: u64 = 0xAC00985000000000;
const H_RESERVED: u64 = 0x28000001;
const L_ESCAPED: u64 = 1;
const H_ESCAPED: u64 = 0;
const L_URIC: u64 = L_RESERVED | L_UNRESERVED | L_ESCAPED;
const H_URIC: u64 = H_RESERVED | H_UNRESERVED | H_ESCAPED;
const L_PCHAR: u64 = L_UNRESERVED | L_ESCAPED | 0x2400185000000000;
const H_PCHAR: u64 = H_UNRESERVED | H_ESCAPED | 0x1;
const L_PATH: u64 = L_PCHAR | 0x800800000000000;
const H_PATH: u64 = H_PCHAR;
const L_DASH: u64 = 0x200000000000;
const H_DASH: u64 = 0;
const L_DOT: u64 = 0x400000000000;
const H_DOT: u64 = 0;
const L_USERINFO: u64 = L_UNRESERVED | L_ESCAPED | 0x2C00185000000000;
const H_USERINFO: u64 = H_UNRESERVED | H_ESCAPED;
const L_REG_NAME: u64 = L_UNRESERVED | L_ESCAPED | 0x2C00185000000000;
const H_REG_NAME: u64 = H_UNRESERVED | H_ESCAPED | 0x1;
const L_SERVER: u64 = L_USERINFO | L_ALPHANUM | L_DASH | 0x400400000000000;
const H_SERVER: u64 = H_USERINFO | H_ALPHANUM | H_DASH | 0x28000001;
const L_SERVER_PERCENT: u64 = L_SERVER | 0x2000000000;
const H_SERVER_PERCENT: u64 = H_SERVER;
const L_SCHEME: u64 = L_ALPHA | L_DIGIT | 0x680000000000;
const H_SCHEME: u64 = H_ALPHA | H_DIGIT;
const L_SCOPE_ID: u64 = L_ALPHANUM | 0x400000000000;
const H_SCOPE_ID: u64 = H_ALPHANUM | 0x80000000;

/// NUL has no mask slot and never matches; nothing at or above 128 matches a mask.
fn mask_matches(unit: u16, low: u64, high: u64) -> bool {
    match unit {
        0 => false,
        1..=63 => (1u64 << unit) & low != 0,
        64..=127 => (1u64 << (unit - 64)) & high != 0,
        _ => false,
    }
}

/// A space separator: general category Zs, Zl or Zp. A surrogate half is Cs, so it is not a space.
// Categories come from ICU4X's Unicode 16 tables; the invisible-units test pins `is_space_char` or `is_iso_control`
// against the recorded set for every unit from U+0080 to U+FFFF.
fn is_space_char(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(|c| {
        let category = compat::character_get_type(c);
        // One sample per separator category, since the category enum belongs to the domain's Unicode tables.
        [' ', '\u{2028}', '\u{2029}']
            .into_iter()
            .any(|sample| compat::character_get_type(sample) == category)
    })
}

/// A C0 control, DEL or a C1 control.
fn is_iso_control(unit: u16) -> bool {
    unit <= 0x1F || (0x7F..=0x9F).contains(&unit)
}

/// An RFC 2396 URI-reference parser that never requires a server-based authority. Positions are UTF-16 indexes and
/// ranges are `[start, end)`. Only the components the predicates read are kept.
struct UriParser<'a> {
    input: &'a [u16],
    scheme: Option<(usize, usize)>,
    host: Option<(usize, usize)>,
    ipv6_byte_count: u32,
}

impl UriParser<'_> {
    fn unit(&self, index: usize) -> u16 {
        self.input[index]
    }

    /// Whether `[start, end)` begins with `c`.
    fn at(&self, start: usize, end: usize, c: char) -> bool {
        start < end && u32::from(self.unit(start)) == u32::from(c)
    }

    /// Whether `[start, end)` begins with the ASCII string `s`.
    fn at_str(&self, start: usize, end: usize, s: &str) -> bool {
        end.checked_sub(start).is_some_and(|room| s.len() <= room)
            && s.bytes()
                .enumerate()
                .all(|(i, b)| self.unit(start + i) == u16::from(b))
    }

    fn is_one_of(unit: u16, chars: &str) -> bool {
        chars.bytes().any(|b| u16::from(b) == unit)
    }

    /// Skips one `c` at `start`, if present.
    fn scan_char(&self, start: usize, end: usize, c: char) -> usize {
        if self.at(start, end, c) {
            start + 1
        } else {
            start
        }
    }

    /// Scans to the first char of `stop`, or `end`; `None` if a char of `err` comes first.
    fn scan_err_stop(&self, start: usize, end: usize, err: &str, stop: &str) -> Option<usize> {
        let mut p = start;
        while p < end {
            let unit = self.unit(p);
            if Self::is_one_of(unit, err) {
                return None;
            }
            if Self::is_one_of(unit, stop) {
                break;
            }
            p += 1;
        }
        Some(p)
    }

    /// Scans to the first char of `stop`, or `end`.
    fn scan_stop(&self, start: usize, end: usize, stop: &str) -> usize {
        let mut p = start;
        while p < end && !Self::is_one_of(self.unit(p), stop) {
            p += 1;
        }
        p
    }

    /// An escape at `start`: a `%XX` pair, or one visible non-ASCII unit; a `%` without two hex digits fails.
    fn scan_escape(&self, start: usize, end: usize, first: u16) -> Parsed<usize> {
        if first == u16::from(b'%') {
            if start + 3 <= end
                && mask_matches(self.unit(start + 1), L_HEX, H_HEX)
                && mask_matches(self.unit(start + 2), L_HEX, H_HEX)
            {
                return Ok(start + 3);
            }
            return Err(UriSyntaxError);
        }
        // U+0080 is a control, so `> 128` and `>= 128` agree here.
        if first > 128 && !is_space_char(first) && !is_iso_control(first) {
            return Ok(start + 1);
        }
        Ok(start)
    }

    /// Scans over chars the masks admit, and over escapes when `low` admits them.
    fn scan(&self, start: usize, end: usize, low: u64, high: u64) -> Parsed<usize> {
        let mut p = start;
        while p < end {
            let unit = self.unit(p);
            if mask_matches(unit, low, high) {
                p += 1;
                continue;
            }
            if low & L_ESCAPED != 0 {
                let q = self.scan_escape(p, end, unit)?;
                if q > p {
                    p = q;
                    continue;
                }
            }
            break;
        }
        Ok(p)
    }

    /// Fails unless the masks admit every char of `[start, end)`.
    fn check_chars(&self, start: usize, end: usize, low: u64, high: u64) -> Parsed<()> {
        if self.scan(start, end, low, high)? < end {
            return Err(UriSyntaxError);
        }
        Ok(())
    }

    /// `[<scheme>:]<scheme-specific-part>[#<fragment>]`.
    fn parse(&mut self) -> Parsed<()> {
        let n = self.input.len();
        let mut p = match self.scan_err_stop(0, n, "/?#", ":") {
            Some(colon) if self.at(colon, n, ':') => {
                if colon == 0 {
                    return Err(UriSyntaxError);
                }
                self.check_chars(0, 1, L_ALPHA, H_ALPHA)?;
                self.check_chars(1, colon, L_SCHEME, H_SCHEME)?;
                self.scheme = Some((0, colon));
                let p = colon + 1;
                if self.at(p, n, '/') {
                    self.parse_hierarchical(p, n)?
                } else {
                    // An opaque scheme-specific part must be nonempty.
                    let q = self.scan_stop(p, n, "#");
                    if q <= p {
                        return Err(UriSyntaxError);
                    }
                    self.check_chars(p, q, L_URIC, H_URIC)?;
                    q
                }
            }
            _ => self.parse_hierarchical(0, n)?,
        };
        if self.at(p, n, '#') {
            self.check_chars(p + 1, n, L_URIC, H_URIC)?;
            p = n;
        }
        if p < n {
            return Err(UriSyntaxError);
        }
        Ok(())
    }

    /// `[//authority]<path>[?<query>]`. An empty authority is allowed before a nonempty path, query or fragment (so
    /// `file:///foo` parses), and a relative path may be empty.
    fn parse_hierarchical(&mut self, start: usize, n: usize) -> Parsed<usize> {
        let mut p = start;
        if self.at(p, n, '/') && self.at(p + 1, n, '/') {
            p += 2;
            let q = self.scan_stop(p, n, "/?#");
            if q > p {
                p = self.parse_authority(p, q)?;
            } else if q >= n {
                return Err(UriSyntaxError);
            }
        }
        let q = self.scan_stop(p, n, "?#");
        self.check_chars(p, q, L_PATH, H_PATH)?;
        p = q;
        if self.at(p, n, '?') {
            p += 1;
            let q = self.scan_stop(p, n, "#");
            self.check_chars(p, q, L_URIC, H_URIC)?;
            p = q;
        }
        Ok(p)
    }

    /// `server | reg_name`. An authority that does not parse completely as a server is a registry name, which has no
    /// host, when every char is a reg_name char, and a syntax error otherwise. The server parse's own failure would
    /// only choose an error message, so both failures collapse to one error here.
    fn parse_authority(&mut self, start: usize, n: usize) -> Parsed<usize> {
        let p = start;
        // A bare '%' counts among server chars unless the authority begins with ']' (which never parses as a
        // server).
        let server_chars = if self.scan_stop(p, n, "]") > p {
            self.scan(p, n, L_SERVER_PERCENT, H_SERVER_PERCENT)? == n
        } else {
            self.scan(p, n, L_SERVER, H_SERVER)? == n
        };
        let reg_chars = self.scan(p, n, L_REG_NAME, H_REG_NAME)? == n;
        if reg_chars && !server_chars {
            return Ok(n);
        }
        if server_chars {
            // A registry fallback is possible exactly when every char is a reg_name char, so the server parse may
            // stop early instead of failing.
            if let Ok(end) = self.parse_server(p, n, reg_chars)
                && end == n
            {
                return Ok(n);
            }
            self.host = None;
        }
        if reg_chars {
            Ok(n)
        } else {
            Err(UriSyntaxError)
        }
    }

    /// `[<userinfo>@]<host>[:<port>]`.
    fn parse_server(
        &mut self,
        start: usize,
        n: usize,
        skip_parse_exception: bool,
    ) -> Parsed<usize> {
        let mut p = start;
        if let Some(q) = self.scan_err_stop(p, n, "/?#", "@")
            && self.at(q, n, '@')
        {
            self.check_chars(p, q, L_USERINFO, H_USERINFO)?;
            p = q + 1;
        }
        if self.at(p, n, '[') {
            // An IPv6 literal (RFC 2732), with an optional "%" scope id.
            p += 1;
            let Some(q) = self
                .scan_err_stop(p, n, "/?#", "]")
                .filter(|&q| q > p && self.at(q, n, ']'))
            else {
                return Err(UriSyntaxError);
            };
            let r = self.scan_stop(p, q, "%");
            if r > p {
                self.parse_ipv6_reference(p, r)?;
                if r + 1 == q {
                    return Err(UriSyntaxError);
                }
                self.check_chars(r + 1, q, L_SCOPE_ID, H_SCOPE_ID)?;
            } else {
                self.parse_ipv6_reference(p, q)?;
            }
            self.host = Some((p - 1, q + 1));
            p = q + 1;
        } else {
            p = match self.parse_ipv4_address(p, n) {
                Some(q) => q,
                None => self.parse_hostname(p, n, skip_parse_exception)?,
            };
        }
        if self.at(p, n, ':') {
            p += 1;
            let q = self.scan_stop(p, n, "/");
            if q > p {
                self.check_chars(p, q, L_DIGIT, H_DIGIT)?;
                // The ASCII digits (checked above) must fit an i32, or the port is malformed. No range check
                // beyond that: port 99999 parses.
                let fits = self.input[p..q].iter().try_fold(0i32, |value, &unit| {
                    value
                        .checked_mul(10)?
                        .checked_add(i32::from(unit - u16::from(b'0')))
                });
                if fits.is_none() {
                    return Err(UriSyntaxError);
                }
                p = q;
            }
        } else if p < n && skip_parse_exception {
            return Ok(p);
        }
        if p < n {
            return Err(UriSyntaxError);
        }
        Ok(p)
    }

    /// Decimal digits whose value fits in a byte, leading zeros allowed.
    fn scan_byte(&self, start: usize, n: usize) -> Parsed<usize> {
        let p = start;
        let q = self.scan(p, n, L_DIGIT, H_DIGIT)?;
        if q <= p {
            return Ok(q);
        }
        let mut i = p;
        while self.scan_char(i, q, '0') > i {
            i += 1;
        }
        let significant = q - i;
        if significant < 3 {
            return Ok(q);
        }
        if significant > 3 {
            return Ok(p);
        }
        let value = self.input[i..q].iter().fold(0u32, |value, &unit| {
            value * 10 + u32::from(unit - u16::from(b'0'))
        });
        Ok(if value > 255 { p } else { q })
    }

    /// `Some(end)` for an IPv4 address; strict mode requires the address to fill `[start, n)` and returns
    /// an error on a malformed one, lenient mode only requires it to start there.
    fn scan_ipv4_address(&self, start: usize, n: usize, strict: bool) -> Parsed<Option<usize>> {
        let mut p = start;
        let m = self.scan(p, n, L_DIGIT | L_DOT, H_DIGIT | H_DOT)?;
        if m <= p || (strict && m != n) {
            return Ok(None);
        }
        // Four bytes (at most three significant digits each, RFC 2732) separated by three dots, filling the run of
        // digits and dots.
        let mut complete = true;
        for index in 0..4 {
            if index > 0 {
                let q = self.scan_char(p, m, '.');
                if q <= p {
                    complete = false;
                    break;
                }
                p = q;
            }
            let q = self.scan_byte(p, m)?;
            if q <= p {
                complete = false;
                break;
            }
            p = q;
        }
        if complete && p >= m {
            return Ok(Some(p));
        }
        if strict {
            return Err(UriSyntaxError);
        }
        Ok(None)
    }

    /// A strict IPv4 address that must fill `[start, n)`.
    fn take_ipv4_address(&self, start: usize, n: usize) -> Parsed<usize> {
        match self.scan_ipv4_address(start, n, true)? {
            Some(p) if p > start => Ok(p),
            _ => Err(UriSyntaxError),
        }
    }

    /// An IPv4 address that may be followed only by `:<port>`; the host is recorded on success.
    fn parse_ipv4_address(&mut self, start: usize, n: usize) -> Option<usize> {
        // Any failure here only means "not an IPv4 host"; lenient scanning never fails anyway.
        let p = self.scan_ipv4_address(start, n, false).ok().flatten()?;
        if p > start && p < n && self.unit(p) != u16::from(b':') {
            return None;
        }
        if p > start {
            self.host = Some((start, p));
        }
        Some(p)
    }

    /// `domainlabel [ "." ] | 1*( domainlabel "." ) toplabel [ "." ]`.
    fn parse_hostname(
        &mut self,
        start: usize,
        n: usize,
        skip_parse_exception: bool,
    ) -> Parsed<usize> {
        let mut p = start;
        let mut last_label = None;
        loop {
            let q = self.scan(p, n, L_ALPHANUM, H_ALPHANUM)?;
            if q <= p {
                break;
            }
            last_label = Some(p);
            p = q;
            let q = self.scan(p, n, L_ALPHANUM | L_DASH, H_ALPHANUM | H_DASH)?;
            if q > p {
                if self.unit(q - 1) == u16::from(b'-') {
                    return Err(UriSyntaxError);
                }
                p = q;
            }
            let q = self.scan_char(p, n, '.');
            if q <= p {
                break;
            }
            p = q;
            if p >= n {
                break;
            }
        }
        if p < n && !self.at(p, n, ':') {
            if skip_parse_exception {
                return Ok(p);
            }
            return Err(UriSyntaxError);
        }
        let Some(label) = last_label else {
            return Err(UriSyntaxError);
        };
        // The rightmost label of a qualified name must start with a letter.
        if label > start && !mask_matches(self.unit(label), L_ALPHA, H_ALPHA) {
            return Err(UriSyntaxError);
        }
        self.host = Some((start, p));
        Ok(p)
    }

    /// An IPv6 address, RFC 2373 with a revised grammar that allows `::12.34.56.78`: an address without compressed
    /// zeros holds exactly 16 bytes, one with them fewer.
    fn parse_ipv6_reference(&mut self, start: usize, n: usize) -> Parsed<usize> {
        let mut p = start;
        let mut compressed_zeros = false;
        if let Some(q) = self.scan_hex_seq(p, n)? {
            p = q;
            if self.at_str(p, n, "::") {
                compressed_zeros = true;
                p = self.scan_hex_post(p + 2, n)?;
            } else if self.at(p, n, ':') {
                p = self.take_ipv4_address(p + 1, n)?;
                self.ipv6_byte_count += 4;
            }
        } else if self.at_str(p, n, "::") {
            compressed_zeros = true;
            p = self.scan_hex_post(p + 2, n)?;
        }
        if p < n
            || self.ipv6_byte_count > 16
            || (!compressed_zeros && self.ipv6_byte_count < 16)
            || (compressed_zeros && self.ipv6_byte_count == 16)
        {
            return Err(UriSyntaxError);
        }
        Ok(p)
    }

    /// `hexseq | hexseq ":" IPv4address | IPv4address`, or nothing.
    fn scan_hex_post(&mut self, start: usize, n: usize) -> Parsed<usize> {
        let mut p = start;
        if p == n {
            return Ok(p);
        }
        if let Some(q) = self.scan_hex_seq(p, n)? {
            p = q;
            if self.at(p, n, ':') {
                p = self.take_ipv4_address(p + 1, n)?;
                self.ipv6_byte_count += 4;
            }
        } else {
            p = self.take_ipv4_address(p, n)?;
            self.ipv6_byte_count += 4;
        }
        Ok(p)
    }

    /// `hex4 *( ":" hex4 )`, stopping before `::` or an IPv4 tail; `None` when no hex group starts at `start` or
    /// the first group begins an IPv4 tail.
    fn scan_hex_seq(&mut self, start: usize, n: usize) -> Parsed<Option<usize>> {
        let mut p = start;
        let q = self.scan(p, n, L_HEX, H_HEX)?;
        if q <= p || self.at(q, n, '.') {
            return Ok(None);
        }
        if q > p + 4 {
            return Err(UriSyntaxError);
        }
        self.ipv6_byte_count += 2;
        p = q;
        while p < n {
            if !self.at(p, n, ':') || self.at(p + 1, n, ':') {
                break;
            }
            p += 1;
            let q = self.scan(p, n, L_HEX, H_HEX)?;
            if q <= p {
                return Err(UriSyntaxError);
            }
            if self.at(q, n, '.') {
                // The group belongs to an IPv4 tail: back up to its ':'.
                p -= 1;
                break;
            }
            if q > p + 4 {
                return Err(UriSyntaxError);
            }
            self.ipv6_byte_count += 2;
            p = q;
        }
        Ok(Some(p))
    }
}

/// Reads the output recorded from Plainbase 0.7 in `tests/fixtures/config-policy/`.
#[cfg(test)]
pub(crate) mod fixture {
    pub fn unhex(hex: &str) -> String {
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        String::from_utf8(bytes).unwrap()
    }

    /// The fixture's rows of one kind as (label, result), where `None` is a recorded null result.
    pub fn rows(kind: &str) -> Vec<(String, Option<String>)> {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/config-policy/config-policy-jvm.tsv"
        ))
        .split_terminator('\n')
        .filter_map(|line| {
            let mut columns = line.split('\t');
            (columns.next()? == kind).then(|| {
                let label = unhex(columns.next().unwrap());
                let result = columns.next().unwrap();
                (label, (result != "-").then(|| unhex(result)))
            })
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::Arc;

    use indexmap::IndexSet;
    use plainbase_domain::root::{HistoryMode, Root, RootBackend};

    use super::fixture::{rows, unhex};
    use super::*;
    use crate::{RootsConfig, RootsOrigin, StorageConfig, ThemeKeyRejection};

    fn base_config() -> PlainbaseConfig {
        PlainbaseConfig::new(
            "/content".into(),
            "/data".into(),
            "127.0.0.1".to_owned(),
            8080,
        )
    }

    fn root(name: &str, editable: bool) -> Root {
        Root::new(
            RootName::require(name).unwrap(),
            RootBackend::Local {
                path: Path::new("/roots").join(name),
            },
            editable,
            HistoryMode::Off,
        )
    }

    fn source(name: &str) -> ConfigSource {
        match name {
            "ENV" => ConfigSource::Env,
            "FILE" => ConfigSource::File,
            "DEFAULT" => ConfigSource::Default,
            other => panic!("unknown ConfigSource {other}"),
        }
    }

    fn non_empty(spec: &str, separator: char) -> Vec<String> {
        spec.split(separator)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// From an oracle dump spec: "<roots>;<primary globs>;<by-root>", roots as "name:T|F" by ',', globs by ',',
    /// by-root entries as "name=glob,glob" by '|'.
    fn glob_config(spec: &str) -> PlainbaseConfig {
        let mut parts = spec.split(';');
        let (roots, primary, by_root) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        );
        let mut config = base_config();
        config.auth.agent_direct_commit_globs = non_empty(primary, ',');
        config.auth.agent_direct_commit_globs_by_root = non_empty(by_root, '|')
            .iter()
            .map(|entry| {
                let (name, globs) = entry.split_once('=').unwrap();
                (RootName::require(name).unwrap(), non_empty(globs, ','))
            })
            .collect();
        let roots: Vec<Root> = non_empty(roots, ',')
            .iter()
            .map(|entry| {
                let (name, editable) = entry.split_once(':').unwrap();
                root(name, editable == "T")
            })
            .collect();
        if !roots.is_empty() {
            config.roots = Arc::new(
                RootsConfig::of(roots, RootsOrigin::Explicit, true, IndexSet::new()).unwrap(),
            );
        }
        config
    }

    #[test]
    fn http_url_predicates_and_the_uri_parse_match_the_differential_corpus() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/config-policy/http-url-corpus.tsv"
        ));
        let rows: Vec<Vec<&str>> = corpus
            .split_terminator('\n')
            .map(|line| line.split('\t').collect())
            .collect();
        assert_eq!(rows.len(), 1395);
        let optional = |column: &str| (column != "-").then(|| unhex(column));
        let mismatches: Vec<String> = rows
            .iter()
            .filter_map(|columns| {
                let input = unhex(columns[0]);
                let expected = (
                    columns[1] == "T",
                    columns[2] == "T",
                    columns[3] == "ok",
                    optional(columns[4]),
                    optional(columns[5]),
                );
                let parsed = Uri::parse(&input);
                let actual = (
                    ConfigValuePolicy::is_absolute_http_url(&input),
                    ConfigValuePolicy::is_https_url(&input),
                    parsed.is_some(),
                    parsed.as_ref().and_then(|uri| uri.scheme.clone()),
                    parsed.and_then(|uri| uri.host),
                );
                (actual != expected).then(|| {
                    format!(
                        "{input:?} ({}): expected {expected:?}, got {actual:?}",
                        columns[3]
                    )
                })
            })
            .collect();
        assert!(
            mismatches.is_empty(),
            "{} mismatches:\n{}",
            mismatches.len(),
            mismatches.join("\n")
        );
    }

    #[test]
    fn unescaped_non_ascii_is_refused_for_exactly_the_space_and_control_units() {
        let invisible: HashSet<u16> = rows("invisible")
            .into_iter()
            .map(|(unit, _)| u16::from_str_radix(&unit, 16).unwrap())
            .collect();
        // 32 C1 controls plus 18 Zs, Zl and Zp separators at or above U+0080.
        assert_eq!(invisible.len(), 50);
        for unit in 0x80..=0xFFFF {
            assert_eq!(
                is_space_char(unit) || is_iso_control(unit),
                invisible.contains(&unit),
                "U+{unit:04X}"
            );
        }
    }

    #[test]
    fn theme_warnings_match_the_oracle_dump() {
        // The recorded example used HOCON block syntax; the TOML configuration shows the table form instead.
        const HOCON_EXAMPLE: &str = "theme { light = \"<name>.css\" }";
        const TOML_EXAMPLE: &str = "[theme] with light = \"<name>.css\"";
        let rows = rows("theme");
        assert_eq!(rows.len(), 50);
        let mut examples = 0;
        for (spec, expected) in rows {
            let expected = expected.map(|text| {
                examples += text.matches(HOCON_EXAMPLE).count();
                text.replace(HOCON_EXAMPLE, TOML_EXAMPLE)
            });
            let mut config = base_config();
            config.theme.rejections = non_empty(&spec, ';')
                .iter()
                .map(|entry| {
                    let fields: Vec<&str> = entry.split('|').collect();
                    let reason = match fields[1] {
                        "NOT_A_BLOCK" => ThemeRejectionReason::NotABlock,
                        "NULL" => ThemeRejectionReason::Null,
                        "NOT_A_STRING" => ThemeRejectionReason::NotAString,
                        "BLANK" => ThemeRejectionReason::Blank,
                        "NOT_A_LEAF" => ThemeRejectionReason::NotALeaf,
                        "OVERRIDE_NAME" => ThemeRejectionReason::OverrideName,
                        other => panic!("unknown ThemeRejectionReason {other}"),
                    };
                    ThemeKeyRejection {
                        key: fields[0].to_owned(),
                        reason,
                        value_type: (fields[2] != "-").then(|| fields[2].to_owned()),
                    }
                })
                .collect();
            assert_eq!(
                Some(ConfigValuePolicy::theme_warnings(&config).join("\n")),
                expected,
                "{spec}"
            );
        }
        assert_eq!(examples, 9);
    }

    #[test]
    fn storage_warnings_match_the_oracle_dump() {
        let rows = rows("storage");
        assert_eq!(rows.len(), 18);
        for (spec, expected) in rows {
            let fields: Vec<&str> = spec.split('|').collect();
            let mut config = base_config();
            config.storage = StorageConfig {
                backend: StorageBackend::parse(Some(fields[0])).unwrap(),
                ignored_object_keys: non_empty(fields[1], ','),
                ..StorageConfig::default()
            };
            config.content_dir_source = source(fields[2]);
            assert_eq!(
                Some(ConfigValuePolicy::storage_warnings(&config).join("\n")),
                expected,
                "{spec}"
            );
        }
    }

    #[test]
    fn ignored_content_dir_warning_matches_the_oracle_dump() {
        let rows = rows("contentdir");
        assert_eq!(rows.len(), 6);
        for (spec, expected) in rows {
            let (declared, name) = spec.split_once('|').unwrap();
            let mut config = base_config();
            config.content_dir_source = source(name);
            config.roots = Arc::new(
                RootsConfig::of(
                    vec![root("docs", true)],
                    RootsOrigin::Explicit,
                    declared == "true",
                    IndexSet::new(),
                )
                .unwrap(),
            );
            assert_eq!(
                ConfigValuePolicy::ignored_content_dir_warning(&config),
                expected.map(|warning| warning.replacen(
                    "roots {} is configured",
                    "[roots] is configured",
                    1
                )),
                "{spec}"
            );
        }
    }

    /// Includes a non-editable main whose globs sit only in the primary list (`docs:F,archive:T;**;`), which a walk of
    /// the by-root map would miss, and a by-root map that names `docs` itself.
    #[test]
    fn editable_glob_warnings_match_the_oracle_dump() {
        let rows = rows("editable");
        assert_eq!(rows.len(), 10);
        for (spec, expected) in rows {
            let actual = ConfigValuePolicy::editable_glob_warnings(&glob_config(&spec)).join("\n");
            assert_eq!(Some(actual), expected, "{spec}");
        }
    }

    #[test]
    fn agent_direct_commit_globs_keep_primary_then_by_root_order_and_refuse_like_the_oracle_dump() {
        let rows = rows("globs");
        assert_eq!(rows.len(), 11);
        for (spec, expected) in rows {
            let actual = match ConfigValuePolicy::agent_direct_commit_globs(&glob_config(&spec)) {
                Ok(globs) => format!(
                    "OK:{}",
                    globs
                        .iter()
                        .map(|glob| glob.root().value())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                Err(error) => format!("ERR:{error}"),
            };
            assert_eq!(Some(actual), expected, "{spec}");
        }
    }
}
