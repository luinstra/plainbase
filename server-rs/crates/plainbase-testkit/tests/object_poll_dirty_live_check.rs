//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectPollDirtyLiveCheckTest.kt`.

use std::error::Error;
use std::sync::{Arc, Mutex};

use plainbase_domain::content::TreePath;
use plainbase_domain::repository::StoreError;

#[path = "support/object.rs"]
pub mod object;
use object::hybrid_fixture::{HybridFixture, HybridFixtureOptions};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

fn seed_unlisted_mirror_page(hybrid: &HybridFixture, path: &TreePath) -> TestResult {
    // Keep the bucket empty so the mirror file and its confirmed ETag become a delete candidate.
    hybrid.mirror.write_mirror(path, b"bytes")?;
    hybrid.state.record_confirmed(path.clone(), "\"e0\"".into());
    hybrid.state.persist();
    hybrid.mirror.scan()?;
    Ok(())
}

#[test]
fn a_dirty_mark_added_mid_poll_after_the_list_before_the_delete_decision_protects_the_path_from_deletion()
-> TestResult {
    let hybrid = HybridFixture::default();
    let path = TreePath::require("mid-poll-dirty.md")?;
    seed_unlisted_mirror_page(&hybrid, &path)?;

    // The synchronous LIST hook fires after any start-of-poll snapshot would have been
    // taken. Only a live lookup under the apply lock can see the new write-ahead mark.
    let journal = hybrid.dirty_paths.clone();
    let pending = path.clone();
    hybrid.fake.set_on_network_op(move || {
        journal.lock().unwrap().insert(pending.clone());
    });
    hybrid.poll_once(|_| Ok(()))?;

    assert_eq!(
        hybrid.mirror.read(&path)?.as_deref(),
        Some(b"bytes".as_slice())
    );
    assert_eq!(hybrid.state.etag_of(&path).as_deref(), Some("\"e0\""));
    Ok(())
}

#[test]
fn minor_1_the_poll_guard_consults_the_per_path_is_dirty_predicate_per_candidate() -> TestResult {
    let probed = Arc::new(Mutex::new(Vec::new()));
    let recorded = probed.clone();
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        is_dirty: Some(Arc::new(move |path| {
            recorded
                .lock()
                .map_err(|_| StoreError::new("probe lock poisoned"))?
                .push(path.clone());
            Ok(false)
        })),
        ..HybridFixtureOptions::default()
    });
    let path = TreePath::require("guarded.md")?;
    seed_unlisted_mirror_page(&hybrid, &path)?;
    hybrid.poll_once(|_| Ok(()))?;

    // The guard probes the nominated path and a false result leaves deletion enabled.
    assert!(probed.lock().unwrap().contains(&path));
    assert_eq!(hybrid.state.etag_of(&path), None);
    Ok(())
}
