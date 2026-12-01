//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/ServerKeyStore.kt`.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use plainbase_domain::repository::StoreError;
use rusqlite::named_params;
use zeroize::Zeroizing;

use crate::sqldelight::{AppDb, query, store_error, xerial_required_text};

const PROXY_CSRF_HMAC_KEY: &str = "proxy_csrf_hmac_key";
const KEY_BYTES: usize = 32;

/// Loads or generates the proxy-CSRF HMAC key. Persisting it avoids spurious 403s across restarts,
/// without operator configuration. A single key does not warrant a domain port. Key material is never logged.
///
/// MUST be called inside the DataDirLock region so two processes cannot race a double generation.
pub fn load_or_create_proxy_csrf_key(db: &AppDb) -> Result<Vec<u8>, StoreError> {
    load_or_create_proxy_csrf_key_with_random(db, |key| {
        getrandom::fill(key).map_err(|error| StoreError::caused_by(error.to_string(), error))
    })
}

/// Loads or generates a key using the supplied random source, propagating storage and random failures.
pub fn load_or_create_proxy_csrf_key_with_random(
    db: &AppDb,
    random: impl FnOnce(&mut [u8]) -> Result<(), StoreError>,
) -> Result<Vec<u8>, StoreError> {
    let stored = db.autocommit(|c| {
        let mut statement = c
            .prepare_cached(query("AppMeta", "selectByKey")?)
            .map_err(store_error)?;
        let mut rows = statement
            .query(named_params! {":key": PROXY_CSRF_HMAC_KEY})
            .map_err(store_error)?;
        rows.next()
            .map_err(store_error)?
            .map(|row| xerial_required_text(c, row, "value"))
            .transpose()
    })?;
    if let Some(stored) = stored {
        let stored = Zeroizing::new(stored);
        if let Ok(key) = URL_SAFE_NO_PAD
            .decode(stored.as_bytes())
            .map(Zeroizing::new)
            && key.len() == KEY_BYTES
        {
            return Ok(key.to_vec());
        }
        // Manual edits or corruption must fail forward to a usable key when decoding or length is invalid.
    }
    let mut key = Zeroizing::new(vec![0; KEY_BYTES]);
    random(&mut key)?;
    let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(&key));
    db.autocommit(|c| {
        c.prepare_cached(query("AppMeta", "upsert")?)
            .map_err(store_error)?
            .execute(named_params! {":key": PROXY_CSRF_HMAC_KEY, ":value": encoded.as_str()})
            .map_err(store_error)?;
        Ok::<_, StoreError>(())
    })?;
    Ok(key.to_vec())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::sqldelight::tokens_audit_test_db as test_db;
    use rusqlite::Connection;

    fn stored(db: &AppDb) -> String {
        db.autocommit::<_, StoreError>(|c| {
            c.query_row(
                query("AppMeta", "selectByKey")?,
                [PROXY_CSRF_HMAC_KEY],
                |row| row.get(0),
            )
            .map_err(store_error)
        })
        .unwrap()
    }

    fn put(db: &AppDb, value: &str) {
        db.autocommit::<_, StoreError>(|c| {
            c.execute(
                query("AppMeta", "upsert")?,
                named_params! {":key": PROXY_CSRF_HMAC_KEY, ":value": value},
            )
            .map_err(store_error)?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn key_load_and_generation_reuse_app_meta_statements() {
        let db = test_db();
        let key = load_or_create_proxy_csrf_key(&db).unwrap();
        assert_eq!(load_or_create_proxy_csrf_key(&db).unwrap(), key);
        db.autocommit::<_, StoreError>(|c| {
            for (label, runs) in [("selectByKey", 2), ("upsert", 1)] {
                assert_eq!(
                    c.prepare_cached(query("AppMeta", label)?)
                        .unwrap()
                        .get_status(rusqlite::StatementStatus::Run),
                    runs,
                    "cached AppMeta.{label}"
                );
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn first_load_generates_persists_a_second_load_over_the_same_db_returns_the_same_key_restart_stable()
     {
        let db = test_db();
        let first = load_or_create_proxy_csrf_key(&db).unwrap();
        let second = load_or_create_proxy_csrf_key(&db).unwrap();
        assert_eq!(first.len(), 32);
        assert_eq!(second, first);
    }

    #[test]
    fn the_stored_app_meta_value_is_base64url_of_32_random_bytes_not_the_raw_key_and_distinct_across_dbs()
     {
        let db1 = test_db();
        let db2 = test_db();
        load_or_create_proxy_csrf_key(&db1).unwrap();
        load_or_create_proxy_csrf_key(&db2).unwrap();
        let stored1 = stored(&db1);
        let stored2 = stored(&db2);
        assert_eq!(URL_SAFE_NO_PAD.decode(&stored1).unwrap().len(), 32);
        assert_ne!(stored1, stored2);
    }

    fn cases() -> impl Iterator<Item = (&'static str, &'static str, bool)> {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/tokens-audit/stored-keys.tsv"
        ))
        .lines()
        .skip(1)
        .map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next().unwrap();
            let encoded = fields.next().unwrap();
            let keep = fields.next().unwrap() == "keep";
            assert!(fields.next().is_none());
            (name, encoded, keep)
        })
    }

    #[test]
    fn a_padded_stored_key_is_regenerated() {
        let db = test_db();
        let (_, encoded, _) = cases().find(|(name, _, _)| *name == "padded").unwrap();
        put(&db, encoded);
        let key = load_or_create_proxy_csrf_key_with_random(&db, |key| {
            key.fill(0x5a);
            Ok(())
        })
        .unwrap();
        assert_eq!(key, vec![0x5a; 32]);
        assert_eq!(stored(&db), URL_SAFE_NO_PAD.encode(key));
    }

    #[test]
    fn stored_key_acceptance_and_fail_forward_match_kotlin() {
        let mut count = 0;
        for (name, encoded, keep) in cases() {
            count += 1;
            let db = test_db();
            put(&db, encoded);
            let mut generated = false;
            let key = load_or_create_proxy_csrf_key_with_random(&db, |key| {
                generated = true;
                key.fill(0x5a);
                Ok(())
            })
            .unwrap();
            assert_eq!(generated, !keep, "{name}");
            assert_eq!(key.len(), 32, "{name}");
            if keep {
                assert_eq!(stored(&db), encoded, "{name}");
            } else {
                assert_eq!(key, vec![0x5a; 32], "{name}");
                assert_eq!(stored(&db), URL_SAFE_NO_PAD.encode(key), "{name}");
            }
        }
        assert_eq!(count, 8);
    }

    #[test]
    fn a_blob_stored_key_is_decoded_like_xerial_get_string() {
        let db = test_db();
        let (_, encoded, _) = cases().find(|(name, _, _)| *name == "canonical").unwrap();
        db.autocommit::<_, StoreError>(|c| {
            c.execute(
                query("AppMeta", "upsert")?,
                named_params! {":key": PROXY_CSRF_HMAC_KEY, ":value": encoded.as_bytes()},
            )
            .map_err(store_error)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            load_or_create_proxy_csrf_key_with_random(&db, |_| panic!("valid key must survive"))
                .unwrap(),
            vec![0; 32]
        );
    }

    #[test]
    fn key_survives_reopening_the_database_without_randomness() {
        let file = crate::sqldelight::tests::DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let db = AppDb::new(move || Connection::open(&path), Duration::from_millis(3000));
        let first = load_or_create_proxy_csrf_key(&db).unwrap();
        drop(db);
        let path = file.path.clone();
        let db = AppDb::new(move || Connection::open(&path), Duration::from_millis(3000));
        assert_eq!(
            load_or_create_proxy_csrf_key_with_random(&db, |_| panic!("restart must not generate"))
                .unwrap(),
            first
        );
    }

    #[test]
    fn read_random_and_persistence_errors_escape_instead_of_regenerating() {
        let opens = Arc::new(AtomicUsize::new(0));
        let opened = Arc::clone(&opens);
        let broken = AppDb::new(
            move || {
                opened.fetch_add(1, Ordering::Relaxed);
                Err(rusqlite::Error::InvalidQuery)
            },
            Duration::from_millis(3000),
        );
        assert!(
            load_or_create_proxy_csrf_key_with_random(&broken, |_| panic!("read failed")).is_err()
        );
        assert_eq!(opens.load(Ordering::Relaxed), 1);

        let db = test_db();
        let error = load_or_create_proxy_csrf_key_with_random(&db, |_| {
            Err(StoreError::new("random failed"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "random failed");
        db.autocommit::<_, StoreError>(|c| c.execute_batch(
            "CREATE TRIGGER refuse_key BEFORE INSERT ON app_meta BEGIN SELECT RAISE(ABORT, 'write failed'); END;"
        ).map_err(store_error)).unwrap();
        let error = load_or_create_proxy_csrf_key_with_random(&db, |_| Ok(())).unwrap_err();
        assert_eq!(error.to_string(), "write failed");
    }
}
