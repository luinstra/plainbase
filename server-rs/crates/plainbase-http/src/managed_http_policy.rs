//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/ManagedHttpPolicy.kt`.

use std::sync::OnceLock;

use plainbase_protocol::ErrorCodes;

/// Raw-header admission over explicitly supplied authorities and origins.
#[derive(Debug)]
pub struct HostOriginPolicy {
    expected_authorities: Vec<String>,
    allowed_origins: Vec<String>,
}

impl HostOriginPolicy {
    /// Authorities are host:port strings, including brackets around IPv6 hosts.
    /// No listener defaults or forwarded-header authority are inferred here.
    pub fn new(expected_authorities: Vec<String>, allowed_origins: Vec<String>) -> Self {
        Self {
            expected_authorities,
            allowed_origins,
        }
    }

    /// Takes every raw Host and Origin field, preserving duplicates and comma-joined values.
    #[must_use = "apply the refusal before entering request handlers or reading the body"]
    pub fn refusal(
        &self,
        method: &str,
        hosts: &[&str],
        origins: &[&str],
    ) -> Option<ManagedHttpPolicyRefusal> {
        // Raw headers only: forwarded or derived request origins have no authority.
        let [host] = hosts else {
            return Some(ManagedHttpPolicyRefusal::Host);
        };
        if !self.expected_authorities.iter().any(|expected| {
            expected == host
                || expected
                    .strip_suffix(":80")
                    .is_some_and(|bare| bare == *host)
        }) {
            return Some(ManagedHttpPolicyRefusal::Host);
        }
        // Kotlin requires exactly the one bound Origin on an unsafe method; an absent Origin is refused too.
        if !matches!(method, "GET" | "HEAD" | "OPTIONS") {
            let [origin] = origins else {
                return Some(ManagedHttpPolicyRefusal::Origin);
            };
            if !self
                .allowed_origins
                .iter()
                .any(|allowed| fold_default_port(allowed) == fold_default_port(origin))
            {
                return Some(ManagedHttpPolicyRefusal::Origin);
            }
        }
        None
    }
}

