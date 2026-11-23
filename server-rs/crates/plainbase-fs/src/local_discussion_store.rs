//! Port of `server/src/main/kotlin/com/plainbase/frameworks/filesystem/LocalDiscussionStore.kt`.

use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::ops::ControlFlow;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::discussion::{
    COLLECTION_DIR, CollectionVisit, DiscussionId, EntriesRead, EntryListing, EntryName,
    EntryVersion, MARKER_NAME, MAX_COMMENT_ENTRIES, Present, RESERVED_COLLECTION_ROOT, RawEntry,
    Stamp, Symlinked, TooMany,
};
use plainbase_domain::root::{RootName, UnavailableCause};
use plainbase_domain::service::{CitationFactory, RootStoreError, RootUnavailable};
use rustix::fs::{Mode, OFlags};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::{absolute_normalized, root_is_traversable, with_directory_stream};

type RootProbe = Box<dyn Fn(&Path) -> bool + Send + Sync>;
type RootLossCallback = Box<dyn Fn(&RootName) + Send + Sync>;
type EntryByteReader = Box<dyn Fn(&Path, usize) -> io::Result<Vec<u8>> + Send + Sync>;
type EntryScanCallback = Box<dyn Fn(&EntryName) -> io::Result<()> + Send + Sync>;

const RACY_STAMP_WINDOW_MILLIS: i128 = 2_000;

/// Local filesystem adapter for the reserved per-root discussion collection.
pub struct LocalDiscussionStore {
    roots: IndexMap<RootName, PathBuf>,
    probe_root: RootProbe,
    on_root_unavailable: RootLossCallback,
    read_entry_bytes: EntryByteReader,
    on_entry_name_scanned: EntryScanCallback,
}

impl fmt::Debug for LocalDiscussionStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalDiscussionStore")
            .field("roots", &self.roots)
            .finish_non_exhaustive()
    }
}

/// The discussion store was asked to use a root absent from its configuration.
/// This non-IO failure leaves roots unprobed and unmarked. Callers handle it like other store failures.
#[derive(Debug, thiserror::Error)]
#[error("unknown root: {root}")]
pub struct UnknownDiscussionRoot {
    /// The requested root name.
    pub root: RootName,
}

