//! Port of `server/src/test/kotlin/com/plainbase/frameworks/koin/ThemeDataDirExclusionTest.kt`.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    response::Response,
};
use http::{Method, Request, StatusCode, header};
use indexmap::IndexMap;
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{
    IndexRuntimeFactory, IndexRuntimeInputs, ObservedIndexInputs, ServerOpeners,
    prepare_root_boot_inputs,
};
use plainbase_cli::{
    DiscussionListeners, RestModuleInputs, ServingDependencies, checkpoint_module, content_module,
    discussion_module, history_module, index_module, index_support, proxy_csrf_for_serving,
    repository_module, rest_module, search_module, security_module, serving_absence,
};
use plainbase_config::{AuthMode, ConfigBootInspector, ConfigLoader, PlainbaseConfig};
use plainbase_domain::content::TreePath;
use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_domain::page::{PageId, ProposalId};
use plainbase_domain::principal::{Human, Principal};
use plainbase_domain::repository::{
    ProposalOperation, ProposalRepository, ProposalRow, ProposalStatus, Role, UserRow,
};
use plainbase_domain::root::RootName;
use plainbase_domain::service::{ContentWriteMonitor, IdProvider};
use plainbase_http::routes::{EmbeddedFrontend, bundle_resource_bytes, take_media_range};
use plainbase_lifecycle::ServerResources;
use plainbase_testkit::write_page;
use time::{Date, Month};
use tower::ServiceExt;

pub mod support;
use support::ids::TestIdProvider;
use support::rest::{BoxError, fixed_principal};
use support::rest_auth::{AuthResponseDecodeError, primitive_content};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

macro_rules! fixture {
    ($file:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/theme_data_dir_exclusion/",
            $file
        ))
    };
}

const INDEX_ID: &str = "01900000-0000-7000-8000-0000000000a1";
const NESTED_CSS: &str = fixture!("nested.css");
const LOGIN: &str = fixture!("login.json");

#[derive(Clone, Copy, Debug)]
enum Layout {
    Plain,
    SymlinkedRoot,
}