fn fold_default_port(origin: &str) -> &str {
    // Only the scheme's default port is equivalent. Do not trim, case-fold or otherwise
    // normalize raw header values, which would broaden the accepted authority.
    let (authority, default_port) = if let Some(authority) = origin.strip_prefix("http://") {
        (authority, ":80")
    } else if let Some(authority) = origin.strip_prefix("https://") {
        (authority, ":443")
    } else {
        return origin;
    };
    // Colons inside an IPv6 literal do not introduce ports.
    let port_authority = if authority.starts_with('[') {
        let Some((_, suffix)) = authority.split_once(']') else {
            return origin;
        };
        suffix
    } else {
        authority
    };
    if port_authority.bytes().filter(|byte| *byte == b':').count() != 1 {
        return origin;
    }
    origin.strip_suffix(default_port).unwrap_or(origin)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedHttpPolicyRefusal {
    Host,
    Origin,
}

impl ManagedHttpPolicyRefusal {
    pub const fn status(self) -> u16 {
        match self {
            Self::Host => 421,
            Self::Origin => 403,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Host => ErrorCodes::MANAGED_HOST_REFUSED,
            Self::Origin => ErrorCodes::CROSS_ORIGIN,
        }
    }
}

/// Ephemeral desktop admission, closed until the actual bound connector is published. Never persisted.
#[doc = include_str!("../tests/fixtures/http-policy/instance-id.md")]
#[derive(Debug)]
pub struct ManagedHttpPolicy {
    instance_id: String,
    policy: OnceLock<HostOriginPolicy>,
}

impl ManagedHttpPolicy {
    pub const INSTANCE_HEADER: &'static str = "X-Plainbase-Instance";

    pub fn new(instance_id: String) -> Self {
        Self {
            instance_id,
            policy: OnceLock::new(),
        }
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// Returns the published origin. The command owner diagnoses validation failures after cleanup.
    pub fn bind(&self, host: &str, port: i32) -> Result<String, ManagedHttpPolicyError> {
        if host != "127.0.0.1" || !(1..=65535).contains(&port) {
            return Err(ManagedHttpPolicyError::InvalidConnector);
        }
        let authority = format!("{host}:{port}");
        let origin = format!("http://{authority}");
        // Publish both sets together, exactly once, so racing requests cannot see a partial binding.
        self.policy
            .set(HostOriginPolicy::new(vec![authority], vec![origin.clone()]))
            .map_err(|_| ManagedHttpPolicyError::AlreadyPublished)?;
        Ok(origin)
    }

    #[must_use = "apply the refusal before entering request handlers or reading the body"]
    pub fn refusal(
        &self,
        method: &str,
        hosts: &[&str],
        origins: &[&str],
    ) -> Option<ManagedHttpPolicyRefusal> {
        self.policy
            .get()
            .map_or(Some(ManagedHttpPolicyRefusal::Host), |policy| {
                policy.refusal(method, hosts, origins)
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ManagedHttpPolicyError {
    #[error("managed connector must be numeric loopback with a bound port")]
    InvalidConnector,
    #[error("managed connector was already published")]
    AlreadyPublished,
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct PredicateCase {
        name: String,
        authorities: Vec<String>,
        allowed_origins: Vec<String>,
        method: String,
        hosts: Vec<String>,
        origins: Vec<String>,
        refusal: Option<(u16, String)>,
    }

    #[test]
    fn host_origin_predicate_cases() {
        let cases: Vec<PredicateCase> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-policy/host_origin.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 36);
        for case in cases {
            let hosts: Vec<_> = case.hosts.iter().map(String::as_str).collect();
            let origins: Vec<_> = case.origins.iter().map(String::as_str).collect();
            let policy = HostOriginPolicy::new(case.authorities, case.allowed_origins);
            assert_eq!(
                policy
                    .refusal(&case.method, &hosts, &origins)
                    .map(|refusal| (refusal.status(), refusal.code().to_owned())),
                case.refusal,
                "{}",
                case.name
            );
        }
    }

    #[derive(Deserialize)]
    struct Binding {
        host: String,
        port: i32,
        authority: String,
        origin: String,
    }

    #[derive(Deserialize)]
    struct Bindings {
        instance_id: String,
        instance_header: String,
        valid: Vec<Binding>,
        invalid: Vec<(String, i32)>,
        invalid_message: String,
        published_message: String,
    }

    fn bindings() -> Bindings {
        let cases: Bindings = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/http-policy/bindings.json"
        )))
        .unwrap();
        assert_eq!(cases.valid.len(), 3);
        assert_eq!(cases.invalid.len(), 8);
        assert_eq!(
            include_str!("../tests/fixtures/http-policy/instance-id.md")
                .matches("```compile_fail")
                .count(),
            1
        );
        cases
    }

    #[test]
    fn managed_binding_is_publish_once_and_closed_until_published() {
        let cases = bindings();
        assert_eq!(ManagedHttpPolicy::INSTANCE_HEADER, cases.instance_header);
        for bound in &cases.valid {
            let policy = ManagedHttpPolicy::new(cases.instance_id.clone());
            assert_eq!(policy.instance_id(), cases.instance_id);
            assert_eq!(
                policy.refusal("GET", &[&bound.authority], &[]),
                Some(ManagedHttpPolicyRefusal::Host)
            );
            assert_eq!(policy.bind(&bound.host, bound.port).unwrap(), bound.origin);
            assert_eq!(
                policy.refusal("POST", &[&bound.authority], &[&bound.origin]),
                None
            );
            // An unsafe method needs exactly the bound Origin; none at all is refused, as in Kotlin.
            assert_eq!(
                policy.refusal("POST", &[&bound.authority], &[]),
                Some(ManagedHttpPolicyRefusal::Origin)
            );
            let error = policy.bind(&bound.host, bound.port).unwrap_err();
            assert_eq!(error, ManagedHttpPolicyError::AlreadyPublished);
            assert_eq!(error.to_string(), cases.published_message);
            assert_eq!(policy.refusal("GET", &[&bound.authority], &[]), None);
        }
    }

    #[test]
    fn managed_binding_rejects_invalid_connectors_without_publishing() {
        let cases = bindings();
        for (host, port) in &cases.invalid {
            let policy = ManagedHttpPolicy::new(cases.instance_id.clone());
            let error = policy.bind(host, *port).unwrap_err();
            assert_eq!(error, ManagedHttpPolicyError::InvalidConnector);
            assert_eq!(error.to_string(), cases.invalid_message);
            let bound = &cases.valid[0];
            assert_eq!(
                policy.refusal("GET", &[&bound.authority], &[]),
                Some(ManagedHttpPolicyRefusal::Host)
            );
            assert_eq!(policy.bind(&bound.host, bound.port).unwrap(), bound.origin);
        }
    }

    #[test]
    fn concurrent_binding_has_one_winner_and_keeps_its_authority() {
        let cases = bindings();
        let policy = ManagedHttpPolicy::new(cases.instance_id);
        let barrier = std::sync::Barrier::new(cases.valid.len());
        std::thread::scope(|scope| {
            let threads: Vec<_> = cases
                .valid
                .iter()
                .map(|bound| {
                    let policy = &policy;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        (bound, policy.bind(&bound.host, bound.port))
                    })
                })
                .collect();
            let mut winners = 0;
            for thread in threads {
                let (bound, result) = thread.join().unwrap();
                match result {
                    Ok(origin) => {
                        winners += 1;
                        assert_eq!(origin, bound.origin);
                        assert_eq!(policy.refusal("GET", &[&bound.authority], &[]), None);
                    }
                    Err(error) => {
                        assert_eq!(error, ManagedHttpPolicyError::AlreadyPublished);
                        assert_eq!(
                            policy.refusal("GET", &[&bound.authority], &[]),
                            Some(ManagedHttpPolicyRefusal::Host)
                        );
                    }
                }
            }
            assert_eq!(winners, 1);
        });
    }
}
