//! Port of the `RootStoreFactory` case of
//! `server/src/test/kotlin/com/plainbase/frameworks/filesystem/LocalContentPolicyTest.kt`: the production policy and the
//! production local store built from the same configuration.

use std::error::Error;
use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_cli::runtime::{LocalStoreInputs, RootStoreFactory};
use plainbase_config::{PlainbaseConfig, RootsConfig, RootsOrigin};
use plainbase_domain::content::{CasResult, CreateResult, StoreRead, TreePath};
use plainbase_domain::principal::grant_for_tests;
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, RootRegistry};
use plainbase_fs::{IgnoreRules, content_policies};

fn size_hash(bytes: &[u8]) -> String {
    bytes.len().to_string()
}

#[test]
fn production_policy_and_store_exclude_a_physical_data_dir_through_a_symlinked_root()
-> Result<(), Box<dyn Error + Send + Sync>> {
    let base = tempfile::Builder::new()
        .prefix("pb-policy-alias-root")
        .tempdir()?;
    let real = base.path().join("real");
    fs::create_dir_all(&real)?;
    let alias = base.path().join("alias");
    symlink(&real, &alias)?;
    let data = real.join("state");
    fs::create_dir_all(&data)?;
    let database_bytes = b"database sentinel";
    let page_bytes = b"# Allowed\n";
    fs::write(data.join("plainbase.db"), database_bytes)?;
    fs::write(real.join("page.md"), page_bytes)?;
    let configured = Root::new(
        RootName::PRIMARY,
        RootBackend::Local {
            path: alias.clone(),
        },
        true,
        HistoryMode::Off,
    );
    let mut config =
        PlainbaseConfig::new(alias.clone(), data.clone(), "127.0.0.1".to_owned(), 8080);
    config.roots = Arc::new(RootsConfig::of(
        vec![configured],
        RootsOrigin::Explicit,
        true,
        IndexSet::new(),
    )?);
    let policy = content_policies(
        &RootRegistry::of(config.roots.list().to_vec())?,
        config.main_content_root(),
        &config.data_dir,
        &IgnoreRules::default(),
    )?
    .shift_remove(&RootName::PRIMARY)
    .ok_or("no primary policy")?;
    let store = RootStoreFactory::local(LocalStoreInputs {
        root: alias,
        ignore_rules: IgnoreRules::default(),
        exclusions: vec![data.clone()],
        root_name: RootName::PRIMARY,
        on_root_unavailable: Arc::new(|| {}),
        on_identity_rebind: Arc::new(|| Ok(())),
        policy: Arc::clone(&policy),
        data_dir: data.clone(),
    })?;
    let hidden = TreePath::require("state/plainbase.db")?;
    let allowed = TreePath::require("page.md")?;

    assert!(!policy.may_traverse(Some(&TreePath::require("state")?)));
    assert!(!policy.allows_file(&hidden));
    assert!(policy.allows_file(&allowed));
    let scanned: Vec<_> = store
        .scan()?
        .files
        .iter()
        .map(|file| file.path.value())
        .collect();
    assert_eq!(scanned, ["page.md"]);
    let listed: Vec<_> = store
        .list(None)
        .iter()
        .map(|entry| entry.path().value())
        .collect();
    assert_eq!(listed, ["page.md"]);
    assert_eq!(store.read(&hidden)?, None);
    assert_eq!(store.read_classified(&hidden)?, StoreRead::NoBytes);
    assert_eq!(store.stat(&hidden), None);
    assert!(matches!(
        store.create_exclusive(&TreePath::require("state/new.md")?, b"blocked", &size_hash)?,
        CreateResult::Rejected { .. }
    ));
    assert!(matches!(
        store.write_asset_exclusive(
            &grant_for_tests(),
            &TreePath::require("state/new.bin")?,
            b"blocked asset",
            &size_hash,
        )?,
        CreateResult::Rejected { .. }
    ));
    assert_eq!(
        store.compare_and_swap_write(
            &hidden,
            &database_bytes.len().to_string(),
            b"changed",
            &size_hash
        )?,
        CasResult::Deleted
    );
    assert_eq!(fs::read(data.join("plainbase.db"))?, database_bytes);
    assert!(fs::symlink_metadata(data.join("new.md")).is_err());
    assert!(fs::symlink_metadata(data.join("new.bin")).is_err());

    assert_eq!(
        store.read(&allowed)?.as_deref(),
        Some(page_bytes.as_slice())
    );
    assert!(store.stat(&allowed).is_some());
    assert!(matches!(
        store.create_exclusive(&TreePath::require("new.md")?, b"# New\n", &size_hash)?,
        CreateResult::Created { .. }
    ));
    Ok(())
}
