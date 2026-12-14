//! Shared services, request authentication, and route state.

use std::{fmt, sync::Arc};

use http::HeaderMap;
use plainbase_domain::root::{
    RootAvailability, RootConvergence, RootLimbo, RootName, RootRegistry,
};
use plainbase_domain::service::{
    AdminFacade, ApiTokenService, IdProvider, LoginService, MutatingFacade, ProposalFacade,
    ReadFacade, SessionService, SetupService,
};
use plainbase_domain::theming::ThemeStylesheets;
use plainbase_protocol::DiscussionTransportFacade;
use plainbase_security::ProxyCsrf;

use crate::{
    Blocking, LoginRateLimiter, PrincipalExtraction, PrincipalExtractionError, SecurityAssembly,
    TransportSettings,
};

/// Topology and wire settings that can be read without entering a blocking hop.
#[derive(Clone, Debug)]
pub struct RouteInputs {
    pub registry: Arc<RootRegistry>,
    /// Health reports live serving state. Guarded routes learn it from the facade after auth.
    pub availability: Arc<RootAvailability>,
    /// Health distinguishes incomplete watch coverage from unavailable content.
    pub convergence: Arc<RootConvergence>,
    /// Health reports the last pass's unresolved bindings. Facades use durable absence authority.
    pub limbo: Arc<RootLimbo>,
    pub transport: TransportSettings,
    trusted_proxy_cidrs: Vec<String>,
    builtin_auth_enabled: bool,
    proxy_auth_enabled: bool,
    public: bool,
}

impl RouteInputs {
    pub(super) fn new(
        registry: Arc<RootRegistry>,
        availability: Arc<RootAvailability>,
        convergence: Arc<RootConvergence>,
        limbo: Arc<RootLimbo>,
        security: &SecurityAssembly,
        transport: TransportSettings,
    ) -> Self {
        Self {
            registry,
            availability,
            convergence,
            limbo,
            transport,
            trusted_proxy_cidrs: security.trusted_proxy_cidrs().to_vec(),
            builtin_auth_enabled: security.builtin_auth_enabled(),
            proxy_auth_enabled: security.proxy_auth_enabled(),
            public: security.public(),
        }
    }

    /// URL grammar uses configured names in registry order. Membership reveals no content.
    pub fn roots(&self) -> impl ExactSizeIterator<Item = &RootName> + Clone {
        self.registry.roots().iter().map(|root| &root.name)
    }

    /// Root-level redirects use the registry's primary, which may follow other roots.
    pub fn primary(&self) -> &RootName {
        &self.registry.primary().name
    }

    pub fn trusted_proxy_cidrs(&self) -> &[String] {
        &self.trusted_proxy_cidrs
    }

    #[must_use]
    pub fn builtin_auth_enabled(&self) -> bool {
        self.builtin_auth_enabled
    }

    #[must_use]
    pub fn proxy_auth_enabled(&self) -> bool {
        self.proxy_auth_enabled
    }

    #[must_use]
    pub(crate) fn public(&self) -> bool {
        self.public
    }
}

type PrincipalExtractor =
    dyn Fn(&HeaderMap, &str) -> Result<PrincipalExtraction, PrincipalExtractionError> + Send + Sync;
type ExtractionObserver = dyn Fn(&PrincipalExtraction) + Send + Sync;

/// Synchronous route dependencies. Borrow each capability so it stays inside the admitted hop.
pub struct Services {
    read: Box<dyn ReadFacade>,
    mutate: Arc<dyn MutatingFacade>,
    proposals: Arc<dyn ProposalFacade>,
    themes: Arc<dyn ThemeStylesheets>,
    discussions: Option<Arc<dyn DiscussionTransportFacade>>,
    id_provider: Arc<dyn IdProvider>,
    security: SecurityAssembly,
    extract_override: Option<Box<PrincipalExtractor>>,
    extract_observer: Option<Box<ExtractionObserver>>,
    admin_rebuild_completed: fn(),
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Services").finish_non_exhaustive()
    }
}

impl Services {
    pub(super) fn new(
        read: Box<dyn ReadFacade>,
        mutate: Arc<dyn MutatingFacade>,
        proposals: Arc<dyn ProposalFacade>,
        themes: Arc<dyn ThemeStylesheets>,
        discussions: Option<Arc<dyn DiscussionTransportFacade>>,
        id_provider: Arc<dyn IdProvider>,
        security: SecurityAssembly,
    ) -> Self {
        Self {
            read,
            mutate,
            proposals,
            themes,
            discussions,
            id_provider,
            security,
            extract_override: None,
            extract_observer: None,
            admin_rebuild_completed: || {},
        }
    }

    pub fn read(&self) -> &dyn ReadFacade {
        self.read.as_ref()
    }

    pub fn mutate(&self) -> &dyn MutatingFacade {
        self.mutate.as_ref()
    }

    pub fn proposals(&self) -> &dyn ProposalFacade {
        self.proposals.as_ref()
    }

