//! Port of `server/src/test/kotlin/com/plainbase/WatcherRootsTest.kt`.

use std::path::Path;
use std::sync::Arc;

use plainbase_cli::watcher_roots;
use plainbase_domain::kt::SystemClock;
use plainbase_domain::root::{
    HistoryMode, Root, RootAvailability, RootBackend, RootName, RootRegistry, UnavailableCause,
};

#[test]
fn only_available_editable_local_roots_receive_discussion_watches() {
    let editable = local_root("docs", true);
    let unavailable = local_root("offline", true);
    let registry = RootRegistry::of(vec![
        editable.clone(),
        unavailable.clone(),
        local_root("reference", false),
        Root::new(
            RootName::require("archive").unwrap(),
            RootBackend::Object {
                bucket: "bucket".to_owned(),
                prefix: "archive".to_owned(),
            },
            true,
            HistoryMode::Off,
        ),
    ])
    .unwrap();
    let availability = RootAvailability::new(Arc::new(SystemClock));
    availability.mark_unavailable(&unavailable.name, UnavailableCause::Vanished);

    assert_eq!(watcher_roots(&registry, &availability), [&editable]);
}

#[test]
fn disabled_editable_roots_have_no_discussion_watcher_while_content_roots_stay_registered() {
    let enabled = local_root("docs", true);
    let disabled = Root {
        discussions_enabled: false,
        ..local_root("extra", true)
    };
    let registry = RootRegistry::of(vec![enabled.clone(), disabled.clone()]).unwrap();

    assert_eq!(
        watcher_roots(&registry, &RootAvailability::new(Arc::new(SystemClock))),
        [&enabled],
    );
    assert_eq!(registry.roots(), &[enabled.clone(), disabled]);
    let all_disabled = RootRegistry::of(vec![Root {
        discussions_enabled: false,
        ..enabled
    }])
    .unwrap();
    assert!(watcher_roots(&all_disabled, &RootAvailability::new(Arc::new(SystemClock))).is_empty());
}

fn local_root(name: &str, editable: bool) -> Root {
    Root::new(
        RootName::require(name).unwrap(),
        RootBackend::Local {
            path: Path::new("/roots").join(name),
        },
        editable,
        HistoryMode::Off,
    )
}
