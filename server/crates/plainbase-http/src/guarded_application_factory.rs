//! Assembly of the guarded HTTP application from its runtime and route inputs.

use std::sync::{Arc, OnceLock, Weak};

use plainbase_domain::service::{LinkChecker, MutatingFacade, ProposalFacade};
use plainbase_domain::theming::ThemeStylesheets;
use plainbase_guard::{
    GuardedMutatingFacade, GuardedMutatingFacadePorts, GuardedProposalFacade,
    GuardedProposalFacadePorts, GuardedReadFacade, GuardedReadFacadePorts, ServingRuntime,
};

use crate::{RouteInputs, RouteParts, SecurityAssembly, Services, TransportSettings};

/// Assemble the guarded route graph over the serving runtime's shared holders.
pub fn build_guarded_application(
    serving: &ServingRuntime,
    security: SecurityAssembly,
    transport: TransportSettings,
    themes: Arc<dyn ThemeStylesheets>,
) -> RouteParts {
    let index = &serving.index;
    let inputs = RouteInputs::new(
        Arc::clone(&index.registry),
        Arc::clone(&index.availability),
        Arc::clone(&index.convergence),
        Arc::clone(&index.limbo),
        &security,
        transport,
    );
    let stores = Arc::new(index.stores.clone());
    // Carry the registered providers into the read facade so a missing provider still fails
    // through its guarded history call, with the requested root in the error.
    let histories = index
        .registry
        .roots()
        .iter()
        .filter_map(|root| {
            index
                .histories
                .get(&root.name)
                .ok()
                .map(|history| (root.name.clone(), Arc::clone(history)))
        })
        .collect();
    let read = Box::new(GuardedReadFacade::new(GuardedReadFacadePorts {
        policy: Arc::clone(&security.policy),
        page_service: Arc::clone(&serving.page_service),
        search_service: Arc::clone(&serving.search_service),
        index_builder: Arc::clone(&index.builder),
        alias_registry: Arc::clone(&index.alias_registry),
        link_checker: LinkChecker,
        registry: Arc::clone(&index.registry),
        availability: Arc::clone(&index.availability),
        resolver: Arc::clone(&serving.resolver),
        absence: Arc::clone(&serving.absence),
        stores: Arc::clone(&stores),
        histories,
        policies: index.policies.clone(),
        public: security.public(),
        themes: themes.catalog(),
    }));

    // Approved proposals use the guarded mutator. The reverse link for agent downgrades is weak
    // so releasing the route graph also releases both facades and their stores.
    let proposal_slot = Arc::<OnceLock<Weak<dyn ProposalFacade>>>::default();
    let lookup_slot = Arc::clone(&proposal_slot);
    let mutate: Arc<dyn MutatingFacade> =
        Arc::new(GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
            policy: Arc::clone(&security.policy),
            write_pipeline: Arc::clone(&serving.write_pipeline),
            stores,
            index_builder: Arc::clone(&index.builder),
            availability: Arc::clone(&index.availability),
            resolver: Arc::clone(&serving.resolver),
            absence: Arc::clone(&serving.absence),
            proposals: Box::new(move || lookup_slot.get().and_then(Weak::upgrade)),
            agent_direct_commit_globs: serving.agent_direct_commit_globs.clone(),
            proposal_labeler: Some(Arc::clone(&serving.proposal_labeler)),
            policies: index.policies.clone(),
        }));
    let builder = Arc::clone(&index.builder);
    let proposals: Arc<dyn ProposalFacade> =
        Arc::new(GuardedProposalFacade::new(GuardedProposalFacadePorts {
            policy: Arc::clone(&security.policy),
            proposals: Arc::clone(&serving.proposal_service),
            labeler: Arc::clone(&serving.proposal_labeler),
            mutate: Arc::clone(&mutate),
            id_provider: Arc::clone(&index.id_provider),
            current_index: Box::new(move || builder.current()),
            resolver: Arc::clone(&serving.resolver),
            availability: Arc::clone(&index.availability),
            absence: Arc::clone(&serving.absence),
            policies: index.policies.clone(),
        }));
    proposal_slot.get_or_init(|| Arc::downgrade(&proposals));

    RouteParts::new(
        inputs,
        Services::new(
            read,
            mutate,
            proposals,
            themes,
            serving.discussion_facade.clone(),
            Arc::clone(&index.id_provider),
            security,
        ),
    )
}
