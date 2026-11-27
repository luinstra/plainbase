use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, StoreError, Supersession};
use plainbase_domain::root::RootedPath;
use plainbase_store::sqldelight::{AppDb, DatabaseFactory, SqlDelightIdMapRepository, query};
use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

pub fn bind(database: &Path, path: &RootedPath, id: PageId) -> Result<(), StoreError> {
    let db = Arc::new(DatabaseFactory::create_driver(database)?);
    let result = SqlDelightIdMapRepository::new(Arc::clone(&db)).bind(
        path,
        id,
        false,
        &Supersession::none(),
    );
    let cleanup = db.close();
    result?;
    cleanup
}

#[derive(Debug, Default)]
pub struct RebindBeforeBindingLookup {
    result: Arc<OnceLock<Result<(), Arc<StoreError>>>>,
}

impl RebindBeforeBindingLookup {
    pub fn open(&self, database: &Path, path: RootedPath, id: PageId) -> Result<AppDb, StoreError> {
        let database = database.to_owned();
        let result = Arc::clone(&self.result);
        let lookup = query("IdMap", "selectBindingByRootId")?;
        let driver = AppDb::new(
            move || {
                let mut connection = Connection::open(&database)?;
                let database = database.clone();
                let path = path.clone();
                let result = Arc::clone(&result);
                connection.trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |event: TraceEvent<'_>| {
                        if let TraceEvent::Stmt(_, sql) = event
                            && sql.trim() == lookup.trim()
                        {
                            // The trace fires before the lookup reads. A separate driver commits
                            // the same binding after the command has captured its freshness stamps.
                            result.get_or_init(|| bind(&database, &path, id).map_err(Arc::new));
                        }
                    }),
                )?;
                Ok(connection)
            },
            Duration::from_secs(3),
        );
        DatabaseFactory::migrate_or_close(driver)
            .map_err(|failure| StoreError::caused_by(failure.to_string(), failure))
    }

    pub fn check_bind_result(&self) -> Result<(), StoreError> {
        if let Some(Err(failure)) = self.result.get() {
            return Err(StoreError::caused_by(
                "same-id rebind failed",
                Arc::clone(failure),
            ));
        }
        Ok(())
    }
}
