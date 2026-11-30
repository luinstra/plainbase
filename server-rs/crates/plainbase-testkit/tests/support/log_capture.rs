//! Log capture for integration tests.

use std::fmt::Debug;
use std::sync::{Arc, Mutex, MutexGuard};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Record};
use tracing::subscriber::{Interest, NoSubscriber};
use tracing::{Dispatch, Event, Id, Level, Metadata, Subscriber};

#[derive(Clone)]
pub struct LogCapture {
    level: Option<Level>,
    target_suffix: Option<&'static str>,
    events: Arc<Mutex<Vec<LogEvent>>>,
    // A second registered subscriber: with only one, tracing caches a callsite as off when another test thread reaches it first.
    _peer: Dispatch,
}

impl LogCapture {
    pub fn new(level: impl Into<Option<Level>>, target_suffix: Option<&'static str>) -> Self {
        Self {
            level: level.into(),
            target_suffix,
            events: Arc::default(),
            _peer: Dispatch::new(NoSubscriber::new()),
        }
    }

    pub fn events(&self) -> MutexGuard<'_, Vec<LogEvent>> {
        self.events.lock().unwrap()
    }
}

/// Each captured event's message and error field, in order.
pub fn captured(capture: &LogCapture) -> Vec<(String, String)> {
    capture
        .events()
        .iter()
        .map(|event| (event.message.clone(), event.error.clone()))
        .collect()
}

impl Subscriber for LogCapture {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.level.is_none_or(|level| *metadata.level() == level)
            && self
                .target_suffix
                .is_none_or(|suffix| metadata.target().ends_with(suffix))
    }

    // Other tests may reach the same callsite without this subscriber.
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut captured = LogEvent::default();
        event.record(&mut captured);
        self.events().push(captured);
    }
}

#[derive(Default)]
pub struct LogEvent {
    pub message: String,
    pub error: String,
    pub path: String,
}

impl Visit for LogEvent {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        match field.name() {
            "message" => self.message = format!("{value:?}"),
            "error" => self.error = format!("{value:?}"),
            "path" => self.path = format!("{value:?}"),
            _ => {}
        }
    }
}
