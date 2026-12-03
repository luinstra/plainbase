use std::error::Error;
use std::sync::Arc;

use http::HeaderMap;
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_domain::history::HistoryProviders;
use plainbase_domain::principal::{Human, Principal};
use plainbase_domain::root::{RootName, RootRegistry, RootStoreEntry, RootStores};
use plainbase_domain::service::{
    Action, AnchorMatches, ApiTokenService, CitationFactory, DenyReason, DiscussionPageResolver,
    DiscussionReads, LoginService, PageService, PolicyService, ProposalAuthorLabeler,
    ProposalService, SearchService, ServiceError, SessionService, SetupService, SetupServicePorts,
    UuidV7ProposalIdProvider,
};
use plainbase_domain::theming::{BundledThemeStylesheets, ThemeBuiltins};
use plainbase_guard::{
    DiscussionReadProjection, GuardedAdminFacade, GuardedAdminFacadePorts, GuardedDiscussionFacade,
    GuardedDiscussionFacadePorts, IndexProposalBaseReader, ObservedIndexRuntime, ServingRuntime,
};
use plainbase_http::{
    Admitted, AuthServices, HttpAdmission, PrincipalExtraction, Resolved, RouteParts,
    SecurityAssembly, build_guarded_application, security_assembly, transport_settings,
};
use plainbase_protocol::DiscussionTransportFacade;
use plainbase_security::{
    ApiTokenMinter, Argon2PasswordHasher, ProxyCsrf, SessionTokenMinter, SetupTokenMinter,
    TokenHasher, dummy_password_hash,
};
use plainbase_testkit::{
    DiscussionWorld, IndexHarness, IndexHarnessOptions, local_root, write_page,
};

type TestError = Box<dyn Error + Send + Sync>;

#[test]
fn primary_comes_from_the_registry() -> Result<(), TestError> {
    let root = tempfile::tempdir()?;
    let registry = Arc::new(RootRegistry::of(vec![
        local_root("archive", &root.path().join("archive"), true)?,
        local_root("docs", root.path(), true)?,
    ])?);
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            root_registry: Some(registry),
            ..IndexHarnessOptions::default()
        },
    )?;
    let state = route_parts(&harness, AuthMode::Off)?.seal();
    let inputs = state.inputs();
    assert_eq!(
        inputs.roots().map(RootName::value).collect::<Vec<_>>(),
        ["archive", "docs"],
    );
    assert_eq!(inputs.primary(), &RootName::PRIMARY);
    drop(state);
    harness.close()
}

#[tokio::test]
async fn test_overrides_are_applied_before_seal() -> Result<(), TestError> {
    let world = DiscussionWorld::new()?;
    let harness = IndexHarness::new(&world.root_path)?;
    let facade = discussion_facade(&harness, &world);
    let fixed = Resolved::without_source(Principal::Human(Human {
        issuer: "builtin".into(),
        external_id: "fixture-reader".into(),
    }));
    let state = route_parts(&harness, AuthMode::Builtin)?
        .with_extract({
            let fixed = fixed.clone();
            move |_, _| Ok(PrincipalExtraction::Resolved(fixed.clone()))
        })
        .with_discussions(Some(facade.clone()))
        .with_write_body_cap(32)
        .seal();

    assert_eq!(state.inputs().transport.max_write_body_bytes, 32);
    assert_eq!(
        state.inputs().transport.max_asset_bytes,
        PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES,
    );
    assert!(state.discussions_enabled());
    let ticket = admitted();
    let (extracted, same_facade) = state
        .blocking()
        .run(&ticket, move |services| {
            let same_facade = services
                .discussions()
                .is_some_and(|installed| std::ptr::addr_eq(installed, facade.as_ref()));
            (
                services.extract(&HeaderMap::new(), "127.0.0.1"),
                same_facade,
            )
        })
        .await?;
    assert_eq!(extracted?, PrincipalExtraction::Resolved(fixed));
    assert!(same_facade);
    drop(state);
    harness.close()?;
    world.close()
}