struct ThemeDataDirFixture {
    root: PathBuf,
    data_dir: PathBuf,
    stylesheets: [[&'static str; 3]; 2],
}

impl ThemeDataDirFixture {
    fn child_names(&self, stage: &str) -> io::Result<BTreeSet<OsString>> {
        let mut raw = fs::read_dir(&self.data_dir)?
            .map(|child| child.map(|entry| entry.file_name()))
            .collect::<Result<Vec<_>, _>>()?;
        raw.sort();
        // SQLite sidecars can appear independently of the content operation under test.
        let sqlite: BTreeSet<_> = ["plainbase.db", "search.db", "discussions.db"]
            .into_iter()
            .flat_map(|name| {
                ["", "-wal", "-shm", "-journal"]
                    .map(|suffix| OsString::from(format!("{name}{suffix}")))
            })
            .collect();
        let filtered = raw
            .iter()
            .filter(|name| !sqlite.contains(*name))
            .cloned()
            .collect();
        tracing::info!(stage, ?raw, ?filtered, "Theme data children");
        Ok(filtered)
    }
}

fn with_theme_data_dir(
    layout: Layout,
    auth_mode: AuthMode,
    plant: impl FnOnce(&ThemeDataDirFixture) -> Result<(), BoxError>,
    prepare_proposals: impl FnOnce(&dyn ProposalRepository) -> Result<(), BoxError>,
    block: impl AsyncFnOnce(
        &ThemeDataDirFixture,
        Router,
        &dyn ProposalRepository,
    ) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let temp = tempfile::Builder::new()
        .prefix("plainbase-theme-data")
        .tempdir()?;
    let mut owner = ServerResources::new();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let base = temp.path().canonicalize()?;
        let root = base.join(match layout {
            Layout::Plain => "R",
            Layout::SymlinkedRoot => "real",
        });
        fs::create_dir(&root)?;
        let declared_root = match layout {
            Layout::Plain => root.clone(),
            Layout::SymlinkedRoot => {
                let alias = base.join("alias");
                symlink(&root, &alias)?;
                alias
            }
        };
        let data_dir = root.join("data");
        fs::create_dir(&data_dir)?;
        let visible = root.join("visible");
        fs::create_dir(&visible)?;
        write_page(&root, "index.md", fixture!("index.md"))?;
        write_page(&data_dir, "plainbase.toml", fixture!("plainbase.toml"))?;
        let stylesheets = serde_json::from_str::<[[&str; 3]; 2]>(fixture!("stylesheets.json"))?;
        for [name, data, content] in stylesheets {
            write_page(&data_dir, name, data)?;
            write_page(&visible, name, content)?;
        }
        let fixture = ThemeDataDirFixture {
            root,
            data_dir,
            stylesheets,
        };
        plant(&fixture)?;
        let mut env = IndexMap::from([
            (
                "CONTENT_DIR".into(),
                declared_root
                    .to_str()
                    .ok_or("non-UTF-8 content path")?
                    .into(),
            ),
            (
                "DATA_DIR".into(),
                declared_root
                    .join("data")
                    .to_str()
                    .ok_or("non-UTF-8 data path")?
                    .into(),
            ),
            ("PLAINBASE_GIT_ENABLED".into(), "false".into()),
        ]);
        if auth_mode != AuthMode::Off {
            env.insert("PLAINBASE_AUTH_MODE".into(), auth_mode.name().into());
        }
        let config = ConfigLoader::from_env_and_file(&env, &base, &base)?;
        let refusals = ConfigBootInspector::boot_refusals(&config)?;
        tracing::info!(?layout, content_dir = ?config.main_content_root(), data_dir = ?config.data_dir, ?refusals, "Theme data boot");
        assert!(refusals.is_empty(), "{refusals:?}");
        let (parts, proposals) = compose_theme_routes(&config, &mut owner, prepare_proposals)?;
        let parts = if auth_mode == AuthMode::Off {
            parts.with_extract(fixed_principal(Principal::Human(Human {
                issuer: "builtin".into(),
                external_id: "theme-probe".into(),
            })))
        } else {
            parts
        };
        let client = rest_module_client(parts)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(block(&fixture, client, proposals.as_ref()))
    }));
    // Close the production databases before the temporary tree disappears, including on unwind.
    let report = owner.shutdown();
    let close = if report.is_clean() {
        Ok(())
    } else {
        Err(io::Error::other(format!("closing theme fixture: {:?}", report.failures())).into())
    };
    let removed = temp.close();
    finish_rest_fixture(outcome, [close, removed.map_err(Into::into)])
}

