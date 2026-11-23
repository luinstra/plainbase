//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectContentStoreOracleTest.kt`.

use std::error::Error;
use std::sync::Arc;

use plainbase_domain::content::ContentStore;
use plainbase_domain::kt::{SystemClock, decode_to_string};
use plainbase_domain::root::{RootAvailability, RootName};
use plainbase_domain::service::{
    AdoptionPass, AdoptionPassError, AdoptionPassPorts, AdoptionPassSource, CitationFactory,
    Disposition, FrontmatterPatcher, Mode, PageIdentityService, Plan, RootLossClassifier,
};
use plainbase_fs::LocalContentStore;
use plainbase_store::sqldelight::{AppDb, DatabaseFactory, SqlDelightIdMapRepository};
use plainbase_testkit::{allow_all_policies, page, write_page};

#[path = "support/object.rs"]
pub mod object;
use object::{TestIds, hybrid_fixture::HybridFixture};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

#[test]
fn adoption_pass_materialize_over_the_hybrid_over_a_local_store_same_dispositions_same_patched_bytes()
-> TestResult {
    let hybrid = HybridFixture::default();
    let oracle_root = tempfile::tempdir()?;
    let local = Arc::new(LocalContentStore::new(oracle_root.path().to_owned())?);
    let a = page("a.md")?;
    let b = page("dir/b.md")?;
    let a_bytes = "---\ntitle: A\n---\n\nbody a\n";
    let b_bytes = "---\ntitle: B\n---\n\nbody b\n";
    hybrid.seed_existing(&a, a_bytes.as_bytes())?;
    hybrid.seed_existing(&b, b_bytes.as_bytes())?;
    write_page(oracle_root.path(), &a.value(), a_bytes)?;
    write_page(oracle_root.path(), &b.value(), b_bytes)?;
    local.scan()?;

    let hybrid_db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    let local_db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    let hybrid_report = adoption_pass(hybrid.store.clone(), &hybrid_db)?
        .run(Mode::Materialize, &mut |_, _| Ok(()))?;
    let local_report =
        adoption_pass(local.clone(), &local_db)?.run(Mode::Materialize, &mut |_, _| Ok(()))?;

    let dispositions = |plan: Plan| {
        plan.pages
            .into_iter()
            .map(|row| (row.path, row.disposition))
            .collect::<Vec<_>>()
    };
    let hybrid_dispositions = dispositions(hybrid_report);
    assert_eq!(hybrid_dispositions.len(), 2);
    assert_eq!(hybrid_dispositions, dispositions(local_report));
    assert!(
        hybrid_dispositions
            .iter()
            .all(|(_, disposition)| *disposition == Disposition::Materialized)
    );
    for path in [&a, &b] {
        let local_bytes = local
            .read(path)?
            .expect("materialization leaves the local page readable");
        assert_eq!(hybrid.store.read(path)?, Some(local_bytes));
    }

    hybrid_db.close()?;
    local_db.close()?;
    hybrid.store.close();
    Ok(())
}

#[test]
fn adoption_pass_over_the_hybrid_injected_mid_pass_mirror_write_failure_the_pass_surfaces_the_failure_fail_closed_the_bucket_keeps_the_durable_patched_bytes_and_a_later_hydrate_heals_the_mirror()
-> TestResult {
    let hybrid = HybridFixture::default();
    let path = page("patchme.md")?;
    hybrid.seed_existing(&path, b"---\ntitle: X\n---\n\nbody\n")?;
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.mirror_atomics.fail_always();

    let db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    // The root still probes live. The mirror fault must surface as a failed write
    // that mutated the authoritative target, since the conditional PUT landed first.
    let error = adoption_pass(hybrid.store.clone(), &db)?
        .run(Mode::Materialize, &mut |_, _| Ok(()))
        .expect_err("mirror apply must fail");
    let AdoptionPassError::AdoptWriteFailed(failed) = error else {
        panic!("expected AdoptWriteFailed, got {error:?}");
    };
    assert!(failed.target_mutated);
    db.close()?;
    let bucket_bytes = hybrid
        .fake
        .current_bytes(&key)
        .expect("patched object remains in the bucket");
    assert!(decode_to_string(&bucket_bytes).contains("id: "));

    // A successful hydrate can recover the local copy from the durable PUT.
    hybrid.mirror_atomics.set_should_fail(|| false);
    hybrid.hydrate(false)?;
    let mirror_bytes = hybrid
        .store
        .read(&path)?
        .expect("hydration restored the patched bytes");
    assert!(decode_to_string(&mirror_bytes).contains("id: "));
    assert_eq!(mirror_bytes, bucket_bytes);
    hybrid.store.close();
    Ok(())
}

fn adoption_pass(store: Arc<dyn ContentStore>, db: &Arc<AppDb>) -> TestResult<AdoptionPass> {
    // Each side starts its own deterministic ID sequence, so IDs and patched bytes
    // line up page for page in scan order.
    Ok(AdoptionPass::new(
        vec![AdoptionPassSource {
            root: RootName::PRIMARY,
            store,
        }],
        &|_| 0,
        AdoptionPassPorts {
            id_map: Arc::new(SqlDelightIdMapRepository::new(db.clone())),
            identity: Arc::new(PageIdentityService::new(Arc::new(TestIds::default()))),
            patcher: Arc::new(FrontmatterPatcher::default()),
            root_loss: Arc::new(RootLossClassifier::new(Arc::new(RootAvailability::new(
                Arc::new(SystemClock),
            )))),
            citations: CitationFactory,
            registered_roots: [RootName::PRIMARY].into(),
            policies: allow_all_policies([RootName::PRIMARY]),
        },
    )?)
}