impl LocalDiscussionStore {
    /// Records root paths as absolute lexical paths, retaining symlinks and absent directories.
    /// Returns `Err` if resolving a relative path requires a working directory that cannot be read.
    /// This error aborts server startup.
    pub fn new(roots: IndexMap<RootName, PathBuf>) -> io::Result<Self> {
        let roots = roots
            .into_iter()
            .map(|(root, path)| {
                // The JVM treats an empty path as the working directory when making it absolute.
                let path = if path.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    &path
                };
                absolute_normalized(path).map(|base| (root, base))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            roots,
            probe_root: Box::new(root_is_traversable),
            on_root_unavailable: Box::new(|_| {}),
            read_entry_bytes: Box::new(read_bounded),
            on_entry_name_scanned: Box::new(|_| Ok(())),
        })
    }

    /// Supplies the liveness check for a normalized root path.
    pub fn with_probe_root(
        mut self,
        probe: impl Fn(&Path) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.probe_root = Box::new(probe);
        self
    }

    /// Supplies the callback that marks a vanished root in shared availability.
    pub fn with_on_root_unavailable(
        mut self,
        callback: impl Fn(&RootName) + Send + Sync + 'static,
    ) -> Self {
        self.on_root_unavailable = Box::new(callback);
        self
    }

    /// Supplies the entry byte reader. It is called with the size cap plus one.
    pub fn with_read_entry_bytes(
        mut self,
        read: impl Fn(&Path, usize) -> io::Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.read_entry_bytes = Box::new(read);
        self
    }

    /// Observes recognized names before the scan checks their filesystem type.
    /// An IO failure stops the scan and takes the same failure path as directory IO.
    pub fn with_on_entry_name_scanned(
        mut self,
        callback: impl Fn(&EntryName) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.on_entry_name_scanned = Box::new(callback);
        self
    }

    /// Visits canonical discussion directories and their symlinks in directory enumeration order.
    /// The caller owns any synchronization around the visit.
    pub fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        self.rooted(
            root,
            |visit| {
                matches!(
                    visit,
                    CollectionVisit::Absent | CollectionVisit::Failed { .. }
                )
            },
            |base| {
                Ok(visit_collection(base, visitor).unwrap_or_else(|error| {
                    CollectionVisit::Failed {
                        cause: message(&error),
                    }
                }))
            },
        )
    }

    /// Returns the metadata stamp, or no stamp for a missing or oversized discussion.
    pub fn stamp(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<Stamp>, RootStoreError> {
        self.rooted(root, Option::is_none, |base| {
            let stamp = match discussion_directory(base, id).map_err(RootStoreError::Io)? {
                DirectoryWalk::Absent | DirectoryWalk::NotDirectory => None,
                DirectoryWalk::Refused(name) => Some(Stamp::new(format!("symlink:{name}"))),
                DirectoryWalk::Ready(path) => {
                    stamp_directory(&path, id).map_err(RootStoreError::Io)?
                }
            };
            Ok(stamp)
        })
    }

    /// Reads all entries, or only the selected names while still counting all regular comments.
    pub fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        self.rooted_read(root, id, |path| self.read_entries(path, only))
    }

    /// Lists recognized entries without opening their bodies.
    pub fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        self.rooted(
            root,
            |listing| matches!(listing, EntryListing::Absent | EntryListing::Failed { .. }),
            |base| {
                let listing = match discussion_directory(base, id) {
                    Ok(DirectoryWalk::Absent | DirectoryWalk::NotDirectory) => {
                        Ok(EntryListing::Absent)
                    }
                    Ok(DirectoryWalk::Refused(entry)) => Ok(EntryListing::Symlinked { entry }),
                    Ok(DirectoryWalk::Ready(path)) => self.list_names(&path),
                    Err(error) => Err(error),
                };
                Ok(listing.unwrap_or_else(|error| EntryListing::Failed {
                    cause: message(&error),
                }))
            },
        )
    }

    /// Reads a single name already selected by a membership scan, without scanning siblings again.
    pub fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.rooted_read(root, id, |directory| {
            let file_name = name.file_name();
            let path = directory.join(&file_name);
            match inspect(&path)? {
                NodeSnapshot::Missing | NodeSnapshot::Other | NodeSnapshot::Directory(_) => {
                    Ok(EntriesRead::Present {
                        entries: Vec::new(),
                        comment_count: 0,
                    })
                }
                NodeSnapshot::Symlink => Err(EntryReadError::Symlink(file_name)),
                NodeSnapshot::Regular(_) => Ok(EntriesRead::Present {
                    entries: vec![self.read_entry(&path, name.clone())?],
                    comment_count: i32::from(matches!(name, EntryName::Comment(_))),
                }),
            }
        })
    }

    fn rooted_read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        read: impl FnOnce(&Path) -> Result<EntriesRead, EntryReadError>,
    ) -> Result<EntriesRead, RootStoreError> {
        self.rooted(
            root,
            |read| matches!(read, EntriesRead::Absent | EntriesRead::Failed { .. }),
            |base| {
                let outcome = match discussion_directory(base, id) {
                    Ok(DirectoryWalk::Absent | DirectoryWalk::NotDirectory) => {
                        Ok(EntriesRead::Absent)
                    }
                    Ok(DirectoryWalk::Refused(name)) => Err(EntryReadError::Symlink(name)),
                    Ok(DirectoryWalk::Ready(path)) => read(&path),
                    Err(error) => Err(error.into()),
                };
                Ok(outcome.unwrap_or_else(|error| match error {
                    EntryReadError::Symlink(entry) => symlinked_read(entry),
                    EntryReadError::Io(error) => EntriesRead::Failed {
                        cause: message(&error),
                    },
                }))
            },
        )
    }

    fn list_names(&self, path: &Path) -> io::Result<EntryListing> {
        let mut marker_present = false;
        let mut marker_link = false;
        let mut first_link = None;
        let mut comment_count = 0_i32;
        let mut comments = Vec::new();
        walk_entries(path, |entries| {
            for child in entries {
                let child = child?;
                let Some((name, file_name)) = parsed_entry_name(&child) else {
                    continue;
                };
                (self.on_entry_name_scanned)(&name)?;
                match inspect(&child)? {
                    NodeSnapshot::Regular(_) => match name {
                        EntryName::Marker => marker_present = true,
                        EntryName::Comment(comment) => {
                            // Directory counts use the JVM's signed 32-bit arithmetic.
                            comment_count = comment_count.wrapping_add(1);
                            if comment_count <= MAX_COMMENT_ENTRIES as i32 + 1 {
                                comments.push((file_name, comment));
                            }
                        }
                    },
                    NodeSnapshot::Symlink => {
                        marker_link |= name == EntryName::Marker;
                        record_first_link(&mut first_link, file_name);
                    }
                    _ => {}
                }
            }
            Ok(())
        })?;
        // A marker link wins even over the count limit, while an over-limit listing hides comment links.
        if marker_link {
            return Ok(EntryListing::Symlinked {
                entry: MARKER_NAME.to_owned(),
            });
        }
        if comment_count > MAX_COMMENT_ENTRIES as i32 {
            return Ok(EntryListing::TooMany {
                count: comment_count,
            });
        }
        if let Some(entry) = first_link {
            return Ok(EntryListing::Symlinked { entry });
        }
        comments.sort_by(|(left, _), (right, _)| left.cmp(right));
        Ok(EntryListing::Present(Present {
            marker_present,
            comments: comments.into_iter().map(|(_, comment)| comment).collect(),
            comment_count,
        }))
    }

    fn read_entries(
        &self,
        directory: &Path,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, EntryReadError> {
        let scan = self.scan_entry_names(directory, only)?;
        if only.is_none() && scan.comment_count > MAX_COMMENT_ENTRIES as i32 {
            if scan.marker_link {
                return Err(EntryReadError::Symlink(MARKER_NAME.to_owned()));
            }
            // Only the marker can contribute a page identity to the over-limit result.
            let marker = if scan.regular_names.contains_key(&EntryName::Marker) {
                Some(self.read_entry(&directory.join(MARKER_NAME), EntryName::Marker)?)
            } else {
                None
            };
            return Ok(EntriesRead::TooMany(TooMany {
                count: scan.comment_count,
                marker,
            }));
        }
        if let Some(entry) = scan.first_link {
            return Err(EntryReadError::Symlink(entry));
        }

        let mut names: Vec<_> = scan.regular_names.into_iter().collect();
        names.sort_by(|(_, left), (_, right)| left.cmp(right));
        let entries = names
            .into_iter()
            .map(|(name, file_name)| self.read_entry(&directory.join(file_name), name))
            .collect::<Result<_, _>>()?;
        Ok(EntriesRead::Present {
            entries,
            comment_count: scan.comment_count,
        })
    }

    fn scan_entry_names(
        &self,
        directory: &Path,
        only: Option<&IndexSet<EntryName>>,
    ) -> io::Result<EntryScan> {
        let mut scan = EntryScan::default();
        walk_entries(directory, |entries| {
            for child in entries {
                let child = child?;
                let Some((name, file_name)) = parsed_entry_name(&child) else {
                    continue;
                };
                (self.on_entry_name_scanned)(&name)?;
                let selected = only.is_none_or(|names| names.contains(&name));
                let marker = name == EntryName::Marker;
                match inspect(&child)? {
                    NodeSnapshot::Regular(_) => {
                        if !marker {
                            scan.comment_count = scan.comment_count.wrapping_add(1);
                            if only.is_none()
                                && scan.comment_count == MAX_COMMENT_ENTRIES as i32 + 1
                            {
                                // Bound retained names even though the caller still needs the full count.
                                scan.regular_names
                                    .retain(|name, _| *name == EntryName::Marker);
                                if scan.first_link.as_deref() != Some(MARKER_NAME) {
                                    scan.first_link = None;
                                }
                            }
                        }
                        if selected
                            && (only.is_some()
                                || marker
                                || scan.comment_count <= MAX_COMMENT_ENTRIES as i32)
                        {
                            scan.regular_names.insert(name, file_name);
                        }
                    }
                    NodeSnapshot::Symlink => {
                        scan.marker_link |= marker;
                        if selected
                            && (only.is_some()
                                || marker
                                || scan.comment_count <= MAX_COMMENT_ENTRIES as i32)
                        {
                            record_first_link(&mut scan.first_link, file_name);
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        })?;
        Ok(scan)
    }

    /// Reads a checked leaf with the bounded reader, also used for boot tombstone reads.
    fn read_entry(&self, path: &Path, name: EntryName) -> Result<RawEntry, EntryReadError> {
        let attempt = match self.read_entry_once(path, &name) {
            Err(ReadAttemptError::Unstable(_)) => self.read_entry_once(path, &name),
            result => result,
        };
        let (bytes, size, within_cap) = attempt.map_err(|error| match error {
            ReadAttemptError::Read(error) => error,
            // Callers can retry the operation after a second identity failure.
            ReadAttemptError::Unstable(error) => EntryReadError::Io(io::Error::other(error)),
        })?;
        let version = content_version_with_size(&bytes, size, name.cap());
        let failure_detail = (!within_cap).then(|| "entry exceeds its size cap".to_owned());
        Ok(RawEntry::new(
            name,
            bytes,
            version,
            within_cap,
            failure_detail,
        ))
    }

    fn read_entry_once(
        &self,
        path: &Path,
        name: &EntryName,
    ) -> Result<(Vec<u8>, u64, bool), ReadAttemptError> {
        let before = read_regular_attributes(path, name)?;
        let bytes = match (self.read_entry_bytes)(path, name.cap() + 1) {
            Ok(bytes) => bytes,
            Err(error) => {
                // A failed no-follow open can mean the leaf was replaced by a link.
                if matches!(
                    inspect(path).map_err(EntryReadError::Io)?,
                    NodeSnapshot::Symlink
                ) {
                    return Err(EntryReadError::Symlink(name.file_name()).into());
                }
                return Err(EntryReadError::Io(error).into());
            }
        };
        let after = read_regular_attributes(path, name)?;
        if !same_identity(&before, &after) {
            return Err(ReadAttemptError::Unstable(UnstableEntry::IdentityChanged));
        }
        let within_cap = before.len() <= name.cap() as u64 && bytes.len() <= name.cap();
        Ok((bytes, after.len(), within_cap))
    }

    /// Runs a collection operation on a live root and rechecks IO failures and ambiguous outcomes.
    pub fn rooted<T>(
        &self,
        root: &RootName,
        ambiguous: impl FnOnce(&T) -> bool,
        operation: impl FnOnce(&Path) -> Result<T, RootStoreError>,
    ) -> Result<T, RootStoreError> {
        let base = self.roots.get(root).ok_or_else(|| {
            RootStoreError::Other(Box::new(UnknownDiscussionRoot { root: root.clone() }))
        })?;
        if !(self.probe_root)(base) {
            return Err(self.root_gone(root));
        }

        let outcome = operation(base);
        // IO failures and ambiguous outcomes can look the same as a root disappearing mid-operation.
        let recheck = match &outcome {
            Ok(value) => ambiguous(value),
            Err(RootStoreError::Io(_)) => true,
            Err(_) => false,
        };
        if recheck && !(self.probe_root)(base) {
            return Err(self.root_gone(root));
        }
        outcome
    }

    fn root_gone(&self, root: &RootName) -> RootStoreError {
        // Publish loss before returning it so readers and recovery polls see the unavailable root.
        (self.on_root_unavailable)(root);
        RootUnavailable {
            root: root.clone(),
            reason: UnavailableCause::Vanished,
        }
        .into()
    }
}

/// A no-follow snapshot of a path used to classify reads and guard later mutations.
#[derive(Debug)]
enum NodeSnapshot {
    Missing,
    Symlink,
    Directory(Metadata),
    Regular(Metadata),
    Other,
}

/// Inspects the leaf itself, treating only an absent leaf or ancestor as missing.
fn inspect(path: &Path) -> io::Result<NodeSnapshot> {
    let attrs = match fs::symlink_metadata(path) {
        Ok(attrs) => attrs,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(NodeSnapshot::Missing),
        Err(error) => return Err(path_error(path, error)),
    };
    Ok(if attrs.is_symlink() {
        NodeSnapshot::Symlink
    } else if attrs.is_dir() {
        NodeSnapshot::Directory(attrs)
    } else if attrs.is_file() {
        NodeSnapshot::Regular(attrs)
    } else {
        NodeSnapshot::Other
    })
}

/// Classification of the reserved collection path for reads and guarded mutations.
#[derive(Debug)]
enum DirectoryWalk {
    Absent,
    NotDirectory,
    Refused(String),
    Ready(PathBuf),
}

/// Checks reserved directory components before accessing the collection, without creating them.
fn collection_directories(base: &Path) -> io::Result<DirectoryWalk> {
    let app = base.join(RESERVED_COLLECTION_ROOT);
    let collection = app.join(COLLECTION_DIR);
    // The configured root itself may be a symlink. The reserved descendants must be real directories.
    for (path, components) in [
        (&app, [RESERVED_COLLECTION_ROOT].as_slice()),
        (
            &collection,
            [RESERVED_COLLECTION_ROOT, COLLECTION_DIR].as_slice(),
        ),
    ] {
        match inspect(path)? {
            NodeSnapshot::Missing => return Ok(DirectoryWalk::Absent),
            NodeSnapshot::Symlink => return Ok(DirectoryWalk::Refused(components.join("/"))),
            NodeSnapshot::Directory(_) => {}
            _ => return Ok(DirectoryWalk::NotDirectory),
        }
    }
    Ok(DirectoryWalk::Ready(collection))
}

/// Resolves a discussion directory with the same no-follow checks as the collection.
fn discussion_directory(base: &Path, id: &DiscussionId) -> io::Result<DirectoryWalk> {
    let collection = match collection_directories(base)? {
        DirectoryWalk::Ready(path) => path,
        outcome => return Ok(outcome),
    };
    let path = collection.join(id.value());
    Ok(match inspect(&path)? {
        NodeSnapshot::Directory(_) => DirectoryWalk::Ready(path),
        NodeSnapshot::Symlink => DirectoryWalk::Refused(format!("{id}/")),
        _ => DirectoryWalk::Absent,
    })
}

fn walk_entries<T>(
    path: &Path,
    body: impl FnOnce(&mut dyn Iterator<Item = io::Result<PathBuf>>) -> io::Result<T>,
) -> io::Result<T> {
    // Attach the directory path to open and iteration failures. Errors from the body keep their
    // own context.
    with_directory_stream(path, |entries| {
        let mut entries = entries.map(|entry| entry.map_err(|error| path_error(path, error)));
        Ok(body(&mut entries))
    })
    .map_err(|error| {
        if error.raw_os_error() == Some(libc::ENOTDIR) {
            return path_only_error(path, error);
        }
        path_error(path, error)
    })?
}

fn visit_collection(
    base: &Path,
    visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
) -> io::Result<CollectionVisit> {
    let path = match collection_directories(base)? {
        DirectoryWalk::Absent | DirectoryWalk::NotDirectory => return Ok(CollectionVisit::Absent),
        DirectoryWalk::Refused(name) => {
            tracing::debug!("Discussion list encountered a symbolic link at {name}");
            return Ok(CollectionVisit::Symlinked);
        }
        DirectoryWalk::Ready(path) => path,
    };
    walk_entries(&path, |entries| {
        let mut count = 0_i32;
        for child in entries {
            let child = child?;
            let Some(id) = child
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(DiscussionId::of)
            else {
                continue;
            };
            let symlinked = match inspect(&child)? {
                NodeSnapshot::Directory(_) => false,
                NodeSnapshot::Symlink => true,
                _ => continue,
            };
            count = count.wrapping_add(1);
            match visitor(&id, symlinked) {
                Ok(ControlFlow::Continue(())) => {}
                Ok(ControlFlow::Break(())) => break,
                Err(error) => {
                    return Ok(CollectionVisit::Failed {
                        cause: message(&error),
                    });
                }
            }
        }
        Ok(CollectionVisit::Visited { count })
    })
}

fn parsed_entry_name(path: &Path) -> Option<(EntryName, String)> {
    // Recognized names are canonical ASCII. A lossy conversion could conflate filesystem names.
    let file_name = path.file_name()?.to_str()?;
    Some((EntryName::parse(file_name)?, file_name.to_owned()))
}

fn record_first_link(first: &mut Option<String>, file_name: String) {
    // Canonical ASCII names have the same byte and UTF-16 order.
    if first.as_ref().is_none_or(|current| &file_name < current) {
        *first = Some(file_name);
    }
}

#[derive(Default)]
struct EntryScan {
    regular_names: IndexMap<EntryName, String>,
    first_link: Option<String>,
    marker_link: bool,
    comment_count: i32,
}

fn symlinked_read(entry: String) -> EntriesRead {
    tracing::debug!("Discussion read encountered a symbolic link at {entry}");
    EntriesRead::Symlinked(Symlinked { entry })
}

/// Failure from a checked entry read. Boot can treat absence and a symlink differently from other IO.
#[derive(Debug, thiserror::Error)]
enum EntryReadError {
    #[error("symbolic link: {0}")]
    Symlink(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, thiserror::Error)]
enum ReadAttemptError {
    #[error(transparent)]
    Read(#[from] EntryReadError),
    #[error(transparent)]
    Unstable(#[from] UnstableEntry),
}

#[derive(Debug, thiserror::Error)]
enum UnstableEntry {
    #[error("entry identity changed while reading")]
    IdentityChanged,
    #[error("entry is not a regular file")]
    NotRegular,
}

fn read_regular_attributes(path: &Path, name: &EntryName) -> Result<Metadata, ReadAttemptError> {
    let attrs =
        fs::symlink_metadata(path).map_err(|error| EntryReadError::Io(path_error(path, error)))?;
    if attrs.is_symlink() {
        return Err(EntryReadError::Symlink(name.file_name()).into());
    }
    if !attrs.is_file() {
        return Err(UnstableEntry::NotRegular.into());
    }
    Ok(attrs)
}

/// Compares filesystem identity without size or mtime, which directory writes can change.
#[must_use]
fn same_file_identity(before: &Metadata, after: &Metadata) -> bool {
    // The Unix provider always supplies a file key. Its device and inode form the identity.
    file_identity(before) == file_identity(after)
}

/// Compares the same file identity, length and full-resolution mtime for guarded reads and writes.
#[must_use]
fn same_identity(before: &Metadata, after: &Metadata) -> bool {
    same_file_identity(before, after)
        && before.len() == after.len()
        && (before.mtime(), before.mtime_nsec()) == (after.mtime(), after.mtime_nsec())
}

fn file_identity(attrs: &Metadata) -> (u64, u64) {
    (attrs.dev(), attrs.ino())
}

fn read_bounded(path: &Path, maximum: usize) -> io::Result<Vec<u8>> {
    // Open first without following the leaf, then size the read from the no-follow path snapshot.
    // One extra byte detects growth without making a small file allocate its entire size cap.
    let file = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| {
        let error = io::Error::from(error);
        if error.raw_os_error() == Some(libc::ELOOP) {
            // If a subsequent stat no longer finds the link, retain the open failure.
            return io::Error::new(
                error.kind(),
                format!("{} (NOFOLLOW_LINKS specified)", message(&error)),
            );
        }
        path_error(path, error)
    })?;
    let attrs = fs::symlink_metadata(path).map_err(|error| path_error(path, error))?;
    let size = bounded_read_size(attrs.len(), maximum);
    let mut bytes = Vec::with_capacity(size);
    File::from(file).take(size as u64).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Caps an entry read at the observed size or the limit, including one extra byte to detect growth.
fn bounded_read_size(file_size: u64, maximum: usize) -> usize {
    file_size.saturating_add(1).min(maximum as u64) as usize
}

/// Formats a filesystem or injected IO failure for a discussion outcome.
fn message(error: &io::Error) -> String {
    if let Some(errno) = error.raw_os_error() {
        let rendered = error.to_string();
        let suffix = format!(" (os error {errno})");
        if let Some(reason) = rendered.strip_suffix(&suffix) {
            return reason.to_owned();
        }
        return rendered;
    }
    error.to_string()
}

#[derive(Debug, thiserror::Error)]
enum PathIoError {
    #[error("{}", .path.display())]
    File {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}: {reason}", .path.display())]
    Other {
        path: PathBuf,
        reason: String,
        #[source]
        source: io::Error,
    },
}

fn path_error(path: &Path, error: io::Error) -> io::Error {
    // The Unix filesystem provider reports missing and inaccessible files as the path alone.
    let mut reason = message(&error);
    match error.raw_os_error() {
        Some(libc::ENOENT | libc::EACCES | libc::EEXIST) => return path_only_error(path, error),
        Some(libc::ELOOP) => reason.push_str(" or unable to access attributes of symbolic link"),
        _ => {}
    }
    io::Error::new(
        error.kind(),
        PathIoError::Other {
            path: path.to_owned(),
            reason,
            source: error,
        },
    )
}

fn path_only_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        PathIoError::File {
            path: path.to_owned(),
            source: error,
        },
    )
}

struct StampedEntry {
    name: String,
    kind: &'static str,
    size: u64,
    modified_nanos: i64,
    file_key: String,
}

fn stamp_directory(path: &Path, id: &DiscussionId) -> io::Result<Option<Stamp>> {
    let mut snapshot = Vec::new();
    let oversized = walk_entries(path, |entries| {
        for child in entries {
            let child = child?;
            let Some((_, name)) = parsed_entry_name(&child) else {
                continue;
            };
            let entry = match inspect(&child)? {
                NodeSnapshot::Symlink => StampedEntry {
                    name,
                    kind: "symlink",
                    size: 0,
                    modified_nanos: 0,
                    file_key: String::new(),
                },
                NodeSnapshot::Regular(attrs) => StampedEntry {
                    name,
                    kind: "regular",
                    size: attrs.len(),
                    modified_nanos: modified_nanos(&attrs),
                    file_key: stamp_file_key(file_identity(&attrs)),
                },
                _ => continue,
            };
            if snapshot.len() > MAX_COMMENT_ENTRIES {
                return Ok(true);
            }
            snapshot.push(entry);
        }
        Ok(false)
    })?;
    if oversized {
        return Ok(None);
    }
    // A final directory snapshot includes transient membership changes even when the children
    // that survived enumeration were untouched.
    let directory = match inspect(path)? {
        NodeSnapshot::Directory(attrs) => attrs,
        NodeSnapshot::Symlink => return Ok(Some(Stamp::new(format!("symlink:{id}/")))),
        _ => return Ok(None),
    };
    snapshot.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(Some(stamp_directory_snapshot(
        directory.len(),
        modified_nanos(&directory),
        &stamp_file_key(file_identity(&directory)),
        &snapshot,
    )))
}

fn stamp_directory_snapshot(
    size: u64,
    modified_nanos: i64,
    file_key: &str,
    entries: &[StampedEntry],
) -> Stamp {
    let mut digest = Sha256::new();
    update(&mut digest, "directory");
    digest.update(size.to_be_bytes());
    digest.update(modified_nanos.to_be_bytes());
    update(&mut digest, file_key);
    digest.update((entries.len() as i32).to_be_bytes());
    let mut newest_millis = modified_nanos / 1_000_000;
    for entry in entries {
        update(&mut digest, &entry.name);
        update(&mut digest, entry.kind);
        digest.update(entry.size.to_be_bytes());
        digest.update(entry.modified_nanos.to_be_bytes());
        update(&mut digest, &entry.file_key);
        // The JVM converts nanoseconds to milliseconds by truncating toward zero.
        newest_millis = newest_millis.max(entry.modified_nanos / 1_000_000);
    }
    let now_millis = OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000);
    // A recent or future mtime can hide a same-size edit at the filesystem's clock resolution.
    let racy = now_millis - i128::from(newest_millis) <= RACY_STAMP_WINDOW_MILLIS;
    let hex = base16ct::lower::encode_string(&digest.finalize());
    Stamp {
        value: format!("sha256:{hex}"),
        racy,
    }
}

fn update(digest: &mut Sha256, value: &str) {
    // A byte length prefix keeps adjacent fields unambiguous and matches persisted stamps.
    digest.update((value.len() as i32).to_be_bytes());
    digest.update(value.as_bytes());
}

fn modified_nanos(attrs: &Metadata) -> i64 {
    let nanos = i128::from(attrs.mtime()) * 1_000_000_000 + i128::from(attrs.mtime_nsec());
    // Java FileTime saturates when a timestamp exceeds the signed nanosecond range.
    nanos.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn stamp_file_key((dev, ino): (u64, u64)) -> String {
    // Keep the Unix provider's file-key text so unchanged trees keep their persisted stamps.
    format!("(dev={dev:x},ino={})", ino as i64)
}

/// Versions bytes to be published by a discussion write.
/// Discussion creation will call this helper.
pub fn content_version(bytes: &[u8], cap: usize) -> EntryVersion {
    content_version_with_size(bytes, bytes.len() as u64, cap)
}

/// Versions the bytes actually read and records the on-disk size if it exceeded the cap.
fn content_version_with_size(bytes: &[u8], size: u64, cap: usize) -> EntryVersion {
    let mut token = CitationFactory.content_hash(bytes);
    if size > cap as u64 {
        use std::fmt::Write;
        // Writing into a String is infallible.
        let _ = write!(token, ":{size}");
    }
    EntryVersion { token }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime};

    use plainbase_domain::content::TreePath;
    use plainbase_domain::discussion::{
        Actor, Anchor, Author, AuthorKind, Comment, CommentId, DiscussionAssembly, DiscussionCodec,
        DiscussionRead, DiscussionRecord, DiscussionRecordFields, DiscussionStatus,
        FrontmatterExtras, MAX_COMMENT_BYTES, PageRef,
    };
    use plainbase_domain::kt::SystemClock;
    use plainbase_domain::page::PageId;
    use plainbase_domain::principal::SubjectKey;
    use plainbase_domain::root::RootAvailability;

    use super::*;

    #[test]
    fn publishes_root_unavailability_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let published = Arc::clone(&availability);
        let store = LocalDiscussionStore::new(IndexMap::from([(root.clone(), dir.path().into())]))
            .unwrap()
            .with_probe_root(|_| false)
            .with_on_root_unavailable(move |root| {
                published.mark_unavailable(root, UnavailableCause::Vanished);
            });

        let result = store.rooted::<()>(&root, |_| false, |_| panic!("ran on an unavailable root"));

        let snapshot = availability.current();
        let mark = snapshot
            .unavailable()
            .get(&root)
            .expect("callback must publish before return");
        assert_eq!(mark.cause, UnavailableCause::Vanished);
        assert!(matches!(result, Err(RootStoreError::Unavailable(error))
            if error.root == root && error.reason == UnavailableCause::Vanished));
    }

    #[test]
    fn unknown_root_returns_a_typed_error_before_probing() {
        let store = LocalDiscussionStore::new(IndexMap::new())
            .unwrap()
            .with_probe_root(|_| panic!("probed an unknown root"))
            .with_on_root_unavailable(|_| panic!("marked an unknown root"));
        let root = RootName::PRIMARY;

        let error = store
            .rooted::<()>(&root, |_| false, |_| panic!("ran on an unknown root"))
            .unwrap_err();

        let RootStoreError::Other(error) = error else {
            panic!("expected a registration error, got {error:?}");
        };
        let error = error.downcast::<UnknownDiscussionRoot>().unwrap();
        assert_eq!(error.root, root);
        assert_eq!(error.to_string(), "unknown root: docs");
    }

    #[test]
    fn ambiguous_outcome_rechecks_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let (store, probes, marks) = observed_store(&root, dir.path());
        assert_eq!(
            store
                .rooted(&root, Option::is_none, |_| Ok(None::<()>))
                .unwrap(),
            None
        );
        assert_eq!(probes.load(Ordering::Relaxed), 2);
        assert_eq!(marks.try_recv(), Err(mpsc::TryRecvError::Empty));

        let result = store.rooted(&root, Option::is_none, |base| {
            fs::remove_dir(base).unwrap();
            Ok(None::<()>)
        });
        assert!(matches!(result, Err(RootStoreError::Unavailable(error))
            if error.root == root && error.reason == UnavailableCause::Vanished));
        assert_eq!(probes.load(Ordering::Relaxed), 4);
        assert_eq!(marks.try_iter().collect::<Vec<_>>(), [root]);
    }

    #[test]
    fn io_failure_rechecks_the_root_and_preserves_io_if_its_still_live() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let (store, probes, marks) = observed_store(&root, dir.path());
        let operation = |base: &Path| fs::read(base.join("missing")).map_err(RootStoreError::Io);
        let unexpected_ambiguity_check = |_: &Vec<u8>| panic!("an IO failure is not an outcome");
        let live = store.rooted(&root, unexpected_ambiguity_check, operation);
        assert!(matches!(live, Err(RootStoreError::Io(error))
            if error.kind() == io::ErrorKind::NotFound));
        assert_eq!(probes.load(Ordering::Relaxed), 2);
        assert_eq!(marks.try_recv(), Err(mpsc::TryRecvError::Empty));

        let vanished = store.rooted(&root, unexpected_ambiguity_check, |base| {
            fs::remove_dir(base).unwrap();
            operation(base)
        });
        assert!(matches!(vanished, Err(RootStoreError::Unavailable(error))
            if error.root == root && error.reason == UnavailableCause::Vanished));
        assert_eq!(probes.load(Ordering::Relaxed), 4);
        assert_eq!(marks.try_iter().collect::<Vec<_>>(), [root]);
    }

    fn observed_store(
        root: &RootName,
        path: &Path,
    ) -> (
        LocalDiscussionStore,
        Arc<AtomicUsize>,
        mpsc::Receiver<RootName>,
    ) {
        let probes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&probes);
        let (publish, marks) = mpsc::channel();
        let store = LocalDiscussionStore::new(IndexMap::from([(root.clone(), path.into())]))
            .unwrap()
            .with_probe_root(move |base| {
                observed.fetch_add(1, Ordering::Relaxed);
                root_is_traversable(base)
            })
            .with_on_root_unavailable(move |root| publish.send(root.clone()).unwrap());
        (store, probes, marks)
    }

    #[test]
    fn unambiguous_success_and_non_io_failures_do_not_recheck() {
        let dir = tempfile::tempdir().unwrap();
        let root = RootName::PRIMARY;
        let probe_count = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&probe_count);
        let store = LocalDiscussionStore::new(IndexMap::from([(root.clone(), dir.path().into())]))
            .unwrap()
            .with_probe_root(move |_| {
                observed.fetch_add(1, Ordering::Relaxed);
                true
            })
            .with_on_root_unavailable(|_| panic!("marked the root for a non-IO failure"));
        let success = store.rooted(&root, |_| false, |_| Ok(7));
        assert_eq!(success.unwrap(), 7);
        assert_eq!(probe_count.load(Ordering::Relaxed), 1);

        let error = store.rooted::<()>(
            &root,
            |_| panic!("checked a non-IO failure"),
            |_| Err(RootStoreError::Other("operation refused".into())),
        );
        assert!(matches!(error, Err(RootStoreError::Other(error))
            if error.to_string() == "operation refused"));
        assert_eq!(probe_count.load(Ordering::Relaxed), 2);

        let unavailable = RootUnavailable {
            root: RootName::require("other").unwrap(),
            reason: UnavailableCause::MissingAtBoot,
        };
        let error = store.rooted::<()>(
            &root,
            |_| panic!("checked a non-IO failure"),
            |_| Err(unavailable.clone().into()),
        );
        assert!(matches!(error, Err(RootStoreError::Unavailable(error))
            if error.root == unavailable.root && error.reason == unavailable.reason));
        assert_eq!(probe_count.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn lexical_normalization_keeps_a_configured_root_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        fs::create_dir(&target).unwrap();
        let link = dir.path().join("link");
        symlink(&target, &link).unwrap();
        let root = RootName::PRIMARY;
        let store = LocalDiscussionStore::new(IndexMap::from([(
            root.clone(),
            link.join("missing").join(".."),
        )]))
        .unwrap();
        let base = store.rooted(&root, |_| false, |base| Ok(base.to_owned()));
        assert_eq!(base.unwrap(), link);
    }

    #[test]
    fn an_empty_configured_path_resolves_to_the_working_directory() {
        let root = RootName::PRIMARY;
        let store =
            LocalDiscussionStore::new(IndexMap::from([(root.clone(), PathBuf::new())])).unwrap();
        let base = store.rooted(&root, |_| false, |base| Ok(base.to_owned()));
        assert_eq!(base.unwrap(), std::env::current_dir().unwrap());
    }

    const ROOT: RootName = RootName::PRIMARY;
    const COMMENT_BYTES: &[u8] = b"comment bytes\n";

    struct Fixture {
        root: tempfile::TempDir,
        store: LocalDiscussionStore,
        id: DiscussionId,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let store = store_at(root.path());
            Self {
                root,
                store,
                id: id(1),
            }
        }

        fn collection(&self) -> PathBuf {
            self.root
                .path()
                .join(RESERVED_COLLECTION_ROOT)
                .join(COLLECTION_DIR)
        }

        fn directory(&self) -> PathBuf {
            let directory = self.collection().join(self.id.value());
            fs::create_dir_all(&directory).unwrap();
            directory
        }

        fn stamp(&self) -> Stamp {
            self.store.stamp(&ROOT, &self.id).unwrap().unwrap()
        }

        fn read(&self) -> EntriesRead {
            self.store.read(&ROOT, &self.id, None).unwrap()
        }
    }

    fn store_at(path: &Path) -> LocalDiscussionStore {
        LocalDiscussionStore::new(IndexMap::from([(ROOT, path.to_owned())])).unwrap()
    }

    fn id(value: usize) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap()
    }

    fn comment(value: usize) -> EntryName {
        let id = CommentId::require(&format!("01900000-0000-7000-8000-{value:012x}")).unwrap();
        EntryName::Comment(Comment { id })
    }

    fn marker_bytes() -> Vec<u8> {
        DiscussionCodec::encode_discussion(
            &DiscussionRecord::new(DiscussionRecordFields {
                id: id(1),
                page: PageRef {
                    page_id: PageId::require("0190aaaa-0000-4000-8000-000000000003").unwrap(),
                    path: TreePath::require("guide.md").unwrap(),
                },
                status: DiscussionStatus::Open,
                created: OffsetDateTime::from_unix_timestamp(1_790_157_600).unwrap(),
                started_by: Author {
                    actor: Actor {
                        subject: SubjectKey::new("builtin", "u-1").unwrap(),
                        label: "Ada".to_owned(),
                    },
                    kind: AuthorKind::Human,
                },
                status_change: None,
                anchor: Anchor::Page {
                    content_hash: format!("sha256:{}", "a".repeat(64)),
                    commit: None,
                },
                reattachment: None,
                extras: FrontmatterExtras::NONE,
            })
            .unwrap(),
        )
        .unwrap()
    }

    fn overflow(directory: &Path, bytes: &[u8]) {
        for index in 1..=MAX_COMMENT_ENTRIES + 1 {
            fs::write(directory.join(comment(index).file_name()), bytes).unwrap();
        }
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        File::open(path).unwrap().set_modified(time).unwrap();
    }

    fn present(read: EntriesRead) -> (Vec<RawEntry>, i32) {
        let EntriesRead::Present {
            entries,
            comment_count,
        } = read
        else {
            panic!("expected a present read, got {read:?}");
        };
        (entries, comment_count)
    }

    fn assert_symlink(read: EntriesRead, name: &str) {
        assert!(matches!(read, EntriesRead::Symlinked(link) if link.entry == name));
    }

    #[test]
    fn stamp_and_visit_agree_with_a_full_read_on_every_arm() {
        let f = Fixture::new();
        let [
            large,
            too_many,
            marker_link,
            comment_link,
            incomplete,
            empty,
            absent,
        ] = [3, 4, 5, 6, 7, 8, 9].map(id);
        let ids = [
            &f.id,
            &large,
            &too_many,
            &marker_link,
            &comment_link,
            &incomplete,
            &empty,
        ];
        let dir = |id: &DiscussionId| f.collection().join(id.value());
        for id in ids {
            fs::create_dir_all(dir(id)).unwrap();
        }
        let marker = marker_bytes();
        let name = comment(2).file_name();
        let outside = tempfile::NamedTempFile::new().unwrap();
        fs::write(outside.path(), &marker).unwrap();
        fs::write(dir(&f.id).join(MARKER_NAME), &marker).unwrap();
        fs::write(dir(&f.id).join(&name), COMMENT_BYTES).unwrap();
        fs::write(dir(&large).join(MARKER_NAME), &marker).unwrap();
        fs::write(dir(&large).join(&name), vec![0; 600 * 1024]).unwrap();
        fs::write(dir(&too_many).join(MARKER_NAME), &marker).unwrap();
        overflow(&dir(&too_many), b"");
        symlink(outside.path(), dir(&marker_link).join(MARKER_NAME)).unwrap();
        fs::write(dir(&comment_link).join(MARKER_NAME), &marker).unwrap();
        symlink(outside.path(), dir(&comment_link).join(&name)).unwrap();
        fs::write(dir(&incomplete).join(&name), COMMENT_BYTES).unwrap();

        let mut visited = IndexSet::new();
        let visit = f
            .store
            .visit(&ROOT, &mut |id, symlinked| {
                assert!(!symlinked);
                visited.insert(id.clone());
                Ok(ControlFlow::Continue(()))
            })
            .unwrap();
        assert_eq!(
            visit,
            CollectionVisit::Visited {
                count: ids.len() as i32
            }
        );
        assert_eq!(visited, ids.into_iter().cloned().collect::<IndexSet<_>>());
        for id in ids.into_iter().chain([&absent]) {
            let stamp = f.store.stamp(&ROOT, id).unwrap();
            if *id == too_many || *id == absent {
                assert_eq!(stamp, None);
            } else {
                let stamp = stamp.unwrap();
                if *id == marker_link || *id == comment_link {
                    assert!(stamp.value.starts_with("sha256:"));
                }
                assert_eq!(f.store.stamp(&ROOT, id).unwrap(), Some(stamp));
            }
        }
        let read = |id: &DiscussionId| f.store.read(&ROOT, id, None).unwrap();
        assert_eq!(present(read(&f.id)).0.len(), 2);
        assert!(
            !present(read(&large))
                .0
                .into_iter()
                .find(|raw| raw.name == comment(2))
                .unwrap()
                .complete
        );
        assert!(matches!(read(&too_many), EntriesRead::TooMany(result) if result.count == 1_001));
        assert_symlink(read(&marker_link), MARKER_NAME);
        assert_symlink(read(&comment_link), &name);
        assert_eq!(
            present(read(&incomplete))
                .0
                .into_iter()
                .map(|raw| raw.name)
                .collect::<Vec<_>>(),
            [comment(2)]
        );
        assert!(present(read(&empty)).0.is_empty());
        assert!(matches!(read(&absent), EntriesRead::Absent));
    }

    #[test]
    fn a_stamp_changes_on_every_listing_or_stat_change_and_not_otherwise() {
        let f = Fixture::new();
        let dir = f.directory();
        let marker = dir.join(MARKER_NAME);
        let comment = dir.join(comment(2).file_name());
        let before = f.stamp();
        fs::write(&marker, b"marker").unwrap();
        let added = f.stamp();
        assert_ne!(added, before);
        fs::write(&comment, COMMENT_BYTES).unwrap();
        let comment_added = f.stamp();
        assert_ne!(comment_added, added);
        fs::write(&marker, b"marker!").unwrap();
        let appended = f.stamp();
        assert_ne!(appended, comment_added);
        fs::remove_file(comment).unwrap();
        let removed = f.stamp();
        assert_ne!(removed, appended);
        set_mtime(&marker, SystemTime::now() + Duration::from_secs(1));
        let touched = f.stamp();
        assert_ne!(touched, removed);
        assert_eq!(f.stamp(), touched);
    }

    #[test]
    fn a_racy_stamp_is_stored_null_and_re_parsed() {
        let f = Fixture::new();
        let marker = f.directory().join(MARKER_NAME);
        fs::write(&marker, marker_bytes()).unwrap();
        set_mtime(&marker, SystemTime::now() - Duration::from_millis(1_500));
        assert!(f.stamp().racy);
        set_mtime(&marker, SystemTime::now() + Duration::from_secs(3));
        assert!(f.stamp().racy);
    }

    #[test]
    fn a_recent_or_future_directory_timestamp_is_racy_with_aged_children() {
        let f = Fixture::new();
        let directory = f.directory();
        let marker = directory.join(MARKER_NAME);
        fs::write(&marker, b"marker").unwrap();
        let now = SystemTime::now();
        set_mtime(&marker, now - Duration::from_secs(10));
        set_mtime(&directory, now - Duration::from_secs(10));
        assert!(!f.stamp().racy);
        set_mtime(&directory, now - Duration::from_millis(500));
        assert!(f.stamp().racy);
        set_mtime(&directory, now + Duration::from_secs(3));
        assert!(f.stamp().racy);
    }

    #[test]
    fn a_recent_empty_directory_timestamp_is_racy() {
        let f = Fixture::new();
        let directory = f.directory();
        let now = SystemTime::now();
        set_mtime(&directory, now - Duration::from_secs(10));
        assert!(!f.stamp().racy);
        set_mtime(&directory, now - Duration::from_millis(500));
        assert!(f.stamp().racy);
    }

    #[test]
    fn a_symlinked_discussion_stamps_stably() {
        let f = Fixture::new();
        fs::create_dir_all(f.collection()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), f.collection().join(f.id.value())).unwrap();
        let expected = Stamp::new(format!("symlink:{}/", f.id));
        assert_eq!(f.stamp(), expected);
        assert_eq!(f.stamp(), expected);
    }

    #[test]
    fn a_symlinked_comment_stamp_changes_with_the_marker() {
        let f = Fixture::new();
        let directory = f.directory();
        let marker = directory.join(MARKER_NAME);
        let outside = tempfile::NamedTempFile::new().unwrap();
        fs::write(&marker, b"marker").unwrap();
        symlink(outside.path(), directory.join(comment(2).file_name())).unwrap();
        let before = f.stamp();
        fs::write(marker, b"marker!").unwrap();
        let changed = f.stamp();
        assert_ne!(changed.value, before.value);
        assert_eq!(f.stamp(), changed);
    }

    #[test]
    fn an_oversized_recognized_directory_has_no_stamp() {
        let f = Fixture::new();
        let directory = f.directory();
        fs::write(directory.join(MARKER_NAME), b"marker").unwrap();
        overflow(&directory, b"x");
        assert_eq!(f.store.stamp(&ROOT, &f.id).unwrap(), None);
    }

    #[test]
    fn versions_derive_from_the_bytes_read_without_a_second_file_read() {
        let f = Fixture::new();
        let name = comment(2);
        let path = f.directory().join(name.file_name());
        let large: Vec<u8> = (0..600 * 1_024).map(|index| (index % 251) as u8).collect();
        fs::write(&path, &large).unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&reads);
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            observed.fetch_add(1, Ordering::Relaxed);
            read_bounded(path, maximum)
        });
        let only = IndexSet::from([name]);
        let read = || {
            present(store.read(&ROOT, &f.id, Some(&only)).unwrap())
                .0
                .pop()
                .unwrap()
        };
        let mut raw = read();
        let prefix = &large[..MAX_COMMENT_BYTES + 1];
        let hex = base16ct::lower::encode_string(&Sha256::digest(prefix));
        assert_eq!(raw.version.token, format!("sha256:{hex}:{}", large.len()));
        assert_eq!(raw.take(), prefix);
        assert_eq!(reads.load(Ordering::Relaxed), 1);

        fs::write(path, COMMENT_BYTES).unwrap();
        let small = read();
        assert_eq!(
            small.version.token,
            CitationFactory.content_hash(COMMENT_BYTES)
        );
        assert_eq!(reads.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_stable_over_cap_entry_found_on_retry_has_its_size_detail() {
        let f = Fixture::new();
        let directory = f.directory();
        fs::write(directory.join(MARKER_NAME), marker_bytes()).unwrap();
        fs::write(directory.join(comment(2).file_name()), COMMENT_BYTES).unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&reads);
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            if path.file_name().unwrap() != MARKER_NAME
                && observed.fetch_add(1, Ordering::Relaxed) == 0
            {
                fs::write(path, vec![b'x'; maximum + 32])?;
            }
            read_bounded(path, maximum)
        });
        let mut read = store.read(&ROOT, &f.id, None).unwrap();
        assert!(matches!(read, EntriesRead::Present { .. }));
        let assembled = DiscussionAssembly::assemble(&f.id, &mut read, &|_| true, &mut |_| {});
        assert!(matches!(assembled, DiscussionRead::Unreadable(error)
            if error.detail.as_deref() == Some("entry exceeds its size cap")));
        assert_eq!(reads.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn the_narrowed_read_reads_only_what_is_named() {
        let f = Fixture::new();
        let directory = f.directory();
        let wanted = comment(2);
        let unwanted = comment(3).file_name();
        fs::write(directory.join(MARKER_NAME), b"marker").unwrap();
        fs::write(directory.join(wanted.file_name()), COMMENT_BYTES).unwrap();
        fs::write(directory.join(&unwanted), b"\xff").unwrap();
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            assert_ne!(path.file_name().unwrap(), unwanted.as_str());
            read_bounded(path, maximum)
        });
        let selected = IndexSet::from([EntryName::Marker, wanted.clone()]);
        let (entries, count) = present(store.read(&ROOT, &f.id, Some(&selected)).unwrap());
        assert_eq!(
            entries
                .into_iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>(),
            [wanted, EntryName::Marker]
        );
        assert_eq!(count, 2);
    }

    #[test]
    fn a_file_that_changes_identity_during_both_reads_fails_as_retryable_io() {
        let f = Fixture::new();
        let name = comment(2);
        let path = f.directory().join(name.file_name());
        fs::write(&path, COMMENT_BYTES).unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&reads);
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            observed.fetch_add(1, Ordering::Relaxed);
            let bytes = read_bounded(path, maximum)?;
            // The replacement exists before the rename, so it must have a different inode.
            let replacement = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            fs::write(replacement.path(), &bytes)?;
            fs::rename(replacement.path(), path)?;
            Ok(bytes)
        });
        let selected = IndexSet::from([name.clone()]);
        let read = store.read(&ROOT, &f.id, Some(&selected)).unwrap();
        assert!(
            matches!(&read, EntriesRead::Failed { cause } if cause == "entry identity changed while reading"),
            "{read:?}"
        );
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        assert!(
            matches!(store.read_entry(&path, name), Err(EntryReadError::Io(error))
            if error.to_string() == "entry identity changed while reading")
        );
        assert_eq!(reads.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn a_file_that_becomes_a_directory_during_its_read_fails() {
        let f = Fixture::new();
        let name = comment(2);
        fs::write(f.directory().join(name.file_name()), COMMENT_BYTES).unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&reads);
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            observed.fetch_add(1, Ordering::Relaxed);
            let bytes = read_bounded(path, maximum)?;
            fs::remove_file(path)?;
            fs::create_dir(path)?;
            Ok(bytes)
        });
        let read = store
            .read(&ROOT, &f.id, Some(&IndexSet::from([name])))
            .unwrap();
        assert!(
            matches!(read, EntriesRead::Failed { cause } if cause == "entry is not a regular file")
        );
        assert_eq!(reads.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_mode_000_comment_over_the_bound_is_not_opened() {
        let f = Fixture::new();
        let directory = f.directory();
        fs::write(directory.join(MARKER_NAME), marker_bytes()).unwrap();
        overflow(&directory, b"\xff");
        fs::set_permissions(
            directory.join(comment(MAX_COMMENT_ENTRIES + 1).file_name()),
            fs::Permissions::from_mode(0o000),
        )
        .unwrap();
        fs::write(directory.join(".pbpurge.ignored.0123456789abcdef"), b"x").unwrap();
        fs::write(directory.join("unknown.txt"), b"ignored").unwrap();
        let (send, reads) = mpsc::channel();
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            send.send(path.file_name().unwrap().to_owned()).unwrap();
            read_bounded(path, maximum)
        });
        let read = store.read(&ROOT, &f.id, None).unwrap();
        assert!(
            matches!(read, EntriesRead::TooMany(result) if result.count == 1_001
            && result.marker.as_ref().is_some_and(|entry| entry.name == EntryName::Marker))
        );
        assert_eq!(reads.try_iter().collect::<Vec<_>>(), [MARKER_NAME]);
    }

    #[test]
    fn a_symlinked_discussions_directory_is_refused() {
        let f = Fixture::new();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(f.collection().parent().unwrap()).unwrap();
        symlink(outside.path(), f.collection()).unwrap();
        assert_symlink(f.read(), ".plainbase/discussions");
        assert_eq!(
            f.store
                .visit(&ROOT, &mut |_, _| panic!("visited a refused collection"))
                .unwrap(),
            CollectionVisit::Symlinked
        );
    }

    #[test]
    fn a_symlinked_discussion_directory_is_reported_and_listed() {
        let f = Fixture::new();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(f.collection()).unwrap();
        symlink(outside.path(), f.collection().join(f.id.value())).unwrap();
        assert_symlink(f.read(), &format!("{}/", f.id));
        let mut found = Vec::new();
        let result = f
            .store
            .visit(&ROOT, &mut |id, link| {
                found.push((id.clone(), link));
                Ok(ControlFlow::Continue(()))
            })
            .unwrap();
        assert_eq!(result, CollectionVisit::Visited { count: 1 });
        assert_eq!(found, [(f.id, true)]);
    }

    #[test]
    fn a_marker_symlink_is_refused_on_normal_and_over_limit_reads() {
        let f = Fixture::new();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let directory = f.directory();
        symlink(outside.path(), directory.join(MARKER_NAME)).unwrap();
        assert_symlink(f.read(), MARKER_NAME);
        overflow(&directory, COMMENT_BYTES);
        assert_symlink(f.read(), MARKER_NAME);
    }

    #[test]
    fn a_live_read_failure_is_failed() {
        let f = Fixture::new();
        fs::write(f.directory().join(MARKER_NAME), b"marker").unwrap();
        let store = f
            .store
            .with_read_entry_bytes(|_, _| Err(io::Error::other("read fault")));
        let read = store
            .read(&ROOT, &f.id, Some(&IndexSet::from([EntryName::Marker])))
            .unwrap();
        assert!(matches!(read, EntriesRead::Failed { cause } if cause == "read fault"));
    }

    #[test]
    fn a_vanished_root_throws_root_unavailable() {
        let f = Fixture::new();
        let (send, marked) = mpsc::channel();
        let store = f
            .store
            .with_on_root_unavailable(move |root| send.send(root.clone()).unwrap());
        f.root.close().unwrap();
        assert!(
            matches!(store.visit(&ROOT, &mut |_, _| panic!("visited a vanished root")),
            Err(RootStoreError::Unavailable(error)) if error.root == ROOT && error.reason == UnavailableCause::Vanished)
        );
        assert_eq!(marked.try_recv().unwrap(), ROOT);
    }

    #[test]
    fn a_root_lost_mid_read_throws_root_unavailable() {
        let f = Fixture::new();
        fs::write(f.directory().join(MARKER_NAME), b"marker").unwrap();
        let root = f.root.path().to_owned();
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            let bytes = read_bounded(path, maximum)?;
            fs::remove_dir_all(&root)?;
            Ok(bytes)
        });
        assert!(
            matches!(store.read(&ROOT, &f.id, Some(&IndexSet::from([EntryName::Marker]))),
            Err(RootStoreError::Unavailable(error)) if error.root == ROOT && error.reason == UnavailableCause::Vanished)
        );
    }

    #[test]
    fn an_unknown_root_name_is_a_programming_error() {
        let f = Fixture::new();
        let other = RootName::require("other").unwrap();
        let error = f
            .store
            .visit(&other, &mut |_, _| panic!("visited an unknown root"))
            .unwrap_err();
        assert!(
            matches!(error, RootStoreError::Other(error) if error.is::<UnknownDiscussionRoot>()
            && error.to_string() == "unknown root: other")
        );
    }

    #[test]
    fn vanished_root_throws_root_unavailable() {
        let f = Fixture::new();
        f.root.close().unwrap();
        assert!(
            matches!(f.store.read(&ROOT, &f.id, None), Err(RootStoreError::Unavailable(error))
            if error.root == ROOT && error.reason == UnavailableCause::Vanished)
        );
    }

    #[test]
    fn stamp_and_visit_agree_with_a_full_read() {
        let f = Fixture::new();
        let [
            large,
            incomplete,
            marker_link,
            comment_link,
            too_many,
            absent,
        ] = [10, 11, 12, 13, 14, 15].map(id);
        let ids = [&large, &incomplete, &marker_link, &comment_link, &too_many];
        let dir = |id: &DiscussionId| f.collection().join(id.value());
        for id in ids {
            fs::create_dir_all(dir(id)).unwrap();
        }
        let name = comment(2).file_name();
        let outside = tempfile::NamedTempFile::new().unwrap();
        fs::write(outside.path(), COMMENT_BYTES).unwrap();
        fs::write(dir(&large).join(MARKER_NAME), COMMENT_BYTES).unwrap();
        fs::write(dir(&large).join(&name), vec![b'a'; 600 * 1024]).unwrap();
        symlink(outside.path(), dir(&marker_link).join(MARKER_NAME)).unwrap();
        let marker = dir(&comment_link).join(MARKER_NAME);
        fs::write(&marker, COMMENT_BYTES).unwrap();
        symlink(outside.path(), dir(&comment_link).join(&name)).unwrap();
        let before = f.store.stamp(&ROOT, &comment_link).unwrap().unwrap();
        fs::write(marker, [COMMENT_BYTES, b"\x01"].concat()).unwrap();
        let after = f.store.stamp(&ROOT, &comment_link).unwrap().unwrap();
        assert_ne!(before.value, after.value);
        assert_eq!(f.store.stamp(&ROOT, &comment_link).unwrap(), Some(after));
        fs::write(dir(&too_many).join(MARKER_NAME), COMMENT_BYTES).unwrap();
        overflow(&dir(&too_many), b"a");

        let mut visited = IndexSet::new();
        let visit = f
            .store
            .visit(&ROOT, &mut |id, _| {
                visited.insert(id.clone());
                Ok(ControlFlow::Continue(()))
            })
            .unwrap();
        assert_eq!(
            visit,
            CollectionVisit::Visited {
                count: ids.len() as i32
            }
        );
        assert_eq!(visited, ids.into_iter().cloned().collect::<IndexSet<_>>());
        for id in ids {
            assert_eq!(f.store.stamp(&ROOT, id).unwrap().is_some(), *id != too_many);
        }
        assert_eq!(f.store.stamp(&ROOT, &absent).unwrap(), None);
        let read = |id: &DiscussionId| f.store.read(&ROOT, id, None).unwrap();
        assert!(matches!(read(&absent), EntriesRead::Absent));
        assert!(matches!(read(&large), EntriesRead::Present { .. }));
        assert!(matches!(
            DiscussionAssembly::assemble(
                &incomplete,
                &mut read(&incomplete),
                &|_| true,
                &mut |_| {}
            ),
            DiscussionRead::Incomplete { .. }
        ));
        assert_symlink(read(&marker_link), MARKER_NAME);
        assert_symlink(read(&comment_link), &name);
        assert!(matches!(read(&too_many), EntriesRead::TooMany(_)));
    }

    #[test]
    fn a_transient_child_changes_the_aged_directory_stamp() {
        let f = Fixture::new();
        let directory = f.directory();
        let marker = directory.join(MARKER_NAME);
        fs::write(&marker, COMMENT_BYTES).unwrap();
        let now = SystemTime::now();
        let aged = now - Duration::from_secs(10);
        set_mtime(&marker, aged);
        set_mtime(&directory, aged);
        let before = f.stamp();
        assert!(!before.racy);
        let transient = directory.join(comment(2).file_name());
        fs::write(&transient, COMMENT_BYTES).unwrap();
        set_mtime(&transient, aged);
        assert_eq!(fs::read(&transient).unwrap(), COMMENT_BYTES);
        fs::remove_file(transient).unwrap();
        set_mtime(&directory, now - Duration::from_millis(500));
        let after = f.stamp();
        assert_ne!(before.value, after.value);
        assert!(after.racy);
    }

    #[test]
    fn visit_stops_with_the_count_or_the_visitor_io() {
        let f = Fixture::new();
        f.directory();
        fs::create_dir(f.collection().join(id(2).value())).unwrap();
        let mut calls = 0;
        let result = f
            .store
            .visit(&ROOT, &mut |_, _| {
                calls += 1;
                Ok(ControlFlow::Break(()))
            })
            .unwrap();
        assert_eq!(result, CollectionVisit::Visited { count: 1 });
        assert_eq!(calls, 1);

        let mut calls = 0;
        let result = f
            .store
            .visit(&ROOT, &mut |_, _| {
                calls += 1;
                Err(io::Error::from_raw_os_error(libc::EIO))
            })
            .unwrap();
        assert_eq!(
            result,
            CollectionVisit::Failed {
                cause: message(&io::Error::from_raw_os_error(libc::EIO))
            }
        );
        assert_eq!(calls, 1);
    }

    #[test]
    fn visitor_io_rechecks_root_loss_but_a_visit_break_does_not() {
        let f = Fixture::new();
        f.directory();
        let result = f
            .store
            .visit(&ROOT, &mut |_, _| {
                fs::remove_dir_all(f.root.path())?;
                Ok(ControlFlow::Break(()))
            })
            .unwrap();
        assert_eq!(result, CollectionVisit::Visited { count: 1 });
        f.directory();
        let result = f.store.visit(&ROOT, &mut |_, _| {
            fs::remove_dir_all(f.root.path())?;
            Err(io::Error::other("visitor fault"))
        });
        assert!(matches!(result, Err(RootStoreError::Unavailable(error))
            if error.root == ROOT && error.reason == UnavailableCause::Vanished));
    }

    #[test]
    fn listing_and_known_read_have_distinct_selection_and_symlink_precedence() {
        let f = Fixture::new();
        let directory = f.directory();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let low = comment(1);
        let high = comment(2);
        let marker = directory.join(MARKER_NAME);
        fs::write(&marker, b"marker").unwrap();
        fs::write(directory.join(high.file_name()), COMMENT_BYTES).unwrap();
        fs::write(directory.join(low.file_name()), COMMENT_BYTES).unwrap();
        let listing = f.store.list_entries(&ROOT, &f.id).unwrap();
        assert!(
            matches!(listing, EntryListing::Present(list) if list.marker_present && list.comment_count == 2
            && list.comments.iter().map(Comment::file_name).eq([low.file_name(), high.file_name()]))
        );

        fs::remove_file(directory.join(low.file_name())).unwrap();
        fs::remove_file(&marker).unwrap();
        symlink(outside.path(), &marker).unwrap();
        symlink(outside.path(), directory.join(low.file_name())).unwrap();
        assert_eq!(
            f.store.list_entries(&ROOT, &f.id).unwrap(),
            EntryListing::Symlinked {
                entry: MARKER_NAME.into()
            }
        );
        assert_symlink(f.read(), &low.file_name());
        let (read, count) = present(f.store.read_known_entry(&ROOT, &f.id, &high).unwrap());
        assert_eq!(count, 1);
        assert_eq!(read[0].name, high);
        let (entries, count) =
            present(f.store.read_known_entry(&ROOT, &f.id, &comment(3)).unwrap());
        assert!(entries.is_empty());
        assert_eq!(count, 0);
        assert_symlink(
            f.store.read_known_entry(&ROOT, &f.id, &low).unwrap(),
            &low.file_name(),
        );
    }

    #[test]
    fn overflow_ignores_comment_links_unless_their_names_were_selected() {
        let f = Fixture::new();
        let directory = f.directory();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let link = comment(MAX_COMMENT_ENTRIES + 2);
        symlink(outside.path(), directory.join(link.file_name())).unwrap();
        overflow(&directory, b"x");
        assert!(
            matches!(f.read(), EntriesRead::TooMany(result) if result.count == 1_001 && result.marker.is_none())
        );
        assert_eq!(
            f.store.list_entries(&ROOT, &f.id).unwrap(),
            EntryListing::TooMany { count: 1_001 }
        );
        let only = IndexSet::from([link.clone()]);
        assert_symlink(
            f.store.read(&ROOT, &f.id, Some(&only)).unwrap(),
            &link.file_name(),
        );
    }

    #[test]
    fn a_link_introduced_after_scan_wins_over_the_byte_read_error() {
        let f = Fixture::new();
        let path = f.directory().join(MARKER_NAME);
        fs::write(&path, b"marker").unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        fs::write(outside.path(), b"outside").unwrap();
        let target = outside.path().to_owned();
        let store = f.store.with_read_entry_bytes(move |path, maximum| {
            fs::remove_file(path)?;
            symlink(&target, path)?;
            read_bounded(path, maximum)
        });
        assert_symlink(store.read(&ROOT, &f.id, None).unwrap(), MARKER_NAME);
        assert_eq!(fs::read(outside.path()).unwrap(), b"outside");
    }

    #[test]
    fn scan_hooks_run_before_classification_and_ignore_noncanonical_names() {
        let f = Fixture::new();
        let directory = f.directory();
        let noncanonical = OsString::from_vec(b"discussion.m\xffd".to_vec());
        assert!(parsed_entry_name(Path::new(&noncanonical)).is_none());
        // Linux filesystems accept invalid UTF-8 names. APFS can reject them at creation.
        #[cfg(target_os = "linux")]
        fs::write(directory.join(noncanonical), b"ignored").unwrap();
        fs::write(
            directory.join(comment(2).file_name().to_uppercase()),
            b"ignored",
        )
        .unwrap();
        fs::create_dir(f.collection().join(id(15).value().to_uppercase())).unwrap();
        let marker = directory.join(MARKER_NAME);
        fs::write(&marker, b"marker").unwrap();
        let (send, scanned) = mpsc::channel();
        let store = f.store.with_on_entry_name_scanned(move |name| {
            send.send(name.clone()).unwrap();
            fs::remove_file(&marker)
        });
        assert_eq!(
            store.list_entries(&ROOT, &f.id).unwrap(),
            EntryListing::Present(Present {
                marker_present: false,
                comments: Vec::new(),
                comment_count: 0
            })
        );
        assert_eq!(scanned.try_iter().collect::<Vec<_>>(), [EntryName::Marker]);
        let mut found = Vec::new();
        let visit = store
            .visit(&ROOT, &mut |id, link| {
                found.push((id.clone(), link));
                Ok(ControlFlow::Continue(()))
            })
            .unwrap();
        assert_eq!(visit, CollectionVisit::Visited { count: 1 });
        assert_eq!(found, [(f.id, false)]);
    }

    #[test]
    fn stamp_framing_matches_the_jvm() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-reads/stamp.tsv"
        ));
        assert_eq!(corpus.lines().count(), 3);
        for line in corpus.lines() {
            let mut fields = line.split('\t');
            let case = fields.next().unwrap();
            let expected = fields.next().unwrap();
            let size = fields.next().unwrap().parse().unwrap();
            let modified = fields.next().unwrap().parse().unwrap();
            let dev = fields.next().unwrap().parse::<i64>().unwrap() as u64;
            let ino = fields.next().unwrap().parse::<i64>().unwrap() as u64;
            let entries: Vec<_> = fields
                .map(|entry| {
                    let mut fields = entry.split(':');
                    let name = fields.next().unwrap().to_owned();
                    let kind = fields.next().unwrap();
                    let size = fields.next().unwrap().parse().unwrap();
                    let modified_nanos = fields.next().unwrap().parse().unwrap();
                    let dev = fields.next().unwrap().parse::<i64>().unwrap() as u64;
                    let ino = fields.next().unwrap().parse::<i64>().unwrap() as u64;
                    assert_eq!(fields.next(), None);
                    let file_key = if kind == "symlink" {
                        String::new()
                    } else {
                        stamp_file_key((dev, ino))
                    };
                    StampedEntry {
                        name,
                        kind,
                        size,
                        modified_nanos,
                        file_key,
                    }
                })
                .collect();
            let stamp =
                stamp_directory_snapshot(size, modified, &stamp_file_key((dev, ino)), &entries);
            assert_eq!(stamp.value, expected, "{case}");
            assert!(!stamp.racy, "{case}");
        }
    }

    #[test]
    fn a_recent_or_future_child_stamp_is_racy_with_an_aged_directory() {
        let f = Fixture::new();
        let directory = f.directory();
        let marker = directory.join(MARKER_NAME);
        fs::write(&marker, b"marker").unwrap();
        let now = SystemTime::now();
        set_mtime(&directory, now - Duration::from_secs(10));
        set_mtime(&marker, now - Duration::from_millis(1_500));
        assert!(f.stamp().racy);
        set_mtime(&marker, now + Duration::from_secs(3));
        assert!(f.stamp().racy);
    }
}
