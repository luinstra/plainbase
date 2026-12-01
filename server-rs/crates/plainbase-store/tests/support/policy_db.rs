use std::sync::Arc;
use std::time::Duration;

use plainbase_store::sqldelight::{AppDb, SQL_SOURCES};
use rusqlite::Connection;

pub fn memory_db() -> Arc<AppDb> {
    Arc::new(AppDb::new(
        || {
            let connection = Connection::open_in_memory()?;
            for (name, label) in [
                ("SubjectRole", "selectByIdentity"),
                ("ApiTokens", "insert"),
                ("AuditLog", "insert"),
            ] {
                let source = SQL_SOURCES.iter().find(|(n, _)| *n == name).unwrap().1;
                connection.execute_batch(source.split(&format!("\n{label}:")).next().unwrap())?;
            }
            Ok(connection)
        },
        Duration::from_millis(3000),
    ))
}
