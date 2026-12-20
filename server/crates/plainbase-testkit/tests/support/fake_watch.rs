//! Serving runs that watch through in-process fakes instead of the operating system.

use std::sync::Arc;

use plainbase_cli::runtime::ServerOpeners;
use plainbase_testkit::FakeWatches;

/// Opens every content and discussion watch of a run on fakes, still building stores through `openers`.
pub fn with_fake_watches(openers: ServerOpeners) -> ServerOpeners {
    let open = FakeWatches::default().factory();
    let open_local = openers.open_local;
    let local_watches = Arc::clone(&open);
    ServerOpeners {
        open_local: Arc::new(move |mut inputs| {
            inputs.watch_backend = Some(Arc::clone(&local_watches));
            open_local(inputs)
        }),
        open_discussion_backend: open,
        ..openers
    }
}