    pub fn themes(&self) -> &dyn ThemeStylesheets {
        self.themes.as_ref()
    }

    #[must_use]
    pub fn discussions(&self) -> Option<&dyn DiscussionTransportFacade> {
        self.discussions.as_deref()
    }

    pub fn id_provider(&self) -> &dyn IdProvider {
        self.id_provider.as_ref()
    }

    pub fn tokens(&self) -> &ApiTokenService {
        &self.security.tokens
    }

    pub fn session(&self) -> &SessionService {
        &self.security.auth.session
    }

    pub fn login(&self) -> &LoginService {
        &self.security.auth.login
    }

    pub fn setup(&self) -> &SetupService {
        &self.security.auth.setup
    }

    pub fn admin(&self) -> &dyn AdminFacade {
        self.security.auth.admin.as_ref()
    }

    pub(crate) fn admin_rebuild_completed(&self) {
        (self.admin_rebuild_completed)();
    }

    pub fn rate_limiter(&self) -> &LoginRateLimiter {
        &self.security.auth.rate_limiter
    }

    /// Always initialized. Only proxy requests use the stateless double-submit token.
    pub fn proxy_csrf(&self) -> &ProxyCsrf {
        &self.security.proxy_csrf
    }

    pub fn extract(
        &self,
        headers: &HeaderMap,
        socket_peer: &str,
    ) -> Result<PrincipalExtraction, PrincipalExtractionError> {
        let extraction = match &self.extract_override {
            Some(extract) => extract(headers, socket_peer),
            None => self.security.extract(headers, socket_peer),
        };
        if let (Some(observe), Ok(resolved)) = (&self.extract_observer, &extraction) {
            observe(resolved);
        }
        extraction
    }
}

/// Composed inputs before the router receives them.
#[derive(Debug)]
pub struct RouteParts {
    inputs: RouteInputs,
    services: Services,
}

impl RouteParts {
    pub(super) fn new(inputs: RouteInputs, services: Services) -> Self {
        Self { inputs, services }
    }

    /// A test harness can replace the read facade before sealing the guarded route graph.
    pub fn with_read(mut self, read: Box<dyn ReadFacade>) -> Self {
        self.services.read = read;
        self
    }

    /// Wrap the composed mutation facade before the guarded route graph is sealed.
    #[doc(hidden)]
    pub fn with_mutating(
        mut self,
        wrap: impl FnOnce(Arc<dyn MutatingFacade>) -> Arc<dyn MutatingFacade>,
    ) -> Self {
        self.services.mutate = wrap(self.services.mutate);
        self
    }

    /// Wrap the composed proposal facade before the guarded route graph is sealed.
    #[doc(hidden)]
    pub fn with_proposals(
        mut self,
        wrap: impl FnOnce(Arc<dyn ProposalFacade>) -> Arc<dyn ProposalFacade>,
    ) -> Self {
        self.services.proposals = wrap(self.services.proposals);
        self
    }

    /// A test harness can supply a fixed principal while retaining the production facade gates.
    pub fn with_extract(
        mut self,
        extract: impl Fn(&HeaderMap, &str) -> Result<PrincipalExtraction, PrincipalExtractionError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.services.extract_override = Some(Box::new(extract));
        self
    }

    /// A test harness can see each extraction the installed extractor returns, without replacing it.
    #[doc(hidden)]
    pub fn with_extract_observer(
        mut self,
        observe: impl Fn(&PrincipalExtraction) + Send + Sync + 'static,
    ) -> Self {
        self.services.extract_observer = Some(Box::new(observe));
        self
    }

    /// Replace or clear the discussion transport before route registration.
    pub fn with_discussions(
        mut self,
        discussions: Option<Arc<dyn DiscussionTransportFacade>>,
    ) -> Self {
        self.services.discussions = discussions;
        self
    }

    pub fn with_write_body_cap(mut self, write_body_cap: i64) -> Self {
        self.inputs.transport.max_write_body_bytes = write_body_cap;
        self
    }

    /// Runs the callback after a successful explicit admin rescan or reindex.
    pub fn with_admin_rebuild_completed(mut self, completed: fn()) -> Self {
        self.services.admin_rebuild_completed = completed;
        self
    }

    pub fn seal(self) -> RouteState {
        RouteState {
            inputs: Arc::new(self.inputs),
            discussions_enabled: self.services.discussions.is_some(),
            blocking: Blocking::new(self.services),
        }
    }
}

/// Router state exposes configuration directly and grants service access through admission.
#[derive(Clone, Debug)]
pub struct RouteState {
    inputs: Arc<RouteInputs>,
    discussions_enabled: bool,
    blocking: Blocking<Services>,
}

impl RouteState {
    pub fn inputs(&self) -> &RouteInputs {
        &self.inputs
    }

    /// Whether discussion routes should be registered for this assembly.
    #[must_use]
    pub fn discussions_enabled(&self) -> bool {
        self.discussions_enabled
    }

    pub fn blocking(&self) -> &Blocking<Services> {
        &self.blocking
    }
}
