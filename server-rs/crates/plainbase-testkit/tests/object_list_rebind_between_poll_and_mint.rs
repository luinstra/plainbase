//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectListRebindBetweenPollAndMintTest.kt`.

use std::collections::HashSet;
use std::error::Error;
use std::sync::Arc;

use plainbase_domain::page::PageId;
use plainbase_domain::repository::{
    IdMapRepository, RetirementRepository, RootTopologyRepository, Supersession,
};
use plainbase_domain::root::{BindingLatch, BindingStatus, RootBinding, RootName, RootedPath};
use plainbase_testkit::{ObjectAbsenceWorld, page, seed_page};

#[path = "support/object.rs"]
pub mod object;
use object::fake_object_store::FakeObjectStore;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

const HANDBOOK: &str = "https://r2.example|handbook|";
const DEPLOY: &str = "guides/deploy.md";
const RUNBOOK: &str = "guides/runbook.md";

fn poll_deletion() -> TestResult<(ObjectAbsenceWorld, PageId, PageId)> {
    let mut world = ObjectAbsenceWorld::new()?;
    let bucket = Arc::new(FakeObjectStore::default());
    let deploy = PageId::require("01900000-0000-7000-9000-0000000000e1")?;
    let runbook = PageId::require("01900000-0000-7000-9000-0000000000e2")?;
    seed_page(DEPLOY, deploy, None, |key, bytes| {
        bucket.seed(key, bytes);
    });
    seed_page(RUNBOOK, runbook, None, |key, bytes| {
        bucket.seed(key, bytes);
    });
    world
        .boot(bucket.clone(), RootBinding::new(HANDBOOK), true)?
        .rebuild()?;
    assert_eq!(
        world
            .topology()
            .topology(&RootName::PRIMARY)?
            .unwrap()
            .status,
        BindingStatus::Trusted,
    );
    assert_eq!(world.id_map().bindings()?.len(), 2);

    bucket.remove(DEPLOY);
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;
    let manifest = store
        .latest_manifest()
        .expect("the deletion poll completed its LIST");
    assert_eq!(manifest.listed, HashSet::from([page(RUNBOOK)?]));
    assert!(manifest.rows_at_start.iter().any(|row| row.id == deploy));
    Ok((world, deploy, runbook))
}

#[test]
fn a_re_bind_landing_between_the_list_and_the_mint_reaps_nothing_the_listing_described_a_different_universe()
-> TestResult {
    let (world, deploy, runbook) = poll_deletion()?;

    // Rebind is the live event that can revoke observation here: restart discards the
    // manifest, and the retirement transaction already checks current availability.
    // The old LIST precedes observation capture, so the latch must reject its old binding.
    let elsewhere = RootBinding::new("https://r2.example|archive|");
    let latch = BindingLatch::new(world.topology());
    assert_eq!(
        latch.observe(&RootName::PRIMARY, &elsewhere)?,
        BindingStatus::Unresolved
    );
    assert_eq!(
        world.store()?.latest_manifest().unwrap().binding,
        RootBinding::new(HANDBOOK)
    );
    world.builder()?.rebuild()?;

    // Both the binding mismatch and the unresolved trust state refuse this generation.
    // It does not exercise a mid-process rebind that has already regained trust.
    assert!(world.id_map().retired_bindings()?.is_empty());
    let bindings = world.id_map().bindings()?;
    assert_eq!(bindings.len(), 2);
    assert_eq!(
        bindings
            .into_iter()
            .map(|row| row.id)
            .collect::<HashSet<_>>(),
        HashSet::from([deploy, runbook]),
    );
    world.close()
}

#[test]
fn control_the_same_delete_under_an_unchanged_binding_does_converge_or_the_row_above_proves_nothing()
-> TestResult {
    let (world, deploy, runbook) = poll_deletion()?;
    // With the same inputs and no rebind, a trusted LIST has enough evidence to retire.
    world.builder()?.rebuild()?;
    assert_eq!(
        world
            .id_map()
            .bindings()?
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        [runbook]
    );
    assert_eq!(
        world
            .id_map()
            .retired_bindings()?
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        [deploy]
    );
    world.close()
}

#[test]
fn an_idempotent_same_id_re_bind_after_list_cannot_refresh_the_manifest_epoch_at_mint() -> TestResult
{
    let (world, deploy, _) = poll_deletion()?;
    let deploy_path = RootedPath {
        root: RootName::PRIMARY,
        path: page(DEPLOY)?,
    };
    let listed_epoch = world.store()?.latest_manifest().unwrap().binding_epoch;
    world
        .id_map()
        .bind(&deploy_path, deploy, true, &Supersession::none())?;
    // Even restoring the same ID advances the durable epoch. The proof still carries
    // the older epoch read with its rows before pagination.
    assert_ne!(
        world.retirements().binding_epoch(&RootName::PRIMARY)?,
        listed_epoch
    );
    world.builder()?.rebuild()?;

    assert!(
        world
            .id_map()
            .binding_in_root(&RootName::PRIMARY, deploy)?
            .is_some()
    );
    assert!(
        world
            .id_map()
            .retired_at(&RootName::PRIMARY, deploy)?
            .is_none()
    );
    world.close()
}