#[tokio::test]
async fn builtin_cookie_less_request_is_anonymous_and_read_requires_authentication()
-> Result<(), TestError> {
    let root = tempfile::tempdir()?;
    write_page(root.path(), "doc.md", "---\ntitle: Doc\n---\n\n# Doc\n")?;
    let harness = IndexHarness::new(root.path())?;
    harness.builder.rebuild()?;
    let snapshot = harness.builder.current();
    let [page] = snapshot.pages() else {
        panic!("expected one indexed fixture page");
    };
    let id = page.id;
    let state = route_parts(&harness, AuthMode::Builtin)?.seal();
    assert!(state.inputs().builtin_auth_enabled());
    let ticket = admitted();
    state
        .blocking()
        .run(&ticket, move |services| -> Result<(), TestError> {
            let extracted = services.extract(&HeaderMap::new(), "127.0.0.1")?;
            assert_eq!(
                extracted,
                PrincipalExtraction::Resolved(Resolved::without_source(Principal::Anonymous)),
            );
            let PrincipalExtraction::Resolved(resolved) = extracted else {
                unreachable!("the request resolved to an anonymous principal");
            };
            let refusal = services.read().page_by_id(&resolved.principal, id, None);
            let Err(ServiceError::Denied(denied)) = refusal else {
                panic!("expected the authentication-required refusal, got {refusal:?}");
            };
            assert_eq!(denied.principal, Principal::Anonymous);
            assert_eq!(denied.reason, DenyReason::Policy);
            assert_eq!(denied.action, Action::Read);
            assert_eq!(denied.resource, id.value());
            Ok(())
        })
        .await??;
    drop(state);
    harness.close()
}

fn admitted() -> Admitted {
    let admission = Arc::new(HttpAdmission::new());
    assert!(admission.arm().unwrap());
    admission.try_admit().unwrap()
}

fn route_parts(harness: &IndexHarness, mode: AuthMode) -> Result<RouteParts, TestError> {
    let mut config = PlainbaseConfig::new(
        harness
            .root_registry
            .primary()
            .local_path()
            .unwrap()
            .to_owned(),
        harness.data_dir().to_owned(),
        PlainbaseConfig::DEFAULT_HOST.into(),
        PlainbaseConfig::DEFAULT_PORT,
    );
    config.auth.mode = mode;

    let stores = RootStores::new(
        harness
            .actual_sources()
            .iter()
            .map(|source| {
                (
                    source.root.name.clone(),
                    RootStoreEntry {
                        store: source.store.clone(),
                        manifests: source.manifests.clone(),
                    },
                )
            })
            .collect(),
    );
    let histories = HistoryProviders::new(
        harness
            .actual_sources()
            .iter()
            .map(|source| (source.root.name.clone(), source.history.clone()))
            .collect(),
    );
    let labeler = author_labeler(harness);
    let builder = harness.builder.clone();
    let resolver = harness.resolver.clone();
    let availability = harness.availability.clone();
    let eligibility = harness.resolver.clone();
    let proposals = ProposalService::new(
        harness.proposal_repository.clone(),
        CitationFactory,
        Arc::new(IndexProposalBaseReader::new(
            Box::new(move || builder.current()),
            Arc::new(stores.clone()),
            harness.absence.clone(),
            harness.policies.clone(),
        )),
        Arc::new(UuidV7ProposalIdProvider),
        Arc::new(SystemClock),
        Box::new(move |root| resolver.status_of(root, &availability.current())),
        Box::new(move |row| eligibility.proposal_eligible(row)),
    );
    let serving = ServingRuntime {
        index: ObservedIndexRuntime {
            builder: harness.builder.clone(),
            registry: harness.root_registry.clone(),
            stores,
            histories,
            availability: harness.availability.clone(),
            convergence: harness.convergence.clone(),
            limbo: harness.limbo.clone(),
            epochs: harness.epochs.clone(),
            bindings: harness.bindings.clone(),
            identity: harness.identity.clone(),
            id_provider: harness.identity_provider.clone(),
            alias_registry: harness.registry.clone(),
            policies: harness.policies.clone(),
        },
        page_service: Arc::new(PageService::new(
            harness.builder.clone(),
            harness.registry.clone(),
            CitationFactory,
        )),
        search_service: Arc::new(SearchService::with_availability(
            harness.search_provider.clone(),
            harness.builder.clone(),
            harness.availability.clone(),
            harness.policies.clone(),
        )),
        write_pipeline: Arc::new(harness.write_pipeline(None, None, None)),
        resolver: harness.resolver.clone(),
        absence: harness.absence.clone(),
        proposal_service: Arc::new(proposals),
        proposal_labeler: labeler,
        agent_direct_commit_globs: Vec::new(),
        discussion_facade: None,
    };
    let themes = Arc::new(BundledThemeStylesheets::new(ThemeBuiltins {
        light: Vec::new(),
        dark: Vec::new(),
    }));
    Ok(build_guarded_application(
        &serving,
        security(harness, &config)?,
        transport_settings(&config),
        themes,
    ))
}

