//! Reads the selected theme stylesheets from local files, falling back to the built-in themes.
//! Also lists and serves the shipped named pairs after the declared ones.

use plainbase_domain::root::RootName;
use plainbase_domain::theming::{
    BUNDLED_PAIR, SHIPPED_PAIRS, THEMES_DIRECTORY, ThemeBuiltins, ThemeCatalog, ThemeFormat,
    ThemeLeaf, ThemeMode, ThemeName, ThemeSelection, ThemeStylesheets, TintedConversion,
    TintedSchemes, shipped_names,
};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

/// The largest stylesheet served, in bytes, including any leading byte order mark.
const MAX_STYLESHEET_BYTES: usize = 262_144;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ThemeRead {
    Bytes { bytes: Vec<u8> },
    Failure { reason: ThemeReadFailure },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThemeReadFailure {
    Missing,
    Empty,
    Oversize,
    InvalidUtf8,
    NotRegular,
    Unreadable,
}

impl ThemeReadFailure {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Missing => "MISSING",
            Self::Empty => "EMPTY",
            Self::Oversize => "OVERSIZE",
            Self::InvalidUtf8 => "INVALID_UTF8",
            Self::NotRegular => "NOT_REGULAR",
            Self::Unreadable => "UNREADABLE",
        }
    }
}

/// A stylesheet channel that distinguishes zero progress from end of input.
pub trait ThemeChannel: Send {
    /// Reads at most `buffer.len()` bytes, returning `Some(0)` for no progress or `None` at EOF.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<Option<usize>>;
    /// Consumes the channel and reports any failure to close it.
    fn close(self: Box<Self>) -> io::Result<()>;
}

impl std::fmt::Debug for dyn ThemeChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThemeChannel").finish_non_exhaustive()
    }
}

/// Opens stylesheet channels, allowing filesystem failures to be injected by callers.
pub trait ThemeChannelOpener: Send + Sync {
    /// Opens the selected path for reading, returning filesystem failures to the caller.
    fn open(&self, path: &Path) -> io::Result<Box<dyn ThemeChannel>>;
}

impl std::fmt::Debug for dyn ThemeChannelOpener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThemeChannelOpener").finish_non_exhaustive()
    }
}

impl<F> ThemeChannelOpener for F
where
    F: Fn(&Path) -> io::Result<Box<dyn ThemeChannel>> + Send + Sync,
{
    fn open(&self, path: &Path) -> io::Result<Box<dyn ThemeChannel>> {
        self(path)
    }
}

/// Opens stylesheet files without following a symlink at the leaf path.
#[derive(Debug, Clone, Copy)]
pub struct NoFollowThemeChannelOpener;

impl ThemeChannelOpener for NoFollowThemeChannelOpener {
    fn open(&self, path: &Path) -> io::Result<Box<dyn ThemeChannel>> {
        // NOFOLLOW must also apply to open, since the leaf can change after lstat.
        let fd = rustix::fs::open(
            path,
            rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )?;
        Ok(Box::new(FileThemeChannel(File::from(fd))))
    }
}

struct FileThemeChannel(File);

impl ThemeChannel for FileThemeChannel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        self.0
            .read(buffer)
            .map(|count| (count != 0).then_some(count))
    }

    fn close(self: Box<Self>) -> io::Result<()> {
        // shortcut: safe File drop cannot report OS close errors; upgrade if a safe close API is added.
        drop(self);
        Ok(())
    }
}

pub struct LocalThemeStylesheets {
    data_dir: PathBuf,
    selection: ThemeSelection,
    named: Vec<(ThemeName, ThemeSelection)>,
    roots: Vec<(RootName, ThemeName)>,
    builtins: ThemeBuiltins,
    opener: Arc<dyn ThemeChannelOpener>,
    nano_time: Arc<dyn Fn() -> i64 + Send + Sync>,
    next_warning_at: AtomicI64,
    suppressed: AtomicI64,
}

impl std::fmt::Debug for LocalThemeStylesheets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalThemeStylesheets")
            .finish_non_exhaustive()
    }
}

impl LocalThemeStylesheets {
    pub fn new(data_dir: PathBuf, selection: ThemeSelection, builtins: ThemeBuiltins) -> Self {
        let start = Instant::now();
        Self::with_ports(
            data_dir,
            selection,
            builtins,
            Arc::new(NoFollowThemeChannelOpener),
            Arc::new(move || start.elapsed().as_nanos() as i64),
        )
    }

    pub fn with_ports(
        data_dir: PathBuf,
        selection: ThemeSelection,
        builtins: ThemeBuiltins,
        opener: Arc<dyn ThemeChannelOpener>,
        nano_time: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        let next_warning_at = AtomicI64::new(nano_time());
        Self {
            data_dir,
            selection,
            named: Vec::new(),
            roots: Vec::new(),
            builtins,
            opener,
            nano_time,
            next_warning_at,
            suppressed: AtomicI64::new(0),
        }
    }

    /// Adds the named pairs, in config order, and each root's assigned pair.
    pub fn with_named(
        mut self,
        named: Vec<(ThemeName, ThemeSelection)>,
        roots: Vec<(RootName, ThemeName)>,
    ) -> Self {
        self.named = named;
        self.roots = roots;
        self
    }

    fn scheme_definition(
        &self,
        bytes: &[u8],
        mode: ThemeMode,
        subject: &str,
    ) -> Result<Vec<u8>, ThemeReadFailure> {
        let text = std::str::from_utf8(bytes).map_err(|_| ThemeReadFailure::InvalidUtf8)?;
        Ok(match TintedSchemes::convert(text, mode) {
            TintedConversion::Definition { css } => css.into_bytes(),
            TintedConversion::Rejected { failure } => {
                let location = failure
                    .line()
                    .map(|line| format!(" at line {line}"))
                    .unwrap_or_default();
                self.warn(
                    subject,
                    &format!("{}{location}", failure.kind().name()),
                    "the bundled definition",
                );
                self.builtins.definition(mode).to_vec()
            }
        })
    }

    fn try_warn(&self) -> bool {
        let now = (self.nano_time)();
        // Compare-and-exchange elects just one warning across concurrent readers.
        let next = self.next_warning_at.load(Ordering::SeqCst);
        // Wrapping i64 subtraction and addition keep working across a monotonic-clock rollover.
        now.wrapping_sub(next) >= 0
            && self
                .next_warning_at
                .compare_exchange(
                    next,
                    now.wrapping_add(60_000_000_000),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
    }

    fn warn(&self, subject: &str, label: &str, serving: &str) {
        if self.try_warn() {
            let hidden = self.suppressed.swap(0, Ordering::SeqCst);
            let message = format!("Theme stylesheet {subject} {label}; serving {serving}");
            if hidden > 0 {
                tracing::warn!(
                    "{message} ({hidden} more theme stylesheet failures suppressed since the last warning)"
                );
            } else {
                tracing::warn!("{message}");
            }
        } else {
            self.suppressed.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub(crate) fn read_selected(&self, leaf: &ThemeLeaf) -> ThemeRead {
        if leaf.value().starts_with(&format!("{THEMES_DIRECTORY}/")) {
            // Only the trusted DATA_DIR may be a symlink; themes itself must be a directory.
            match fs::symlink_metadata(self.data_dir.join(THEMES_DIRECTORY)) {
                Ok(attributes) if !attributes.is_dir() => {
                    return failure(ThemeReadFailure::NotRegular);
                }
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(_) => return failure(ThemeReadFailure::Unreadable),
            }
        }
        self.read(&self.data_dir.join(leaf.value()))
    }

    pub(crate) fn read(&self, leaf_path: &Path) -> ThemeRead {
        // lstat rejects symlinks (including dangling ones), without resolving the trusted base.
        let attributes = match fs::symlink_metadata(leaf_path) {
            Ok(attributes) => attributes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return failure(ThemeReadFailure::Missing);
            }
            Err(_) => return failure(ThemeReadFailure::Unreadable),
        };
        if !attributes.is_file() {
            return failure(ThemeReadFailure::NotRegular);
        }
        let mut channel = match self.opener.open(leaf_path) {
            Ok(channel) => channel,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return failure(ThemeReadFailure::Missing);
            }
            Err(_) => return failure(ThemeReadFailure::Unreadable),
        };
        let mut bytes = vec![0; MAX_STYLESHEET_BYTES + 1];
        let mut count = 0;
        // Close exactly once before inspecting bytes, including when reading fails.
        let read_result = (|| -> io::Result<()> {
            while count < bytes.len() {
                match channel.read(&mut bytes[count..])? {
                    None => break,
                    Some(read) if read <= bytes.len() - count => count += read,
                    Some(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "theme channel read exceeds buffer",
                        ));
                    }
                }
            }
            Ok(())
        })();
        let close_result = channel.close();
        if read_result.is_err() || close_result.is_err() {
            return failure(ThemeReadFailure::Unreadable);
        }
        if count > MAX_STYLESHEET_BYTES {
            return failure(ThemeReadFailure::Oversize);
        }
        bytes.truncate(count);
        let bom_length = if bytes.starts_with(b"\xef\xbb\xbf") {
            3
        } else {
            0
        };
        // Strict UTF-8 decoding, after removing a single BOM.
        if std::str::from_utf8(&bytes[bom_length..]).is_err() {
            return failure(ThemeReadFailure::InvalidUtf8);
        }
        // CSS whitespace is exactly `u8::is_ascii_whitespace`; `str::trim` would also strip Unicode spaces.
        if bytes[bom_length..]
            .iter()
            .all(|byte| matches!(byte, 0x09 | 0x0a | 0x0c | 0x0d | 0x20))
        {
            return failure(ThemeReadFailure::Empty);
        }
        ThemeRead::Bytes {
            bytes: bytes[bom_length..].to_vec(),
        }
    }

    /// Serves `selection`'s leaf for `mode`, warning under `{key}.{mode}` when it falls back.
    fn selected_definition(
        &self,
        selection: &ThemeSelection,
        mode: ThemeMode,
        key: &str,
    ) -> Vec<u8> {
        let Some(leaf) = selection.leaf(mode) else {
            return self.builtins.definition(mode).to_vec();
        };
        // Enum names are ASCII, so ASCII lowercase spells the mode as the `theme.*` keys do.
        let subject = format!(
            "{key}.{} {}",
            mode.name().to_ascii_lowercase(),
            leaf.value()
        );
        let result = match self.read_selected(leaf) {
            ThemeRead::Bytes { bytes } => {
                if leaf.format() == ThemeFormat::Css {
                    Ok(bytes)
                } else {
                    self.scheme_definition(&bytes, mode, &subject)
                }
            }
            ThemeRead::Failure { reason } => Err(reason),
        };
        match result {
            Ok(bytes) => bytes,
            Err(reason) => {
                self.warn(&subject, reason.name(), "the bundled definition");
                self.builtins.definition(mode).to_vec()
            }
        }
    }
}