fn compose_theme_routes(
    config: &PlainbaseConfig,
    owner: &mut ServerResources,
    prepare_proposals: impl FnOnce(&dyn ProposalRepository) -> Result<(), BoxError>,
) -> Result<(plainbase_http::RouteParts, Arc<dyn ProposalRepository>), BoxError> {
    let openers = ServerOpeners::new();
    let boot = prepare_root_boot_inputs(
        config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )?;
    let repositories = repository_module(config, owner)?;
    let content_repositories = repositories.content_repositories();
    // This factory arms the prepared store signals against the epoch shared by the index.
    let content = content_module(
        config,
        &boot,
        content_repositories,
        &*openers.open_object,
        owner,
    )?;
    let credentials = security_module(Arc::clone(&repositories.api_tokens));
    let history = history_module(&boot.history);
    let search = search_module(
        config,
        owner,
        Arc::clone(&content_repositories.id_map),
        boot.policies.clone(),
    )?;
    let mut support = index_support(content_repositories)?;
    let ids: Arc<dyn IdProvider> = Arc::new(TestIdProvider::default());
    support.identity = IndexRuntimeFactory::identity(Arc::clone(&ids));
    support.id_provider = ids;
    let frontmatter_parser = Arc::clone(&support.frontmatter_parser);
    let citations = support.citations;
    let registry = Arc::new(boot.registry);
    let listeners = DiscussionListeners::default();
    let index = index_module(
        IndexRuntimeInputs {
            registry,
            policies: boot.policies,
            stores: content.stores,
            support,
            retirements: Arc::clone(&content_repositories.retirements),
            search_indexer: Some(Arc::clone(&search.indexer)),
        },
        ObservedIndexInputs {
            histories: IndexMap::from([(
                RootName::PRIMARY,
                Arc::clone(history.providers.primary()?),
            )]),
            availability: content.availability,
            convergence: content.convergence,
            limbo: content.limbo,
            epochs: content.epoch,
            bindings: content.binding_latch,
            listeners: vec![listeners.publication_listener()],
            page_listeners: vec![listeners.page_reindex_listener()],
        },
        Some(checkpoint_module(Arc::clone(
            &content_repositories.checkpoints,
        ))),
        None,
    )?;
    index.builder.rebuild()?;
    if config.auth.mode == AuthMode::Builtin {
        let username = primitive_content(LOGIN.as_bytes(), &[], "username")?;
        let password = primitive_content(LOGIN.as_bytes(), &[], "password")?;
        let now = SystemClock.now();
        let id = index.id_provider.next().value();
        repositories.users.insert(UserRow {
            id: id.clone(),
            username,
            password_hash: credentials
                .password_hasher
                .hash(&password.encode_utf16().collect::<Vec<_>>())?,
            display_name: None,
            disabled: false,
            created_at: now,
            updated_at: now,
        })?;
        repositories
            .roles
            .upsert("builtin", &id, Role::Viewer, now)?;
    }
    prepare_proposals(repositories.proposals.as_ref())?;
    let dependencies = ServingDependencies::new(
        config,
        &repositories,
        &index.registry,
        &index.policies,
        &index.id_provider,
    );
    let discussion = discussion_module(
        config,
        Arc::clone(&index.registry),
        Arc::clone(&index.availability),
        history.providers,
        Arc::new(ContentWriteMonitor::default()),
        dependencies,
        owner,
    )?;
    let absence = serving_absence(&repositories, &index);
    let parts = rest_module(RestModuleInputs {
        config,
        repositories: &repositories,
        credentials: &credentials,
        index,
        search: &search,
        frontmatter_parser,
        citations,
        write_history: history.write_hook,
        absence,
        discussion: &discussion,
        proxy_csrf: proxy_csrf_for_serving(&repositories)?,
    })?;
    Ok((parts, repositories.proposals))
}

async fn request(
    client: &Router,
    method: Method,
    path: &str,
    body: impl Into<Body>,
    content_type: Option<&str>,
) -> Result<Response, BoxError> {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    Ok(client.clone().oneshot(request.body(body.into())?).await?)
}

async fn get(client: &Router, path: &str) -> Result<Response, BoxError> {
    request(client, Method::GET, path, Body::empty(), None).await
}

async fn upload(client: &Router, id: &str, name: &str, bytes: &[u8]) -> Result<Response, BoxError> {
    request(
        client,
        Method::POST,
        &format!("/api/v1/pages/{id}/assets?filename={name}"),
        Bytes::copy_from_slice(bytes),
        Some("application/octet-stream"),
    )
    .await
}

async fn body_bytes(response: Response) -> Result<Bytes, BoxError> {
    Ok(to_bytes(response.into_body(), usize::MAX).await?)
}

fn is_css(response: &Response) -> bool {
    let Some(mut field) = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    // These content assertions compare the parsed type without parameters.
    take_media_range(&mut field, |_, _| {})
        .split_once('/')
        .is_some_and(|(kind, subtype)| {
            kind.trim_ascii().eq_ignore_ascii_case("text")
                && subtype.trim_ascii().eq_ignore_ascii_case("css")
        })
}

fn contains_theme_bytes(body: &[u8], needle: &[u8]) -> bool {
    !body.is_empty()
        && (needle.is_empty() || body.windows(needle.len()).any(|window| window == needle))
}

