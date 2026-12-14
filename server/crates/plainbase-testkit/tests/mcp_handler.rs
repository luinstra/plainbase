pub mod support;

use std::{error::Error, sync::Arc};

use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_domain::history::HistoryProviders;
use plainbase_domain::principal::Agent;
use plainbase_domain::repository::AgentMode;
use plainbase_domain::root::{RootStoreEntry, RootStores};
use plainbase_domain::service::{
    ApiTokenService, CitationFactory, LoginService, PageService, PolicyService,
    ProposalAuthorLabeler, ProposalService, SearchService, SessionService, SetupService,
    SetupServicePorts, UuidV7ProposalIdProvider,
};
use plainbase_domain::theming::{BundledThemeStylesheets, ThemeBuiltins};
use plainbase_guard::{
    GuardedAdminFacade, GuardedAdminFacadePorts, IndexProposalBaseReader, ObservedIndexRuntime,
    ServingRuntime,
};
use plainbase_http::mcp::{McpArguments, PlainbaseMcpServer, build_plainbase_mcp_server};
use plainbase_http::{
    AuthServices, HttpAdmission, RouteParts, SecurityAssembly, build_guarded_application,
    security_assembly, transport_settings,
};
use plainbase_protocol::JsonTree;
use plainbase_security::{
    ApiTokenMinter, Argon2PasswordHasher, ProxyCsrf, SessionTokenMinter, SetupTokenMinter,
    TokenHasher, dummy_password_hash,
};
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, JsonRpcRequest, ServerResult};
use rmcp::service::{Peer, RequestContext, RoleServer, Service, serve_directly};
use serde_json::{Value, json};
use support::mcp_result;

type TestError = Box<dyn Error + Send + Sync>;

fn with_server(test: impl AsyncFnOnce(&PlainbaseMcpServer, &Peer<RoleServer>, &IndexHarness)) {
    with_temp_tree(
        |root| write_page(root, "doc.md", "---\ntitle: Doc\n---\n\n# Doc\n"),
        |root| {
            let harness = IndexHarness::new(root).unwrap();
            harness.builder.rebuild().unwrap();
            let state = route_parts(&harness, AuthMode::Builtin).unwrap().seal();
            assert!(state.inputs().builtin_auth_enabled());
            let server = build_plainbase_mcp_server(state);
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let (transport, _client) = tokio::io::duplex(1024);
                    let service = serve_directly(server.clone(), transport, None);
                    test(&server, service.peer(), &harness).await;
                    service.cancel().await.unwrap();
                });
            drop(server);
            harness.close().unwrap();
            Ok(())
        },
    )
    .unwrap();
}

fn request(message: ClientJsonRpcMessage) -> JsonRpcRequest<ClientRequest> {
    let ClientJsonRpcMessage::Request(request) = message else {
        panic!("expected a JSON-RPC request");
    };
    request
}

#[test]
fn unsupported_method_errors_match_the_four_wire_fixtures() {
    with_server(async |server, peer, _| {
        let fixture =
            include_str!("../../plainbase-http/tests/fixtures/mcp/unsupported-methods.tsv");
        assert_eq!(fixture.lines().count(), 4);
        for line in fixture.lines() {
            let (raw, expected) = line.split_once('\t').unwrap();
            let request = request(serde_json::from_str(raw).unwrap());
            let method = request.request.method().to_owned();
            assert!(
                !matches!(&request.request, ClientRequest::CustomRequest(_)),
                "{method} must dispatch to its typed handler"
            );
            let context = RequestContext::new(request.id, peer.clone());
            let error = server
                .handle_request(request.request, context)
                .await
                .unwrap_err();
            assert_eq!(
                serde_json::to_value(error).unwrap(),
                serde_json::from_str::<Value>(expected).unwrap(),
                "{method}"
            );
        }
    });
}

#[test]
fn read_only_agent_propose_change_is_forbidden() {
    with_server(async |server, peer, harness| {
        let minted = harness
            .api_tokens
            .mint("read-only", AgentMode::ReadOnly, None)
            .unwrap();
        let snapshot = harness.builder.current();
        let [page] = snapshot.pages() else {
            panic!("expected one indexed fixture page");
        };
        let arguments = json!({
            "operation": "edit",
            "page_id": page.id.value(),
            "base_hash": page.content_hash,
            "proposed_content": "---\ntitle: Doc\n---\n\n# Doc\n\nedited body.\n",
            "rationale": "improve the doc",
        });
        let raw_request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "propose_change", "arguments": arguments },
        });
        let request = request(serde_json::from_value(raw_request).unwrap());

        let admission = Arc::new(HttpAdmission::new());
        assert!(admission.arm().unwrap());
        let mut parts = http::Request::new(()).into_parts().0;
        parts.extensions.insert(admission.try_admit().unwrap());
        parts.extensions.insert(Agent {
            token_id: minted.id,
        });
        parts.extensions.insert(McpArguments(Some(
            JsonTree::parse(&arguments.to_string()).unwrap(),
        )));

        let mut context = RequestContext::new(request.id, peer.clone());
        context.extensions.insert(parts);
        let result = server
            .handle_request(request.request, context)
            .await
            .unwrap();
        let ServerResult::CallToolResult(result) = result else {
            panic!("expected a tool result, got {result:?}");
        };
        assert_eq!(result.content.len(), 1);
        let result = serde_json::to_value(result).unwrap();
        assert!(mcp_result::is_err(&result));
        let body: Value = serde_json::from_str(mcp_result::text(&result)).unwrap();
        assert_eq!(body["error"]["code"], "forbidden");
        assert_eq!(
            body["error"]["message"],
            "You do not have permission for this action"
        );
    });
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
