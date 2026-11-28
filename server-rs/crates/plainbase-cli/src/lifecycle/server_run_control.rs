//! Port of `server/src/main/kotlin/com/plainbase/frameworks/lifecycle/ServerRunControl.kt`.

use std::error::Error;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;

use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::WatchHandle;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{RootAvailability, RootName};
use plainbase_domain::service::{IndexBuilder, RebuildScheduler};
use plainbase_git::Restored;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{HttpServer, HttpServerControl, HttpStopOutcome, RouteParts, RouteState};
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_lifecycle::{FailureSink, StopLatch};
use plainbase_store::search::SearchDb;
use plainbase_store::sqldelight::AppDb;

use crate::runtime::{DeferredObjectHistory, ObjectHistoryCallbacks};
use crate::{ObjectContent, RoutePartsBuilder, ServingGitBundleDr, ServingObjectStore};

type BoxError = Box<dyn Error + Send + Sync>;
type Operation<T, R = ()> = Box<dyn Fn(&T) -> Result<R, BoxError> + Send + Sync>;
type Observe<T> = Box<dyn Fn(&T) + Send + Sync>;
type CloseDatabase<T> = Box<dyn Fn(&T) -> Result<(), StoreError> + Send + Sync>;
type Start = Box<
    dyn for<'a> Fn(
            &HttpServer,
            Box<dyn FnOnce() -> Result<(), BoxError> + 'a>,
        ) -> Result<(), BoxError>
        + Send
        + Sync,
>;
type CreateHttp = Box<
    dyn Fn(
            &PlainbaseConfig,
            RouteState,
            EmbeddedFrontend,
            FailureSink,
            Arc<StopLatch>,
            HttpServerControl,
        ) -> Result<Arc<HttpServer>, BoxError>
        + Send
        + Sync,
>;
type BuildRoutes =
    Box<dyn for<'a> Fn(RoutePartsBuilder<'a>) -> Result<RouteParts, BoxError> + Send + Sync>;
type Arm = Box<dyn Fn(Arc<StopLatch>) + Send + Sync>;
type Ready = Box<dyn Fn(&HttpServer, SocketAddr) -> Result<(), BoxError> + Send + Sync>;
type AcquireWatcher = Box<dyn Fn(&RootName, &dyn WatchHandle) + Send + Sync>;
type CreateScheduler =
    Box<dyn Fn(Arc<IndexBuilder>) -> Result<Arc<RebuildScheduler>, BoxError> + Send + Sync>;
type ArmObjectHistory = Box<
    dyn Fn(&DeferredObjectHistory, ObjectHistoryCallbacks) -> Result<(), BoxError> + Send + Sync,
>;
type Hydrate = Box<dyn Fn(&ObjectContent, bool) -> Result<(), BoxError> + Send + Sync>;
type Reconcile =
    Box<dyn Fn(&Arc<ServingGitBundleDr>, &Restored) -> Result<(), BoxError> + Send + Sync>;

