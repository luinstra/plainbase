use std::error::Error;
use std::fs;
use std::io;
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_config::ConfigLoader;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::root::RootName;
use plainbase_domain::search::{PageDocuments, SearchProvider, SectionDocument};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_store::sqldelight::{DatabaseFactory, query};
use rusqlite::named_params;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

// search.db is derived state: deletable with zero data loss, since the next sync repopulates it from the
// content, and always a separate file from the app database, so deleting it never touches app state.
#[test]
fn _4_hard_rule_search_db_is_a_separate_file_deleting_it_never_touches_app_state() -> TestResult {
    let dir = tempfile::Builder::new()
        .prefix("plainbase-searchdb-test")
        .tempdir()?;
    let data_dir = dir.path().to_str().ok_or("temp path is not UTF-8")?;
    let env = IndexMap::from([("DATA_DIR".to_owned(), data_dir.to_owned())]);
    let config = ConfigLoader::from_env(&env, dir.path())?;
    let app = config.app_database_path();
    let search = config.search_database_path();
    assert_ne!(search, app);
    assert_eq!(search.parent(), app.parent());

    let db = DatabaseFactory::create_driver(&app)?;
    db.autocommit::<_, Box<dyn Error + Send + Sync>>(|c| {
        c.prepare_cached(query("AppMeta", "upsert")?)?
            .execute(named_params! {":key": "survival.key", ":value": "app-state"})?;
        Ok(())
    })?;
    db.close()?;
    let search_db = Arc::new(SearchDb::new(&search)?);
    Fts5SearchProvider::new(Arc::clone(&search_db))
        .index(&[page_documents(1, "derived state")?])?;
    search_db.close()?;

    // The WAL and shared-memory sidecars share the prefix.
    for entry in fs::read_dir(dir.path())? {
        let entry = entry?;
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"search.db")
        {
            match fs::remove_file(entry.path()) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
    }
    assert!(!search.try_exists()?);
    assert!(app.try_exists()?);

    let db = DatabaseFactory::create_driver(&app)?;
    let value = db.autocommit::<String, Box<dyn Error + Send + Sync>>(|c| {
        Ok(c.prepare_cached(query("AppMeta", "selectByKey")?)?
            .query_row(named_params! {":key": "survival.key"}, |row| row.get(0))?)
    })?;
    db.close()?;
    assert_eq!(value, "app-state");
    Ok(())
}

/// Page `n` with one page-level document whose body is `preamble`.
fn page_documents(n: u32, preamble: &str) -> Result<PageDocuments, Box<dyn Error + Send + Sync>> {
    let page_id = PageId::require(&format!("0197aaaa-0000-7000-8000-{n:012x}"))?;
    let path = TreePath::require(&format!("docs/page-{n}.md"))?;
    Ok(PageDocuments {
        page_id,
        content_hash: format!("sha256:{n}"),
        root: RootName::PRIMARY,
        path: path.clone(),
        sections: vec![SectionDocument {
            page_id,
            heading_id: None,
            title: format!("Page {n}"),
            heading: None,
            heading_path: Vec::new(),
            body: preamble.to_owned(),
            tags: Vec::new(),
            owner: None,
            aliases: Vec::new(),
            path,
            status: "active".to_owned(),
        }],
    })
}
