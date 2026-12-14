use plainbase_domain::{compat, repository::StoreError};
use rusqlite::{
    Connection, Row,
    types::{ToSqlOutput, Type, ValueRef},
};
use time::OffsetDateTime;

pub fn store_error(error: impl std::error::Error + Send + Sync + 'static) -> StoreError {
    StoreError::caused_by(error.to_string(), error)
}

// Repositories refuse a NULL differently; the storage-class conversions are shared.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Null {
    Required,
    Named,
    Column,
}

impl Null {
    fn error(self, row: &Row<'_>, name: &str) -> StoreError {
        match self {
            Self::Required => StoreError::new(format!("required column {name} is NULL")),
            Self::Named => StoreError::new(format!("NULL {name}")),
            Self::Column => store_error(null_column(row, name)),
        }
    }
}

fn null_column(row: &Row<'_>, name: &str) -> rusqlite::Error {
    match row.as_ref().column_index(name) {
        Ok(index) => rusqlite::Error::InvalidColumnType(index, name.into(), Type::Null),
        Err(error) => error,
    }
}

// SQLite owns numeric formatting and prefix parsing; text and blobs retain their original bytes.
fn optional_bytes(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<Option<Vec<u8>>> {
    match row.get_ref(name)? {
        ValueRef::Null => Ok(None),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Ok(Some(bytes.to_vec())),
        value => c
            .prepare_cached("SELECT CAST(?1 AS BLOB)")?
            .query_row([ToSqlOutput::Borrowed(value)], |r| r.get(0))
            .map(Some),
    }
}

pub(crate) fn optional_long(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> rusqlite::Result<Option<i64>> {
    match row.get_ref(name)? {
        ValueRef::Null => Ok(None),
        ValueRef::Integer(value) => Ok(Some(value)),
        value => c
            .prepare_cached("SELECT CAST(?1 AS INTEGER)")?
            .query_row([ToSqlOutput::Borrowed(value)], |r| r.get(0))
            .map(Some),
    }
}

pub(crate) fn column_bytes(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<Vec<u8>> {
    optional_bytes(c, row, name)?.ok_or_else(|| null_column(row, name))
}

pub(crate) fn optional_text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> rusqlite::Result<Option<String>> {
    Ok(optional_bytes(c, row, name)?.map(|bytes| compat::decode_to_string(&bytes)))
}

pub(crate) fn column_text(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<String> {
    Ok(compat::decode_to_string(&column_bytes(c, row, name)?))
}

pub(crate) fn column_long(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<i64> {
    optional_long(c, row, name)?.ok_or_else(|| null_column(row, name))
}

pub(crate) fn bytes(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
    null: Null,
) -> Result<Vec<u8>, StoreError> {
    optional_bytes(c, row, name)
        .map_err(store_error)?
        .ok_or_else(|| null.error(row, name))
}

/// A column read as text whatever its storage class, so rows already in a database decode as they always have.
///
/// NULL is `None`. TEXT and BLOB keep their stored bytes; INTEGER and REAL become SQLite's own text for the
/// number (`CAST(? AS BLOB)`). The bytes then decode with [`compat::decode_to_string`], replacing malformed UTF-8.
pub fn coerced_text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Option<String>, StoreError> {
    optional_text(c, row, name).map_err(store_error)
}

pub(crate) fn required_text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
    null: Null,
) -> Result<String, StoreError> {
    coerced_text(c, row, name)?.ok_or_else(|| null.error(row, name))
}

/// [`coerced_text`], refusing NULL with `required column <name> is NULL`.
pub fn required_coerced_text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<String, StoreError> {
    required_text(c, row, name, Null::Required)
}

/// The column's bytes under [`coerced_text`]'s storage-class rules, undecoded, refusing NULL as
/// [`required_coerced_text`] does.
pub fn required_coerced_bytes(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Vec<u8>, StoreError> {
    bytes(c, row, name, Null::Required)
}

pub(crate) fn named_bytes(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Vec<u8>, StoreError> {
    bytes(c, row, name, Null::Named)
}

pub(crate) fn named_text(c: &Connection, row: &Row<'_>, name: &str) -> Result<String, StoreError> {
    required_text(c, row, name, Null::Named)
}

pub(crate) fn stored_bytes(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Vec<u8>, StoreError> {
    bytes(c, row, name, Null::Column)
}

pub(crate) fn stored_text(c: &Connection, row: &Row<'_>, name: &str) -> Result<String, StoreError> {
    required_text(c, row, name, Null::Column)
}

pub(crate) fn required_long(c: &Connection, row: &Row<'_>, name: &str) -> Result<i64, StoreError> {
    optional_long(c, row, name)
        .map_err(store_error)?
        .ok_or_else(|| Null::Required.error(row, name))
}

pub(crate) fn long(c: &Connection, row: &Row<'_>, name: &str) -> Result<i64, StoreError> {
    Ok(optional_long(c, row, name)
        .map_err(store_error)?
        .unwrap_or(0))
}

pub fn epoch_milliseconds(at: OffsetDateTime) -> i64 {
    // OffsetDateTime's bounded years fit i64 milliseconds, even with time's large-dates feature.
    // Whole seconds floor before the epoch; the nonnegative millisecond part preserves that floor.
    at.unix_timestamp() * 1_000 + i64::from(at.millisecond())
}

pub fn instant_from_epoch_milliseconds(millis: i64) -> Result<OffsetDateTime, StoreError> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000).map_err(store_error)
}

pub fn optional_stored_instant(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Option<OffsetDateTime>, StoreError> {
    optional_long(c, row, name)
        .map_err(store_error)?
        .map(instant_from_epoch_milliseconds)
        .transpose()
}

pub fn required_stored_instant(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<OffsetDateTime, StoreError> {
    optional_stored_instant(c, row, name)?.ok_or_else(|| Null::Required.error(row, name))
}

pub(crate) fn instant(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<OffsetDateTime, StoreError> {
    instant_from_epoch_milliseconds(long(c, row, name)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_overflow_returns_a_store_error() {
        for millis in [i64::MIN, i64::MAX] {
            assert!(instant_from_epoch_milliseconds(millis).is_err());
        }
    }

    #[test]
    fn every_representable_date_fits_epoch_milliseconds() {
        for at in [
            time::PrimitiveDateTime::MIN.assume_utc(),
            time::PrimitiveDateTime::MAX.assume_utc(),
        ] {
            assert_eq!(
                i128::from(epoch_milliseconds(at)),
                at.unix_timestamp_nanos().div_euclid(1_000_000)
            );
        }
    }
}