fn failure(reason: ThemeReadFailure) -> ThemeRead {
    ThemeRead::Failure { reason }
}

impl ThemeStylesheets for LocalThemeStylesheets {
    fn definition(&self, mode: ThemeMode) -> Vec<u8> {
        self.selected_definition(&self.selection, mode, "theme")
    }

    fn r#override(&self) -> Vec<u8> {
        match self.read(&self.data_dir.join("custom.css")) {
            ThemeRead::Bytes { bytes } => bytes,
            ThemeRead::Failure { reason } => {
                if !matches!(reason, ThemeReadFailure::Missing | ThemeReadFailure::Empty) {
                    self.warn("custom.css", reason.name(), "no override");
                }
                Vec::new()
            }
        }
    }

    fn catalog(&self) -> ThemeCatalog {
        let declared = || self.named.iter().map(|(name, _)| name);
        // A declared pair replaces a shipped pair of the same name, in its config position.
        let shipped = shipped_names()
            .filter(|shipped| !declared().any(|name| name.value() == *shipped))
            .filter_map(ThemeName::of);
        ThemeCatalog {
            names: declared().cloned().chain(shipped).collect(),
            roots: self.roots.clone(),
        }
    }

    fn named(&self, name: &ThemeName, mode: ThemeMode) -> Option<Vec<u8>> {
        if let Some((_, selection)) = self.named.iter().find(|(named, _)| named == name) {
            let key = format!("theme.named.{}", name.value());
            return Some(self.selected_definition(selection, mode, &key));
        }
        if name.value() == BUNDLED_PAIR {
            return Some(self.builtins.definition(mode).to_vec());
        }
        let pair = SHIPPED_PAIRS
            .iter()
            .find(|pair| pair.name == name.value())?;
        let css = match mode {
            ThemeMode::Light => pair.light,
            ThemeMode::Dark => pair.dark,
        };
        Some(css.as_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::{Barrier, Mutex};
    use tracing::{
        Event, Metadata, Subscriber,
        field::{Field, Visit},
        span::{Attributes, Id, Record},
    };

    const CSS: &[u8] = b"body { color: purple; }";
    const BOM: &[u8] = b"\xef\xbb\xbf";
    const SECOND: i64 = 1_000_000_000;
    const LIGHT_WARNING: &str =
        "Theme stylesheet theme.light paper.css MISSING; serving the bundled definition";
    const DARK_WARNING: &str =
        "Theme stylesheet theme.dark night.css INVALID_UTF8; serving the bundled definition";

    #[test]
    fn scheme_conversion_returns_invalid_utf8_to_the_caller() {
        let data = data_dir();
        assert_eq!(
            selected(data.path()).scheme_definition(&[0xff], ThemeMode::Light, "theme.light"),
            Err(ThemeReadFailure::InvalidUtf8)
        );
    }

    #[test]
    fn an_invalid_channel_count_closes_and_returns_unreadable() {
        struct InvalidCountChannel {
            closes: Arc<AtomicI64>,
            first_read: bool,
        }

        impl ThemeChannel for InvalidCountChannel {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
                if self.first_read {
                    self.first_read = false;
                    buffer[0] = b'x';
                    Ok(Some(1))
                } else {
                    Ok(Some(usize::MAX))
                }
            }

            fn close(self: Box<Self>) -> io::Result<()> {
                self.closes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::write(&path, CSS).unwrap();
        let closes = Arc::new(AtomicI64::new(0));
        let observed = closes.clone();
        let adapter = with_opener(
            data.path(),
            move |_: &Path| -> io::Result<Box<dyn ThemeChannel>> {
                Ok(Box::new(InvalidCountChannel {
                    closes: observed.clone(),
                    first_read: true,
                }))
            },
        );
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::Unreadable));
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }

    fn data_dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn builtins() -> ThemeBuiltins {
        ThemeBuiltins {
            light: b"light builtin".to_vec(),
            dark: b"dark builtin".to_vec(),
        }
    }

    fn selected(data: &Path) -> LocalThemeStylesheets {
        selected_leaf(data, ThemeMode::Light, "paper.css")
    }

    fn selected_leaf(data: &Path, mode: ThemeMode, name: &str) -> LocalThemeStylesheets {
        LocalThemeStylesheets::new(data.to_owned(), selection(mode, name), builtins())
    }

    fn selection(mode: ThemeMode, name: &str) -> ThemeSelection {
        let leaf = Some(ThemeLeaf::of(name).unwrap());
        match mode {
            ThemeMode::Light => ThemeSelection {
                light: leaf,
                dark: None,
            },
            ThemeMode::Dark => ThemeSelection {
                light: None,
                dark: leaf,
            },
        }
    }

    fn with_opener(
        data: &Path,
        opener: impl ThemeChannelOpener + 'static,
    ) -> LocalThemeStylesheets {
        LocalThemeStylesheets::with_ports(
            data.to_owned(),
            selection(ThemeMode::Light, "paper.css"),
            builtins(),
            Arc::new(opener),
            Arc::new(|| 0),
        )
    }

    fn assert_failure(adapter: &LocalThemeStylesheets, path: &Path, reason: ThemeReadFailure) {
        assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        assert_eq!(adapter.read(path), failure(reason));
    }

    // SHA-256 f6f5a7f3a28a3c305a021328b32a8849ca76cfce3da340dc2c1e69f3cbd8bc17:
    // this existing upstream fixture is byte-identical to base16/dracula.yaml in the pinned scheme corpus.
    fn dracula() -> String {
        fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../contrib/tinted/sources/upstream/base16-dracula.yaml"),
        )
        .unwrap()
    }

    fn converted(text: &str, mode: ThemeMode) -> Vec<u8> {
        match TintedSchemes::convert(text, mode) {
            TintedConversion::Definition { css } => css.into_bytes(),
            rejected => panic!("{rejected:?}"),
        }
    }

    #[derive(Clone, Default)]
    struct Warnings(Arc<Mutex<Vec<String>>>);

    #[test]
    fn capture_keeps_callsites_registered_by_threads_without_subscribers_enabled() {
        fn emit() {
            tracing::warn!("thread-local capture");
        }
        let warnings = Warnings::default();
        warnings.capture(|| {
            std::thread::spawn(emit).join().unwrap();
            emit();
        });
        assert_eq!(warnings.messages(), ["thread-local capture"]);
    }

    impl Warnings {
        fn messages(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
        fn len(&self) -> usize {
            self.0.lock().unwrap().len()
        }
        fn capture<T>(&self, body: impl FnOnce() -> T) -> T {
            // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
            let _interest_guard = tracing::Dispatch::new(self.clone());
            tracing::subscriber::with_default(self.clone(), body)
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
            assert_eq!(*event.metadata().level(), tracing::Level::WARN);
            struct Message(String);
            impl Visit for Message {
                fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                    assert_eq!(field.name(), "message", "no paths or attached error fields");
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

    macro_rules! bytes_test {
        ($name:ident, $bytes:expr, $expected:expr) => {
            #[test]
            fn $name() {
                let data = data_dir();
                let bytes: Vec<u8> = $bytes;
                fs::write(data.path().join("paper.css"), &bytes).unwrap();
                assert_eq!(
                    selected(data.path()).definition(ThemeMode::Light),
                    $expected
                );
            }
        };
    }
    macro_rules! failure_test {
        ($name:ident, $bytes:expr, $reason:ident) => {
            #[test]
            fn $name() {
                let data = data_dir();
                let path = data.path().join("paper.css");
                fs::write(&path, $bytes).unwrap();
                assert_failure(&selected(data.path()), &path, ThemeReadFailure::$reason);
            }
        };
    }
    bytes_test!(
        exactly_262144_bytes_are_served_without_padding_or_truncation,
        vec![b'a'; 262144],
        vec![b'a'; 262144]
    );
    failure_test!(
        _262145_bytes_fall_back_with_the_oversize_category,
        vec![b'a'; 262145],
        Oversize
    );
    bytes_test!(
        a_bom_plus_262141_bytes_fits_the_cap_and_serves_only_the_payload,
        [BOM, &vec![b'a'; 262141]].concat(),
        vec![b'a'; 262141]
    );
    failure_test!(
        a_bom_plus_262142_bytes_exceeds_the_cap_including_its_bom,
        [BOM, &vec![b'a'; 262142]].concat(),
        Oversize
    );
    bytes_test!(
        a_cap_sized_file_ending_in_a_complete_three_byte_character_is_served_exactly,
        [&vec![b'a'; 262141], "€".as_bytes()].concat(),
        [&vec![b'a'; 262141], "€".as_bytes()].concat()
    );
    bytes_test!(
        one_leading_bom_is_stripped_from_the_served_definition,
        [BOM, CSS].concat(),
        CSS
    );
    failure_test!(
        a_bom_only_file_falls_back_with_the_empty_category,
        BOM,
        Empty
    );
    failure_test!(
        a_bom_followed_by_css_whitespace_falls_back_with_the_empty_category,
        [BOM, b"\n \t"].concat(),
        Empty
    );
    bytes_test!(
        a_double_bom_serves_exactly_its_second_bom,
        [BOM, BOM].concat(),
        BOM
    );
    bytes_test!(
        a_non_leading_u_feff_is_served_unchanged,
        [b"before".as_slice(), BOM, b"after"].concat(),
        [b"before".as_slice(), BOM, b"after"].concat()
    );
    failure_test!(
        a_zero_byte_file_falls_back_with_the_empty_category,
        [],
        Empty
    );
    failure_test!(
        all_five_css_whitespace_bytes_alone_fall_back_with_the_empty_category,
        [0x09, 0x0a, 0x0c, 0x0d, 0x20],
        Empty
    );
    bytes_test!(
        nbsp_alone_is_served_as_nonempty_utf_8,
        vec![0xc2, 0xa0],
        [0xc2, 0xa0]
    );
    bytes_test!(
        comment_only_css_is_served_exactly,
        b"/* */".to_vec(),
        b"/* */"
    );
    failure_test!(
        a_lone_continuation_byte_falls_back_with_the_invalid_utf_8_category,
        [0x80],
        InvalidUtf8
    );
    failure_test!(
        an_overlong_sequence_falls_back_with_the_invalid_utf_8_category,
        [0xc0, 0xaf],
        InvalidUtf8
    );
    failure_test!(
        a_surrogate_encoding_falls_back_with_the_invalid_utf_8_category,
        [0xed, 0xa0, 0x80],
        InvalidUtf8
    );
    failure_test!(
        a_truncated_sequence_at_eof_falls_back_with_the_invalid_utf_8_category,
        [0xe2, 0x82],
        InvalidUtf8
    );
    failure_test!(
        a_utf_16le_bom_falls_back_with_the_invalid_utf_8_category,
        [0xff, 0xfe],
        InvalidUtf8
    );

    #[test]
    fn a_selected_mode_definition_reads_the_data_dir_root_leaf_exactly() {
        for mode in ThemeMode::ENTRIES {
            let data = data_dir();
            fs::write(data.path().join("paper.css"), CSS).unwrap();
            fs::create_dir(data.path().join("themes")).unwrap();
            fs::write(data.path().join("themes/paper.css"), b"wrong directory").unwrap();
            assert_eq!(
                selected_leaf(data.path(), mode, "paper.css").definition(mode),
                CSS
            );
        }
    }

    #[test]
    fn a_leaf_present_only_under_themes_is_missing_at_the_data_dir_root() {
        let data = data_dir();
        fs::create_dir(data.path().join("themes")).unwrap();
        fs::write(data.path().join("themes/paper.css"), CSS).unwrap();
        assert_failure(
            &selected(data.path()),
            &data.path().join("paper.css"),
            ThemeReadFailure::Missing,
        );
    }

    #[test]
    fn a_selected_themes_css_leaf_is_served_exactly_in_mode() {
        for mode in ThemeMode::ENTRIES {
            let data = data_dir();
            fs::write(data.path().join("paper.css"), b"wrong directory").unwrap();
            fs::create_dir(data.path().join("themes")).unwrap();
            fs::write(data.path().join("themes/paper.css"), CSS).unwrap();
            assert_eq!(
                selected_leaf(data.path(), mode, "themes/paper.css").definition(mode),
                CSS
            );
        }
    }

    #[test]
    fn a_scheme_without_a_variant_is_served_in_mode() {
        let text = dracula().replacen("variant: \"dark\"\n", "", 1);
        assert!(!text.contains("variant:"));
        for mode in ThemeMode::ENTRIES {
            let data = data_dir();
            fs::write(data.path().join("dracula.yaml"), &text).unwrap();
            assert_eq!(
                selected_leaf(data.path(), mode, "dracula.yaml").definition(mode),
                converted(&text, mode)
            );
        }
    }

    #[test]
    fn a_selected_name_is_converted_through_the_domain_parser() {
        for name in ["themes/dracula.yaml", "dracula.yaml"] {
            let data = data_dir();
            let path = data.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text = dracula();
            fs::write(path, &text).unwrap();
            assert_eq!(
                selected_leaf(data.path(), ThemeMode::Dark, name).definition(ThemeMode::Dark),
                converted(&text, ThemeMode::Dark)
            );
        }
    }

    #[test]
    #[ignore = "needs the pinned Tinted corpus in PLAINBASE_TEST_TINTED_CORPUS"]
    fn a_selected_cyber_yml_is_converted_through_the_domain_parser() {
        let oracle = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../fixtures/tinted/scheme-oracle.json"),
        )
        .unwrap();
        let commit = oracle
            .split_once("\"corpusCommit\"")
            .and_then(|(_, rest)| rest.split('"').nth(1))
            .expect("scheme-oracle.json names its corpusCommit");
        let base = std::env::var_os("PLAINBASE_TEST_TINTED_CORPUS").expect(
            "PLAINBASE_TEST_TINTED_CORPUS is required: the directory that \
             mise run frontend:tinted-corpus fills, frontend/build/tinted/corpus",
        );
        let corpus = PathBuf::from(base).join(commit);
        assert!(
            corpus.is_dir(),
            "Pinned Tinted corpus directory is missing: {}",
            corpus.display()
        );
        let text = fs::read_to_string(corpus.join("base16/cyberpunk.yml")).unwrap();
        let data = data_dir();
        fs::write(data.path().join("cyber.yml"), &text).unwrap();
        assert_eq!(
            selected_leaf(data.path(), ThemeMode::Dark, "cyber.yml").definition(ThemeMode::Dark),
            converted(&text, ThemeMode::Dark)
        );
    }

    #[test]
    fn a_missing_themes_directory_reports_missing_for_its_selected_leaf() {
        let data = data_dir();
        let leaf = ThemeLeaf::of("themes/paper.css").unwrap();
        let adapter = selected_leaf(data.path(), ThemeMode::Light, leaf.value());
        assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        assert_eq!(
            adapter.read_selected(&leaf),
            failure(ThemeReadFailure::Missing)
        );
    }

    #[test]
    fn a_symlinked_themes_directory_is_not_regular_and_serves_the_builtin() {
        let outside = data_dir();
        fs::write(outside.path().join("paper.css"), CSS).unwrap();
        let data = data_dir();
        symlink(
            outside.path().canonicalize().unwrap(),
            data.path().join("themes"),
        )
        .unwrap();
        let leaf = ThemeLeaf::of("themes/paper.css").unwrap();
        let adapter = selected_leaf(data.path(), ThemeMode::Light, leaf.value());
        assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        assert_eq!(
            adapter.read_selected(&leaf),
            failure(ThemeReadFailure::NotRegular)
        );
    }

    #[test]
    fn a_regular_file_named_themes_is_not_regular_for_a_selected_nested_leaf() {
        let data = data_dir();
        fs::write(data.path().join("themes"), b"not a directory").unwrap();
        let leaf = ThemeLeaf::of("themes/paper.css").unwrap();
        let adapter = selected_leaf(data.path(), ThemeMode::Light, leaf.value());
        assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        assert_eq!(
            adapter.read_selected(&leaf),
            failure(ThemeReadFailure::NotRegular)
        );
    }

    #[test]
    fn a_selected_directory_leaf_under_real_themes_is_not_regular() {
        let data = data_dir();
        fs::create_dir_all(data.path().join("themes/x.css")).unwrap();
        let leaf = ThemeLeaf::of("themes/x.css").unwrap();
        let adapter = selected_leaf(data.path(), ThemeMode::Light, leaf.value());
        assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        assert_eq!(
            adapter.read_selected(&leaf),
            failure(ThemeReadFailure::NotRegular)
        );
    }

    #[test]
    fn a_symlinked_data_dir_with_a_real_themes_directory_is_accepted() {
        let temporary = data_dir();
        let base = temporary.path().canonicalize().unwrap();
        let real = base.join("real");
        fs::create_dir_all(real.join("themes")).unwrap();
        fs::write(real.join("themes/paper.css"), CSS).unwrap();
        let linked = base.join("linked-data");
        symlink(real, &linked).unwrap();
        assert_eq!(
            selected_leaf(&linked, ThemeMode::Light, "themes/paper.css")
                .definition(ThemeMode::Light),
            CSS
        );
    }

    #[test]
    fn a_selected_symlinked_scheme_leaf_under_real_themes_is_not_regular() {
        let data = data_dir();
        let target = data.path().join("target.yaml");
        fs::write(&target, dracula()).unwrap();
        fs::create_dir(data.path().join("themes")).unwrap();
        symlink(
            target.canonicalize().unwrap(),
            data.path().join("themes/dracula.yaml"),
        )
        .unwrap();
        let leaf = ThemeLeaf::of("themes/dracula.yaml").unwrap();
        let adapter = selected_leaf(data.path(), ThemeMode::Dark, leaf.value());
        assert_eq!(adapter.definition(ThemeMode::Dark), builtins().dark);
        assert_eq!(
            adapter.read_selected(&leaf),
            failure(ThemeReadFailure::NotRegular)
        );
    }

    #[test]
    fn a_missing_scheme_falls_back_before_conversion() {
        let data = data_dir();
        let leaf = ThemeLeaf::of("dracula.yaml").unwrap();
        let adapter = selected_leaf(data.path(), ThemeMode::Dark, leaf.value());
        assert_eq!(adapter.definition(ThemeMode::Dark), builtins().dark);
        assert_eq!(
            adapter.read_selected(&leaf),
            failure(ThemeReadFailure::Missing)
        );
    }

    #[test]
    fn a_scheme_with_reason_falls_back_before_conversion_in_either_mode() {
        for (reason, bytes) in [
            (ThemeReadFailure::Oversize, vec![b'x'; 262145]),
            (ThemeReadFailure::InvalidUtf8, vec![0xff]),
            (ThemeReadFailure::Empty, b"\t\n\x0c\r ".to_vec()),
        ] {
            let data = data_dir();
            fs::write(data.path().join("dracula.yaml"), bytes).unwrap();
            for mode in ThemeMode::ENTRIES {
                let leaf = ThemeLeaf::of("dracula.yaml").unwrap();
                let adapter = selected_leaf(data.path(), mode, leaf.value());
                assert_eq!(adapter.definition(mode), builtins().definition(mode));
                assert_eq!(adapter.read_selected(&leaf), failure(reason));
            }
        }
    }

    #[test]
    fn a_corpus_scheme_with_label_converts_to_the_original_output() {
        let text = dracula();
        for bytes in [
            [BOM, text.as_bytes()].concat(),
            text.replace('\n', "\r\n").into_bytes(),
        ] {
            let data = data_dir();
            fs::write(data.path().join("dracula.yaml"), bytes).unwrap();
            assert_eq!(
                selected_leaf(data.path(), ThemeMode::Dark, "dracula.yaml")
                    .definition(ThemeMode::Dark),
                converted(&text, ThemeMode::Dark)
            );
        }
    }

    #[test]
    fn a_same_size_same_mtime_scheme_edit_is_converted_on_the_next_read() {
        let data = data_dir();
        let path = data.path().join("dracula.yaml");
        let text = dracula();
        fs::write(&path, &text).unwrap();
        let timestamp = fs::metadata(&path).unwrap().modified().unwrap();
        let size = fs::metadata(&path).unwrap().len();
        let adapter = selected_leaf(data.path(), ThemeMode::Dark, "dracula.yaml");
        let first = adapter.definition(ThemeMode::Dark);
        let changed = text.replacen("#282a36", "#282a37", 1);
        fs::write(&path, &changed).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(timestamp))
            .unwrap();
        let next = adapter.definition(ThemeMode::Dark);
        assert_eq!(fs::metadata(&path).unwrap().len(), size);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), timestamp);
        assert_eq!(first, converted(&text, ThemeMode::Dark));
        assert_eq!(next, converted(&changed, ThemeMode::Dark));
        assert_ne!(first, next);
    }

    #[test]
    fn a_dark_scheme_selected_for_light_serves_the_light_builtin() {
        let data = data_dir();
        fs::write(data.path().join("dracula.yaml"), dracula()).unwrap();
        assert_eq!(
            selected_leaf(data.path(), ThemeMode::Light, "dracula.yaml")
                .definition(ThemeMode::Light),
            builtins().light
        );
    }

    #[test]
    fn the_fixed_override_reads_custom_css_directly_from_data_dir() {
        let data = data_dir();
        fs::write(data.path().join("custom.css"), CSS).unwrap();
        assert_eq!(
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins())
                .r#override(),
            CSS
        );
    }

    #[test]
    fn an_unselected_mode_definition_serves_its_distinct_builtin_exactly() {
        for mode in ThemeMode::ENTRIES {
            let data = data_dir();
            fs::write(data.path().join("paper.css"), CSS).unwrap();
            let other = if mode == ThemeMode::Light {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            assert_eq!(
                selected_leaf(data.path(), other, "paper.css").definition(mode),
                builtins().definition(mode)
            );
        }
    }

    #[test]
    fn an_absent_override_is_an_empty_sheet_with_a_missing_read_category() {
        let data = data_dir();
        let adapter = selected(data.path());
        assert!(adapter.r#override().is_empty());
        assert_eq!(
            adapter.read(&data.path().join("custom.css")),
            failure(ThemeReadFailure::Missing)
        );
    }

    #[test]
    fn a_selected_symlink_to_a_file_inside_data_dir_falls_back_as_not_regular() {
        let data = data_dir();
        let target = data.path().join("target.css");
        fs::write(&target, CSS).unwrap();
        let path = data.path().join("paper.css");
        symlink(target.canonicalize().unwrap(), &path).unwrap();
        assert_failure(&selected(data.path()), &path, ThemeReadFailure::NotRegular);
    }

    #[test]
    fn a_selected_symlink_to_a_file_outside_data_dir_falls_back_as_not_regular() {
        let outside = data_dir();
        let target = outside.path().join("target.css");
        fs::write(&target, CSS).unwrap();
        let data = data_dir();
        let path = data.path().join("paper.css");
        symlink(target.canonicalize().unwrap(), &path).unwrap();
        assert_failure(&selected(data.path()), &path, ThemeReadFailure::NotRegular);
    }

    #[test]
    fn a_dangling_selected_symlink_is_not_regular_rather_than_missing() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        symlink("missing.css", &path).unwrap();
        assert_failure(&selected(data.path()), &path, ThemeReadFailure::NotRegular);
    }

    #[test]
    fn a_directory_named_as_the_selected_stylesheet_falls_back_as_not_regular() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::create_dir(&path).unwrap();
        assert_failure(&selected(data.path()), &path, ThemeReadFailure::NotRegular);
    }

    #[test]
    fn a_symlinked_data_dir_is_the_trusted_base_for_a_regular_selected_leaf() {
        let temporary = data_dir();
        let base = temporary.path().canonicalize().unwrap();
        let real = base.join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("paper.css"), CSS).unwrap();
        let data = base.join("linked-data");
        symlink(real, &data).unwrap();
        assert!(fs::symlink_metadata(&data).unwrap().is_symlink());
        assert_eq!(selected(&data).definition(ThemeMode::Light), CSS);
    }

    #[test]
    fn an_override_with_reason_produces_an_empty_sheet_and_its_exact_read_category() {
        for (reason, bytes) in [
            (ThemeReadFailure::Empty, vec![]),
            (ThemeReadFailure::Oversize, vec![b'a'; 262145]),
            (ThemeReadFailure::InvalidUtf8, vec![0x80]),
        ] {
            let data = data_dir();
            let path = data.path().join("custom.css");
            fs::write(&path, bytes).unwrap();
            let adapter = LocalThemeStylesheets::new(
                data.path().to_owned(),
                ThemeSelection::BUNDLED,
                builtins(),
            );
            assert!(adapter.r#override().is_empty());
            assert_eq!(adapter.read(&path), failure(reason));
        }
    }

    #[test]
    fn a_directory_override_produces_an_empty_sheet_and_the_not_regular_category() {
        let data = data_dir();
        let path = data.path().join("custom.css");
        fs::create_dir(&path).unwrap();
        let adapter = selected(data.path());
        assert!(adapter.r#override().is_empty());
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::NotRegular));
    }

    #[test]
    fn a_symlinked_override_warns_and_produces_an_empty_sheet_with_the_not_regular_category() {
        let data = data_dir();
        let target = data.path().join("target.css");
        fs::write(&target, CSS).unwrap();
        let path = data.path().join("custom.css");
        symlink(target.canonicalize().unwrap(), &path).unwrap();
        let adapter = selected(data.path());
        let warnings = Warnings::default();
        warnings.capture(|| assert!(adapter.r#override().is_empty()));
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::NotRegular));
        assert_eq!(
            warnings.messages(),
            ["Theme stylesheet custom.css NOT_REGULAR; serving no override"]
        );
    }

    #[test]
    fn an_override_open_failure_produces_an_empty_sheet_and_the_unreadable_category() {
        let data = data_dir();
        let path = data.path().join("custom.css");
        fs::write(&path, CSS).unwrap();
        let opens = Arc::new(AtomicI64::new(0));
        let observed = opens.clone();
        let adapter = with_opener(
            data.path(),
            move |_: &Path| -> io::Result<Box<dyn ThemeChannel>> {
                observed.fetch_add(1, Ordering::SeqCst);
                Err(io::Error::other("injected open failure"))
            },
        );
        assert!(path.is_file());
        assert!(adapter.r#override().is_empty());
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::Unreadable));
        assert_eq!(opens.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_missing_override_logs_nothing() {
        let data = data_dir();
        let warnings = Warnings::default();
        warnings.capture(|| assert!(selected(data.path()).r#override().is_empty()));
        assert_eq!(warnings.len(), 0);
    }

    #[test]
    fn an_empty_override_logs_nothing() {
        let data = data_dir();
        fs::write(data.path().join("custom.css"), []).unwrap();
        let warnings = Warnings::default();
        warnings.capture(|| assert!(selected(data.path()).r#override().is_empty()));
        assert_eq!(warnings.len(), 0);
    }

    #[test]
    fn a_replacement_before_channel_open_serves_the_complete_new_bytes() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::write(&path, b"old complete stylesheet").unwrap();
        let replacement = b"new complete stylesheet";
        let temporary = data.path().join("replacement.css");
        fs::write(&temporary, replacement).unwrap();
        let adapter = with_opener(data.path(), move |leaf: &Path| {
            fs::rename(&temporary, leaf)?;
            NoFollowThemeChannelOpener.open(leaf)
        });
        assert!(fs::symlink_metadata(&path).is_ok_and(|attributes| attributes.is_file()));
        assert_eq!(adapter.definition(ThemeMode::Light), replacement);
    }

    #[test]
    fn a_replacement_after_channel_open_serves_the_old_bytes_then_the_fresh_bytes() {
        let data = data_dir();
        let old = b"old complete stylesheet";
        let replacement = b"new complete stylesheet";
        fs::write(data.path().join("paper.css"), old).unwrap();
        let temporary = data.path().join("replacement.css");
        fs::write(&temporary, replacement).unwrap();
        let replaced = AtomicI64::new(0);
        let adapter = with_opener(data.path(), move |leaf: &Path| {
            let channel = NoFollowThemeChannelOpener.open(leaf)?;
            if replaced.swap(1, Ordering::SeqCst) == 0 {
                fs::rename(&temporary, leaf)?;
            }
            Ok(channel)
        });
        assert_eq!(adapter.definition(ThemeMode::Light), old);
        assert_eq!(adapter.definition(ThemeMode::Light), replacement);
    }

    #[test]
    fn growth_after_the_precheck_is_measured_by_the_channel_and_rejected_as_oversize() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::write(&path, CSS).unwrap();
        let adapter = with_opener(data.path(), |leaf: &Path| {
            fs::write(leaf, vec![b'a'; 262145])?;
            NoFollowThemeChannelOpener.open(leaf)
        });
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::Oversize));
        assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
    }

    #[test]
    fn a_symlink_swapped_in_after_the_precheck_is_unreadable_and_never_serves_its_sentinel() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::write(&path, CSS).unwrap();
        let sentinel = b"swapped sentinel stylesheet";
        let target = data.path().join("sentinel.css");
        fs::write(&target, sentinel).unwrap();
        let target = target.canonicalize().unwrap();
        let open_failures = Arc::new(AtomicI64::new(0));
        let observed = open_failures.clone();
        let adapter = with_opener(data.path(), move |leaf: &Path| {
            fs::remove_file(leaf)?;
            symlink(&target, leaf)?;
            let result = NoFollowThemeChannelOpener.open(leaf);
            if result.is_err() {
                observed.fetch_add(1, Ordering::SeqCst);
            }
            result
        });
        assert!(fs::symlink_metadata(&path).unwrap().is_file());
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::Unreadable));
        fs::remove_file(&path).unwrap();
        fs::write(&path, CSS).unwrap();
        assert!(fs::symlink_metadata(&path).unwrap().is_file());
        let served = adapter.definition(ThemeMode::Light);
        assert_eq!(served, builtins().light);
        assert_ne!(served, sentinel);
        assert_eq!(open_failures.load(Ordering::SeqCst), 2);
    }

    #[derive(Default)]
    struct ChannelCounts {
        opens: usize,
        closes: usize,
        reads: usize,
        bytes: usize,
        zeros: usize,
    }

    struct CountingChannel {
        delegate: Box<dyn ThemeChannel>,
        counts: Arc<Mutex<ChannelCounts>>,
        throw_after_first: bool,
        zero_next: bool,
        alternating_zero: bool,
        fail_close: bool,
    }

    impl ThemeChannel for CountingChannel {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
            let mut counts = self.counts.lock().unwrap();
            counts.reads += 1;
            if self.throw_after_first && counts.reads > 1 {
                return Err(io::Error::other("injected mid-read failure"));
            }
            if self.alternating_zero && self.zero_next {
                self.zero_next = false;
                counts.zeros += 1;
                return Ok(Some(0));
            }
            self.zero_next = true;
            let limit = if self.throw_after_first {
                buffer.len().min(2)
            } else if self.alternating_zero {
                buffer.len().min(3)
            } else {
                buffer.len()
            };
            let read = self.delegate.read(&mut buffer[..limit])?;
            counts.bytes += read.unwrap_or(0);
            Ok(read)
        }
        fn close(self: Box<Self>) -> io::Result<()> {
            self.counts.lock().unwrap().closes += 1;
            self.delegate.close()?;
            if self.fail_close {
                Err(io::Error::other("injected close failure"))
            } else {
                Ok(())
            }
        }
    }

    fn counting_adapter(
        data: &Path,
        counts: Arc<Mutex<ChannelCounts>>,
        mid_read: bool,
        zero: bool,
        close: bool,
    ) -> LocalThemeStylesheets {
        with_opener(
            data,
            move |leaf: &Path| -> io::Result<Box<dyn ThemeChannel>> {
                let delegate = NoFollowThemeChannelOpener.open(leaf)?;
                counts.lock().unwrap().opens += 1;
                Ok(Box::new(CountingChannel {
                    delegate,
                    counts: counts.clone(),
                    throw_after_first: mid_read,
                    zero_next: true,
                    alternating_zero: zero,
                    fail_close: close,
                }))
            },
        )
    }

    #[test]
    fn zero_length_channel_reads_continue_until_the_complete_stylesheet_is_served() {
        let data = data_dir();
        fs::write(data.path().join("paper.css"), CSS).unwrap();
        let counts = Arc::new(Mutex::new(ChannelCounts::default()));
        let adapter = counting_adapter(data.path(), counts.clone(), false, true, false);
        assert_eq!(adapter.definition(ThemeMode::Light), CSS);
        let counts = counts.lock().unwrap();
        assert!(counts.zeros > 0);
        assert!(counts.reads > counts.zeros);
        assert_eq!(counts.bytes, CSS.len());
        assert_eq!(counts.closes, 1);
    }

    #[test]
    fn injected_open_unreadability_falls_back_for_both_public_sheets_without_echoing_its_message() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        let custom = data.path().join("custom.css");
        fs::write(&path, CSS).unwrap();
        fs::write(&custom, CSS).unwrap();
        let opens = Arc::new(Mutex::new(Vec::new()));
        let observed = opens.clone();
        let adapter = with_opener(
            data.path(),
            move |leaf: &Path| -> io::Result<Box<dyn ThemeChannel>> {
                observed.lock().unwrap().push(leaf.to_owned());
                Err(io::Error::other("injected"))
            },
        );
        assert!(fs::symlink_metadata(&path).is_ok_and(|attributes| attributes.is_file()));
        assert!(fs::symlink_metadata(&custom).is_ok_and(|attributes| attributes.is_file()));
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::Unreadable));
        assert_eq!(adapter.read(&custom), failure(ThemeReadFailure::Unreadable));
        let warnings = Warnings::default();
        warnings.capture(|| {
            assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
            assert!(adapter.r#override().is_empty());
        });
        assert_eq!(
            warnings.messages(),
            ["Theme stylesheet theme.light paper.css UNREADABLE; serving the bundled definition"]
        );
        let opens = opens.lock().unwrap();
        assert_eq!(opens.iter().filter(|p| *p == &path).count(), 2);
        assert_eq!(opens.iter().filter(|p| *p == &custom).count(), 2);
    }

    fn assert_closes(bytes: &[u8], reason: Option<ThemeReadFailure>) {
        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::write(&path, bytes).unwrap();
        let counts = Arc::new(Mutex::new(ChannelCounts::default()));
        let result = counting_adapter(data.path(), counts.clone(), false, false, false).read(&path);
        assert_eq!(
            result,
            reason.map(failure).unwrap_or(ThemeRead::Bytes {
                bytes: bytes.to_vec()
            })
        );
        let counts = counts.lock().unwrap();
        assert_eq!(counts.opens, 1);
        assert_eq!(counts.closes, 1);
    }
    #[test]
    fn a_successful_read_closes_its_channel_exactly_once() {
        assert_closes(CSS, None);
    }
    #[test]
    fn an_oversize_read_closes_its_channel_exactly_once() {
        assert_closes(&vec![b'a'; 262145], Some(ThemeReadFailure::Oversize));
    }
    #[test]
    fn an_invalid_utf_8_read_closes_its_channel_exactly_once() {
        assert_closes(&[0xff], Some(ThemeReadFailure::InvalidUtf8));
    }
    #[test]
    fn an_empty_read_closes_its_channel_exactly_once() {
        assert_closes(&[], Some(ThemeReadFailure::Empty));
    }

    #[test]
    fn a_mid_read_ioexception_closes_its_channel_exactly_once_and_is_unreadable() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::write(&path, CSS).unwrap();
        let counts = Arc::new(Mutex::new(ChannelCounts::default()));
        let adapter = counting_adapter(data.path(), counts.clone(), true, false, false);
        assert_eq!(adapter.read(&path), failure(ThemeReadFailure::Unreadable));
        let counts = counts.lock().unwrap();
        assert_eq!(counts.bytes, 2);
        assert_eq!(counts.reads, 2);
        assert_eq!(counts.opens, 1);
        assert_eq!(counts.closes, 1);
    }

    #[test]
    fn a_close_failure_is_unreadable_even_after_a_successful_read() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        fs::write(&path, CSS).unwrap();
        let counts = Arc::new(Mutex::new(ChannelCounts::default()));
        assert_eq!(
            counting_adapter(data.path(), counts.clone(), false, false, true).read(&path),
            failure(ThemeReadFailure::Unreadable)
        );
        assert_eq!(counts.lock().unwrap().closes, 1);
    }

    #[test]
    fn same_size_same_mtime_replacement_deletion_and_recreation_are_read_freshly() {
        let data = data_dir();
        let path = data.path().join("paper.css");
        let timestamp = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_000);
        let adapter = selected(data.path());
        for bytes in [b"aaaa", b"bbbb"] {
            fs::write(&path, bytes).unwrap();
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(timestamp))
                .unwrap();
            assert_eq!(fs::metadata(&path).unwrap().len(), 4);
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), timestamp);
            assert_eq!(adapter.definition(ThemeMode::Light), bytes);
        }
        fs::remove_file(&path).unwrap();
        assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        fs::write(&path, b"cccc").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(timestamp))
            .unwrap();
        assert_eq!(adapter.definition(ThemeMode::Light), b"cccc");
    }

    fn warning_adapter(data: &Path, clock: &Arc<AtomicI64>) -> LocalThemeStylesheets {
        let clock = clock.clone();
        LocalThemeStylesheets::with_ports(
            data.to_owned(),
            ThemeSelection {
                light: ThemeLeaf::of("paper.css"),
                dark: ThemeLeaf::of("night.css"),
            },
            builtins(),
            Arc::new(NoFollowThemeChannelOpener),
            Arc::new(move || clock.load(Ordering::SeqCst)),
        )
    }

    fn plant_other_failures(data: &Path) {
        fs::write(data.join("night.css"), [0xff]).unwrap();
        fs::write(data.join("custom.css"), vec![b'x'; 262145]).unwrap();
    }

    fn suppressed(message: &str, count: i64) -> String {
        format!(
            "{message} ({count} more theme stylesheet failures suppressed since the last warning)"
        )
    }

    #[test]
    fn the_first_eligible_failure_logs_one_warning_immediately() {
        let data = data_dir();
        let adapter = warning_adapter(data.path(), &Arc::new(AtomicI64::new(0)));
        let warnings = Warnings::default();
        warnings.capture(|| assert_eq!(adapter.definition(ThemeMode::Light), builtins().light));
        assert_eq!(warnings.messages(), [LIGHT_WARNING]);
    }

    #[test]
    fn an_unreadable_named_file_serves_the_bundled_definition_and_warns_with_its_named_subject() {
        let data = data_dir();
        fs::write(data.path().join("ink.css"), [0xff]).unwrap();
        let name = ThemeName::of("ink").unwrap();
        let adapter =
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins())
                .with_named(
                    vec![(name.clone(), selection(ThemeMode::Dark, "ink.css"))],
                    Vec::new(),
                );
        let warnings = Warnings::default();
        warnings
            .capture(|| assert_eq!(adapter.named(&name, ThemeMode::Dark), Some(builtins().dark)));
        assert_eq!(
            warnings.messages(),
            [
                "Theme stylesheet theme.named.ink.dark ink.css INVALID_UTF8; serving the bundled definition"
            ]
        );
    }

    fn catalog_names(adapter: &LocalThemeStylesheets) -> Vec<String> {
        let names = adapter.catalog().names;
        names.iter().map(|name| name.value().to_owned()).collect()
    }

    #[test]
    fn with_nothing_declared_the_catalog_lists_the_shipped_pairs_in_menu_order() {
        let data = data_dir();
        let adapter =
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins());
        assert_eq!(
            catalog_names(&adapter),
            [
                "plainbase",
                "catppuccin",
                "da-one",
                "github",
                "sepia",
                "slate"
            ]
        );
    }

    #[test]
    fn declared_pairs_come_first_and_a_declared_shipped_name_is_listed_once() {
        let data = data_dir();
        let adapter =
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins())
                .with_named(
                    vec![
                        (ThemeName::of("sepia").unwrap(), ThemeSelection::BUNDLED),
                        (ThemeName::of("ink").unwrap(), ThemeSelection::BUNDLED),
                    ],
                    Vec::new(),
                );
        assert_eq!(
            catalog_names(&adapter),
            [
                "sepia",
                "ink",
                "plainbase",
                "catppuccin",
                "da-one",
                "github",
                "slate"
            ]
        );
    }

    #[test]
    fn plainbase_serves_the_bundled_definitions_whatever_theme_selects() {
        let data = data_dir();
        fs::write(data.path().join("paper.css"), CSS).unwrap();
        let leaf = ThemeLeaf::of("paper.css");
        let adapter = LocalThemeStylesheets::new(
            data.path().to_owned(),
            ThemeSelection {
                light: leaf.clone(),
                dark: leaf,
            },
            builtins(),
        );
        let plainbase = ThemeName::of("plainbase").unwrap();
        for mode in ThemeMode::ENTRIES {
            assert_eq!(adapter.definition(mode), CSS);
            assert_eq!(
                adapter.named(&plainbase, mode),
                Some(builtins().definition(mode).to_vec())
            );
        }
    }

    #[test]
    fn a_declared_plainbase_pair_replaces_the_bundled_one_in_its_config_position() {
        let data = data_dir();
        fs::write(data.path().join("mine.css"), CSS).unwrap();
        let plainbase = ThemeName::of("plainbase").unwrap();
        let adapter =
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins())
                .with_named(
                    vec![
                        (plainbase.clone(), selection(ThemeMode::Light, "mine.css")),
                        (ThemeName::of("ink").unwrap(), ThemeSelection::BUNDLED),
                    ],
                    Vec::new(),
                );
        assert_eq!(
            catalog_names(&adapter),
            [
                "plainbase",
                "ink",
                "catppuccin",
                "da-one",
                "github",
                "sepia",
                "slate"
            ]
        );
        assert_eq!(
            adapter.named(&plainbase, ThemeMode::Light),
            Some(CSS.to_vec())
        );
    }

    #[test]
    fn a_shipped_name_serves_its_pair_in_both_modes_and_logs_nothing() {
        let data = data_dir();
        let adapter =
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins());
        let warnings = Warnings::default();
        warnings.capture(|| {
            for pair in SHIPPED_PAIRS {
                let name = ThemeName::of(pair.name).unwrap();
                for (mode, css) in [(ThemeMode::Light, pair.light), (ThemeMode::Dark, pair.dark)] {
                    assert_eq!(adapter.named(&name, mode), Some(css.as_bytes().to_vec()));
                }
            }
        });
        assert_eq!(warnings.messages(), Vec::<String>::new());
    }

    #[test]
    fn a_declared_one_sided_shipped_name_serves_the_bundled_definition_on_its_unset_side() {
        let data = data_dir();
        fs::write(data.path().join("mine.css"), CSS).unwrap();
        let sepia = ThemeName::of("sepia").unwrap();
        let adapter =
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins())
                .with_named(
                    vec![(sepia.clone(), selection(ThemeMode::Light, "mine.css"))],
                    Vec::new(),
                );
        assert_eq!(adapter.named(&sepia, ThemeMode::Light), Some(CSS.to_vec()));
        assert_eq!(
            adapter.named(&sepia, ThemeMode::Dark),
            Some(builtins().dark)
        );
    }

    #[test]
    fn an_unknown_name_is_not_served_beside_the_shipped_pairs() {
        let data = data_dir();
        let adapter =
            LocalThemeStylesheets::new(data.path().to_owned(), ThemeSelection::BUNDLED, builtins());
        let nosuch = ThemeName::of("nosuch").unwrap();
        assert_eq!(adapter.named(&nosuch, ThemeMode::Light), None);
        assert_eq!(adapter.named(&nosuch, ThemeMode::Dark), None);
    }

    #[test]
    fn an_override_failure_names_custom_css_once() {
        let data = data_dir();
        plant_other_failures(data.path());
        let warnings = Warnings::default();
        warnings.capture(|| {
            assert!(
                warning_adapter(data.path(), &Arc::new(AtomicI64::new(0)))
                    .r#override()
                    .is_empty()
            )
        });
        assert_eq!(
            warnings.messages(),
            ["Theme stylesheet custom.css OVERSIZE; serving no override"]
        );
    }

    fn private_scheme() -> String {
        let mut scheme =
            "system: \"base16\"\nname: \"PRIVATE_NAME\"\nauthor: \"PRIVATE_AUTHOR\"\npalette:\n"
                .to_owned();
        for slot in "0123456789ABCDEF".chars() {
            scheme.push_str(&format!("  base0{slot}: \"#a1b2c3\"\n"));
        }
        scheme
    }

    fn palette_failure() -> String {
        private_scheme()
            .replacen("base00", "PRIVATE_PALETTE_KEY", 1)
            .replacen("#a1b2c3", "PRIVATE_PALETTE_VALUE", 1)
    }

    #[test]
    fn label_logs_its_exact_sanitized_scheme_reason_and_serves_the_builtin() {
        let scheme = private_scheme();
        for (bytes, reason) in [
            (palette_failure().into_bytes(), "SCHEME_PALETTE at line 5"),
            (
                [BOM, palette_failure().as_bytes()].concat(),
                "SCHEME_PALETTE at line 5",
            ),
            (
                scheme.split_once('\n').unwrap().1.as_bytes().to_vec(),
                "SCHEME_SYSTEM",
            ),
            (
                format!("PRIVATE_KEY: 'PRIVATE_VALUE'\n{scheme}").into_bytes(),
                "SCHEME_SYNTAX at line 1",
            ),
            (
                format!("variant: PRIVATE_VARIANT\n{scheme}").into_bytes(),
                "SCHEME_VARIANT at line 1",
            ),
            (
                format!("variant: dark\n{scheme}").into_bytes(),
                "VARIANT_MISMATCH at line 1",
            ),
        ] {
            let data = data_dir();
            fs::create_dir(data.path().join("themes")).unwrap();
            fs::write(data.path().join("themes/paper.yaml"), bytes).unwrap();
            let adapter = selected_leaf(data.path(), ThemeMode::Light, "themes/paper.yaml");
            let warnings = Warnings::default();
            warnings.capture(|| assert_eq!(adapter.definition(ThemeMode::Light), builtins().light));
            assert_eq!(
                warnings.messages(),
                [format!(
                    "Theme stylesheet theme.light themes/paper.yaml {reason}; serving the bundled definition"
                )]
            );
            for message in warnings.messages() {
                for marker in [
                    "PRIVATE_NAME",
                    "PRIVATE_AUTHOR",
                    "PRIVATE_PALETTE_KEY",
                    "PRIVATE_PALETTE_VALUE",
                    "PRIVATE_KEY",
                    "PRIVATE_VALUE",
                    "PRIVATE_VARIANT",
                    "#a1b2c3",
                    data.path().to_str().unwrap(),
                    data.path().canonicalize().unwrap().to_str().unwrap(),
                ] {
                    assert!(!message.contains(marker));
                }
            }
        }
    }

    #[test]
    fn scheme_and_css_failures_share_the_warning_window_with_scheme_first_scheme_first() {
        for scheme_first in [true, false] {
            let data = data_dir();
            fs::create_dir(data.path().join("themes")).unwrap();
            fs::write(data.path().join("themes/paper.yaml"), palette_failure()).unwrap();
            let clock = Arc::new(AtomicI64::new(0));
            let now = clock.clone();
            let adapter = LocalThemeStylesheets::with_ports(
                data.path().to_owned(),
                ThemeSelection {
                    light: ThemeLeaf::of("themes/paper.yaml"),
                    dark: ThemeLeaf::of("night.css"),
                },
                builtins(),
                Arc::new(NoFollowThemeChannelOpener),
                Arc::new(move || now.load(Ordering::SeqCst)),
            );
            let (first, other, warning) = if scheme_first {
                (
                    ThemeMode::Light,
                    ThemeMode::Dark,
                    "Theme stylesheet theme.light themes/paper.yaml SCHEME_PALETTE at line 5; serving the bundled definition",
                )
            } else {
                (
                    ThemeMode::Dark,
                    ThemeMode::Light,
                    "Theme stylesheet theme.dark night.css MISSING; serving the bundled definition",
                )
            };
            let warnings = Warnings::default();
            warnings.capture(|| {
                assert_eq!(adapter.definition(first), builtins().definition(first));
                assert_eq!(warnings.len(), 1);
                clock.store(SECOND, Ordering::SeqCst);
                assert_eq!(adapter.definition(other), builtins().definition(other));
                assert_eq!(warnings.len(), 1);
                clock.store(60 * SECOND, Ordering::SeqCst);
                assert_eq!(adapter.definition(first), builtins().definition(first));
                assert_eq!(warnings.len(), 2);
            });
            assert_eq!(
                warnings.messages(),
                [warning.to_owned(), suppressed(warning, 1)]
            );
        }
    }

    #[test]
    fn the_shared_warning_boundary_is_inclusive_at_sixty_seconds() {
        let data = data_dir();
        let clock = Arc::new(AtomicI64::new(0));
        let adapter = warning_adapter(data.path(), &clock);
        let warnings = Warnings::default();
        warnings.capture(|| {
            for (now, count) in [(0, 1), (60 * SECOND - 1, 1), (60 * SECOND, 2)] {
                clock.store(now, Ordering::SeqCst);
                adapter.definition(ThemeMode::Light);
                assert_eq!(warnings.len(), count);
            }
        });
        assert_eq!(
            warnings.messages(),
            [LIGHT_WARNING.to_owned(), suppressed(LIGHT_WARNING, 1)]
        );
    }

    #[test]
    fn dark_light_and_override_failures_share_one_warning_window() {
        let data = data_dir();
        plant_other_failures(data.path());
        let clock = Arc::new(AtomicI64::new(0));
        let adapter = warning_adapter(data.path(), &clock);
        let warnings = Warnings::default();
        warnings.capture(|| {
            adapter.definition(ThemeMode::Dark);
            clock.store(SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
            clock.store(2 * SECOND, Ordering::SeqCst);
            adapter.r#override();
        });
        assert_eq!(warnings.messages(), [DARK_WARNING]);
    }

    #[test]
    fn a_successful_read_leaves_the_first_warning_deadline_intact() {
        let data = data_dir();
        let clock = Arc::new(AtomicI64::new(0));
        let adapter = warning_adapter(data.path(), &clock);
        let warnings = Warnings::default();
        warnings.capture(|| {
            adapter.definition(ThemeMode::Light);
            assert_eq!(warnings.len(), 1);
            clock.store(5 * SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
            clock.store(10 * SECOND, Ordering::SeqCst);
            let path = data.path().join("paper.css");
            fs::write(&path, CSS).unwrap();
            assert_eq!(adapter.definition(ThemeMode::Light), CSS);
            fs::remove_file(path).unwrap();
            clock.store(30 * SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
            assert_eq!(warnings.len(), 1);
            clock.store(60 * SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
            assert_eq!(warnings.len(), 2);
        });
        assert_eq!(
            warnings.messages(),
            [LIGHT_WARNING.to_owned(), suppressed(LIGHT_WARNING, 2)]
        );
    }

    #[test]
    fn a_missing_override_consumes_no_warning_opportunity() {
        let data = data_dir();
        let adapter = warning_adapter(data.path(), &Arc::new(AtomicI64::new(0)));
        let warnings = Warnings::default();
        warnings.capture(|| {
            assert!(adapter.r#override().is_empty());
            assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        });
        assert_eq!(warnings.messages(), [LIGHT_WARNING]);
    }

    #[test]
    fn suppressed_failures_are_reported_once_and_restart_in_the_next_window() {
        let data = data_dir();
        plant_other_failures(data.path());
        let clock = Arc::new(AtomicI64::new(0));
        let adapter = warning_adapter(data.path(), &clock);
        let warnings = Warnings::default();
        warnings.capture(|| {
            adapter.definition(ThemeMode::Light);
            assert_eq!(warnings.len(), 1);
            clock.store(SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Dark);
            clock.store(2 * SECOND, Ordering::SeqCst);
            adapter.r#override();
            clock.store(3 * SECOND, Ordering::SeqCst);
            fs::remove_file(data.path().join("custom.css")).unwrap();
            adapter.r#override();
            assert_eq!(warnings.len(), 1);
            clock.store(60 * SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
            assert_eq!(warnings.len(), 2);
            clock.store(61 * SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Dark);
            clock.store(120 * SECOND, Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
            assert_eq!(warnings.len(), 3);
        });
        assert_eq!(
            warnings.messages(),
            [
                LIGHT_WARNING.to_owned(),
                suppressed(LIGHT_WARNING, 2),
                suppressed(LIGHT_WARNING, 1)
            ]
        );
    }

    #[test]
    fn concurrent_eligible_failures_elect_one_warning_across_fifty_fresh_adapters() {
        let data = data_dir();
        for _ in 0..50 {
            let adapter = warning_adapter(data.path(), &Arc::new(AtomicI64::new(0)));
            let barrier = Barrier::new(16);
            let warnings = Warnings::default();
            std::thread::scope(|scope| {
                for _ in 0..16 {
                    let barrier = &barrier;
                    let adapter = &adapter;
                    let warnings = warnings.clone();
                    scope.spawn(move || {
                        warnings.capture(|| {
                            barrier.wait();
                            adapter.definition(ThemeMode::Light);
                        })
                    });
                }
            });
            assert_eq!(warnings.len(), 1);
        }
    }

    #[test]
    fn warnings_exclude_filesystem_paths_stylesheet_bytes_and_attached_throwables() {
        let data = data_dir();
        let clock = Arc::new(AtomicI64::new(0));
        let now = clock.clone();
        let path = data.path().join("paper.css");
        let invalid = [b"zz-sentinel-f6".as_slice(), &[0xff, b'x']].concat();
        assert_eq!(invalid.len(), 16);
        fs::write(&path, invalid).unwrap();
        let opens = Arc::new(AtomicI64::new(0));
        let observed = opens.clone();
        let adapter = LocalThemeStylesheets::with_ports(
            data.path().to_owned(),
            selection(ThemeMode::Light, "paper.css"),
            builtins(),
            Arc::new(move |leaf: &Path| {
                if observed.fetch_add(1, Ordering::SeqCst) == 0 {
                    NoFollowThemeChannelOpener.open(leaf)
                } else {
                    Err(io::Error::other(leaf.display().to_string()))
                }
            }),
            Arc::new(move || now.load(Ordering::SeqCst)),
        );
        let warnings = Warnings::default();
        warnings.capture(|| {
            adapter.definition(ThemeMode::Light);
            clock.store(60 * SECOND, Ordering::SeqCst);
            fs::remove_file(&path).unwrap();
            adapter.definition(ThemeMode::Light);
            clock.store(120 * SECOND, Ordering::SeqCst);
            fs::write(&path, CSS).unwrap();
            adapter.definition(ThemeMode::Light);
        });
        assert_eq!(opens.load(Ordering::SeqCst), 2);
        assert_eq!(
            warnings.messages(),
            [
                "Theme stylesheet theme.light paper.css INVALID_UTF8; serving the bundled definition",
                LIGHT_WARNING,
                "Theme stylesheet theme.light paper.css UNREADABLE; serving the bundled definition"
            ]
        );
        for message in warnings.messages() {
            assert!(!message.contains(data.path().to_str().unwrap()));
            assert!(!message.contains(data.path().canonicalize().unwrap().to_str().unwrap()));
            assert!(!message.contains("zz-sentinel"));
        }
    }

    #[test]
    fn warning_deadlines_and_suppression_wrap_like_i64_arithmetic() {
        let data = data_dir();
        let start = i64::MAX - SECOND;
        let clock = Arc::new(AtomicI64::new(start));
        let adapter = warning_adapter(data.path(), &clock);
        let warnings = Warnings::default();
        warnings.capture(|| {
            adapter.definition(ThemeMode::Light);
            clock.store(start.wrapping_add(60 * SECOND - 1), Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
            clock.store(start.wrapping_add(60 * SECOND), Ordering::SeqCst);
            adapter.definition(ThemeMode::Light);
        });
        assert_eq!(
            warnings.messages(),
            [LIGHT_WARNING.to_owned(), suppressed(LIGHT_WARNING, 1)]
        );
        adapter.suppressed.store(i64::MAX, Ordering::SeqCst);
        adapter.definition(ThemeMode::Light);
        assert_eq!(adapter.suppressed.load(Ordering::SeqCst), i64::MIN);
    }

    mod native {
        use super::*;

        fn scheme() -> String {
            let mut scheme =
                "system: \"base24\"\r\nname: \"Paper\"\r\nauthor: \"José 日本\"\r\npalette:\r\n"
                    .to_owned();
            for slot in "0123456789ABCDEF".chars() {
                scheme.push_str(&format!("  base0{slot}: \"#AABBCC\"\r\n"));
            }
            for slot in '0'..='7' {
                scheme.push_str(&format!("  base1{slot}: \"#DDEEFF\"\r\n"));
            }
            scheme
        }

        fn expected_scheme_css() -> String {
            let mut css = ":where(:root:not([data-theme=\"dark\"])) {\n".to_owned();
            for (token, value) in [
                ("background", "aabbcc"),
                ("foreground", "aabbcc"),
                ("primary", "aabbcc"),
                ("primary-foreground", "aabbcc"),
                ("muted", "aabbcc"),
                ("muted-foreground", "aabbcc"),
                ("ring", "ddeeff"),
                ("selection", "aabbcc"),
                ("selection-foreground", "aabbcc"),
                ("destructive", "ddeeff"),
                ("warning", "ddeeff"),
                ("success", "ddeeff"),
                ("syntax-keyword", "ddeeff"),
                ("syntax-string", "ddeeff"),
                ("syntax-comment", "aabbcc"),
                ("syntax-literal", "aabbcc"),
                ("syntax-title", "ddeeff"),
                ("syntax-attribute", "ddeeff"),
            ] {
                css.push_str(&format!("  --pb-theme-{token}: #{value};\n"));
            }
            css.push_str("}\n");
            css
        }

        #[test]
        fn themes_directory_scheme_with_non_ascii_author_converts() {
            let data = data_dir();
            fs::create_dir(data.path().join("themes")).unwrap();
            let leaf = ThemeLeaf::of("themes/paper.yaml").unwrap();
            fs::write(
                data.path().join(leaf.value()),
                [BOM, scheme().as_bytes()].concat(),
            )
            .unwrap();
            let adapter = selected_leaf(data.path(), ThemeMode::Light, leaf.value());
            assert_eq!(
                adapter.read_selected(&leaf),
                ThemeRead::Bytes {
                    bytes: scheme().into_bytes()
                }
            );
            assert_eq!(
                adapter.definition(ThemeMode::Light),
                expected_scheme_css().as_bytes()
            );
        }

        #[test]
        fn line_separator_in_scheme_falls_back() {
            let data = data_dir();
            let path = data.path().join("paper.yaml");
            fs::write(&path, scheme()).unwrap();
            let adapter = selected_leaf(data.path(), ThemeMode::Light, "paper.yaml");
            assert_eq!(
                adapter.definition(ThemeMode::Light),
                expected_scheme_css().as_bytes()
            );
            fs::write(path, format!("# before\u{2028}after\r\n{}", scheme())).unwrap();
            assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        }

        #[test]
        fn symlinked_themes_directory_is_not_regular() {
            let outside = data_dir();
            fs::write(outside.path().join("paper.css"), CSS).unwrap();
            let data = data_dir();
            symlink(
                outside.path().canonicalize().unwrap(),
                data.path().join("themes"),
            )
            .unwrap();
            let leaf = ThemeLeaf::of("themes/paper.css").unwrap();
            let adapter = selected_leaf(data.path(), ThemeMode::Light, leaf.value());
            // Following the link reaches a regular file, so only the no-follow check refuses it.
            assert!(
                fs::metadata(data.path().join(leaf.value()))
                    .is_ok_and(|attributes| attributes.is_file())
            );
            assert_eq!(
                adapter.read_selected(&leaf),
                failure(ThemeReadFailure::NotRegular)
            );
            assert_eq!(adapter.definition(ThemeMode::Light), builtins().light);
        }
        #[test]
        fn selected_symlink_to_file_is_not_regular() {
            a_selected_symlink_to_a_file_inside_data_dir_falls_back_as_not_regular();
        }
        #[test]
        fn dangling_selected_symlink_is_not_regular() {
            a_dangling_selected_symlink_is_not_regular_rather_than_missing();
        }
        #[test]
        fn selected_directory_is_not_regular() {
            a_directory_named_as_the_selected_stylesheet_falls_back_as_not_regular();
        }
        #[test]
        fn symlinked_data_directory_serves_regular_selected_leaf() {
            a_symlinked_data_dir_is_the_trusted_base_for_a_regular_selected_leaf();
        }
        #[test]
        fn symlink_swapped_after_precheck_is_unreadable() {
            a_symlink_swapped_in_after_the_precheck_is_unreadable_and_never_serves_its_sentinel();
        }

        #[test]
        fn one_leading_utf8_bom_is_stripped() {
            let data = data_dir();
            let path = data.path().join("paper.css");
            fs::write(&path, [BOM, CSS].concat()).unwrap();
            let adapter = selected(data.path());
            assert_eq!(
                adapter.read(&path),
                ThemeRead::Bytes {
                    bytes: CSS.to_vec()
                }
            );
            assert_eq!(adapter.definition(ThemeMode::Light), CSS);
        }

        #[test]
        fn malformed_utf8_is_rejected_without_replacement() {
            for bytes in [vec![0x80], vec![0xc0, 0xaf], vec![0xed, 0xa0, 0x80]] {
                let data = data_dir();
                let path = data.path().join("paper.css");
                fs::write(&path, bytes).unwrap();
                assert_failure(&selected(data.path()), &path, ThemeReadFailure::InvalidUtf8);
            }
        }

        #[test]
        fn exact_cap_including_bom_serves_the_complete_payload() {
            for prefix in [b"".as_slice(), BOM] {
                let data = data_dir();
                let path = data.path().join("paper.css");
                let payload = vec![b'a'; 262144 - prefix.len()];
                fs::write(&path, [prefix, &payload].concat()).unwrap();
                let adapter = selected(data.path());
                assert_eq!(
                    adapter.read(&path),
                    ThemeRead::Bytes {
                        bytes: payload.clone()
                    }
                );
                assert_eq!(adapter.definition(ThemeMode::Light), payload);
            }
        }

        #[test]
        fn one_byte_beyond_cap_including_bom_is_oversize() {
            for prefix in [b"".as_slice(), BOM] {
                let data = data_dir();
                let path = data.path().join("paper.css");
                fs::write(&path, [prefix, &vec![b'a'; 262145 - prefix.len()]].concat()).unwrap();
                assert_failure(&selected(data.path()), &path, ThemeReadFailure::Oversize);
            }
        }
    }
}
