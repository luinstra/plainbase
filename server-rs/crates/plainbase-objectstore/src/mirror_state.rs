//! Loads and persists the local mirror's path-to-ETag map.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use plainbase_domain::content::TreePath;
use plainbase_fs::{FileAtomics, RealFileAtomics, close_file};
use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize};

/// Derived, deletable cache of the bucket generation each mirror file is known to hold.
/// An entry asserts that the mirror bytes at its path are the bucket generation its etag names;
/// whenever that is not known to be true, the entry must be absent. Absence is the only
/// staleness marker: a missing entry is a normal cache miss, resolved by reading the bucket again.
///
/// Only `record_confirmed`, `invalidate` and `invalidate_where` mutate the map. Callers record
/// only after a successful mirror write under their apply monitor, and own the separate flush
/// cadence: once per operation or once per poll/hydration batch.
/// The mutex protects map consistency across poll and writer threads; only persistence
/// performs local file I/O while holding it, never network I/O.
pub struct MirrorState {
    file: PathBuf,
    atomics: Arc<dyn FileAtomics>,
    // Both snapshots and persisted documents expose insertion order, including after reload.
    entries: Mutex<IndexMap<TreePath, String>>,
}

impl std::fmt::Debug for MirrorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MirrorState")
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Serialize)]
struct Document<E = IndexMap<String, String>> {
    version: i32,
    entries: E,
}

struct PersistedEntries<'a>(&'a IndexMap<TreePath, String>);

impl Serialize for PersistedEntries<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (path, etag) in self.0 {
            map.serialize_entry(&path.value(), etag)?;
        }
        map.end()
    }
}

struct StringEntries(IndexMap<String, String>);

impl<'de> Deserialize<'de> for StringEntries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntriesVisitor;
        impl<'de> Visitor<'de> for EntriesVisitor {
            type Value = StringEntries;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object with string etags")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<StringEntries, M::Error> {
                let mut values = IndexMap::new();
                while let Some((key, value)) = map.next_entry::<String, String>()? {
                    values.insert(key, value);
                }
                Ok(StringEntries(values))
            }
        }
        deserializer.deserialize_map(EntriesVisitor)
    }
}

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DocumentVisitor;
        impl<'de> Visitor<'de> for DocumentVisitor {
            type Value = Document;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a mirror-state document")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Document, M::Error> {
                let mut version = None;
                let mut decoded = IndexMap::new();
                let mut entries_seen = false;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "version" => {
                            let token: Box<serde_json::value::RawValue> = map.next_value()?;
                            version = Some(
                                parse_version(token.get())
                                    .ok_or_else(|| de::Error::custom("invalid version integer"))?,
                            );
                        }
                        "entries" => {
                            // The last entries field supplies the entire map in its original order.
                            // Decode every occurrence so an earlier invalid value cannot be hidden.
                            let StringEntries(values) = map.next_value()?;
                            decoded = values;
                            entries_seen = true;
                        }
                        _ => return Err(de::Error::unknown_field(&key, &["version", "entries"])),
                    }
                }
                if !entries_seen {
                    return Err(de::Error::missing_field("entries"));
                }
                Ok(Document {
                    version: version.ok_or_else(|| de::Error::missing_field("version"))?,
                    entries: decoded,
                })
            }
        }
        deserializer.deserialize_map(DocumentVisitor)
    }
}

