//! `ObservedIndexRuntime` and `ServingRuntime` from
//! `server/src/main/kotlin/com/plainbase/frameworks/runtime/IndexRuntimeFactory.kt`.

use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_domain::content::ContentPathPolicy;
use plainbase_domain::history::HistoryProviders;
use plainbase_domain::root::{
    BindingLatch, ObservationEpoch, RootAvailability, RootConvergence, RootLimbo, RootName,
    RootRegistry, RootStores,
};
use plainbase_domain::service::{
    AbsenceClassifier, CommitGlob, IdProvider, IndexBuilder, PageIdentityService, PageRootResolver,
    PageService, ProposalAuthorLabeler, ProposalService, SearchService, UrlAliasRegistry,
    WritePipeline,
};
use plainbase_protocol::DiscussionTransportFacade;

/// The serving index and the shared topology and authority used by the guarded facades.
pub struct ObservedIndexRuntime {
    pub builder: Arc<IndexBuilder>,
    pub registry: Arc<RootRegistry>,
    pub stores: RootStores,
    pub histories: HistoryProviders,
    pub availability: Arc<RootAvailability>,
    pub convergence: Arc<RootConvergence>,
    pub limbo: Arc<RootLimbo>,
    pub epochs: Arc<ObservationEpoch>,
    pub bindings: Arc<BindingLatch>,
    pub identity: Arc<PageIdentityService>,
    pub id_provider: Arc<dyn IdProvider>,
    pub alias_registry: Arc<UrlAliasRegistry>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for ObservedIndexRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObservedIndexRuntime")
            .finish_non_exhaustive()
    }
}

/// Shared services assembled by serving composition for guarded application construction.
pub struct ServingRuntime {
    pub index: ObservedIndexRuntime,
    pub page_service: Arc<PageService>,
    pub search_service: Arc<SearchService>,
    pub write_pipeline: Arc<WritePipeline>,
    pub resolver: Arc<PageRootResolver>,
    pub absence: Arc<AbsenceClassifier>,
    pub proposal_service: Arc<ProposalService>,
    pub proposal_labeler: Arc<ProposalAuthorLabeler>,
    pub agent_direct_commit_globs: Vec<CommitGlob>,
    pub discussion_facade: Option<Arc<dyn DiscussionTransportFacade>>,
}

impl fmt::Debug for ServingRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServingRuntime").finish_non_exhaustive()
    }
}