fn security(
    harness: &IndexHarness,
    config: &PlainbaseConfig,
) -> Result<SecurityAssembly, TestError> {
    let policy = policy(harness, config.auth.mode != AuthMode::Off);
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let tokens = Arc::new(ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        Arc::new(TokenHasher),
        harness.api_token_repository.clone(),
        clock.clone(),
    ));
    let session = Arc::new(SessionService::new(
        Arc::new(SessionTokenMinter::default()),
        Arc::new(TokenHasher),
        harness.session_repository.clone(),
        clock.clone(),
    ));
    let hasher = Arc::new(Argon2PasswordHasher::default());
    let setup = Arc::new(SetupService::new(SetupServicePorts {
        minter: Arc::new(SetupTokenMinter::default()),
        hasher: Arc::new(TokenHasher),
        setup_tokens: harness.setup_token_repository.clone(),
        users: harness.user_repository.clone(),
        sessions: session.clone(),
        password_hasher: hasher.clone(),
        id_provider: harness.identity_provider.clone(),
        transactions: harness.transaction_runner.clone(),
        clock: clock.clone(),
    }));
    let login = Arc::new(LoginService::new(
        harness.user_repository.clone(),
        hasher.clone(),
        session.clone(),
        harness.transaction_runner.clone(),
        dummy_password_hash(hasher.as_ref())?,
    ));
    let admin = Arc::new(GuardedAdminFacade::new(GuardedAdminFacadePorts {
        policy: policy.clone(),
        users: harness.user_repository.clone(),
        roles: harness.role_repository.clone(),
        setup: setup.clone(),
        sessions: session.clone(),
        password_hasher: hasher,
        id_provider: harness.identity_provider.clone(),
        transactions: harness.transaction_runner.clone(),
        clock,
        tokens: tokens.clone(),
        audit: harness.audit_repository.clone(),
    }));
    Ok(security_assembly(
        config,
        policy,
        tokens,
        AuthServices {
            session,
            login,
            setup,
            admin,
            rate_limiter: Arc::default(),
        },
        ProxyCsrf::new(vec![0; 32])?,
    ))
}

fn policy(harness: &IndexHarness, enforced: bool) -> Arc<PolicyService> {
    Arc::new(PolicyService::new(
        harness.role_repository.clone(),
        harness.api_token_repository.clone(),
        harness.audit_repository.clone(),
        harness.identity_provider.clone(),
        Arc::new(SystemClock),
        enforced,
        |_| true,
    ))
}

fn author_labeler(harness: &IndexHarness) -> Arc<ProposalAuthorLabeler> {
    Arc::new(ProposalAuthorLabeler::new(
        harness.api_token_repository.clone(),
        harness.user_repository.clone(),
    ))
}

fn discussion_facade(
    harness: &IndexHarness,
    world: &DiscussionWorld,
) -> Arc<dyn DiscussionTransportFacade> {
    let reads = Arc::new(DiscussionReads::new(
        world.observed_rows().clone(),
        world.store.clone(),
        world.full_reads.clone(),
        world.sync.clone(),
        world.availability.clone(),
    ));
    let stores = Arc::new(RootStores::new(Default::default()));
    let projection = DiscussionReadProjection::new(
        reads.clone(),
        Arc::new(DiscussionPageResolver::new(
            world.sync.clone(),
            world.availability.clone(),
            harness.absence.clone(),
        )),
        Arc::new(AnchorMatches::new(
            world.rows.clone(),
            world.store.clone(),
            world.full_reads.clone(),
            world.sync.clone(),
        )),
        harness.absence.clone(),
        stores.clone(),
    );
    Arc::new(GuardedDiscussionFacade::new(GuardedDiscussionFacadePorts {
        policy: policy(harness, true),
        writer: Arc::new(world.writer(None)),
        reads,
        registry: harness.root_registry.clone(),
        availability: world.availability.clone(),
        resolver: harness.resolver.clone(),
        absence: harness.absence.clone(),
        index_builder: harness.builder.clone(),
        stores,
        labeler: author_labeler(harness),
        projection: Arc::new(projection),
    }))
}