fn parse_version(token: &str) -> Option<i32> {
    // Version tokens accept quotes and integral exponent notation. Mantissas use ASCII digits
    // with an optional leading minus. Decimal points and escaped digits are invalid.
    let token = token
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .unwrap_or(token);
    let mut mantissa = 0_i64;
    let mut exponent = 0_i64;
    let mut in_exponent = false;
    let mut positive_exponent = false;
    let mut negative = false;
    for (index, byte) in token.bytes().enumerate() {
        match byte {
            b'e' | b'E' if index > 0 && !in_exponent => {
                in_exponent = true;
                positive_exponent = true;
            }
            b'-' | b'+' if in_exponent => positive_exponent = byte == b'+',
            b'-' if index == 0 => negative = true,
            b'0'..=b'9' => {
                let digit = i64::from(byte - b'0');
                if in_exponent {
                    exponent = exponent.wrapping_mul(10).wrapping_add(digit);
                } else {
                    // Accumulate negatively so the signed minimum remains representable.
                    // Wrap before the sign check to preserve the persisted integer grammar.
                    mantissa = mantissa.wrapping_mul(10).wrapping_sub(digit);
                    if mantissa > 0 {
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
    if token.is_empty() || token == "-" {
        return None;
    }
    if in_exponent {
        let power = (exponent as f64) * if positive_exponent { 1.0 } else { -1.0 };
        let value = (mantissa as f64) * 10_f64.powf(power);
        if !value.is_finite()
            || value < i64::MIN as f64
            || value > i64::MAX as f64
            || value.floor() != value
        {
            return None;
        }
        mantissa = value as i64;
    }
    let value = if negative {
        mantissa
    } else {
        mantissa.checked_neg()?
    };
    i32::try_from(value).ok()
}

impl MirrorState {
    const VERSION: i32 = 1;

    pub fn new(file: PathBuf) -> Self {
        Self::with_atomics(file, Arc::new(RealFileAtomics))
    }

    pub fn with_atomics(file: PathBuf, atomics: Arc<dyn FileAtomics>) -> Self {
        let entries = Mutex::new(Self::load(&file));
        Self {
            file,
            atomics,
            entries,
        }
    }

    #[must_use]
    pub fn etag_of(&self, path: &TreePath) -> Option<String> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
            .cloned()
    }

    /// An independent snapshot for the poll/boot diff.
    pub fn snapshot(&self) -> IndexMap<TreePath, String> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Records a confirmed mirror write without flushing; callers own the apply monitor.
    pub fn record_confirmed(&self, path: TreePath, etag: String) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.insert(path, etag);
    }

    /// Removes a relation that is no longer known to be true, without flushing.
    pub fn invalidate(&self, path: &TreePath) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.shift_remove(path);
    }

    /// Removes, in one pass and without flushing, every relation whose path `retired` selects.
    pub fn invalidate_where(&self, retired: impl Fn(&TreePath) -> bool) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|path, _| !retired(path));
    }

    /// Best-effort temp-sibling replacement, with copy/delete on unsupported atomic moves.
    /// A full or faulted state directory must not kill polling or replace an honest mirror-write
    /// refusal with a server error. The authoritative in-memory map survives a failed flush;
    /// a later flush or boot hydration repairs the stale, absent or corrupt disk cache.
    pub fn persist(&self) {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        self.persist_with_close(&entries, close_file);
    }

    /// Flushes like [`Self::persist`] but returns the failure, and syncs the file and its
    /// directory, for a caller that must not proceed unless the disk cache, even after power
    /// loss, no longer vouches for a retired record.
    pub fn try_persist(&self) -> io::Result<()> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        self.try_persist_with_close(&entries, close_file, true)
    }

    fn persist_with_close(
        &self,
        entries: &IndexMap<TreePath, String>,
        close: impl FnOnce(File) -> io::Result<()>,
    ) {
        // Routine flushes skip the syncs: losing one only costs a refetch.
        if let Err(error) = self.try_persist_with_close(entries, close, false) {
            tracing::warn!(
                "mirror-state persist to {} failed ({error}); keeping the authoritative in-memory map, retrying next flush",
                self.file.display()
            );
        }
    }

    fn try_persist_with_close(
        &self,
        entries: &IndexMap<TreePath, String>,
        close: impl FnOnce(File) -> io::Result<()>,
        durable: bool,
    ) -> io::Result<()> {
        let parent = self
            .file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let document = Document {
            version: Self::VERSION,
            entries: PersistedEntries(entries),
        };
        // The temporary sibling is created with owner-only permissions.
        let mut tmp = tempfile::Builder::new()
            .prefix(".mirror-state.")
            .suffix(".tmp")
            .tempfile_in(parent)?;
        let written = serde_json::to_writer(&mut tmp, &document)
            .map_err(io::Error::from)
            .and_then(|()| tmp.flush());
        let (out, tmp) = tmp.into_parts();
        let closed = close(out);
        let sync = |path: &Path| {
            if durable {
                self.atomics.fsync(path)
            } else {
                Ok(())
            }
        };
        let published = written
            .and(closed)
            .and_then(|()| sync(&tmp))
            .and_then(|()| match self.atomics.atomic_move(&tmp, &self.file) {
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    tracing::warn!(
                        "atomic rename unsupported for {}; falling back to copy+delete (non-atomic)",
                        self.file.display()
                    );
                    self.atomics
                        .copy_replace(&tmp, &self.file)
                        .and_then(|()| sync(&self.file))
                }
                result => result,
            })
            .and_then(|()| sync(parent));
        // A temp file that is already gone is harmless; other cleanup errors win.
        match tmp.close() {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        published
    }

    /// A missing, unreadable or wrong-version file, or one naming an invalid path, loads empty:
    /// the state is derived, so the next hydration reads the bucket again.
    fn load(file: &Path) -> IndexMap<TreePath, String> {
        if !file.is_file() {
            return IndexMap::new();
        }
        let document = (|| -> Result<Document, Box<dyn std::error::Error>> {
            // Reject invalid UTF-8 before decoding the JSON state.
            Ok(serde_json::from_str(&fs::read_to_string(file)?)?)
        })();
        let document = match document {
            Ok(document) => document,
            Err(error) => {
                tracing::warn!(
                    "mirror-state at {} is unreadable ({error}); starting empty (cold path, derived state)",
                    file.display()
                );
                return IndexMap::new();
            }
        };
        if document.version != Self::VERSION {
            tracing::warn!(
                "mirror-state at {} has version {} (expected {}); starting empty (cold path)",
                file.display(),
                document.version,
                Self::VERSION
            );
            return IndexMap::new();
        }
        let mut loaded = IndexMap::new();
        for (raw, etag) in document.entries {
            let Some(path) = TreePath::of(&raw) else {
                tracing::warn!(
                    "mirror-state at {} names an invalid path '{raw}'; starting empty (cold path)",
                    file.display()
                );
                return IndexMap::new();
            };
            // NFC-equivalent names replace the value without moving the original insertion slot.
            loaded.insert(path, etag);
        }
        loaded
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::Value;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    const COLD: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mirror-state/cold.json"
    ));
    const ORDERED: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mirror-state/ordered.json"
    ));

    #[derive(Debug, Deserialize)]
    struct ColdCase {
        name: String,
        document: String,
    }

    fn cold_cases() -> Vec<ColdCase> {
        let cases: Vec<ColdCase> = serde_json::from_str(COLD).unwrap();
        assert_eq!(cases.len(), 8);
        cases
    }

    fn assert_cold(name: &str) {
        let case = cold_cases()
            .into_iter()
            .find(|case| case.name == name)
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        fs::write(&file, case.document).unwrap();
        assert!(MirrorState::new(file).snapshot().is_empty(), "{name}");
    }

    #[test]
    fn persist_then_reload_round_trips_the_map_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        let a = TreePath::require("a.md").unwrap();
        let b = TreePath::require("dir/b.md").unwrap();
        let state = MirrorState::new(file.clone());
        state.record_confirmed(a.clone(), "\"etag-a\"".to_owned());
        state.record_confirmed(b.clone(), "\"etag-b\"".to_owned());
        state.persist();
        let snapshot = MirrorState::new(file).snapshot();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[&a], "\"etag-a\"");
        assert_eq!(snapshot[&b], "\"etag-b\"");
    }

    #[test]
    fn an_invalidate_is_durable_across_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        let a = TreePath::require("a.md").unwrap();
        let state = MirrorState::new(file.clone());
        state.record_confirmed(a.clone(), "\"etag-a\"".to_owned());
        state.persist();
        state.invalidate(&a);
        state.persist();
        assert_eq!(MirrorState::new(file).etag_of(&a), None);
    }

    #[test]
    fn a_missing_file_loads_empty_the_cold_path() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            MirrorState::new(dir.path().join("does-not-exist"))
                .snapshot()
                .is_empty()
        );
    }

    #[test]
    fn unparseable_json_loads_empty_the_cold_path() {
        assert_cold("garbage");
    }

    #[test]
    fn a_wrong_version_number_loads_empty_the_cold_path() {
        assert_cold("wrong-version");
    }

    #[test]
    fn an_invalid_path_name_inside_the_document_loads_empty_the_cold_path() {
        assert_cold("invalid-path");
    }

    #[test]
    fn persist_is_crash_safe_temp_atomic_move_never_leaves_a_torn_file_old_or_new_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        let a = TreePath::require("a.md").unwrap();
        let state = MirrorState::new(file.clone());
        state.record_confirmed(a.clone(), "\"etag-a\"".to_owned());
        state.persist();
        let first = fs::read_to_string(&file).unwrap();
        state.record_confirmed(a, "\"etag-a-v2\"".to_owned());
        state.persist();
        let second = fs::read_to_string(&file).unwrap();
        // The rename replaces the complete document in one operation; no temporary sibling remains.
        assert!(first.contains("etag-a"));
        assert!(second.contains("etag-a-v2"));
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1);
        assert_eq!(names[0], "mirror-state");
    }

    #[test]
    fn several_keys_preserve_insertion_order_through_persist_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        let expected: Document = serde_json::from_str(ORDERED).unwrap();
        assert_eq!(expected.entries.len(), 6);
        let state = MirrorState::new(file.clone());
        for (raw, etag) in &expected.entries {
            state.record_confirmed(TreePath::require(raw).unwrap(), etag.to_owned());
        }
        state.persist();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            ORDERED.trim_end_matches('\n')
        );
        let reloaded = MirrorState::new(file);
        assert!(state.snapshot().iter().eq(reloaded.snapshot().iter()));
        assert!(
            reloaded
                .snapshot()
                .keys()
                .map(TreePath::value)
                .eq(expected.entries.keys().cloned())
        );
    }

    #[test]
    fn overwriting_keeps_the_slot_and_invalidating_then_reinserting_appends() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        fs::write(&file, ORDERED).unwrap();
        let state = MirrorState::new(file.clone());
        let original = state.snapshot();
        let first = original.first().unwrap().0;
        state.record_confirmed(first.clone(), "updated".to_owned());
        assert!(state.snapshot().keys().eq(original.keys()));
        state.invalidate(first);
        assert!(state.snapshot().keys().eq(original.keys().skip(1)));
        state.record_confirmed(first.clone(), "reinserted".to_owned());
        assert_eq!(state.snapshot().last().unwrap().0, first);
        state.persist();
        assert!(
            state
                .snapshot()
                .iter()
                .eq(MirrorState::new(file).snapshot().iter())
        );
        assert_eq!(original[first], "z-first");
    }

    #[test]
    fn cold_schema_failures_discard_the_whole_map() {
        for case in cold_cases() {
            assert_cold(&case.name);
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(
            MirrorState::new(dir.path().to_owned())
                .snapshot()
                .is_empty()
        );
    }

    #[test]
    fn malformed_utf8_is_a_cold_miss_without_rewriting_the_file() {
        let hex = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mirror-state/invalid-utf8.hex"
        ));
        let bytes: Vec<u8> = hex
            .trim_end_matches('\n')
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        assert_eq!(bytes.len(), 2);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        fs::write(&file, &bytes).unwrap();
        assert!(MirrorState::new(file.clone()).snapshot().is_empty());
        assert_eq!(fs::read(file).unwrap(), bytes);
    }

    #[test]
    fn canonical_aliases_replace_the_value_without_reordering() {
        let document = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mirror-state/nfc.json"
        ));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        fs::write(&file, document).unwrap();
        let snapshot = MirrorState::new(file).snapshot();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot.first().unwrap().0.value(), "café.md");
        assert_eq!(snapshot.first().unwrap().1, "new");
        assert_eq!(snapshot.last().unwrap().0.value(), "middle.md");
    }

    #[test]
    fn version_tokens_follow_the_persisted_integer_grammar() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mirror-state/numbers.tsv"
        ));
        let mut count = 0;
        for line in corpus.lines().filter(|line| !line.starts_with('#')) {
            count += 1;
            let (token, expected) = line.split_once('\t').unwrap();
            let actual = parse_version(token)
                .map(|version| version.to_string())
                .unwrap_or_else(|| "error".to_owned());
            assert_eq!(actual, expected, "{token}");
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("mirror-state");
            fs::write(
                &file,
                format!("{{\"version\":{token},\"entries\":{{\"a.md\":\"etag\"}}}}"),
            )
            .unwrap();
            assert_eq!(
                !MirrorState::new(file).snapshot().is_empty(),
                expected == "1",
                "{token}"
            );
        }
        assert_eq!(count, 19);
    }

    #[test]
    fn duplicate_entries_fields_keep_only_the_last_map_and_duplicate_keys_keep_first_positions() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mirror-state/duplicates.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 7);
        for case in cases {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("mirror-state");
            fs::write(&file, case["input"].as_str().unwrap()).unwrap();
            let state = MirrorState::new(file.clone());
            if let Some(expected) = case["output"].as_str() {
                state.persist();
                assert_eq!(fs::read_to_string(file).unwrap(), expected);
            } else {
                assert!(state.snapshot().is_empty());
            }
        }
    }

    #[derive(Debug)]
    struct FaultAtomics {
        move_error: io::ErrorKind,
        fail_copy: bool,
    }

    impl FileAtomics for FaultAtomics {
        fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
            RealFileAtomics.create_link(link, existing)
        }
        fn atomic_move(&self, _source: &Path, _target: &Path) -> io::Result<()> {
            Err(io::Error::new(self.move_error, "injected move failure"))
        }
        fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
            if self.fail_copy {
                Err(io::Error::other("injected copy failure"))
            } else {
                RealFileAtomics.copy_replace(source, target)
            }
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            RealFileAtomics.fsync(path)
        }
    }

    #[derive(Clone, Default)]
    pub(crate) struct Warnings(pub(crate) Arc<Mutex<Vec<String>>>);

    impl Warnings {
        pub(crate) fn capture(&self, operation: impl FnOnce()) {
            // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
            let _interest_guard = tracing::Dispatch::new(self.clone());
            tracing::subscriber::with_default(self.clone(), operation);
        }
    }

    impl Subscriber for Warnings {
        fn register_callsite(
            &self,
            _: &'static Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Thread-local subscribers must not cache another thread's interest globally.
            tracing::subscriber::Interest::sometimes()
        }
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            *metadata.level() == tracing::Level::WARN
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            struct Message(String);
            impl Visit for Message {
                fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                    assert_eq!(field.name(), "message");
                    self.0 = format!("{value:?}");
                }
            }
            let mut message = Message(String::new());
            event.record(&mut message);
            self.0.lock().unwrap().push(message.0);
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    #[test]
    fn persist_logs_the_expected_warnings_for_move_and_copy_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        for (atomics, fallback, error) in [
            (
                Arc::new(RealFileAtomics) as Arc<dyn FileAtomics>,
                false,
                None,
            ),
            (
                Arc::new(FaultAtomics {
                    move_error: io::ErrorKind::CrossesDevices,
                    fail_copy: false,
                }),
                true,
                None,
            ),
            (
                Arc::new(FaultAtomics {
                    move_error: io::ErrorKind::CrossesDevices,
                    fail_copy: true,
                }),
                true,
                Some("injected copy failure"),
            ),
            (
                Arc::new(FaultAtomics {
                    move_error: io::ErrorKind::PermissionDenied,
                    fail_copy: false,
                }),
                false,
                Some("injected move failure"),
            ),
        ] {
            let state = MirrorState::with_atomics(file.clone(), atomics);
            state.record_confirmed(TreePath::require("a.md").unwrap(), "etag".to_owned());
            let warnings = Warnings::default();
            warnings.capture(|| state.persist());
            let mut expected = Vec::new();
            if fallback {
                expected.push(format!(
                    "atomic rename unsupported for {}; falling back to copy+delete (non-atomic)",
                    file.display()
                ));
            }
            expected.extend(error.into_iter().map(|error| format!(
                "mirror-state persist to {} failed ({error}); keeping the authoritative in-memory map, retrying next flush",
                file.display()
            )));
            assert_eq!(*warnings.0.lock().unwrap(), expected);
        }
    }

    #[test]
    fn only_the_checked_flush_syncs_its_temp_file_before_the_rename_and_the_directory_after() {
        struct Recording {
            dir: PathBuf,
            log: Mutex<Vec<&'static str>>,
        }

        impl FileAtomics for Recording {
            fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
                RealFileAtomics.create_link(link, existing)
            }
            fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
                self.log.lock().unwrap().push("move");
                RealFileAtomics.atomic_move(source, target)
            }
            fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
                RealFileAtomics.copy_replace(source, target)
            }
            fn fsync(&self, path: &Path) -> io::Result<()> {
                let temp = path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(".mirror-state."));
                self.log.lock().unwrap().push(if path == self.dir {
                    "sync directory"
                } else if temp {
                    "sync temp"
                } else {
                    "sync other"
                });
                RealFileAtomics.fsync(path)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let atomics = Arc::new(Recording {
            dir: dir.path().to_owned(),
            log: Mutex::default(),
        });
        let file = dir.path().join("mirror-state");
        let state = MirrorState::with_atomics(file.clone(), atomics.clone());
        state.record_confirmed(TreePath::require("a.md").unwrap(), "etag".to_owned());

        state.persist();
        assert_eq!(std::mem::take(&mut *atomics.log.lock().unwrap()), ["move"]);
        state.try_persist().unwrap();
        assert_eq!(
            std::mem::take(&mut *atomics.log.lock().unwrap()),
            ["sync temp", "move", "sync directory"]
        );
        assert_eq!(
            MirrorState::new(file).etag_of(&TreePath::require("a.md").unwrap()),
            Some("etag".to_owned())
        );
    }

    #[test]
    fn cleanup_errors_other_than_not_found_replace_the_move_result() {
        #[derive(Debug)]
        struct CleanupFaultAtomics(bool);

        impl FileAtomics for CleanupFaultAtomics {
            fn create_link(&self, link: &Path, existing: &Path) -> io::Result<()> {
                RealFileAtomics.create_link(link, existing)
            }
            fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
                RealFileAtomics.atomic_move(source, target)?;
                fs::create_dir(source)?;
                if self.0 {
                    Err(io::Error::other("injected move failure"))
                } else {
                    Ok(())
                }
            }
            fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
                RealFileAtomics.copy_replace(source, target)
            }
            fn fsync(&self, path: &Path) -> io::Result<()> {
                RealFileAtomics.fsync(path)
            }
        }

        for fail_move in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("mirror-state");
            let state =
                MirrorState::with_atomics(file.clone(), Arc::new(CleanupFaultAtomics(fail_move)));
            let warnings = Warnings::default();
            warnings.capture(|| state.persist());
            let temp = fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.is_dir())
                .unwrap();
            let cleanup = fs::remove_file(&temp).unwrap_err();
            assert_ne!(cleanup.kind(), io::ErrorKind::NotFound);
            assert_eq!(
                *warnings.0.lock().unwrap(),
                vec![format!(
                    "mirror-state persist to {} failed ({cleanup} at path {temp:?}); keeping the authoritative in-memory map, retrying next flush",
                    file.display(),
                )]
            );
        }
    }

    fn assert_fault(move_error: io::ErrorKind, fail_copy: bool, succeeds: bool) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        fs::write(&file, ORDERED).unwrap();
        let state = MirrorState::with_atomics(
            file.clone(),
            Arc::new(FaultAtomics {
                move_error,
                fail_copy,
            }),
        );
        let before = state.snapshot();
        let first = before.first().unwrap().0;
        state.record_confirmed(first.clone(), "new".to_owned());
        state.persist();
        assert_eq!(state.etag_of(first).as_deref(), Some("new"));
        let loaded = MirrorState::new(file);
        assert_eq!(
            loaded.etag_of(first).as_deref(),
            Some(if succeeds { "new" } else { "z-first" })
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn unsupported_atomic_moves_copy_but_other_failures_keep_memory_and_clean_the_temp() {
        assert_fault(io::ErrorKind::CrossesDevices, false, true);
        assert_fault(io::ErrorKind::CrossesDevices, true, false);
        assert_fault(io::ErrorKind::PermissionDenied, false, false);
    }

    #[test]
    fn a_failed_directory_creation_is_best_effort_and_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("parent");
        fs::write(&parent, "obstruction").unwrap();
        let file = parent.join("mirror-state");
        let state = MirrorState::new(file.clone());
        let path = TreePath::require("a.md").unwrap();
        state.record_confirmed(path.clone(), "etag".to_owned());
        state.persist();
        assert_eq!(state.etag_of(&path).as_deref(), Some("etag"));
        fs::remove_file(parent).unwrap();
        state.persist();
        assert_eq!(
            MirrorState::new(file).etag_of(&path).as_deref(),
            Some("etag")
        );
    }

    fn source_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
    }

    fn tokens(source: &str) -> Vec<(usize, &str)> {
        let bytes = source.as_bytes();
        let mut tokens = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            if bytes[i].is_ascii_whitespace() {
                i += 1;
            } else if source[i..].starts_with("//") {
                i += source[i..].find('\n').unwrap_or(bytes.len() - i);
            } else if source[i..].starts_with("/*") {
                i += 2;
                let mut depth = 1;
                while depth > 0 {
                    assert!(i < bytes.len(), "unclosed comment");
                    if source[i..].starts_with("/*") {
                        depth += 1;
                        i += 2;
                    } else if source[i..].starts_with("*/") {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += source[i..].chars().next().unwrap().len_utf8();
                    }
                }
            } else if source[i..].starts_with('r')
                && source[i + 1..].trim_start_matches('#').starts_with('"')
            {
                let hashes = bytes[i + 1..].iter().take_while(|b| **b == b'#').count();
                i += hashes + 2;
                let end = format!("\"{}", "#".repeat(hashes));
                i += source[i..].find(&end).expect("unclosed raw string") + end.len();
            } else if bytes[i] == b'"' {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            } else if bytes[i] == b'\''
                && source[i + 1..].chars().next().is_some_and(|c| {
                    let len = if c == '\\' { 2 } else { c.len_utf8() };
                    bytes.get(i + 1 + len) == Some(&b'\'')
                })
            {
                i += 2 + if bytes[i + 1] == b'\\' {
                    2
                } else {
                    source[i + 1..].chars().next().unwrap().len_utf8()
                };
            } else {
                i += 1;
                if bytes[start].is_ascii_alphanumeric()
                    || bytes[start] == b'_'
                    || bytes[start] >= 128
                {
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] >= 128)
                    {
                        i += 1;
                    }
                }
                tokens.push((start, &source[start..i]));
            }
        }
        tokens
    }

    fn production(source: &str) -> String {
        let tokens = tokens(source);
        let mut bytes = source.as_bytes().to_vec();
        let mut i = 0;
        while i + 7 <= tokens.len() {
            if tokens[i..i + 7]
                .iter()
                .map(|(_, token)| *token)
                .eq(["#", "[", "cfg", "(", "test", ")", "]"])
            {
                let start = tokens[i].0;
                i += 7;
                let mut depth = 0;
                while i < tokens.len() {
                    let (offset, token) = tokens[i];
                    i += 1;
                    match token {
                        "{" | "(" | "[" => depth += 1,
                        "}" | ")" | "]" => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 && matches!(token, "}" | ";") {
                        bytes[start..offset + token.len()].fill(b' ');
                        break;
                    }
                }
            } else {
                i += 1;
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    fn body(source: &str, name: &str) -> std::ops::Range<usize> {
        let signature = source.find(&format!("fn {name}(")).unwrap();
        let open = signature + source[signature..].find('{').unwrap();
        let mut depth = 0;
        for (offset, byte) in source.as_bytes().iter().enumerate().skip(open) {
            match byte {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return open + 1..offset;
                    }
                }
                _ => {}
            }
        }
        panic!("unbalanced method body: {name}");
    }

    fn mutations(source: &str) -> Vec<usize> {
        // Scans entries chains for calls (unknown calls fail closed), index/compound and deref
        // assignments, and &mut borrows (including std/core mem take/replace/swap).
        // Walks stop at expression boundaries; nested call arguments stay within their group.
        // shortcut: renamed guards are not followed, extend the scan if alias tracking is required.
        const READ_ONLY: &str = "lock unwrap unwrap_or_else expect into_inner clone cloned
            capacity hasher len is_empty iter keys values contains_key get get_key_value get_full
            get_index_of get_index get_range first last as_slice binary_search_keys binary_search_by
            binary_search_by_key is_sorted is_sorted_by is_sorted_by_key partition_point";
        let tokens = tokens(source);
        let mut sites = Vec::new();
        for (i, &(offset, token)) in tokens.iter().enumerate() {
            if token != "entries"
                || (i > 0 && tokens[i - 1].1 == "let")
                || (i >= 2 && tokens[i - 2].1 == "let" && tokens[i - 1].1 == "mut")
            {
                continue;
            }
            let mut start = i;
            let mut wrappers = 0;
            while start > 0 {
                match tokens[start - 1].1 {
                    "." if start >= 2 => start -= 2,
                    "*" => start -= 1,
                    "(" => {
                        if start >= 2 {
                            let before = tokens[start - 2].1;
                            if matches!(before, ")" | "]")
                                || (before != "mut"
                                    && before != "return"
                                    && before
                                        .starts_with(|c: char| c.is_alphanumeric() || c == '_'))
                            {
                                break;
                            }
                        }
                        wrappers += 1;
                        start -= 1;
                    }
                    _ => break,
                }
            }
            if start >= 2 && tokens[start - 2].1 == "&" && tokens[start - 1].1 == "mut" {
                sites.push(offset);
                continue;
            }
            let mut depth = 0;
            let mut j = i + 1;
            while j < tokens.len() {
                let token = tokens[j].1;
                if depth > 0 {
                    match token {
                        "(" | "[" | "{" => depth += 1,
                        ")" | "]" | "}" => depth -= 1,
                        _ => {}
                    }
                } else {
                    match token {
                        "(" | "[" => depth += 1,
                        ")" if wrappers > 0 => wrappers -= 1,
                        "." if j + 2 < tokens.len() => {
                            if matches!(tokens[j + 2].1, "(" | ":")
                                && !READ_ONLY
                                    .split_ascii_whitespace()
                                    .any(|name| name == tokens[j + 1].1)
                            {
                                sites.push(offset);
                                break;
                            }
                            j += 1;
                        }
                        "=" if tokens
                            .get(j + 1)
                            .is_none_or(|(_, t)| !matches!(*t, "=" | ">")) =>
                        {
                            sites.push(offset);
                            break;
                        }
                        "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^"
                            if tokens.get(j + 1).is_some_and(|(_, t)| *t == "=") =>
                        {
                            sites.push(offset);
                            break;
                        }
                        "<" | ">"
                            if tokens.get(j + 1).is_some_and(|(_, t)| *t == token)
                                && tokens.get(j + 2).is_some_and(|(_, t)| *t == "=") =>
                        {
                            sites.push(offset);
                            break;
                        }
                        "?" => {}
                        _ => break,
                    }
                }
                j += 1;
            }
        }
        sites
    }

    fn source_files(root: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for entry in fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                files.extend(source_files(&entry.path()));
            } else if entry.file_type().unwrap().is_file()
                && entry.path().extension().is_some_and(|ext| ext == "rs")
            {
                files.push(entry.path());
            }
        }
        files
    }

    #[test]
    fn the_scan_actually_sees_the_objectstore_source_tree_anti_vacuous_floor() {
        let files = source_files(&source_root());
        assert!(files.len() > 5);
        assert!(
            files
                .iter()
                .any(|path| path.file_name().unwrap() == "mirror_state.rs")
        );
        assert_eq!(mutations("entries.clear()"), vec![0]);
        assert_eq!(
            mutations("self.entries.lock().unwrap_or_else(|e| e.into_inner()).clear()"),
            vec![5]
        );
    }

    #[test]
    fn the_scan_catches_map_mutators_through_chains_and_statement_bearing_closures() {
        for method in "insert insert_full insert_sorted insert_sorted_by insert_sorted_by_key
            insert_before shift_insert replace_index remove remove_entry shift_remove shift_remove_entry
            shift_remove_full shift_remove_index swap_remove swap_remove_entry swap_remove_full swap_remove_index
            clear extend retain retain2 entry drain extract_if splice append get_mut get_key_value_mut
            get_full_mut get_full_mut2 get_index_mut get_index_mut2 get_index_entry get_disjoint_mut
            get_disjoint_indices_mut get_range_mut iter_mut iter_mut2 values_mut as_mut_slice first_mut
            last_mut first_entry last_entry pop pop_if truncate split_off reserve reserve_exact try_reserve
            try_reserve_exact shrink_to shrink_to_fit sort_keys sort_by sort_by_key sort_by_cached_key
            sort_unstable_keys sort_unstable_by sort_unstable_by_key reverse move_index swap_indices
            clone_from index_mut a_future_mutator".split_ascii_whitespace() {
            assert_eq!(
                mutations(&format!("entries.{method}()")),
                vec![0],
                "{method}"
            );
            assert_eq!(
                mutations(&format!(
                    "self.entries\n.lock().unwrap_or_else(|e| {{ let guard = e.into_inner(); guard }}).{method}()"
                )),
                vec![5],
                "{method}"
            );
        }
        assert!(mutations("entries.lock().unwrap().get(key).cloned(); other.clear();").is_empty());
        assert!(mutations("for (k, v) in document.entries { loaded.insert(k, v); }").is_empty());
        assert_eq!(mutations("(entries).clear()"), vec![1]);
        assert_eq!(
            mutations("(&mut *self.entries.lock().unwrap()).clear()"),
            vec![12]
        );
    }

    macro_rules! mutation_control {
        ($name:ident, $source:expr) => {
            #[test]
            fn $name() {
                let source = $source;
                assert_eq!(
                    mutations(source),
                    vec![source.find("entries").unwrap()],
                    "{source}"
                );
            }
        };
    }

    mutation_control!(scan_control_index_assignment, "entries[k] = v;");
    mutation_control!(
        scan_control_locked_index_assignment,
        "self.entries.lock().unwrap_or_else(|e| { let guard = e.into_inner(); guard })[k] = v;"
    );
    mutation_control!(scan_control_add_assignment, "entries[k] += v;");
    mutation_control!(scan_control_sub_assignment, "entries[k] -= v;");
    mutation_control!(scan_control_mul_assignment, "entries[k] *= v;");
    mutation_control!(scan_control_div_assignment, "entries[k] /= v;");
    mutation_control!(scan_control_rem_assignment, "entries[k] %= v;");
    mutation_control!(scan_control_and_assignment, "entries[k] &= v;");
    mutation_control!(scan_control_or_assignment, "entries[k] |= v;");
    mutation_control!(scan_control_xor_assignment, "entries[k] ^= v;");
    mutation_control!(scan_control_shl_assignment, "entries[k] <<= v;");
    mutation_control!(scan_control_shr_assignment, "entries[k] >>= v;");
    mutation_control!(
        scan_control_deref_assignment,
        "*self.entries.lock().unwrap() = map;"
    );
    mutation_control!(
        scan_control_std_take,
        "std::mem::take(&mut *self.entries.lock().unwrap());"
    );
    mutation_control!(
        scan_control_std_replace,
        "std::mem::replace(&mut entries, map);"
    );
    mutation_control!(
        scan_control_std_swap,
        "std::mem::swap(&mut other, &mut entries);"
    );
    mutation_control!(scan_control_core_take, "core::mem::take(&mut entries);");
    mutation_control!(
        scan_control_core_replace,
        "core::mem::replace(&mut *self.entries.lock().unwrap(), map);"
    );
    mutation_control!(
        scan_control_core_swap,
        "core::mem::swap(&mut entries, &mut other);"
    );
    mutation_control!(scan_control_mut_borrow, "change(&mut entries);");
    mutation_control!(
        scan_control_locked_mut_borrow,
        "change(&mut *self.entries.lock().unwrap());"
    );
    mutation_control!(
        scan_control_grouped_mut_borrow,
        "change(&mut (self.entries.lock().unwrap()));"
    );

    #[test]
    fn scan_control_stops_at_expression_boundaries() {
        for source in [
            "if self.entries.lock().unwrap().contains_key(p) { log.flush(); }",
            "self.entries.lock().unwrap().contains_key(p); log.flush();",
            "{ self.entries.lock().unwrap().contains_key(p) } log.flush();",
            "check(self.entries.lock().unwrap().contains_key(p)).flush();",
            "check(self.entries.lock().unwrap().contains_key(p), log.flush());",
            "let mut map = self.entries.lock().unwrap(); map.clear();",
            "entries[k] == v; log.flush();",
        ] {
            assert!(mutations(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn production_excludes_only_test_items_and_keeps_later_and_nested_production() {
        let source = r###"
            fn before() { entries.clear(); }
            #[cfg(test)]
            mod tests { const TEXT: &str = r#" } ; "#; fn hidden() { entries.clear(); } }
            fn after() { entries.drain(..); }
            impl Example {
                #[cfg ( test )] fn fixture() { let brace = '}'; /* } /* nested */ */ }
                fn survives() { entries.retain(predicate); }
            }
            #[cfg(test)] const ONLY: &str = "};";
            #[cfg(not(test))] fn tail() { entries.get_mut(key); }
        "###;
        let filtered = production(source);
        for name in ["before", "after", "survives", "tail"] {
            assert_eq!(
                mutations(&filtered[body(&filtered, name)]).len(),
                1,
                "{name}"
            );
        }
        for excluded in ["hidden", "fixture", "ONLY"] {
            assert!(!filtered.contains(excluded), "{excluded}");
        }
        assert_eq!(mutations(&filtered).len(), 4);
    }

    #[test]
    fn source_walk_includes_nested_rust_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("nested/deeper");
        fs::create_dir_all(&nested).unwrap();
        let rust = nested.join("source.rs");
        fs::write(&rust, "fn nested() {}").unwrap();
        fs::write(nested.join("ignored.txt"), "not Rust").unwrap();
        assert_eq!(source_files(dir.path()), vec![rust]);
    }

    #[test]
    fn mirror_states_entries_map_has_exactly_three_write_seams() {
        let source = fs::read_to_string(source_root().join("mirror_state.rs")).unwrap();
        let source = production(&source);
        let seams =
            ["record_confirmed", "invalidate", "invalidate_where"].map(|name| body(&source, name));
        let sites = mutations(&source);
        assert_eq!(sites.len(), 3);
        assert!(
            sites
                .iter()
                .all(|site| seams.iter().any(|seam| seam.contains(site)))
        );
        assert!(source.contains("entries: Mutex<IndexMap<TreePath, String>>"));
        assert!(!source.contains("pub entries:"));
    }

    #[test]
    fn persist_never_mutates_the_entries_map_a_file_operation_only() {
        let source = fs::read_to_string(source_root().join("mirror_state.rs")).unwrap();
        let source = production(&source);
        assert!(mutations(&source[body(&source, "persist")]).is_empty());
    }

    #[test]
    fn no_frameworks_objectstore_main_source_constructs_its_own_entropy_source_secure_random() {
        for path in source_files(&source_root()) {
            let source = fs::read_to_string(&path).unwrap();
            let source = production(&source);
            for forbidden in [
                "SecureRandom",
                "getInstanceStrong",
                "OsRng",
                "ThreadRng",
                "StdRng::",
                "thread_rng(",
                "rand::rng(",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "{}: {forbidden}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn persist_warns_on_close_failure_and_keeps_disk_and_memory_generations() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mirror-state");
        fs::write(&file, ORDERED).unwrap();
        let state = MirrorState::new(file.clone());
        let path = TreePath::require("z.md").unwrap();
        state.record_confirmed(path.clone(), "new".to_owned());

        let warnings = Warnings::default();
        warnings.capture(|| {
            state.persist_with_close(&state.snapshot(), |out| {
                close_file(out)?;
                Err(io::Error::other("injected state close failure"))
            });
        });

        assert_eq!(
            *warnings.0.lock().unwrap(),
            vec![format!(
                "mirror-state persist to {} failed (injected state close failure); keeping the authoritative in-memory map, retrying next flush",
                file.display()
            )]
        );
        assert_eq!(fs::read(&file).unwrap(), ORDERED.as_bytes());
        assert_eq!(state.etag_of(&path).as_deref(), Some("new"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