fn entry_exists(path: &Path) -> io::Result<bool> {
    // Count a symlink itself, including a dangling one, as a filesystem entry.
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

async fn error_code(response: Response) -> Result<Option<String>, BoxError> {
    let bytes = body_bytes(response).await?;
    let text = String::from_utf8_lossy(&bytes);
    match primitive_content(text.as_bytes(), &["error"], "code") {
        Ok(code) => Ok(Some(code)),
        Err(AuthResponseDecodeError::MissingField(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn verify_theme_data_create(layout: Layout, folder: &str) -> Result<(), BoxError> {
    with_theme_data_dir(
        layout,
        AuthMode::Off,
        |fixture| fs::create_dir_all(fixture.root.join(folder)).map_err(Into::into),
        |_| Ok(()),
        async |fixture, client, _| {
            let before = fixture.child_names("create before")?;
            let create = |folder| {
                fixture!("create.json")
                    .trim_end()
                    .replace("{folder}", folder)
            };
            let control = request(
                &client,
                Method::POST,
                "/api/v1/pages",
                create("visible"),
                Some("application/json"),
            )
            .await?;
            let attempt = request(
                &client,
                Method::POST,
                "/api/v1/pages",
                create(folder),
                Some("application/json"),
            )
            .await?;
            let control_status = control.status();
            let attempt_status = attempt.status();
            let code = error_code(attempt).await?;
            let control_exists = entry_exists(&fixture.root.join("visible/probe.md"))?;
            let attempt_absent = !entry_exists(&fixture.root.join(folder).join("probe.md"))?;
            let after = fixture.child_names("create after")?;
            tracing::info!(?layout, folder, %control_status, control_exists, %attempt_status, ?code, attempt_absent, "Theme data create");
            assert_eq!(control_status, StatusCode::CREATED, "visible create status");
            assert!(control_exists, "visible create destination");
            assert_eq!(
                attempt_status,
                StatusCode::BAD_REQUEST,
                "{folder} create status"
            );
            assert_eq!(
                code.as_deref(),
                Some("invalid_create_request"),
                "{folder} create error code"
            );
            assert!(attempt_absent, "{folder} create destination absent");
            assert_eq!(after, before, "data children unchanged");
            Ok(())
        },
    )
}

fn pending_theme_create(
    id: ProposalId,
    page_id: PageId,
    folder: &str,
) -> Result<ProposalRow, BoxError> {
    Ok(ProposalRow {
        id,
        operation: ProposalOperation::Create,
        page_id: Some(page_id),
        root: RootName::PRIMARY,
        base_hash: None,
        target_path: TreePath::require(&format!("{folder}/probe-apply.md"))?,
        proposed_content: fixture!("probe-apply.md")
            .replace("{id}", &page_id.value())
            .into_bytes(),
        rationale: "Create a page".into(),
        diff_artifact: String::new(),
        status: ProposalStatus::Pending,
        author_issuer: "builtin".into(),
        author_external_id: "theme-probe".into(),
        author_label: "theme-probe".into(),
        approver_issuer: None,
        approver_external_id: None,
        decision_comment: None,
        created_at: Date::from_calendar_date(2026, Month::January, 1)?
            .midnight()
            .assume_utc(),
        decided_at: None,
        applied_commit: None,
        status_reason: None,
    })
}

#[test]
fn the_production_graph_serves_selected_and_override_themes_from_the_data_directory()
-> Result<(), BoxError> {
    with_theme_data_dir(
        Layout::Plain,
        AuthMode::Off,
        |_| Ok(()),
        |_| Ok(()),
        async |fixture, client, _| {
            let light = get(&client, "/_plainbase/theme-light.css").await?;
            let custom = get(&client, "/_plainbase/custom.css").await?;
            let dark = get(&client, "/_plainbase/theme-dark.css").await?;
            let [[_, override_css, _], [_, paper, _]] = fixture.stylesheets;
            assert_eq!(light.status(), StatusCode::OK, "selected theme status");
            assert_eq!(
                body_bytes(light).await?.as_ref(),
                paper.as_bytes(),
                "selected theme bytes"
            );
            assert_eq!(custom.status(), StatusCode::OK, "override status");
            assert_eq!(
                body_bytes(custom).await?.as_ref(),
                override_css.as_bytes(),
                "override bytes"
            );
            assert_eq!(dark.status(), StatusCode::OK, "unselected theme status");
            let builtin = bundle_resource_bytes(
                &EmbeddedFrontend::embedded(),
                "_plainbase/plainbase-theme-dark.css",
            )
            .ok_or("missing embedded dark stylesheet")?;
            assert_eq!(
                body_bytes(dark).await?.as_ref(),
                builtin,
                "unselected theme bytes"
            );
            Ok(())
        },
    )
}

#[test]
fn a_root_asset_upload_does_not_replace_the_data_directory_override() -> Result<(), BoxError> {
    with_theme_data_dir(
        Layout::Plain,
        AuthMode::Off,
        |_| Ok(()),
        |_| Ok(()),
        async |fixture, client, _| {
            let uploaded: [u8; 16] = serde_json::from_str(fixture!("binary-upload.json"))?;
            let upload = upload(&client, INDEX_ID, "custom.css", &uploaded).await?;
            let custom = get(&client, "/_plainbase/custom.css").await?;
            let [[_, override_css, _], _] = fixture.stylesheets;
            assert_eq!(upload.status(), StatusCode::CREATED, "upload status");
            assert_eq!(
                fs::read(fixture.root.join("custom.css"))?,
                uploaded,
                "uploaded asset bytes"
            );
            assert_eq!(custom.status(), StatusCode::OK, "override status");
            assert_eq!(
                body_bytes(custom).await?.as_ref(),
                override_css.as_bytes(),
                "override bytes"
            );
            Ok(())
        },
    )
}

#[test]
fn data_directory_stylesheets_are_unavailable_as_content_assets() -> Result<(), BoxError> {
    with_theme_data_dir(
        Layout::Plain,
        AuthMode::Off,
        plant_nested_stylesheet,
        |_| Ok(()),
        async |fixture, client, _| {
            let before = fixture.child_names("read before")?;
            let mut controls = Vec::new();
            let mut attempts = Vec::new();
            for [name, ..] in fixture.stylesheets {
                controls.push(get(&client, &format!("/assets/docs/visible/{name}")).await?);
            }
            for [name, ..] in fixture.stylesheets {
                attempts.push(get(&client, &format!("/assets/docs/data/{name}")).await?);
            }
            let nested = get(&client, "/assets/docs/data/themes/paper.css").await?;
            let after = fixture.child_names("read after")?;
            for (([name, data, visible], control), attempt) in
                fixture.stylesheets.into_iter().zip(controls).zip(attempts)
            {
                assert_eq!(control.status(), StatusCode::OK, "visible {name} status");
                assert!(is_css(&control), "visible {name} content type");
                assert_eq!(
                    body_bytes(control).await?.as_ref(),
                    visible.as_bytes(),
                    "visible {name} bytes"
                );
                assert_eq!(
                    attempt.status(),
                    StatusCode::NOT_FOUND,
                    "data {name} status"
                );
                assert!(!is_css(&attempt), "data {name} not served as CSS");
                assert!(
                    !contains_theme_bytes(&body_bytes(attempt).await?, data.as_bytes()),
                    "data {name} has no sentinel bytes"
                );
            }
            assert_eq!(
                nested.status(),
                StatusCode::NOT_FOUND,
                "data/themes/paper.css status"
            );
            assert!(!is_css(&nested), "data/themes/paper.css not served as CSS");
            assert!(
                !contains_theme_bytes(&body_bytes(nested).await?, NESTED_CSS.as_bytes()),
                "data/themes/paper.css has no sentinel bytes"
            );
            assert_eq!(after, before, "data children unchanged");
            Ok(())
        },
    )
}

fn plant_nested_stylesheet(fixture: &ThemeDataDirFixture) -> Result<(), BoxError> {
    fs::create_dir(fixture.data_dir.join("themes"))?;
    write_page(&fixture.data_dir, "themes/paper.css", NESTED_CSS)?;
    Ok(())
}

mod rust_only {
    use super::*;
    use support::rest_auth::cookie_client;

    #[test]
    fn composed_builtin_page_read_requires_authentication() -> Result<(), BoxError> {
        with_theme_data_dir(
            Layout::Plain,
            AuthMode::Builtin,
            |_| Ok(()),
            |_| Ok(()),
            async |_, client, _| {
                let response = get(&client, &format!("/api/v1/pages/{INDEX_ID}")).await?;
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                assert_eq!(error_code(response).await?.as_deref(), Some("unauthorized"));
                Ok(())
            },
        )
    }

    #[test]
    fn composed_builtin_theme_endpoints_serve_selected_bytes_anonymously() -> Result<(), BoxError> {
        with_theme_data_dir(
            Layout::Plain,
            AuthMode::Builtin,
            |_| Ok(()),
            |_| Ok(()),
            async |fixture, client, _| {
                let [[_, override_css, _], [_, paper, _]] = fixture.stylesheets;
                for (path, expected) in [
                    ("/_plainbase/theme-light.css", paper),
                    ("/_plainbase/custom.css", override_css),
                ] {
                    let response = get(&client, path).await?;
                    assert_eq!(response.status(), StatusCode::OK, "{path}");
                    assert_eq!(
                        body_bytes(response).await?.as_ref(),
                        expected.as_bytes(),
                        "{path}"
                    );
                }
                Ok(())
            },
        )
    }

    #[test]
    fn composed_builtin_session_cannot_read_data_directory_stylesheets() -> Result<(), BoxError> {
        with_theme_data_dir(
            Layout::Plain,
            AuthMode::Builtin,
            plant_nested_stylesheet,
            |_| Ok(()),
            async |fixture, router, _| {
                let mut client = cookie_client(router);
                let login = Request::post("/api/v1/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(LOGIN))?;
                assert_eq!(client.request(login).await?.status(), StatusCode::OK);

                for [name, _, visible] in fixture.stylesheets {
                    let request =
                        Request::get(format!("/assets/docs/visible/{name}")).body(Body::empty())?;
                    let response = client.request(request).await?;
                    assert_eq!(response.status(), StatusCode::OK, "visible {name}");
                    assert_eq!(body_bytes(response).await?.as_ref(), visible.as_bytes());
                }
                let [[custom_name, custom, _], [paper_name, paper, _]] = fixture.stylesheets;
                for (name, expected) in [
                    (custom_name, custom),
                    (paper_name, paper),
                    ("themes/paper.css", NESTED_CSS),
                ] {
                    let request =
                        Request::get(format!("/assets/docs/data/{name}")).body(Body::empty())?;
                    let response = client.request(request).await?;
                    assert_eq!(response.status(), StatusCode::NOT_FOUND, "data {name}");
                    assert!(!is_css(&response), "data {name} was served as CSS");
                    assert!(
                        !contains_theme_bytes(&body_bytes(response).await?, expected.as_bytes()),
                        "data {name} leaked its stylesheet bytes"
                    );
                }
                Ok(())
            },
        )
    }
}

#[test]
fn page_creation_refuses_the_data_directory() -> Result<(), BoxError> {
    verify_theme_data_create(Layout::Plain, "data")
}

#[test]
fn page_creation_refuses_the_data_directory_through_a_symlinked_content_root()
-> Result<(), BoxError> {
    verify_theme_data_create(Layout::SymlinkedRoot, "data")
}

#[test]
fn page_creation_refuses_a_nested_data_directory_subfolder() -> Result<(), BoxError> {
    verify_theme_data_create(Layout::Plain, "data/themes")
}

#[test]
fn asset_upload_refuses_a_page_planted_in_the_data_directory() -> Result<(), BoxError> {
    let ids = TestIdProvider::new(101);
    let attempt_id = ids.next();
    let control_id = ids.next();
    with_theme_data_dir(
        Layout::Plain,
        AuthMode::Off,
        |fixture| {
            for (folder, id) in [("data", attempt_id), ("visible", control_id)] {
                write_page(
                    &fixture.root,
                    &format!("{folder}/probe.md"),
                    &fixture!("probe.md").replace("{id}", &id.value()),
                )?;
            }
            Ok(())
        },
        |_| Ok(()),
        async |fixture, client, _| {
            let before = fixture.child_names("upload before")?;
            let uploaded = fixture!("upload.css").as_bytes();
            let control = upload(&client, &control_id.value(), "probe-asset.css", uploaded).await?;
            let attempt = upload(&client, &attempt_id.value(), "probe-asset.css", uploaded).await?;
            let control_status = control.status();
            let attempt_status = attempt.status();
            let code = error_code(attempt).await?;
            let control_exists = entry_exists(&fixture.root.join("visible/probe-asset.css"))?;
            let attempt_absent = !entry_exists(&fixture.data_dir.join("probe-asset.css"))?;
            let after = fixture.child_names("upload after")?;
            tracing::info!(%control_status, control_exists, %attempt_status, ?code, attempt_absent, "Theme data upload");
            assert_eq!(control_status, StatusCode::CREATED, "visible upload status");
            assert!(control_exists, "visible upload destination");
            assert_eq!(attempt_status, StatusCode::NOT_FOUND, "data upload status");
            assert_eq!(
                code.as_deref(),
                Some("page_not_found"),
                "data upload error code"
            );
            assert!(attempt_absent, "data upload destination absent");
            assert_eq!(after, before, "data children unchanged");
            Ok(())
        },
    )
}

#[test]
fn proposal_approval_refuses_a_create_targeting_the_data_directory() -> Result<(), BoxError> {
    let ids = TestIdProvider::new(201);
    let attempt_page_id = ids.next();
    let control_page_id = ids.next();
    let attempt_id = ProposalId::require(&ids.next().value())?;
    let control_id = ProposalId::require(&ids.next().value())?;
    with_theme_data_dir(
        Layout::Plain,
        AuthMode::Off,
        |_| Ok(()),
        |proposals| {
            proposals.insert(pending_theme_create(attempt_id, attempt_page_id, "data")?)?;
            proposals.insert(pending_theme_create(
                control_id,
                control_page_id,
                "visible",
            )?)?;
            Ok(())
        },
        async |fixture, client, proposals| {
            let before = fixture.child_names("apply before")?;
            let approve = |id| format!("/api/v1/changes/{id}/approve");
            let control = request(
                &client,
                Method::POST,
                &approve(control_id),
                Body::empty(),
                None,
            )
            .await?;
            let attempt = request(
                &client,
                Method::POST,
                &approve(attempt_id),
                Body::empty(),
                None,
            )
            .await?;
            let control_status = control.status();
            let attempt_status = attempt.status();
            let code = error_code(attempt).await?;
            let control_exists = entry_exists(&fixture.root.join("visible/probe-apply.md"))?;
            let attempt_absent = !entry_exists(&fixture.data_dir.join("probe-apply.md"))?;
            let proposal_status = proposals.find_by_id(attempt_id)?.map(|row| row.status);
            let after = fixture.child_names("apply after")?;
            tracing::info!(%control_status, control_exists, %attempt_status, ?code, attempt_absent, ?proposal_status, "Theme data apply");
            assert_eq!(control_status, StatusCode::OK, "visible apply status");
            assert!(control_exists, "visible apply destination");
            assert_eq!(attempt_status, StatusCode::NOT_FOUND, "data apply status");
            assert_eq!(code.as_deref(), Some("not_found"), "data apply error code");
            assert!(attempt_absent, "data apply destination absent");
            assert_eq!(
                proposal_status,
                Some(ProposalStatus::Pending),
                "data apply proposal remains pending"
            );
            assert_eq!(after, before, "data children unchanged");
            Ok(())
        },
    )
}
