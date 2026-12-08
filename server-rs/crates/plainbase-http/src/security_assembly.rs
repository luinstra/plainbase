//! Assembly of HTTP authentication and authorization services.

use std::{fmt, sync::Arc};

use http::HeaderMap;
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::service::{ApiTokenService, PolicyService};
use plainbase_security::ProxyCsrf;

use crate::{
    AuthServices, PrincipalExtraction, PrincipalExtractionError, PrincipalRequest, Resolved,
    extract_anonymous_principal, extract_principal,
};

/// Normalized security inputs and the principal source for the guarded routes.
pub struct SecurityAssembly {
    pub policy: Arc<PolicyService>,
    pub tokens: Arc<ApiTokenService>,
    pub auth: AuthServices,
    pub proxy_csrf: ProxyCsrf,
    mode: AuthMode,
    public: bool,
    trusted_proxy_cidrs: Vec<String>,
    proxy_secret: Option<String>,
    proxy_identity_header: String,
}

impl fmt::Debug for SecurityAssembly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecurityAssembly")
            .field("mode", &self.mode)
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

impl SecurityAssembly {
    #[must_use]
    pub(crate) fn public(&self) -> bool {
        self.public
    }

    pub fn trusted_proxy_cidrs(&self) -> &[String] {
        &self.trusted_proxy_cidrs
    }

    #[must_use]
    pub fn builtin_auth_enabled(&self) -> bool {
        self.mode == AuthMode::Builtin
    }

    #[must_use]
    pub fn proxy_auth_enabled(&self) -> bool {
        self.mode == AuthMode::Proxy
    }

    #[must_use]
    pub fn proxy_secret(&self) -> Option<&str> {
        self.proxy_secret.as_deref()
    }

    pub fn proxy_identity_header(&self) -> &str {
        &self.proxy_identity_header
    }

    /// Resolve against the same token and session graph the routes use. Keep extraction errors
    /// typed for the HTTP boundary, where the request context is available for logging.
    /// Public mode resolves every request as `Anonymous` without reading headers.
    pub fn extract(
        &self,
        headers: &HeaderMap,
        socket_peer: &str,
    ) -> Result<PrincipalExtraction, PrincipalExtractionError> {
        if self.public {
            return Ok(PrincipalExtraction::Resolved(Resolved::without_source(
                extract_anonymous_principal(),
            )));
        }
        extract_principal(
            PrincipalRequest {
                headers,
                socket_peer,
                trusted_proxy_cidrs: self.trusted_proxy_cidrs(),
                builtin_auth_enabled: self.builtin_auth_enabled(),
                proxy_auth_enabled: self.proxy_auth_enabled(),
                proxy_identity_header: self.proxy_identity_header(),
                configured_proxy_secret: self.proxy_secret(),
            },
            &self.tokens,
            Some(&self.auth.session),
        )
    }
}

pub fn security_assembly(
    config: &PlainbaseConfig,
    policy: Arc<PolicyService>,
    tokens: Arc<ApiTokenService>,
    auth: AuthServices,
    proxy_csrf: ProxyCsrf,
) -> SecurityAssembly {
    let public = config.public;
    let config = &config.auth;
    SecurityAssembly {
        policy,
        tokens,
        auth,
        proxy_csrf,
        mode: config.mode,
        public,
        trusted_proxy_cidrs: config.trusted_proxy_cidrs.clone(),
        proxy_secret: config.proxy_secret.clone(),
        proxy_identity_header: config.proxy_identity_header.clone(),
    }
}