/// Observations and production operations belonging to one server run.
pub struct ServerRunControl {
    pub start_server: Start,
    /// Arms process signal intake after recovery. Tests may request a stop through the same latch.
    pub arm: Option<Arm>,
    pub on_ready: Option<Ready>,
    pub on_boot_availability: Observe<RootAvailability>,
    /// Lets close observers read through the same database as the serving repositories.
    #[doc(hidden)]
    pub on_app_database_acquired: Option<Observe<Arc<AppDb>>>,
    /// Lets tests retain the search database acquired by this run for identity checks.
    #[doc(hidden)]
    pub on_search_database_acquired: Option<Observe<Arc<SearchDb>>>,
    pub on_runtime_context: Observe<RouteParts>,
    pub after_route_parts_built: Operation<RouteParts>,
    pub build_route_parts: BuildRoutes,
    pub create_http_server: CreateHttp,
    pub on_http_acquired: Observe<HttpServer>,
    pub http: HttpServerControl,
    /// Observes an admitted handler's first body poll. Production leaves it unset.
    pub body_entry_observer: Option<Arc<dyn Fn() + Send + Sync>>,
    pub on_watcher_registration: Observe<RootName>,
    pub on_watcher_acquired: AcquireWatcher,
    pub create_scheduler: CreateScheduler,
    pub initial_rebuild: Operation<IndexBuilder>,
    pub on_dr_acquired: Operation<Arc<ServingGitBundleDr>>,
    pub arm_object_history: ArmObjectHistory,
    pub restore_bundle: Operation<ServingGitBundleDr, Restored>,
    pub hydrate_object: Hydrate,
    pub reconcile_bundle: Reconcile,
    pub after_dr_arm: Observe<ServingGitBundleDr>,
    pub after_dr_restore: Observe<ServingGitBundleDr>,
    pub after_object_hydrate: Observe<ServingObjectStore>,
    pub after_dr_reconcile: Observe<ServingGitBundleDr>,
    pub close_http: Box<dyn Fn(&HttpServer) -> HttpStopOutcome + Send + Sync>,
    pub close_watcher: Operation<dyn WatchHandle>,
    pub close_dr: Operation<ServingGitBundleDr>,
    pub close_driver: CloseDatabase<AppDb>,
    pub close_search: CloseDatabase<SearchDb>,
    pub close_object: Operation<ServingObjectStore>,
}

impl fmt::Debug for ServerRunControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerRunControl").finish_non_exhaustive()
    }
}

impl Default for ServerRunControl {
    fn default() -> Self {
        Self {
            start_server: Box::new(|_, start| start()),
            arm: None,
            on_ready: None,
            on_boot_availability: Box::new(|_| {}),
            on_app_database_acquired: None,
            on_search_database_acquired: None,
            on_runtime_context: Box::new(|_| {}),
            after_route_parts_built: Box::new(|_| Ok(())),
            build_route_parts: Box::new(|build| build()),
            create_http_server: Box::new(|_, state, frontend, sink, latch, http| {
                Ok(Arc::new(HttpServer::new(
                    state, frontend, None, sink, latch, http,
                )?))
            }),
            on_http_acquired: Box::new(|_| {}),
            http: HttpServerControl::default(),
            body_entry_observer: None,
            on_watcher_registration: Box::new(|_| {}),
            on_watcher_acquired: Box::new(|_, _| {}),
            create_scheduler: Box::new(|builder| {
                let alarm = Arc::new(ExecutorAlarm::new()?);
                Ok(RebuildScheduler::new(
                    move || builder.rebuild().map(|_| ()).map_err(Into::into),
                    alarm,
                ))
            }),
            initial_rebuild: Box::new(|builder| Ok(builder.rebuild().map(|_| ())?)),
            on_dr_acquired: Box::new(|_| Ok(())),
            arm_object_history: Box::new(|history, callbacks| Ok(history.arm(callbacks)?)),
            restore_bundle: Box::new(|dr| Ok(dr.restore()?)),
            hydrate_object: Box::new(|content, strict| {
                Ok(content.store.hydrate(strict, || content.dirty_paths())?)
            }),
            reconcile_bundle: Box::new(|dr, restored| Ok(dr.reconcile_boot_commit(restored)?)),
            after_dr_arm: Box::new(|_| {}),
            after_dr_restore: Box::new(|_| {}),
            after_object_hydrate: Box::new(|_| {}),
            after_dr_reconcile: Box::new(|_| {}),
            close_http: Box::new(|server| server.stop_retaining(&mut || {})),
            close_watcher: Box::new(|watcher| Ok(watcher.close()?)),
            close_dr: Box::new(|dr| Ok(dr.close()?)),
            close_driver: Box::new(AppDb::close),
            close_search: Box::new(SearchDb::close),
            close_object: Box::new(|store| {
                store.close();
                Ok(())
            }),
        }
    }
}
