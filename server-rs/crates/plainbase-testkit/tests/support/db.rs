//! Port of `server/src/test/kotlin/com/plainbase/frameworks/sqldelight/DbTestSupport.kt`.

use rusqlite::{
    Connection, Result,
    types::{ToSqlOutput, ValueRef},
};

/// Reads the first row and column directly from SQLite so a typed ID adapter cannot mask its on-disk representation.
pub fn query_long(connection: &Connection, sql: &str) -> Result<i64> {
    connection.query_row(sql, [], |row| match row.get_ref(0)? {
        ValueRef::Null => row.get(0),
        ValueRef::Integer(value) => Ok(value),
        // SQLite's integer cast uses the same conversion as JDBC's getLong.
        value => connection
            .prepare_cached("SELECT CAST(?1 AS INTEGER)")?
            .query_row([ToSqlOutput::Borrowed(value)], |row| row.get(0)),
    })
}
