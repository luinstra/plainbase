//! The discussion store for local roots: comment entries, stamps and tombstones in each root's
//! discussion collection.

use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::ControlFlow;
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::discussion::{
    BootTombstone, COLLECTION_DIR, CollectionVisit, DiscussionId, DiscussionStore, EntriesRead,
    EntryListing, EntryName, EntryPath, EntryPut, EntryVersion, Failed, MARKER_NAME,
    MAX_COMMENT_ENTRIES, Present, RESERVED_COLLECTION_ROOT, RawEntry, Refused, Stamp, StoreWrite,
    Symlinked, Tombstone, TooMany, Written,
};
use plainbase_domain::root::{RootName, UnavailableCause};
use plainbase_domain::service::{CitationFactory, RootStoreError, RootUnavailable};
use rustix::fs::{CWD, Mode, OFlags, RenameFlags, renameat_with};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::{
    FileAtomics, RealFileAtomics, absolute_normalized, close_file, root_is_traversable,
    with_directory_stream,
};

type RootProbe = Box<dyn Fn(&Path) -> bool + Send + Sync>;
type RootLossCallback = Box<dyn Fn(&RootName) + Send + Sync>;
type EntryByteReader = Box<dyn Fn(&Path, usize) -> io::Result<Vec<u8>> + Send + Sync>;
type EntryScanCallback = Box<dyn Fn(&EntryName) -> io::Result<()> + Send + Sync>;
type PathAction = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;
type EntryHasher = Box<dyn Fn(&Path, usize) -> io::Result<EntryVersion> + Send + Sync>;
type DirectoryAttributes = Box<dyn Fn(&Path) -> io::Result<Metadata> + Send + Sync>;
type ExclusiveRename = Box<dyn Fn(&Path, &Path) -> Result<(), Errno> + Send + Sync>;
type TempSuffix = Box<dyn Fn() -> String + Send + Sync>;

const RACY_STAMP_WINDOW_MILLIS: i128 = 2_000;
const TEMP_PREFIX: &str = ".pbtmp.";
const TEMP_EXTENSION: &str = ".tmp";
const TOMBSTONE_PREFIX: &str = ".pbpurge.";

/// Local filesystem adapter for the reserved per-root discussion collection.
pub struct LocalDiscussionStore {
    roots: IndexMap<RootName, PathBuf>,
    probe_root: RootProbe,
    on_root_unavailable: RootLossCallback,
    read_entry_bytes: EntryByteReader,
    on_entry_name_scanned: EntryScanCallback,
    atomics: Arc<dyn FileAtomics>,
    rename_no_replace: ExclusiveRename,
    delete: PathAction,
    hash_file: EntryHasher,
    read_created_directory_attributes: DirectoryAttributes,
    temp_suffix: Option<TempSuffix>,
    on_temp_path: Option<PathAction>,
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
                // An empty path means the working directory when it is made absolute.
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
            atomics: Arc::new(RealFileAtomics),
            rename_no_replace: Box::new(|source, target| {
                renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE)
            }),
            delete: Box::new(delete_path),
            hash_file: Box::new(capped_sha256),
            read_created_directory_attributes: Box::new(|path| {
                fs::symlink_metadata(path).map_err(|error| path_error(path, error))
            }),
            temp_suffix: None,
            on_temp_path: None,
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

    /// Supplies the filesystem-dependent link and move primitives.
    pub fn with_atomics(mut self, atomics: Arc<dyn FileAtomics>) -> Self {
        self.atomics = atomics;
        self
    }

    /// Supplies the removal operation used by write cleanup.
    pub fn with_delete(
        mut self,
        delete: impl Fn(&Path) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.delete = Box::new(delete);
        self
    }

    /// Supplies the capped on-disk version check used to guard writes and cleanup.
    pub fn with_hash_file(
        mut self,
        hash: impl Fn(&Path, usize) -> io::Result<EntryVersion> + Send + Sync + 'static,
    ) -> Self {
        self.hash_file = Box::new(hash);
        self
    }

    /// Supplies the no-follow identity snapshot taken immediately after creating an ID directory.
    pub fn with_read_created_directory_attributes(
        mut self,
        read: impl Fn(&Path) -> io::Result<Metadata> + Send + Sync + 'static,
    ) -> Self {
        self.read_created_directory_attributes = Box::new(read);
        self
    }

    /// Supplies a deterministic suffix in place of the random hex for write temporaries.
    pub fn with_temp_suffix(mut self, suffix: impl Fn() -> String + Send + Sync + 'static) -> Self {
        self.temp_suffix = Some(Box::new(suffix));
        self
    }

    /// Observes a temporary path just before the exclusive open.
    pub fn with_on_temp_path(
        mut self,
        callback: impl Fn(&Path) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.on_temp_path = Some(Box::new(callback));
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

    /// Creates entry files exclusively, publishing a new discussion's marker after its comments.
    /// The caller owns synchronization across a discussion mutation and its publication.
    pub fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        self.rooted(root, is_root_ambiguous, |base| {
            let mut names = IndexSet::new();
            if puts.is_empty() || puts.iter().any(|put| !names.insert(&put.name)) {
                return Ok(StoreWrite::Refused(Refused {
                    reason: "invalid entry".to_owned(),
                }));
            }
            if puts.iter().any(|put| put.bytes.len() > put.name.cap()) {
                return Ok(write_failed("entry exceeds its size cap"));
            }
            let marker_put = names.contains(&EntryName::Marker);
            match self.create_in_root(root, base, id, puts, marker_put) {
                Err(RootStoreError::Io(error)) => Ok(write_failed(message(&error))),
                outcome => outcome,
            }
        })
    }

    /// Atomically replaces an entry if its identity and version still match before publication.
    /// The caller owns synchronization across the mutation and its publication.
    pub fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.rooted(root, is_root_ambiguous, |base| {
            if bytes.len() > entry.name.cap() {
                return Ok(write_failed("replacement exceeds entry cap"));
            }
            self.write_existing(root, base, entry, version, |directory, path, before| {
                self.replace_target(directory, path, &entry.name, version, bytes, before)
            })
        })
    }

    /// Moves a version-matched entry to a tombstone for later restore or discard.
    /// The caller owns synchronization across the mutation and its publication.
    pub fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.rooted(root, is_root_ambiguous, |base| {
            self.write_existing(root, base, entry, version, |directory, path, _| {
                self.purge_target(directory, path, entry, version)
            })
        })
    }

    fn write_existing(
        &self,
        root: &RootName,
        base: &Path,
        entry: &EntryPath,
        expected: &EntryVersion,
        write: impl FnOnce(&Path, &Path, &Metadata) -> Result<StoreWrite, RootStoreError>,
    ) -> Result<StoreWrite, RootStoreError> {
        let outcome = (|| {
            let (directory, path) = match existing_entry(base, entry).map_err(RootStoreError::Io)? {
                ExistingEntry::Missing => return Ok(StoreWrite::Missing),
                ExistingEntry::Refused { name, reason } => {
                    return Ok(refuse_write(root, &name, reason));
                }
                ExistingEntry::Ready { directory, path } => (directory, path),
            };
            let before = fs::symlink_metadata(&path)
                .map_err(|error| RootStoreError::Io(path_error(&path, error)))?;
            if before.is_symlink() {
                return Ok(refuse_write(root, &entry.name.file_name(), "symlink"));
            }
            if !before.is_file() {
                return Ok(StoreWrite::Missing);
            }
            let current = (self.hash_file)(&path, entry.name.cap()).map_err(RootStoreError::Io)?;
            if current != *expected {
                return Ok(StoreWrite::Mismatch {
                    current: Some(current),
                });
            }
            write(&directory, &path, &before)
        })();
        match outcome {
            Err(RootStoreError::Io(error)) => Ok(write_failed(message(&error))),
            outcome => outcome,
        }
    }

    fn replace_target(
        &self,
        directory: &Path,
        path: &Path,
        name: &EntryName,
        expected: &EntryVersion,
        bytes: &[u8],
        before: &Metadata,
    ) -> Result<StoreWrite, RootStoreError> {
        let temp = self.temporary_path(directory)?;
        // Only a successful exclusive open makes this temp ours to delete.
        let file = self.open_temporary(&temp).map_err(RootStoreError::Io)?;
        let mut temp_needs_delete = true;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            write_bytes(file, bytes)?;
            let NodeSnapshot::Regular(after) = inspect(path)? else {
                return Ok(StoreWrite::Mismatch { current: None });
            };
            // An in-place edit can preserve the inode, length and mtime. Read the bytes again
            // and check identity once more because an editor can replace the file during hashing.
            let rechecked = (self.hash_file)(path, name.cap())?;
            if !same_identity(before, &after) || rechecked != *expected {
                return Ok(StoreWrite::Mismatch {
                    current: Some(rechecked),
                });
            }
            match inspect(path)? {
                NodeSnapshot::Regular(latest) if same_identity(before, &latest) => {}
                NodeSnapshot::Regular(_) => {
                    let latest = (self.hash_file)(path, name.cap())?;
                    return Ok(StoreWrite::Mismatch {
                        current: Some(latest),
                    });
                }
                _ => return Ok(StoreWrite::Mismatch { current: None }),
            }
            match self.atomics.atomic_move(&temp, path) {
                Ok(()) => {
                    temp_needs_delete = false;
                    Ok(StoreWrite::Written(Written {
                        versions: IndexMap::from([(
                            name.clone(),
                            content_version(bytes, name.cap()),
                        )]),
                        tombstone: None,
                    }))
                }
                // Copying would expose partial replacement bytes to readers.
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    Ok(write_failed("atomic move is unavailable"))
                }
                Err(error) => Err(move_error(&temp, path, error)),
            }
        }));
        // A failed cleanup takes precedence over the write outcome, even a mismatch.
        if temp_needs_delete {
            self.delete_if_present(&temp).map_err(RootStoreError::Io)?;
        }
        match outcome {
            Ok(result) => result.map_err(RootStoreError::Io),
            Err(payload) => resume_unwind(payload),
        }
    }

    fn purge_target(
        &self,
        directory: &Path,
        path: &Path,
        entry: &EntryPath,
        expected: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        let cap = entry.name.cap();
        let tombstone_name = format!(
            "{TOMBSTONE_PREFIX}{}.{}",
            entry.name.file_name(),
            random_hex()?
        );
        let tombstone = directory.join(&tombstone_name);
        if !matches!(
            inspect(&tombstone).map_err(RootStoreError::Io)?,
            NodeSnapshot::Missing
        ) {
            return Ok(write_failed("purge tombstone name already exists"));
        }
        self.move_entry_no_replace(path, &tombstone)
            .map_err(RootStoreError::Io)?;

        // The path can change between the first hash and the move. Verify what was moved,
        // and attempt rollback on a hash failure or unwind while the entry is parked.
        let checked = match catch_unwind(AssertUnwindSafe(|| (self.hash_file)(&tombstone, cap))) {
            Ok(result) => result.map_err(|error| message(&error)),
            Err(payload) => Err(payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("a panic without a message")
                .to_owned()),
        };
        if matches!(&checked, Ok(version) if version == expected) {
            return Ok(StoreWrite::Written(Written {
                versions: IndexMap::new(),
                tombstone: Some(Tombstone {
                    entry: entry.clone(),
                    file_name: tombstone_name,
                }),
            }));
        }

        let restored = self.move_back(&tombstone, path);
        Ok(match (checked, restored) {
            (Ok(current), true) => StoreWrite::Mismatch {
                current: Some(current),
            },
            (Ok(_), false) => StoreWrite::Failed(Failed {
                cause: "purge version changed and tombstone could not be restored".to_owned(),
                residual: true,
            }),
            (Err(cause), true) => write_failed(cause),
            (Err(mut cause), false) => {
                cause.push_str("; tombstone could not be restored");
                StoreWrite::Failed(Failed {
                    cause,
                    residual: true,
                })
            }
        })
    }

    fn move_entry_no_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
        let result = match (self.rename_no_replace)(source, target) {
            Err(Errno::INVAL | Errno::NOTSUP | Errno::NOSYS | Errno::PERM) => {
                // EINVAL, ENOTSUP and ENOSYS can mean NOREPLACE is unavailable. Older seccomp
                // profiles can return EPERM for renameat2. If the rename itself is forbidden,
                // plain rename also returns EPERM with the same error text.
                // This lstat-then-rename fallback can overwrite a target recreated between those
                // operations. With NOREPLACE, the rename never overwrites a recreated target.
                match inspect(target) {
                    Ok(NodeSnapshot::Missing) | Err(_) => fs::rename(source, target),
                    Ok(_) => Err(Errno::EXIST.into()),
                }
            }
            result => result.map_err(io::Error::from),
        };
        result.map_err(|error| match error.raw_os_error() {
            Some(libc::EEXIST) => path_only_error(target, error),
            Some(libc::ENOENT)
                if fs::symlink_metadata(source)
                    .is_err_and(|error| error.raw_os_error() == Some(libc::ENOENT)) =>
            {
                path_only_error(source, error)
            }
            _ => move_error(source, target, error),
        })
    }

    #[must_use]
    fn move_back(&self, source: &Path, target: &Path) -> bool {
        self.move_entry_no_replace(source, target).is_ok()
    }

    fn create_in_root(
        &self,
        root: &RootName,
        base: &Path,
        id: &DiscussionId,
        mut puts: Vec<EntryPut>,
        marker_put: bool,
    ) -> Result<StoreWrite, RootStoreError> {
        let collection =
            match collection_directories(base, marker_put).map_err(RootStoreError::Io)? {
                DirectoryWalk::Refused(name) => return Ok(refuse_write(root, &name, "symlink")),
                DirectoryWalk::NotDirectory => {
                    return Ok(refuse_write(
                        root,
                        RESERVED_COLLECTION_ROOT,
                        "not a directory",
                    ));
                }
                DirectoryWalk::Absent if marker_put => {
                    return Ok(write_failed("collection directory is missing"));
                }
                DirectoryWalk::Absent => return Ok(StoreWrite::Missing),
                DirectoryWalk::Ready(path) => path,
            };
        let id_name = id.value();
        let id_path = collection.join(&id_name);
        let created_directory = match self
            .ensure_id_directory(root, &id_name, &id_path, marker_put)
            .map_err(RootStoreError::Io)?
        {
            IdDirectorySetup::Ready(attributes) => attributes,
            IdDirectorySetup::Finished(outcome) => return Ok(outcome),
        };

        // Keep the caller's comment order. Linking the marker last keeps a partial create unpublished.
        puts.sort_by_key(|put| put.name == EntryName::Marker);
        let mut created = Vec::new();
        let mut versions = IndexMap::new();
        let mut residual = false;
        let mut failure = None;
        for EntryPut { name, bytes } in puts {
            let target = id_path.join(name.file_name());
            let temp = self.temporary_path(&id_path)?;
            let file = match self.open_temporary(&temp) {
                Ok(file) => file,
                Err(error) => {
                    failure = Some(message(&error));
                    break;
                }
            };
            let outcome = (|| {
                write_bytes(file, &bytes)?;
                let identity =
                    fs::symlink_metadata(&temp).map_err(|error| path_error(&temp, error))?;
                let version = content_version(&bytes, name.cap());
                let link = self.atomics.create_link(&target, &temp);
                let entry = CreatedFile {
                    path: target,
                    name,
                    identity,
                    version,
                };
                match link {
                    Ok(()) => {
                        versions.insert(entry.name.clone(), entry.version.clone());
                        created.push(entry);
                        Ok(())
                    }
                    Err(error) => {
                        let error = link_error(&entry.path, &temp, error);
                        // A collision belongs to someone else. Other link failures may have
                        // installed our entry before reporting an error.
                        if error.kind() != io::ErrorKind::AlreadyExists {
                            match self.created_file_ownership(&entry) {
                                Ok(CreatedFileOwnership::Owned) => created.push(entry),
                                Ok(CreatedFileOwnership::Missing) => {}
                                Ok(CreatedFileOwnership::Changed) | Err(_) => residual = true,
                            }
                        }
                        Err(error)
                    }
                }
            })();
            // Clean up only after a successful exclusive open. Later put failures take precedence
            // over temp cleanup errors, and a cleanup error by itself still lets the puts finish.
            if let Err(error) = self.delete_if_present(&temp) {
                residual = true;
                failure.get_or_insert_with(|| message(&error));
            }
            if let Err(error) = outcome {
                failure = Some(message(&error));
                break;
            }
        }
        Ok(match failure {
            Some(cause) => self.rollback_create(
                &id_path,
                &id_name,
                created_directory.as_ref(),
                created,
                cause,
                residual,
            ),
            None => StoreWrite::Written(Written {
                versions,
                tombstone: None,
            }),
        })
    }

    fn ensure_id_directory(
        &self,
        root: &RootName,
        id_name: &str,
        path: &Path,
        create_id: bool,
    ) -> io::Result<IdDirectorySetup> {
        let outcome = match inspect(path)? {
            NodeSnapshot::Missing if create_id => match fs::create_dir(path) {
                Ok(()) => {
                    return Ok(match (self.read_created_directory_attributes)(path) {
                        Ok(attributes) => IdDirectorySetup::Ready(Some(attributes)),
                        // Creation succeeded, but without its identity cleanup cannot own it.
                        Err(error) => IdDirectorySetup::Finished(StoreWrite::Failed(Failed {
                            cause: message(&error),
                            residual: true,
                        })),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if matches!(inspect(path)?, NodeSnapshot::Directory(_)) {
                        StoreWrite::Exists
                    } else {
                        refuse_write(root, id_name, "not a directory")
                    }
                }
                Err(error) => return Err(path_error(path, error)),
            },
            NodeSnapshot::Missing => StoreWrite::Missing,
            NodeSnapshot::Symlink => refuse_write(root, id_name, "symlink"),
            NodeSnapshot::Directory(_) if create_id => StoreWrite::Exists,
            NodeSnapshot::Directory(_) => return Ok(IdDirectorySetup::Ready(None)),
            _ => refuse_write(root, id_name, "not a directory"),
        };
        Ok(IdDirectorySetup::Finished(outcome))
    }

    fn created_file_ownership(&self, entry: &CreatedFile) -> io::Result<CreatedFileOwnership> {
        let before = inspect(&entry.path)?;
        if matches!(before, NodeSnapshot::Missing) {
            return Ok(CreatedFileOwnership::Missing);
        }
        let matches_created = |snapshot| {
            matches!(snapshot, NodeSnapshot::Regular(attributes)
                if same_identity(&entry.identity, &attributes))
        };
        // Even identical bytes can belong to a replacement. Recheck the identity after hashing
        // too, since an editor can replace the file while the hash is being read.
        if matches_created(before)
            && (self.hash_file)(&entry.path, entry.name.cap())? == entry.version
            && matches_created(inspect(&entry.path)?)
        {
            Ok(CreatedFileOwnership::Owned)
        } else {
            Ok(CreatedFileOwnership::Changed)
        }
    }

    fn rollback_create(
        &self,
        id_path: &Path,
        id_name: &str,
        created_directory: Option<&Metadata>,
        created: Vec<CreatedFile>,
        cause: String,
        residual: bool,
    ) -> StoreWrite {
        let mut failure = Failed { cause, residual };
        // Unpublish the marker before removing any comments that it made visible.
        for entry in created.into_iter().rev() {
            let cleanup = match self.created_file_ownership(&entry) {
                Ok(CreatedFileOwnership::Owned) => self.delete_if_present(&entry.path),
                Ok(CreatedFileOwnership::Missing) => Ok(()),
                Ok(CreatedFileOwnership::Changed) => {
                    append_rollback_failure(
                        &mut failure,
                        format_args!("rollback left changed entry {}", entry.name.file_name()),
                    );
                    continue;
                }
                Err(error) => Err(error),
            };
            if let Err(error) = cleanup {
                append_rollback_failure(
                    &mut failure,
                    format_args!("rollback: {}", message(&error)),
                );
            }
        }
        if let Some(identity) = created_directory {
            match self.rollback_created_directory(id_path, identity) {
                Ok(true) => append_rollback_failure(
                    &mut failure,
                    format_args!("rollback left changed directory {id_name}"),
                ),
                Ok(false) => {}
                Err(error) => append_rollback_failure(
                    &mut failure,
                    format_args!("rollback directory: {}", message(&error)),
                ),
            }
        }
        StoreWrite::Failed(failure)
    }

    fn rollback_created_directory(&self, path: &Path, identity: &Metadata) -> io::Result<bool> {
        match inspect(path)? {
            NodeSnapshot::Missing => {}
            NodeSnapshot::Directory(current) if same_file_identity(identity, &current) => {
                // Our writes changed size and mtime, and foreign children must stay in place.
                if !directory_has_entries(path)? {
                    self.delete_if_present(path)?;
                }
            }
            _ => return Ok(true),
        }
        Ok(false)
    }

    fn temporary_path(&self, parent: &Path) -> Result<PathBuf, RootStoreError> {
        let suffix = match &self.temp_suffix {
            Some(suffix) => suffix(),
            None => random_hex()?,
        };
        Ok(parent.join(format!("{TEMP_PREFIX}{suffix}{TEMP_EXTENSION}")))
    }

    fn open_temporary(&self, path: &Path) -> io::Result<File> {
        if let Some(callback) = &self.on_temp_path {
            callback(path)?;
        }
        // CREATE_NEW is exclusive even when the existing leaf is a dangling symlink.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| path_error(path, error))
    }

    fn delete_if_present(&self, path: &Path) -> io::Result<()> {
        match (self.delete)(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            outcome => outcome,
        }
    }

    /// Removes an empty ID directory after a tombstone has been discarded, logging cleanup failures.
    fn cleanup_empty_id_directory(&self, root: &RootName, id: &DiscussionId, path: &Path) {
        let cleanup = (|| {
            if !directory_has_entries(path)? {
                (self.delete)(path)?;
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(error) = cleanup {
            tracing::warn!(
                error = &error as &dyn std::error::Error,
                "discarded discussion tombstone for root {root}, discussion {id}; empty-directory cleanup failed: {}",
                message(&error)
            );
        }
    }

    fn sweep_directory(
        &self,
        directory: &Path,
        id: &DiscussionId,
        cutoff: i64,
        found: &mut Vec<BootTombstone>,
    ) -> io::Result<()> {
        walk_entries(directory, |entries| {
            for entry in entries {
                let entry = entry?;
                // Both missing and unreadable leaves are skipped. A link is never swept or offered for restore.
                let Ok(NodeSnapshot::Regular(attrs)) = inspect(&entry) else {
                    continue;
                };
                let Some(file_name) = entry.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if file_name
                    .strip_prefix(TEMP_PREFIX)
                    .and_then(|name| name.strip_suffix(TEMP_EXTENSION))
                    .is_some_and(is_residue_suffix)
                {
                    // Milliseconds truncate toward zero, including for files dated before the epoch.
                    let nanos =
                        i128::from(attrs.mtime()) * 1_000_000_000 + i128::from(attrs.mtime_nsec());
                    if nanos / 1_000_000 <= i128::from(cutoff) && (self.delete)(&entry).is_err() {
                        tracing::warn!("Could not sweep aged discussion temp {}", entry.display());
                    }
                } else if let Some((target, name)) = tombstone_target(file_name) {
                    // An unreadable target cannot establish absence.
                    let target_missing =
                        matches!(inspect(&directory.join(target)), Ok(NodeSnapshot::Missing));
                    found.push(BootTombstone {
                        tombstone: Tombstone {
                            entry: EntryPath {
                                id: id.clone(),
                                name,
                            },
                            file_name: file_name.to_owned(),
                        },
                        target_missing,
                    });
                }
            }
            Ok(())
        })?;
        // Check after closing the stream. Other writers may have left entries or made the directory nonempty.
        let cleanup = directory_has_entries(directory).and_then(|has_entries| {
            if has_entries {
                Ok(())
            } else {
                (self.delete)(directory)
            }
        });
        if cleanup.is_err() {
            tracing::warn!(
                "Could not check discussion directory {} for boot cleanup",
                directory.display()
            );
        }
        Ok(())
    }

    fn write_tombstone(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
        action: TombstoneAction,
    ) -> Result<StoreWrite, RootStoreError> {
        self.rooted(root, is_root_ambiguous, |base| {
            if !valid_tombstone(tombstone) {
                return Ok(StoreWrite::Refused(Refused {
                    reason: "invalid tombstone".to_owned(),
                }));
            }
            let outcome = (|| {
                let directory = match discussion_directory(base, &tombstone.entry.id)? {
                    DirectoryWalk::Absent | DirectoryWalk::NotDirectory => {
                        return Ok(StoreWrite::Missing);
                    }
                    DirectoryWalk::Refused(name) => {
                        // Read paths include a trailing slash on an ID directory; write warnings name its leaf.
                        return Ok(refuse_write(root, name.trim_end_matches('/'), "symlink"));
                    }
                    DirectoryWalk::Ready(path) => path,
                };
                let source = directory.join(&tombstone.file_name);
                match inspect(&source)? {
                    NodeSnapshot::Missing => return Ok(StoreWrite::Missing),
                    NodeSnapshot::Symlink => {
                        return Ok(refuse_write(root, &tombstone.file_name, "symlink"));
                    }
                    _ => {}
                }
                match action {
                    TombstoneAction::Restore => {
                        let target = directory.join(tombstone.entry.name.file_name());
                        // Report an existing entry separately from a move failure. The move also checks
                        // for a target created after this inspection.
                        if !matches!(inspect(&target)?, NodeSnapshot::Missing) {
                            return Ok(StoreWrite::Exists);
                        }
                        self.move_entry_no_replace(&source, &target)?;
                    }
                    TombstoneAction::Discard => {
                        // Delete only the parked name. Cleanup after deletion can warn without undoing success.
                        (self.delete)(&source)?;
                        self.cleanup_empty_id_directory(root, &tombstone.entry.id, &directory);
                    }
                }
                Ok(StoreWrite::Written(Written {
                    versions: IndexMap::new(),
                    tombstone: None,
                }))
            })();
            Ok(outcome.unwrap_or_else(|error| {
                StoreWrite::Failed(Failed {
                    cause: message(&error),
                    residual: matches!(action, TombstoneAction::Discard),
                })
            }))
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
                            // Directory counts use signed 32-bit wrapping arithmetic.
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
    fn rooted<T>(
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

impl DiscussionStore for LocalDiscussionStore {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        Self::visit(self, root, visitor)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        Self::stamp(self, root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.rooted(
            root,
            |_| false,
            |base| {
                let collection =
                    match collection_directories(base, false).map_err(RootStoreError::Io)? {
                        DirectoryWalk::Absent => return Ok(Vec::new()),
                        DirectoryWalk::NotDirectory => {
                            return Err(RootStoreError::Io(io::Error::other(
                                "discussion collection is not a directory",
                            )));
                        }
                        DirectoryWalk::Refused(name) => {
                            return Err(RootStoreError::Io(io::Error::other(format!(
                                "symlink:{name}"
                            ))));
                        }
                        DirectoryWalk::Ready(path) => path,
                    };
                // Duration rules out a negative age. Compare whole milliseconds and keep signed cutoff arithmetic.
                let now_millis = now.unix_timestamp_nanos().div_euclid(1_000_000) as i64;
                let age_millis = i64::try_from(min_age.as_millis()).unwrap_or(i64::MAX);
                let cutoff = now_millis.wrapping_sub(age_millis);
                let mut found = Vec::new();
                // Keep the filesystem's traversal order, which is the order boot attempts restoration.
                walk_entries(&collection, |children| {
                    for child in children {
                        let child = child?;
                        let Some(id) = child
                            .file_name()
                            .and_then(|name| name.to_str())
                            .and_then(DiscussionId::of)
                        else {
                            continue;
                        };
                        if matches!(inspect(&child)?, NodeSnapshot::Directory(_)) {
                            self.sweep_directory(&child, &id, cutoff, &mut found)?;
                        }
                    }
                    Ok(())
                })
                .map_err(RootStoreError::Io)?;
                Ok(found)
            },
        )
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.rooted(root, Option::is_none, |base| {
            if !valid_tombstone(tombstone) {
                return Ok(None);
            }
            let DirectoryWalk::Ready(directory) =
                discussion_directory(base, &tombstone.entry.id).map_err(RootStoreError::Io)?
            else {
                return Ok(None);
            };
            // Boot can compare a blob only if the bounded read has all its bytes.
            match self.read_entry(
                &directory.join(&tombstone.file_name),
                tombstone.entry.name.clone(),
            ) {
                Ok(mut entry) if entry.complete => Ok(Some(entry.take()?)),
                Ok(_) => Ok(None),
                Err(EntryReadError::Symlink(_)) => Ok(None),
                Err(EntryReadError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                    Ok(None)
                }
                Err(EntryReadError::Io(error)) => Err(RootStoreError::Io(error)),
            }
        })
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        Self::read(self, root, id, only)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        Self::list_entries(self, root, id)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        Self::read_known_entry(self, root, id, name)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        Self::create_files(self, root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        Self::replace(self, root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        Self::purge(self, root, entry, version)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.write_tombstone(root, tombstone, TombstoneAction::Restore)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.write_tombstone(root, tombstone, TombstoneAction::Discard)
    }
}

#[derive(Clone, Copy)]
enum TombstoneAction {
    Restore,
    Discard,
}

#[must_use]
fn valid_tombstone(tombstone: &Tombstone) -> bool {
    // The full filename must encode the requested entry, so no caller can supply a different leaf or path.
    tombstone_target(&tombstone.file_name).is_some_and(|(_, name)| name == tombstone.entry.name)
}

#[must_use]
fn tombstone_target(file_name: &str) -> Option<(&str, EntryName)> {
    let (target, suffix) = file_name.strip_prefix(TOMBSTONE_PREFIX)?.rsplit_once('.')?;
    if !is_residue_suffix(suffix) {
        return None;
    }
    Some((target, EntryName::parse(target)?))
}

fn is_residue_suffix(suffix: &str) -> bool {
    // Only the fixed-width lowercase ASCII hex emitted for crash artifacts is recognized.
    suffix.len() == 16
        && suffix
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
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

enum IdDirectorySetup {
    Ready(Option<Metadata>),
    Finished(StoreWrite),
}

enum ExistingEntry {
    Missing,
    Refused { name: String, reason: &'static str },
    Ready { directory: PathBuf, path: PathBuf },
}

struct CreatedFile {
    path: PathBuf,
    name: EntryName,
    identity: Metadata,
    version: EntryVersion,
}

enum CreatedFileOwnership {
    Missing,
    Owned,
    Changed,
}

/// Determines whether a write outcome needs a root liveness recheck.
#[must_use]
fn is_root_ambiguous(outcome: &StoreWrite) -> bool {
    matches!(
        outcome,
        StoreWrite::Missing | StoreWrite::Mismatch { current: None } | StoreWrite::Failed(_)
    )
}

fn refuse_write(root: &RootName, name: &str, reason: &str) -> StoreWrite {
    tracing::warn!("Refused discussion write for root {root} at {name}: {reason}");
    StoreWrite::Refused(Refused {
        reason: reason.to_owned(),
    })
}

fn write_failed(cause: impl Into<String>) -> StoreWrite {
    StoreWrite::Failed(Failed {
        cause: cause.into(),
        residual: false,
    })
}

fn append_rollback_failure(failure: &mut Failed, detail: fmt::Arguments<'_>) {
    use std::fmt::Write;
    failure.residual = true;
    let _ = write!(failure.cause, "; {detail}");
}

#[derive(Debug, thiserror::Error)]
#[error("nextBytes() failed")]
struct RandomSuffixFailure(#[source] getrandom::Error);

fn random_hex() -> Result<String, RootStoreError> {
    let mut bytes = [0; 8];
    // Temp and tombstone names use an unpredictable 16-digit lowercase hex suffix.
    getrandom::fill(&mut bytes)
        .map_err(|error| RootStoreError::Other(Box::new(RandomSuffixFailure(error))))?;
    Ok(base16ct::lower::encode_string(&bytes))
}

fn write_bytes(mut file: File, bytes: &[u8]) -> io::Result<()> {
    let written = file.write_all(bytes);
    let closed = close_file(file);
    // Close before linking, and preserve the write error if close also fails.
    written.and(closed)
}

fn delete_path(path: &Path) -> io::Result<()> {
    let attributes = fs::symlink_metadata(path).map_err(|error| path_error(path, error))?;
    // Delete a symlink itself, including when its target is a directory.
    if attributes.is_dir() {
        fs::remove_dir(path).map_err(|error| {
            if matches!(error.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST)) {
                path_only_error(path, error)
            } else {
                path_error(path, error)
            }
        })
    } else {
        fs::remove_file(path).map_err(|error| path_error(path, error))
    }
}

fn link_error(target: &Path, temp: &Path, error: io::Error) -> io::Error {
    // The Unix provider reports both hard-link paths in destination, source order.
    path_pair_error(target, temp, error)
}

fn move_error(source: &Path, target: &Path, error: io::Error) -> io::Error {
    path_pair_error(source, target, error)
}

fn path_pair_error(first: &Path, second: &Path, error: io::Error) -> io::Error {
    if error.raw_os_error().is_none() {
        return error;
    }
    let mut paths = first.as_os_str().to_owned();
    paths.push(" -> ");
    paths.push(second);
    path_error(Path::new(&paths), error)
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

/// Checks reserved directory components, creating missing ones only for a new discussion.
fn collection_directories(base: &Path, create: bool) -> io::Result<DirectoryWalk> {
    let app = base.join(RESERVED_COLLECTION_ROOT);
    let collection = app.join(COLLECTION_DIR);
    // The configured root itself may be a symlink. The reserved descendants must be real directories.
    for (path, leaf) in [
        (&app, RESERVED_COLLECTION_ROOT),
        (&collection, COLLECTION_DIR),
    ] {
        match inspect(path)? {
            NodeSnapshot::Missing if create => {
                if let Some(obstruction) = create_directory(path, leaf)? {
                    return Ok(obstruction);
                }
            }
            NodeSnapshot::Missing => return Ok(DirectoryWalk::Absent),
            NodeSnapshot::Symlink => {
                let name = if leaf == RESERVED_COLLECTION_ROOT {
                    leaf.to_owned()
                } else {
                    format!("{RESERVED_COLLECTION_ROOT}/{leaf}")
                };
                return Ok(DirectoryWalk::Refused(name));
            }
            NodeSnapshot::Directory(_) => {}
            _ => return Ok(DirectoryWalk::NotDirectory),
        }
    }
    Ok(DirectoryWalk::Ready(collection))
}

fn create_directory(path: &Path, leaf: &str) -> io::Result<Option<DirectoryWalk>> {
    match fs::create_dir(path) {
        Ok(()) => Ok(None),
        // Another writer may have installed a reserved component since the no-follow check.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(match inspect(path)? {
            NodeSnapshot::Directory(_) => None,
            NodeSnapshot::Symlink => Some(DirectoryWalk::Refused(leaf.to_owned())),
            _ => Some(DirectoryWalk::NotDirectory),
        }),
        Err(error) => Err(path_error(path, error)),
    }
}

/// Resolves a discussion directory with the same no-follow checks as the collection.
fn discussion_directory(base: &Path, id: &DiscussionId) -> io::Result<DirectoryWalk> {
    let collection = match collection_directories(base, false)? {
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

fn existing_entry(base: &Path, entry: &EntryPath) -> io::Result<ExistingEntry> {
    let collection = match collection_directories(base, false)? {
        DirectoryWalk::Ready(path) => path,
        DirectoryWalk::Absent => return Ok(ExistingEntry::Missing),
        DirectoryWalk::Refused(name) => {
            return Ok(ExistingEntry::Refused {
                name,
                reason: "symlink",
            });
        }
        DirectoryWalk::NotDirectory => {
            return Ok(ExistingEntry::Refused {
                name: RESERVED_COLLECTION_ROOT.to_owned(),
                reason: "not a directory",
            });
        }
    };
    let id = entry.id.value();
    let directory = collection.join(&id);
    match inspect(&directory)? {
        NodeSnapshot::Directory(_) => {}
        NodeSnapshot::Missing => return Ok(ExistingEntry::Missing),
        obstruction => {
            let reason = if matches!(obstruction, NodeSnapshot::Symlink) {
                "symlink"
            } else {
                "not a directory"
            };
            return Ok(ExistingEntry::Refused { name: id, reason });
        }
    }
    let name = entry.name.file_name();
    let path = directory.join(&name);
    Ok(match inspect(&path)? {
        NodeSnapshot::Regular(_) => ExistingEntry::Ready { directory, path },
        NodeSnapshot::Symlink => ExistingEntry::Refused {
            name,
            reason: "symlink",
        },
        _ => ExistingEntry::Missing,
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

fn directory_has_entries(path: &Path) -> io::Result<bool> {
    walk_entries(path, |entries| Ok(entries.next().transpose()?.is_some()))
}

fn visit_collection(
    base: &Path,
    visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
) -> io::Result<CollectionVisit> {
    let path = match collection_directories(base, false)? {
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
    let file = open_read_no_follow(path)?;
    let attrs = fs::symlink_metadata(path).map_err(|error| path_error(path, error))?;
    read_prefix(&file, bounded_read_size(attrs.len(), maximum))
}

fn capped_sha256(path: &Path, cap: usize) -> io::Result<EntryVersion> {
    // Use the pre-open size to bound allocation and the final size for the version suffix.
    let before = fs::symlink_metadata(path).map_err(|error| path_error(path, error))?;
    let file = open_read_no_follow(path)?;
    let bytes = read_prefix(
        &file,
        bounded_read_size(before.len(), cap.saturating_add(1)),
    );
    let closed = close_file(file);
    let bytes = bytes?;
    closed?;
    let after = fs::symlink_metadata(path).map_err(|error| path_error(path, error))?;
    if !after.is_file() {
        return Err(io::Error::other(UnstableEntry::NotRegular));
    }
    Ok(content_version_with_size(&bytes, after.len(), cap))
}

fn open_read_no_follow(path: &Path) -> io::Result<File> {
    rustix::fs::open(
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
    })
    .map(File::from)
}

fn read_prefix(file: &File, size: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(size);
    file.take(size as u64).read_to_end(&mut bytes)?;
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
        // Nanoseconds convert to milliseconds by truncating toward zero.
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
    // Saturate at the signed 64-bit nanosecond range: persisted stamps hash this value.
    nanos.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn stamp_file_key((dev, ino): (u64, u64)) -> String {
    // Keep the Unix provider's file-key text so unchanged trees keep their persisted stamps.
    format!("(dev={dev:x},ino={})", ino as i64)
}

/// Versions bytes to be published by a discussion write.
fn content_version(bytes: &[u8], cap: usize) -> EntryVersion {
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use plainbase_domain::compat::SystemClock;
    use plainbase_domain::content::TreePath;
    use plainbase_domain::discussion::{
        Actor, Anchor, Author, AuthorKind, Comment, CommentId, DiscussionAssembly, DiscussionCodec,
        DiscussionRead, DiscussionRecord, DiscussionRecordFields, DiscussionStatus,
        FrontmatterExtras, MAX_COMMENT_BYTES, PageRef,
    };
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
    // Opaque test content. `seed_encoded_comment` writes a real encoded record instead.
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

    struct LinkHook<F>(F);

    impl<F> FileAtomics for LinkHook<F>
    where
        F: Fn(&Path, &Path) -> io::Result<()> + Send + Sync,
    {
        fn create_link(&self, target: &Path, temp: &Path) -> io::Result<()> {
            (self.0)(target, temp)
        }

        fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
            RealFileAtomics.atomic_move(source, target)
        }

        fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
            RealFileAtomics.copy_replace(source, target)
        }

        fn fsync(&self, path: &Path) -> io::Result<()> {
            RealFileAtomics.fsync(path)
        }
    }

    fn hook_links(
        hook: impl Fn(&Path, &Path) -> io::Result<()> + Send + Sync + 'static,
    ) -> Arc<dyn FileAtomics> {
        Arc::new(LinkHook(hook))
    }

    struct MoveHook<F> {
        run: F,
        copies: AtomicUsize,
    }

    impl<F> MoveHook<F> {
        fn new(run: F) -> Self {
            Self {
                run,
                copies: AtomicUsize::new(0),
            }
        }
    }

    impl<F> FileAtomics for MoveHook<F>
    where
        F: Fn(&Path, &Path) -> io::Result<()> + Send + Sync,
    {
        fn create_link(&self, target: &Path, temp: &Path) -> io::Result<()> {
            RealFileAtomics.create_link(target, temp)
        }

        fn atomic_move(&self, source: &Path, target: &Path) -> io::Result<()> {
            (self.run)(source, target)
        }

        fn copy_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
            self.copies.fetch_add(1, Ordering::Relaxed);
            RealFileAtomics.copy_replace(source, target)
        }

        fn fsync(&self, _: &Path) -> io::Result<()> {
            panic!("discussion replacement called FileAtomics::fsync");
        }
    }

    fn put(name: EntryName, bytes: impl Into<Vec<u8>>) -> EntryPut {
        EntryPut {
            name,
            bytes: bytes.into(),
        }
    }

    fn start_puts() -> Vec<EntryPut> {
        use plainbase_domain::discussion::CommentRecord;
        let comment_id = CommentId::require("01900000-0000-7000-8000-000000000002").unwrap();
        let comment = DiscussionCodec::encode_comment(&CommentRecord {
            id: comment_id.clone(),
            discussion_id: id(1),
            author: Author {
                actor: Actor {
                    subject: SubjectKey::new("builtin", "u-1").unwrap(),
                    label: "Ada".to_owned(),
                },
                kind: AuthorKind::Human,
            },
            created: OffsetDateTime::from_unix_timestamp(1_790_157_600).unwrap(),
            edited_at: None,
            retraction: None,
            body: "hello\n".to_owned(),
            extras: FrontmatterExtras::NONE,
        })
        .unwrap();
        vec![
            put(EntryName::Comment(Comment { id: comment_id }), comment),
            put(EntryName::Marker, marker_bytes()),
        ]
    }

    fn write_fixture(path: &Path, bytes: &[u8]) -> io::Result<()> {
        write_bytes(File::create_new(path)?, bytes)
    }

    fn read_single_entry(store: &LocalDiscussionStore, entry: &EntryPath) -> RawEntry {
        let only = IndexSet::from([entry.name.clone()]);
        let (mut entries, _) = present(store.read(&ROOT, &entry.id, Some(&only)).unwrap());
        assert_eq!(entries.len(), 1);
        entries.pop().unwrap()
    }

    fn seed_encoded_comment(f: &Fixture) -> (EntryPath, PathBuf, Vec<u8>) {
        let put = start_puts().into_iter().next().unwrap();
        let path = f.directory().join(put.name.file_name());
        write_fixture(&path, &put.bytes).unwrap();
        (
            EntryPath {
                id: f.id.clone(),
                name: put.name,
            },
            path,
            put.bytes,
        )
    }

    fn mutation_artifacts(directory: &Path) -> Vec<PathBuf> {
        fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter_map(|entry| {
                let name = entry.file_name();
                let name = name.as_encoded_bytes();
                (name.starts_with(b".pbtmp") || name.starts_with(b".pbpurge")).then(|| entry.path())
            })
            .collect()
    }

    fn assert_missing(path: &Path) {
        assert_eq!(
            fs::symlink_metadata(path).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    fn assert_failed(outcome: StoreWrite, cause: &str, residual: bool) {
        let StoreWrite::Failed(failure) = outcome else {
            panic!("expected a failed write, got {outcome:?}");
        };
        assert_eq!(failure.cause, cause);
        assert_eq!(failure.residual, residual);
    }

    fn fail_marker_link(target: &Path, temp: &Path) -> io::Result<()> {
        if target.file_name().unwrap() == MARKER_NAME {
            return Err(io::Error::other("marker link failed"));
        }
        RealFileAtomics.create_link(target, temp)
    }

    #[test]
    fn a_second_create_of_the_same_id_is_exists() {
        let f = Fixture::new();
        let links = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&links);
        let store = f.store.with_atomics(hook_links(move |target, temp| {
            observed
                .lock()
                .unwrap()
                .push(target.file_name().unwrap().to_owned());
            RealFileAtomics.create_link(target, temp)
        }));
        let versions = start_puts()
            .into_iter()
            .map(|put| {
                (
                    put.name,
                    EntryVersion {
                        token: CitationFactory.content_hash(&put.bytes),
                    },
                )
            })
            .collect::<IndexMap<_, _>>();

        assert_eq!(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            StoreWrite::Written(Written {
                versions,
                tombstone: None
            })
        );
        assert_eq!(
            *links.lock().unwrap(),
            [comment(2).file_name().as_str(), MARKER_NAME]
        );
        assert_eq!(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            StoreWrite::Exists
        );
    }

    #[test]
    fn a_failed_marker_link_removes_what_the_create_wrote() {
        let f = Fixture::new();
        let collection = f.collection();
        let store = f.store.with_atomics(hook_links(fail_marker_link));
        assert_failed(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            "marker link failed",
            false,
        );
        assert_missing(&collection.join(f.id.value()));
        assert!(collection.exists());
    }

    #[test]
    fn create_refuses_an_entry_over_its_cap() {
        let f = Fixture::new();
        let puts = vec![
            put(comment(2), vec![0; MAX_COMMENT_BYTES + 1]),
            put(EntryName::Marker, marker_bytes()),
        ];
        assert_failed(
            f.store.create_files(&ROOT, &f.id, puts).unwrap(),
            "entry exceeds its size cap",
            false,
        );
        assert_missing(&f.collection().join(f.id.value()));
    }

    #[test]
    fn a_failed_comment_create_in_an_existing_discussion_is_not_a_residual() {
        let f = Fixture::new();
        let directory = f.directory();
        let marker = marker_bytes();
        write_fixture(&directory.join(MARKER_NAME), &marker).unwrap();
        let store = f.store.with_atomics(hook_links(|_, _| {
            Err(io::Error::other("comment link failed"))
        }));
        let first_put = start_puts().remove(0);

        assert_failed(
            store.create_files(&ROOT, &f.id, vec![first_put]).unwrap(),
            "comment link failed",
            false,
        );
        assert!(fs::symlink_metadata(&directory).unwrap().is_dir());
        assert_eq!(fs::read(directory.join(MARKER_NAME)).unwrap(), marker);
        assert_missing(&directory.join(comment(2).file_name()));
    }

    #[test]
    fn a_failed_link_leaves_a_foreign_entry_and_reports_a_residual() {
        let f = Fixture::new();
        let target = f.directory().join(comment(2).file_name());
        let store = f.store.with_atomics(hook_links(|target, _| {
            write_fixture(target, b"foreign")?;
            Err(io::Error::other("comment link failed"))
        }));
        let first_put = start_puts().remove(0);

        let outcome = store.create_files(&ROOT, &f.id, vec![first_put]).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"foreign");
        assert_failed(outcome, "comment link failed", true);
    }

    #[test]
    fn a_stat_failure_after_creating_the_discussion_directory_reports_a_residual() {
        let f = Fixture::new();
        let directory = f.collection().join(f.id.value());
        let store = f
            .store
            .with_read_created_directory_attributes(|_| Err(io::Error::other("stat failed")));
        assert_eq!(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            StoreWrite::Failed(Failed {
                cause: "stat failed".to_owned(),
                residual: true,
            })
        );
        assert!(fs::symlink_metadata(directory).unwrap().is_dir());
    }

    #[test]
    fn a_later_put_that_exists_rolls_back_and_fails() {
        let f = Fixture::new();
        let directory = f.collection().join(f.id.value());
        let second = comment(3);
        let second_name = second.file_name();
        let store = f
            .store
            .with_temp_suffix(|| "test".to_owned())
            .with_atomics(hook_links(move |target, temp| {
                if target.file_name().unwrap() == second_name.as_str() {
                    write_fixture(target, b"foreign")?;
                }
                RealFileAtomics.create_link(target, temp)
            }));
        let mut puts = start_puts();
        puts.insert(1, put(second, puts[0].bytes.clone()));
        let foreign = directory.join(comment(3).file_name());
        assert_failed(
            store.create_files(&ROOT, &f.id, puts).unwrap(),
            &format!(
                "{} -> {}",
                foreign.display(),
                directory.join(".pbtmp.test.tmp").display(),
            ),
            false,
        );
        assert!(directory.exists());
        assert_missing(&directory.join(comment(2).file_name()));
        assert_eq!(fs::read(&foreign).unwrap(), b"foreign");
    }

    #[test]
    fn a_failed_rollback_reports_a_residual() {
        let f = Fixture::new();
        let path = f
            .collection()
            .join(f.id.value())
            .join(comment(2).file_name());
        let store = f
            .store
            .with_atomics(hook_links(fail_marker_link))
            .with_delete(|path| {
                if path.file_name().unwrap() == comment(2).file_name().as_str() {
                    return Err(io::Error::other("rollback failed"));
                }
                delete_path(path)
            });
        assert_eq!(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            StoreWrite::Failed(Failed {
                cause: "marker link failed; rollback: rollback failed".to_owned(),
                residual: true,
            })
        );
        assert!(path.exists());
    }

    #[test]
    fn create_rollback_leaves_an_identity_changed_entry_and_reports_a_residual() {
        let f = Fixture::new();
        let path = f
            .collection()
            .join(f.id.value())
            .join(comment(2).file_name());
        let replaced = path.clone();
        let saved = f.root.path().join("original");
        let puts = start_puts();
        let expected = puts[0].bytes.clone();
        let store = f.store.with_atomics(hook_links(move |target, temp| {
            if target.file_name().unwrap() == MARKER_NAME {
                let modified = fs::metadata(&replaced)?.modified()?;
                // Keep the old inode alive until after the replacement has identical bytes and mtime.
                fs::rename(&replaced, &saved)?;
                write_fixture(&replaced, &fs::read(&saved)?)?;
                set_mtime(&replaced, modified);
                return Err(io::Error::other("marker link failed"));
            }
            RealFileAtomics.create_link(target, temp)
        }));
        let result = store.create_files(&ROOT, &f.id, puts).unwrap();
        assert_eq!(
            fs::read(path).expect("rollback must preserve the replacement"),
            expected
        );
        assert_eq!(
            result,
            StoreWrite::Failed(Failed {
                cause: format!(
                    "marker link failed; rollback left changed entry {}",
                    comment(2).file_name()
                ),
                residual: true,
            })
        );
    }

    #[test]
    fn create_rollback_leaves_an_entry_replaced_during_hashing() {
        let f = Fixture::new();
        let path = f
            .collection()
            .join(f.id.value())
            .join(comment(2).file_name());
        let saved = f.root.path().join("original");
        let puts = start_puts();
        let expected = puts[0].bytes.clone();
        let store = f
            .store
            .with_atomics(hook_links(fail_marker_link))
            .with_hash_file(move |path, cap| {
                let version = capped_sha256(path, cap)?;
                let original = fs::metadata(path)?;
                fs::rename(path, &saved)?;
                write_fixture(path, &fs::read(&saved)?)?;
                set_mtime(path, original.modified()?);
                let replacement = fs::metadata(path)?;
                assert_ne!(replacement.ino(), original.ino());
                assert_eq!(replacement.modified()?, original.modified()?);
                Ok(version)
            });

        let outcome = store.create_files(&ROOT, &f.id, puts).unwrap();
        assert_eq!(
            fs::read(path).expect("rollback must preserve the replacement"),
            expected
        );
        assert_failed(
            outcome,
            &format!(
                "marker link failed; rollback left changed entry {}",
                comment(2).file_name()
            ),
            true,
        );
    }

    fn native_puts() -> Vec<EntryPut> {
        vec![
            put(comment(2), COMMENT_BYTES),
            put(EntryName::Marker, b"marker bytes\n".as_slice()),
        ]
    }

    fn assert_refused(outcome: StoreWrite, reason: &str) {
        assert_eq!(
            outcome,
            StoreWrite::Refused(Refused {
                reason: reason.to_owned()
            })
        );
    }

    #[test]
    fn symlinked_collection_is_refused_and_never_followed() {
        let f = Fixture::new();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("sentinel");
        write_fixture(&sentinel, b"outside").unwrap();
        symlink(outside.path(), f.root.path().join(RESERVED_COLLECTION_ROOT)).unwrap();
        assert_refused(
            f.store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            "symlink",
        );
        assert_eq!(
            f.store
                .visit(&ROOT, &mut |_, _| Ok(ControlFlow::Continue(())))
                .unwrap(),
            CollectionVisit::Symlinked
        );
        assert_eq!(fs::read(sentinel).unwrap(), b"outside");
        assert_missing(&outside.path().join(COLLECTION_DIR));
    }

    #[derive(Clone, Default)]
    struct DiscussionLogs(Arc<Mutex<Vec<(tracing::Level, String)>>>);

    impl tracing::Subscriber for DiscussionLogs {
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Other tests can have a different subscriber on their own threads.
            tracing::subscriber::Interest::sometimes()
        }
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() <= tracing::Level::DEBUG
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::Id {
            tracing::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            use tracing::field::{Field, Visit};

            struct Message(String);
            impl Visit for Message {
                fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut message = Message(String::new());
            event.record(&mut message);
            self.0
                .lock()
                .unwrap()
                .push((*event.metadata().level(), message.0));
        }
        fn enter(&self, _: &tracing::Id) {}
        fn exit(&self, _: &tracing::Id) {}
    }

    fn discussion_logs(body: impl FnOnce()) -> Vec<(tracing::Level, String)> {
        let logs = DiscussionLogs::default();
        // Keep callsite interest from being cached for a single thread's dispatch.
        let _interest_guard = tracing::Dispatch::new(logs.clone());
        tracing::subscriber::with_default(logs.clone(), body);
        std::mem::take(&mut *logs.0.lock().unwrap())
    }

    #[test]
    fn a_regular_file_where_a_directory_belongs_reads_as_absent_and_refuses_writes() {
        let f = Fixture::new();
        let reserved = f.root.path().join(RESERVED_COLLECTION_ROOT);
        write_fixture(&reserved, b"regular file").unwrap();
        let logs = discussion_logs(|| {
            assert_eq!(
                f.store
                    .visit(&ROOT, &mut |_, _| Ok(ControlFlow::Continue(())))
                    .unwrap(),
                CollectionVisit::Absent
            );
            assert_refused(
                f.store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
                "not a directory",
            );
            fs::remove_file(&reserved).unwrap();
            fs::create_dir_all(f.collection()).unwrap();
            write_fixture(&f.collection().join(f.id.value()), b"regular file").unwrap();
            assert_refused(
                f.store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
                "not a directory",
            );
        });
        assert_eq!(
            logs,
            [
                (
                    tracing::Level::WARN,
                    format!(
                        "Refused discussion write for root {ROOT} at {RESERVED_COLLECTION_ROOT}: not a directory"
                    )
                ),
                (
                    tracing::Level::WARN,
                    format!(
                        "Refused discussion write for root {ROOT} at {}: not a directory",
                        f.id
                    )
                ),
            ]
        );
    }

    #[test]
    fn create_is_exclusive_and_links_the_marker_last() {
        let f = Fixture::new();
        let links = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&links);
        let store = f.store.with_atomics(hook_links(move |target, temp| {
            observed
                .lock()
                .unwrap()
                .push(target.file_name().unwrap().to_owned());
            RealFileAtomics.create_link(target, temp)
        }));
        assert!(matches!(
            store.create_files(&ROOT, &f.id, native_puts()).unwrap(),
            StoreWrite::Written(_)
        ));
        assert_eq!(
            *links.lock().unwrap(),
            [comment(2).file_name().as_str(), MARKER_NAME]
        );
        assert_eq!(
            store.create_files(&ROOT, &f.id, native_puts()).unwrap(),
            StoreWrite::Exists
        );
    }

    mod native {
        use super::*;

        #[test]
        fn symlinked_collection_is_refused_and_never_followed() {
            let f = Fixture::new();
            let outside = tempfile::tempdir().unwrap();
            let sentinel = outside.path().join("sentinel");
            write_fixture(&sentinel, b"outside").unwrap();
            symlink(outside.path(), f.root.path().join(RESERVED_COLLECTION_ROOT)).unwrap();
            assert!(matches!(f.read(), EntriesRead::Symlinked(_)));
            assert!(matches!(
                f.store.create_files(&ROOT, &f.id, native_puts()).unwrap(),
                StoreWrite::Refused(_)
            ));
            assert_eq!(fs::read(sentinel).unwrap(), b"outside");
            assert_missing(&outside.path().join(COLLECTION_DIR));
        }

        #[test]
        fn boot_sweep_removes_only_aged_temps_and_empty_directories() {
            let f = Fixture::new();
            fs::create_dir_all(f.collection()).unwrap();
            let empty = f.collection().join(id(20).value());
            let kept = f.collection().join(id(21).value());
            fs::create_dir(&empty).unwrap();
            fs::create_dir(&kept).unwrap();
            let old = empty.join(".pbtmp.0123456789abcdef.tmp");
            let fresh = kept.join(".pbtmp.fedcba9876543210.tmp");
            let keep = kept.join("keep");
            write_fixture(&old, b"old").unwrap();
            write_fixture(&fresh, b"fresh").unwrap();
            write_fixture(&keep, b"ordinary").unwrap();
            let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000);
            set_mtime(&old, mtime - Duration::from_secs(25 * 60 * 60));
            set_mtime(&fresh, mtime);

            let store: &dyn DiscussionStore = &f.store;
            let now = OffsetDateTime::from_unix_timestamp(2_000_000_000).unwrap();
            assert!(
                store
                    .sweep_boot_residue(&ROOT, now, BOOT_MIN_AGE)
                    .unwrap()
                    .is_empty()
            );
            assert_missing(&old);
            assert!(fresh.is_file());
            assert_missing(&empty);
            assert!(keep.is_file());
        }
    }

    #[test]
    fn metadata_scan_enforces_global_symlink_and_too_many_precedence() {
        let f = Fixture::new();
        let root = RootName::require("docs").unwrap();
        let store =
            LocalDiscussionStore::new(IndexMap::from([(root.clone(), f.root.path().to_owned())]))
                .unwrap();
        assert!(matches!(
            store
                .create_files(&root, &f.id, vec![put(EntryName::Marker, vec![1])])
                .unwrap(),
            StoreWrite::Written(_)
        ));
        let directory = f.collection().join(f.id.value());
        let absent = directory.join("absent.md");
        symlink(&absent, directory.join(comment(2).file_name())).unwrap();
        assert!(matches!(
            store.list_entries(&root, &f.id).unwrap(),
            EntryListing::Symlinked { .. }
        ));
        for index in 1000..2001 {
            write_fixture(&directory.join(comment(index).file_name()), &[1]).unwrap();
        }
        assert_eq!(
            store.list_entries(&root, &f.id).unwrap(),
            EntryListing::TooMany { count: 1001 }
        );
        let marker = directory.join(MARKER_NAME);
        fs::remove_file(&marker).unwrap();
        symlink(absent, marker).unwrap();
        assert_eq!(
            store.list_entries(&root, &f.id).unwrap(),
            EntryListing::Symlinked {
                entry: MARKER_NAME.to_owned()
            }
        );
    }

    #[test]
    fn known_entry_read_keeps_no_follow_guards() {
        let f = Fixture::new();
        let root = RootName::require("docs").unwrap();
        let store =
            LocalDiscussionStore::new(IndexMap::from([(root.clone(), f.root.path().to_owned())]))
                .unwrap();
        assert!(matches!(
            store
                .create_files(&root, &f.id, vec![put(EntryName::Marker, vec![1])])
                .unwrap(),
            StoreWrite::Written(_)
        ));
        let directory = f.collection().join(f.id.value());
        let marker = directory.join(MARKER_NAME);
        let read = || {
            store
                .read_known_entry(&root, &f.id, &EntryName::Marker)
                .unwrap()
        };
        assert!(matches!(read(), EntriesRead::Present { .. }));
        fs::remove_file(&marker).unwrap();
        symlink(directory.join("absent.md"), &marker).unwrap();
        assert_symlink(read(), MARKER_NAME);
        fs::remove_file(marker).unwrap();
        let elsewhere = directory.with_file_name("elsewhere");
        fs::rename(&directory, &elsewhere).unwrap();
        symlink(elsewhere, directory).unwrap();
        assert_symlink(read(), &format!("{}/", f.id));
    }

    #[test]
    fn create_keeps_comment_order_when_the_marker_is_supplied_first() {
        let f = Fixture::new();
        let links = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&links);
        let store = f.store.with_atomics(hook_links(move |target, temp| {
            if target.file_name().unwrap() != MARKER_NAME {
                assert!(!target.with_file_name(MARKER_NAME).exists());
            }
            observed
                .lock()
                .unwrap()
                .push(target.file_name().unwrap().to_owned());
            RealFileAtomics.create_link(target, temp)
        }));
        let puts = vec![
            put(EntryName::Marker, b"marker".as_slice()),
            put(comment(3), b"third".as_slice()),
            put(comment(2), b"second".as_slice()),
        ];
        let StoreWrite::Written(written) = store.create_files(&ROOT, &f.id, puts).unwrap() else {
            panic!("create must write all entries");
        };
        assert_eq!(
            *links.lock().unwrap(),
            [
                comment(3).file_name().as_str(),
                comment(2).file_name().as_str(),
                MARKER_NAME
            ]
        );
        assert_eq!(
            written.versions.keys().collect::<Vec<_>>(),
            [&comment(3), &comment(2), &EntryName::Marker]
        );
    }

    #[test]
    fn create_validates_puts_before_touching_the_collection() {
        use plainbase_domain::discussion::MAX_MARKER_BYTES;
        let f = Fixture::new();
        let create = |puts| f.store.create_files(&ROOT, &f.id, puts).unwrap();
        assert_refused(create(Vec::new()), "invalid entry");
        assert_refused(
            create(vec![
                put(EntryName::Marker, vec![]),
                put(EntryName::Marker, vec![0; MAX_MARKER_BYTES + 1]),
            ]),
            "invalid entry",
        );
        assert_eq!(
            create(vec![put(EntryName::Marker, vec![0; MAX_MARKER_BYTES + 1])]),
            StoreWrite::Failed(Failed {
                cause: "entry exceeds its size cap".to_owned(),
                residual: false,
            })
        );
        assert_eq!(
            create(vec![put(comment(2), b"comment".as_slice())]),
            StoreWrite::Missing
        );
        assert!(!f.root.path().join(RESERVED_COLLECTION_ROOT).exists());
        assert!(matches!(
            create(vec![
                put(EntryName::Marker, vec![0; MAX_MARKER_BYTES]),
                put(comment(2), vec![0; MAX_COMMENT_BYTES])
            ]),
            StoreWrite::Written(_)
        ));
    }

    #[test]
    fn create_rolls_back_a_marker_link_that_reported_failure_after_installing_it() {
        let f = Fixture::new();
        let directory = f.collection().join(f.id.value());
        let removed = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&removed);
        let store = f
            .store
            .with_atomics(hook_links(|target, temp| {
                RealFileAtomics.create_link(target, temp)?;
                if target.file_name().unwrap() == MARKER_NAME {
                    return Err(io::Error::other("marker link failed"));
                }
                Ok(())
            }))
            .with_delete(move |path| {
                if path.extension().is_some_and(|ext| ext == "md") {
                    observed
                        .lock()
                        .unwrap()
                        .push(path.file_name().unwrap().to_owned());
                }
                delete_path(path)
            });
        assert_eq!(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            StoreWrite::Failed(Failed {
                cause: "marker link failed".to_owned(),
                residual: false,
            })
        );
        assert_eq!(
            *removed.lock().unwrap(),
            [MARKER_NAME, comment(2).file_name().as_str()]
        );
        assert_missing(&directory);
    }

    #[test]
    fn create_rollback_preserves_an_empty_replacement_directory() {
        let f = Fixture::new();
        let directory = f.collection().join(f.id.value());
        let saved = f.root.path().join("original");
        let store = f.store.with_on_temp_path(move |temp| {
            let parent = temp.parent().unwrap();
            fs::rename(parent, &saved)?;
            fs::create_dir(parent)?;
            Err(io::Error::other("temp open failed"))
        });
        assert_failed(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            &format!("temp open failed; rollback left changed directory {}", f.id),
            true,
        );
        assert!(fs::symlink_metadata(&directory).unwrap().is_dir());
        assert!(fs::read_dir(directory).unwrap().next().is_none());
    }

    #[test]
    fn a_temp_cleanup_error_keeps_the_residual_even_when_the_next_link_fails() {
        let f = Fixture::new();
        let directory = f.collection().join(f.id.value());
        let temps = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&temps);
        let next = AtomicUsize::new(0);
        let store = f
            .store
            .with_atomics(hook_links(fail_marker_link))
            .with_temp_suffix(move || next.fetch_add(1, Ordering::Relaxed).to_string())
            .with_delete(move |path| {
                if path.extension().is_some_and(|ext| ext == "tmp") {
                    let mut paths = observed.lock().unwrap();
                    paths.push(path.to_owned());
                    if paths.len() == 1 {
                        return Err(io::Error::other("first temp could not be removed"));
                    }
                }
                delete_path(path)
            });
        assert_failed(
            store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
            "marker link failed",
            true,
        );
        let paths = temps.lock().unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths[0].exists());
        assert_missing(&paths[1]);
        assert_missing(&directory.join(comment(2).file_name()));
        assert_missing(&directory.join(MARKER_NAME));
    }

    #[test]
    fn create_leaves_a_planted_temp_symlink_and_its_target_untouched() {
        let f = Fixture::new();
        let directory = f.directory();
        let target = f.root.path().join("outside");
        write_fixture(&target, b"outside sentinel").unwrap();
        let destination = target.clone();
        let temp = directory.join(".pbtmp.planted.tmp");
        let store = f
            .store
            .with_temp_suffix(|| "planted".to_owned())
            .with_on_temp_path(move |path| symlink(&destination, path));
        let result = store
            .create_files(&ROOT, &f.id, vec![put(comment(2), COMMENT_BYTES)])
            .unwrap();
        assert_eq!(
            result,
            StoreWrite::Failed(Failed {
                cause: temp.display().to_string(),
                residual: false
            })
        );
        assert_eq!(fs::read(target).unwrap(), b"outside sentinel");
        assert!(fs::symlink_metadata(temp).unwrap().is_symlink());
        assert_missing(&directory.join(comment(2).file_name()));
    }

    #[test]
    fn create_rechecks_root_loss_after_a_failed_write() {
        let f = Fixture::new();
        let removed = f.root.path().to_owned();
        let (sent, received) = mpsc::channel();
        let store = f
            .store
            .with_on_temp_path(move |_| fs::remove_dir_all(&removed))
            .with_on_root_unavailable(move |root| sent.send(root.clone()).unwrap());
        assert!(matches!(store.create_files(&ROOT, &f.id, start_puts()),
            Err(RootStoreError::Unavailable(error)) if error.root == ROOT && error.reason == UnavailableCause::Vanished));
        assert_eq!(received.try_recv().unwrap(), ROOT);
    }

    #[test]
    fn a_same_size_same_mtime_edit_refuses_the_cas() {
        let f = Fixture::new();
        let file = f.directory().join(MARKER_NAME);
        let original = b"original";
        let external = b"external";
        write_fixture(&file, original).unwrap();
        let fixed_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        set_mtime(&file, fixed_time);
        let edited = file.clone();
        let store = f.store.with_on_temp_path(move |_| {
            let file = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&edited)?;
            write_bytes(file, external)?;
            set_mtime(&edited, fixed_time);
            Ok(())
        });
        let entry = EntryPath {
            id: f.id,
            name: EntryName::Marker,
        };
        let expected = read_single_entry(&store, &entry).version;
        let outcome = store
            .replace(&ROOT, &entry, &expected, b"replacement")
            .unwrap();

        assert_eq!(
            outcome,
            StoreWrite::Mismatch {
                current: Some(content_version(external, entry.name.cap())),
            }
        );
        let attributes = fs::metadata(&file).unwrap();
        assert_eq!(attributes.len(), original.len() as u64);
        assert_eq!(attributes.modified().unwrap(), fixed_time);
        assert_eq!(fs::read(file).unwrap(), external);
    }

    #[test]
    fn create_and_replace_do_not_write_through_a_planted_temp_symlink() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let directory = f.directory();
        write_fixture(&directory.join(MARKER_NAME), &marker_bytes()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("outside.md");
        write_fixture(&sentinel, b"outside sentinel").unwrap();
        let destination = sentinel.clone();
        let temp = directory.join(".pbtmp.planted.tmp");
        let store = f
            .store
            .with_temp_suffix(|| "planted".to_owned())
            .with_on_temp_path(move |candidate| {
                match fs::remove_file(candidate) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                symlink(&destination, candidate)
            });
        let new_comment = comment(4);
        let created = store
            .create_files(
                &ROOT,
                &entry.id,
                vec![put(new_comment.clone(), bytes.clone())],
            )
            .unwrap();
        let expected = read_single_entry(&store, &entry).version;
        let replaced = store
            .replace(&ROOT, &entry, &expected, b"replacement")
            .unwrap();

        assert!(matches!(created, StoreWrite::Failed(_)));
        assert!(matches!(replaced, StoreWrite::Failed(_)));
        assert_eq!(fs::read(sentinel).unwrap(), b"outside sentinel");
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert_missing(&directory.join(new_comment.file_name()));
        assert!(fs::symlink_metadata(temp).unwrap().is_symlink());
    }

    #[test]
    fn stale_replace_and_stale_purge_are_mismatches() {
        let f = Fixture::new();
        let (entry, path, _) = seed_encoded_comment(&f);
        let expected = read_single_entry(&f.store, &entry).version;
        write_bytes(File::create(&path).unwrap(), b"new bytes").unwrap();

        let mismatch = StoreWrite::Mismatch {
            current: Some(content_version(b"new bytes", entry.name.cap())),
        };
        assert_eq!(
            f.store
                .replace(&ROOT, &entry, &expected, b"replacement")
                .unwrap(),
            mismatch
        );
        assert_eq!(f.store.purge(&ROOT, &entry, &expected).unwrap(), mismatch);
        assert_eq!(fs::read(path).unwrap(), b"new bytes");
        assert!(mutation_artifacts(&f.directory()).is_empty());
    }

    #[test]
    fn a_same_content_identity_change_during_replace_carries_the_current_version() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let replacement = f.directory().join("same-content.tmp");
        let hashes = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&hashes);
        let store = f.store.with_hash_file(move |path, cap| {
            let current = capped_sha256(path, cap)?;
            if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                write_fixture(&replacement, &fs::read(path)?)?;
                fs::remove_file(path)?;
                fs::rename(&replacement, path)?;
            }
            Ok(current)
        });
        let expected = read_single_entry(&store, &entry).version;
        let result = store
            .replace(&ROOT, &entry, &expected, b"replacement")
            .unwrap();

        assert_eq!(
            result,
            StoreWrite::Mismatch {
                current: Some(expected)
            }
        );
        assert_eq!(hashes.load(Ordering::Relaxed), 2);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
    }

    #[test]
    fn atomic_move_unavailable_fails_closed() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let atomics = Arc::new(MoveHook::new(|_: &Path, _: &Path| {
            Err(io::Error::from_raw_os_error(libc::EXDEV))
        }));
        let store = f.store.with_atomics(atomics.clone());
        let expected = read_single_entry(&store, &entry).version;

        assert_failed(
            store
                .replace(&ROOT, &entry, &expected, b"replacement")
                .unwrap(),
            "atomic move is unavailable",
            false,
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(atomics.copies.load(Ordering::Relaxed), 0);
        assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
    }

    #[test]
    fn a_purge_hash_failure_moves_back() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let store = f.store.with_hash_file(|path, cap| {
            if is_purge_tombstone(path) {
                return Err(io::Error::other("hash failed"));
            }
            capped_sha256(path, cap)
        });
        let expected = content_version(&bytes, entry.name.cap());

        assert_failed(
            store.purge(&ROOT, &entry, &expected).unwrap(),
            "hash failed",
            false,
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
    }

    #[test]
    fn purge_leaves_a_tombstone_without_no_replace_rename_support() {
        for unsupported in [Errno::INVAL, Errno::NOTSUP, Errno::NOSYS, Errno::PERM] {
            let mut f = Fixture::new();
            let (entry, path, bytes) = seed_encoded_comment(&f);
            let expected = content_version(&bytes, entry.name.cap());
            f.store.rename_no_replace = Box::new(move |_, _| Err(unsupported));

            let result = f.store.purge(&ROOT, &entry, &expected).unwrap();
            let StoreWrite::Written(Written {
                versions,
                tombstone: Some(tombstone),
            }) = result
            else {
                panic!("expected a tombstone with {unsupported:?}, got {result:?}");
            };
            assert!(versions.is_empty());
            assert_eq!(tombstone.entry, entry);
            assert_missing(&path);
            assert_eq!(
                fs::read(path.with_file_name(tombstone.file_name)).unwrap(),
                bytes
            );
        }
    }

    #[test]
    fn purge_rolls_back_without_no_replace_rename_support() {
        for unsupported in [Errno::INVAL, Errno::NOTSUP, Errno::NOSYS, Errno::PERM] {
            let f = Fixture::new();
            let (entry, path, bytes) = seed_encoded_comment(&f);
            let expected = content_version(&bytes, entry.name.cap());
            let mut store = f.store.with_hash_file(|path, cap| {
                if is_purge_tombstone(path) {
                    return Err(io::Error::other("hash failed"));
                }
                capped_sha256(path, cap)
            });
            let attempts = Arc::new(AtomicUsize::new(0));
            let rename_attempts = attempts.clone();
            store.rename_no_replace = Box::new(move |_, _| {
                rename_attempts.fetch_add(1, Ordering::Relaxed);
                Err(unsupported)
            });

            assert_failed(
                store.purge(&ROOT, &entry, &expected).unwrap(),
                "hash failed",
                false,
            );
            assert_eq!(attempts.load(Ordering::Relaxed), 2);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
        }
    }

    #[test]
    fn move_refuses_a_dangling_target_symlink_without_no_replace_rename_support() {
        for unsupported in [Errno::INVAL, Errno::NOTSUP, Errno::NOSYS, Errno::PERM] {
            let mut f = Fixture::new();
            let (_, source, bytes) = seed_encoded_comment(&f);
            let target = source.with_file_name("occupied");
            let missing = source.with_file_name("missing");
            symlink(&missing, &target).unwrap();
            f.store.rename_no_replace = Box::new(move |_, _| Err(unsupported));

            let error = f.store.move_entry_no_replace(&source, &target).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(error.to_string(), target.display().to_string());
            assert_eq!(fs::read_link(target).unwrap(), missing);
            assert_eq!(fs::read(source).unwrap(), bytes);
        }
    }

    #[test]
    fn move_reports_permission_denied_without_falling_back() {
        let mut f = Fixture::new();
        let (_, source, bytes) = seed_encoded_comment(&f);
        let target = source.with_file_name("missing");
        f.store.rename_no_replace = Box::new(|_, _| Err(Errno::ACCESS));

        let error = f.store.move_entry_no_replace(&source, &target).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            error.to_string(),
            format!("{} -> {}", source.display(), target.display())
        );
        assert_eq!(fs::read(source).unwrap(), bytes);
        assert_missing(&target);
    }

    #[test]
    fn purge_reports_only_the_source_path_when_the_entry_vanishes_after_hashing() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let expected = content_version(&bytes, entry.name.cap());
        let store = f.store.with_hash_file(|path, cap| {
            let version = capped_sha256(path, cap)?;
            fs::remove_file(path)?;
            Ok(version)
        });

        assert_failed(
            store.purge(&ROOT, &entry, &expected).unwrap(),
            &path.display().to_string(),
            false,
        );
        assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
    }

    fn is_purge_tombstone(path: &Path) -> bool {
        path.file_name()
            .unwrap()
            .as_encoded_bytes()
            .starts_with(b".pbpurge.")
    }

    fn park_entry(
        store: &dyn DiscussionStore,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Tombstone {
        let outcome = store.purge(&ROOT, entry, version).unwrap();
        let StoreWrite::Written(Written {
            tombstone: Some(tombstone),
            versions,
        }) = outcome
        else {
            panic!("expected a parked entry, got {outcome:?}");
        };
        assert!(versions.is_empty());
        assert_eq!(&tombstone.entry, entry);
        tombstone
    }

    fn assert_tombstone_write(outcome: StoreWrite) {
        assert_eq!(
            outcome,
            StoreWrite::Written(Written {
                versions: IndexMap::new(),
                tombstone: None
            })
        );
    }

    #[test]
    fn restore_never_clobbers_a_recreated_entry() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let version = read_single_entry(&f.store, &entry).version;
        let tombstone = park_entry(&f.store, &entry, &version);
        write_fixture(&path, b"new target").unwrap();

        let outcome = f.store.restore(&ROOT, &tombstone).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"new target",
            "restore overwrote the recreated target"
        );
        assert_eq!(outcome, StoreWrite::Exists);
        assert_eq!(
            fs::read(path.with_file_name(tombstone.file_name)).unwrap(),
            bytes
        );
    }

    #[test]
    fn purge_tombstones_and_restore_brings_back_exact_bytes() {
        let f = Fixture::new();
        let entry = EntryPath {
            id: f.id.clone(),
            name: comment(2),
        };
        let path = f.directory().join(entry.name.file_name());
        let bytes: Vec<_> = (0..251_u8).cycle().take(600 * 1024).collect();
        write_fixture(&path, &bytes).unwrap();
        let store: &dyn DiscussionStore = &f.store;
        let names = IndexSet::from([entry.name.clone()]);
        let (mut entries, _) = present(store.read(&ROOT, &f.id, Some(&names)).unwrap());
        let initial = entries.pop().unwrap();
        assert!(!initial.complete);
        let tombstone = park_entry(store, &entry, &initial.version);

        assert_missing(&path);
        assert!(
            present(store.read(&ROOT, &f.id, Some(&names)).unwrap())
                .0
                .is_empty()
        );
        assert_eq!(store.tombstone_bytes(&ROOT, &tombstone).unwrap(), None);
        assert_tombstone_write(store.restore(&ROOT, &tombstone).unwrap());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_missing(&path.with_file_name(tombstone.file_name));
    }

    #[test]
    fn purge_moves_to_tombstone_and_restore_is_byte_exact() {
        let f = Fixture::new();
        let store: &dyn DiscussionStore = &f.store;
        assert!(matches!(
            store.create_files(&ROOT, &f.id, native_puts()).unwrap(),
            StoreWrite::Written(_)
        ));
        let entry = EntryPath {
            id: f.id.clone(),
            name: comment(2),
        };
        let path = f.directory().join(entry.name.file_name());
        let initial = read_single_entry(&f.store, &entry);
        let tombstone = park_entry(store, &entry, &initial.version);

        assert_missing(&path);
        assert_eq!(
            store.tombstone_bytes(&ROOT, &tombstone).unwrap().as_deref(),
            Some(&b"comment bytes\n"[..])
        );
        assert_tombstone_write(store.restore(&ROOT, &tombstone).unwrap());
        assert_eq!(
            read_single_entry(&f.store, &entry).take().unwrap(),
            b"comment bytes\n"
        );
    }

    #[test]
    fn discard_reports_success_when_empty_directory_cleanup_fails_after_deletion() {
        let f = Fixture::new();
        let directory = f.directory();
        let name = comment(2);
        let tombstone = Tombstone {
            file_name: format!(".pbpurge.{}.0123456789abcdef", name.file_name()),
            entry: EntryPath {
                id: f.id.clone(),
                name,
            },
        };
        let source = directory.join(&tombstone.file_name);
        write_fixture(&source, b"tombstone").unwrap();
        let refused = directory.clone();
        let store = f.store.with_delete(move |path| {
            if path == refused {
                return Err(io::Error::other("directory delete failed"));
            }
            delete_path(path)
        });

        let logs =
            discussion_logs(|| assert_tombstone_write(store.discard(&ROOT, &tombstone).unwrap()));
        assert_missing(&source);
        assert!(directory.is_dir());
        assert_eq!(
            logs,
            [(
                tracing::Level::WARN,
                format!(
                    "discarded discussion tombstone for root {ROOT}, discussion {}; empty-directory cleanup failed: directory delete failed",
                    f.id
                )
            )]
        );
    }

    #[test]
    fn a_file_created_at_the_target_name_after_the_move_survives() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let recreated = path.clone();
        let store = f.store.with_hash_file(move |source, cap| {
            let version = capped_sha256(source, cap)?;
            if is_purge_tombstone(source) {
                write_fixture(&recreated, b"new target")?;
            }
            Ok(version)
        });
        let version = read_single_entry(&store, &entry).version;
        let tombstone = park_entry(&store, &entry, &version);
        let source = path.with_file_name(&tombstone.file_name);

        assert_eq!(fs::read(&path).unwrap(), b"new target");
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_tombstone_write(store.discard(&ROOT, &tombstone).unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"new target");
        assert_missing(&source);
    }

    #[test]
    fn discard_failure_leaves_an_ignored_tombstone() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let version = read_single_entry(&f.store, &entry).version;
        let tombstone = park_entry(&f.store, &entry, &version);
        let store = f
            .store
            .with_delete(|_| Err(io::Error::other("delete failed")));

        assert_failed(
            store.discard(&ROOT, &tombstone).unwrap(),
            "delete failed",
            true,
        );
        assert!(
            present(store.read(&ROOT, &f.id, None).unwrap())
                .0
                .is_empty()
        );
        assert_eq!(
            fs::read(path.with_file_name(tombstone.file_name)).unwrap(),
            bytes
        );
    }

    #[test]
    fn an_id_directory_symlink_refuses_every_write_and_leaves_its_target_alone() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let version = read_single_entry(&f.store, &entry).version;
        let tombstone = park_entry(&f.store, &entry, &version);
        let directory = path.parent().unwrap();
        let docs = f.root.path().join("docs");
        fs::create_dir(&docs).unwrap();
        fs::rename(directory, f.root.path().join("saved-discussion-id")).unwrap();
        symlink(&docs, directory).unwrap();

        let old_version = EntryVersion {
            token: "old".to_owned(),
        };
        let store: &dyn DiscussionStore = &f.store;
        let logs = discussion_logs(|| {
            assert_refused(
                store.create_files(&ROOT, &f.id, start_puts()).unwrap(),
                "symlink",
            );
            assert_refused(
                store.replace(&ROOT, &entry, &old_version, &bytes).unwrap(),
                "symlink",
            );
            assert_refused(store.purge(&ROOT, &entry, &old_version).unwrap(), "symlink");
            assert_refused(store.restore(&ROOT, &tombstone).unwrap(), "symlink");
            assert_refused(store.discard(&ROOT, &tombstone).unwrap(), "symlink");
        });
        assert_eq!(fs::read_dir(&docs).unwrap().count(), 0);
        assert_eq!(
            logs,
            vec![
                (
                    tracing::Level::WARN,
                    format!(
                        "Refused discussion write for root {ROOT} at {}: symlink",
                        f.id
                    )
                );
                5
            ]
        );
    }

    #[test]
    fn known_comment_symlinks_are_debug_logged_on_reads_and_warn_on_writes() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("outside.md");
        write_fixture(&sentinel, b"outside").unwrap();
        let name = entry.name.file_name();
        fs::remove_file(&path).unwrap();
        symlink(&sentinel, &path).unwrap();
        let version = EntryVersion {
            token: "old".to_owned(),
        };
        let store: &dyn DiscussionStore = &f.store;

        let logs = discussion_logs(|| {
            assert_symlink(
                store
                    .read(&ROOT, &f.id, Some(&IndexSet::from([entry.name.clone()])))
                    .unwrap(),
                &name,
            );
            assert_refused(
                store.replace(&ROOT, &entry, &version, &bytes).unwrap(),
                "symlink",
            );
            assert_refused(store.purge(&ROOT, &entry, &version).unwrap(), "symlink");
        });
        assert_eq!(fs::read(sentinel).unwrap(), b"outside");
        let warning = format!("Refused discussion write for root {ROOT} at {name}: symlink");
        assert_eq!(
            &logs[..],
            &[
                (
                    tracing::Level::DEBUG,
                    format!("Discussion read encountered a symbolic link at {name}")
                ),
                (tracing::Level::WARN, warning.clone()),
                (tracing::Level::WARN, warning),
            ]
        );
    }

    const BOOT_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

    #[test]
    fn boot_sweep_removes_only_aged_temps_and_empty_directories() {
        let f = Fixture::new();
        let retained = f.directory();
        let empty = f.collection().join(id(9).value());
        fs::create_dir(&empty).unwrap();
        let aged = retained.join(".pbtmp.0123456789abcdef.tmp");
        let recent = retained.join(".pbtmp.fedcba9876543210.tmp");
        let other = retained.join("other.tmp");
        write_fixture(&aged, b"1").unwrap();
        write_fixture(&recent, b"2").unwrap();
        write_fixture(&other, b"3").unwrap();
        let now = 1_790_424_000;
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(now);
        set_mtime(&aged, mtime - BOOT_MIN_AGE * 2);
        set_mtime(&recent, mtime);

        let now = OffsetDateTime::from_unix_timestamp(now.try_into().unwrap()).unwrap();
        assert!(
            f.store
                .sweep_boot_residue(&ROOT, now, BOOT_MIN_AGE)
                .unwrap()
                .is_empty()
        );
        assert_missing(&aged);
        assert!(recent.is_file());
        assert!(other.is_file());
        assert_missing(&empty);
        assert!(retained.is_dir());
    }

    #[test]
    fn sweep_uses_inclusive_millisecond_age_and_recognizes_only_canonical_regular_artifacts() {
        let f = Fixture::new();
        let directory = f.directory();
        let now_seconds = 2_000_000_000;
        let cutoff = SystemTime::UNIX_EPOCH + Duration::from_secs(now_seconds) - BOOT_MIN_AGE;
        let aged = directory.join(".pbtmp.0123456789abcdef.tmp");
        let fresh = directory.join(".pbtmp.0000000000000001.tmp");
        let invalid_temp = directory.join(".pbtmp.000000000000000F.tmp");
        write_fixture(&aged, b"old").unwrap();
        write_fixture(&fresh, b"fresh").unwrap();
        write_fixture(&invalid_temp, b"unrecognized").unwrap();
        set_mtime(&aged, cutoff + Duration::from_micros(999));
        set_mtime(&fresh, cutoff + Duration::from_millis(1));
        set_mtime(&invalid_temp, cutoff);
        let linked_temp = directory.join(".pbtmp.0000000000000002.tmp");
        symlink(&invalid_temp, &linked_temp).unwrap();

        let name = comment(2);
        let marker_tombstone = format!(".pbpurge.{MARKER_NAME}.0123456789abcdef");
        let comment_tombstone = format!(".pbpurge.{}.0123456789abcdef", name.file_name());
        let invalid_tombstone = directory.join(".pbpurge.unexpected.md.0123456789abcdef");
        write_fixture(&directory.join(&marker_tombstone), b"marker").unwrap();
        write_fixture(&directory.join(&comment_tombstone), b"comment").unwrap();
        write_fixture(&invalid_tombstone, b"unrecognized").unwrap();
        let missing = directory.join("missing");
        symlink(&missing, directory.join(name.file_name())).unwrap();
        symlink(
            &missing,
            directory.join(format!(".pbpurge.{MARKER_NAME}.0000000000000001")),
        )
        .unwrap();
        fs::create_dir(directory.join(format!(".pbpurge.{MARKER_NAME}.0000000000000002"))).unwrap();

        let outside = tempfile::tempdir().unwrap();
        let outside_temp = outside.path().join(".pbtmp.0123456789abcdef.tmp");
        write_fixture(&outside_temp, b"outside").unwrap();
        set_mtime(&outside_temp, cutoff);
        symlink(outside.path(), f.collection().join(id(3).value())).unwrap();
        let invalid_id = f.collection().join(f.id.value().replace('-', ""));
        fs::create_dir(&invalid_id).unwrap();
        let misplaced_temp = invalid_id.join(".pbtmp.0123456789abcdef.tmp");
        write_fixture(&misplaced_temp, b"outside collection layout").unwrap();
        set_mtime(&misplaced_temp, cutoff);

        let now = OffsetDateTime::from_unix_timestamp(now_seconds.try_into().unwrap()).unwrap();
        let mut found = f
            .store
            .sweep_boot_residue(&ROOT, now, BOOT_MIN_AGE)
            .unwrap();
        // The adapter keeps traversal order, which is filesystem-defined.
        found.sort_by(|left, right| left.tombstone.file_name.cmp(&right.tombstone.file_name));
        assert_eq!(
            found,
            [
                BootTombstone {
                    tombstone: Tombstone {
                        entry: EntryPath {
                            id: f.id.clone(),
                            name
                        },
                        file_name: comment_tombstone,
                    },
                    target_missing: false,
                },
                BootTombstone {
                    tombstone: Tombstone {
                        entry: EntryPath {
                            id: f.id,
                            name: EntryName::Marker
                        },
                        file_name: marker_tombstone,
                    },
                    target_missing: true,
                },
            ]
        );
        assert_missing(&aged);
        assert!(fresh.is_file());
        assert!(invalid_temp.is_file());
        assert!(fs::symlink_metadata(linked_temp).unwrap().is_symlink());
        assert!(invalid_tombstone.is_file());
        assert!(outside_temp.is_file());
        assert!(misplaced_temp.is_file());
    }

    #[test]
    fn sweep_distinguishes_absence_and_collection_obstructions() {
        let f = Fixture::new();
        let now = OffsetDateTime::UNIX_EPOCH;
        assert_eq!(
            f.store
                .sweep_boot_residue(&ROOT, now, BOOT_MIN_AGE)
                .unwrap(),
            Vec::new()
        );
        let reserved = f.root.path().join(RESERVED_COLLECTION_ROOT);
        write_fixture(&reserved, b"file").unwrap();
        let result = f.store.sweep_boot_residue(&ROOT, now, BOOT_MIN_AGE);
        assert!(
            matches!(result, Err(RootStoreError::Io(error)) if error.to_string() == "discussion collection is not a directory")
        );
        fs::remove_file(&reserved).unwrap();
        symlink(f.root.path().join("missing"), &reserved).unwrap();
        let result = f.store.sweep_boot_residue(&ROOT, now, BOOT_MIN_AGE);
        assert!(
            matches!(result, Err(RootStoreError::Io(error)) if error.to_string() == "symlink:.plainbase")
        );
    }

    #[test]
    fn sweep_warns_and_continues_when_temp_and_directory_deletes_fail() {
        let f = Fixture::new();
        let directory = f.directory();
        let empty = f.collection().join(id(4).value());
        fs::create_dir(&empty).unwrap();
        let aged = directory.join(".pbtmp.0123456789abcdef.tmp");
        write_fixture(&aged, b"old").unwrap();
        set_mtime(&aged, SystemTime::UNIX_EPOCH);
        let now = OffsetDateTime::from_unix_timestamp(2_000_000_000).unwrap();
        let store = f
            .store
            .with_delete(|_| Err(io::Error::other("delete failed")));

        let mut logs = discussion_logs(|| {
            assert!(
                store
                    .sweep_boot_residue(&ROOT, now, BOOT_MIN_AGE)
                    .unwrap()
                    .is_empty()
            );
        });
        logs.sort_by(|left, right| left.1.cmp(&right.1));
        assert_eq!(
            logs,
            [
                (
                    tracing::Level::WARN,
                    format!(
                        "Could not check discussion directory {} for boot cleanup",
                        empty.display()
                    )
                ),
                (
                    tracing::Level::WARN,
                    format!("Could not sweep aged discussion temp {}", aged.display())
                ),
            ]
        );
        assert!(aged.is_file());
        assert!(empty.is_dir());
    }

    #[test]
    fn tombstone_calls_validate_the_entry_name_and_never_follow_a_parked_link() {
        let f = Fixture::new();
        let directory = f.directory();
        let requested = comment(2);
        let invalid = Tombstone {
            entry: EntryPath {
                id: f.id.clone(),
                name: requested.clone(),
            },
            file_name: format!(".pbpurge.{MARKER_NAME}.0123456789abcdef"),
        };
        let unrelated = directory.join(&invalid.file_name);
        write_fixture(&unrelated, b"other entry").unwrap();
        let valid = Tombstone {
            entry: EntryPath {
                id: f.id.clone(),
                name: requested.clone(),
            },
            file_name: format!(".pbpurge.{}.0123456789abcdef", requested.file_name()),
        };
        let target = directory.join(requested.file_name());
        let source = directory.join(&valid.file_name);

        assert_eq!(f.store.tombstone_bytes(&ROOT, &invalid).unwrap(), None);
        assert_refused(
            f.store.restore(&ROOT, &invalid).unwrap(),
            "invalid tombstone",
        );
        assert_refused(
            f.store.discard(&ROOT, &invalid).unwrap(),
            "invalid tombstone",
        );
        assert_eq!(fs::read(&unrelated).unwrap(), b"other entry");

        assert_eq!(f.store.tombstone_bytes(&ROOT, &valid).unwrap(), None);
        assert_eq!(f.store.restore(&ROOT, &valid).unwrap(), StoreWrite::Missing);
        assert_eq!(f.store.discard(&ROOT, &valid).unwrap(), StoreWrite::Missing);

        symlink(&unrelated, &source).unwrap();
        assert_eq!(f.store.tombstone_bytes(&ROOT, &valid).unwrap(), None);
        assert_refused(f.store.restore(&ROOT, &valid).unwrap(), "symlink");
        assert_refused(f.store.discard(&ROOT, &valid).unwrap(), "symlink");
        assert_eq!(fs::read_link(source).unwrap(), unrelated);
        assert_missing(&target);
    }

    #[test]
    fn restore_reuses_the_no_replace_fallback_after_inspecting_the_target() {
        let mut f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let version = read_single_entry(&f.store, &entry).version;
        let tombstone = park_entry(&f.store, &entry, &version);
        let source = path.with_file_name(&tombstone.file_name);
        f.store.rename_no_replace = Box::new(|_, target| {
            write_fixture(target, b"new target").unwrap();
            Err(Errno::NOTSUP)
        });

        assert_failed(
            f.store.restore(&ROOT, &tombstone).unwrap(),
            &path.display().to_string(),
            false,
        );
        assert_eq!(fs::read(&path).unwrap(), b"new target");
        assert_eq!(fs::read(&source).unwrap(), bytes);

        fs::remove_file(&path).unwrap();
        f.store.rename_no_replace = Box::new(|_, _| Err(Errno::NOTSUP));
        assert_tombstone_write(f.store.restore(&ROOT, &tombstone).unwrap());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_missing(&source);
    }

    #[test]
    fn a_purge_whose_move_back_is_blocked_keeps_the_tombstone() {
        assert_purge_rollback_is_blocked(
            false,
            "purge version changed and tombstone could not be restored",
        );
    }

    #[test]
    fn a_purge_whose_hash_and_move_back_both_fail_keeps_the_tombstone() {
        assert_purge_rollback_is_blocked(true, "hash failed; tombstone could not be restored");
    }

    fn assert_purge_rollback_is_blocked(hash_fails: bool, cause: &str) {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let recreated = path.clone();
        let (sent, received) = mpsc::channel();
        let store = f.store.with_hash_file(move |path, cap| {
            if !is_purge_tombstone(path) {
                return capped_sha256(path, cap);
            }
            if !hash_fails {
                read_bounded(path, cap + 1)?;
            }
            sent.send(()).unwrap();
            write_fixture(&recreated, b"new target")?;
            if hash_fails {
                Err(io::Error::other("hash failed"))
            } else {
                Ok(EntryVersion {
                    token: "different".to_owned(),
                })
            }
        });
        let expected = read_single_entry(&store, &entry).version;

        assert_failed(store.purge(&ROOT, &entry, &expected).unwrap(), cause, true);
        received.try_recv().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new target");
        let artifacts = mutation_artifacts(path.parent().unwrap());
        assert_eq!(artifacts.len(), 1);
        assert!(is_purge_tombstone(&artifacts[0]));
        assert_eq!(fs::read(&artifacts[0]).unwrap(), bytes);
    }

    #[test]
    fn a_root_lost_mid_replace_throws_root_unavailable() {
        let f = Fixture::new();
        let bytes = marker_bytes();
        write_fixture(&f.directory().join(MARKER_NAME), &bytes).unwrap();
        let root = f.root.path().to_owned();
        let entry = EntryPath {
            id: f.id,
            name: EntryName::Marker,
        };
        let store = f.store.with_atomics(Arc::new(MoveHook::new(
            move |source: &Path, target: &Path| {
                fs::remove_dir_all(&root)?;
                RealFileAtomics.atomic_move(source, target)
            },
        )));
        let expected = read_single_entry(&store, &entry).version;

        assert!(matches!(store.replace(&ROOT, &entry, &expected, &bytes),
            Err(RootStoreError::Unavailable(error)) if error.root == ROOT && error.reason == UnavailableCause::Vanished));
    }

    #[test]
    fn stale_version_replace_is_mismatch_and_keeps_bytes() {
        let f = Fixture::new();
        f.store.create_files(&ROOT, &f.id, native_puts()).unwrap();
        let entry = EntryPath {
            id: f.id,
            name: comment(2),
        };
        let initial = read_single_entry(&f.store, &entry);
        let replacement = b"replacement\n";
        assert!(matches!(
            f.store
                .replace(&ROOT, &entry, &initial.version, replacement)
                .unwrap(),
            StoreWrite::Written(_)
        ));
        let stale = f
            .store
            .replace(&ROOT, &entry, &initial.version, COMMENT_BYTES)
            .unwrap();
        assert!(
            matches!(stale, StoreWrite::Mismatch { current } if current.as_ref() != Some(&initial.version))
        );
        assert_eq!(
            read_single_entry(&f.store, &entry).take().unwrap(),
            replacement
        );
    }

    #[test]
    fn replace_rechecks_identity_after_rehashing_the_target() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let replacement = f.directory().join("same-content.tmp");
        write_fixture(&replacement, &bytes).unwrap();
        let hashes = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&hashes);
        let store = f.store.with_hash_file(move |path, cap| {
            let version = capped_sha256(path, cap)?;
            if calls.fetch_add(1, Ordering::Relaxed) == 1 {
                fs::rename(&replacement, path)?;
            }
            Ok(version)
        });
        let expected = read_single_entry(&store, &entry).version;

        assert_eq!(
            store
                .replace(&ROOT, &entry, &expected, b"replacement")
                .unwrap(),
            StoreWrite::Mismatch {
                current: Some(expected)
            }
        );
        assert_eq!(hashes.load(Ordering::Relaxed), 3);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
    }

    #[test]
    fn replace_cleanup_failure_takes_precedence_over_a_mismatch() {
        let f = Fixture::new();
        let (entry, path, _) = seed_encoded_comment(&f);
        let edited = path.clone();
        let store = f
            .store
            .with_on_temp_path(move |_| write_bytes(File::create(&edited)?, b"external"))
            .with_delete(|_| Err(io::Error::other("temp cleanup failed")));
        let expected = read_single_entry(&store, &entry).version;

        assert_failed(
            store
                .replace(&ROOT, &entry, &expected, b"replacement")
                .unwrap(),
            "temp cleanup failed",
            false,
        );
        assert_eq!(fs::read(&path).unwrap(), b"external");
        let artifacts = mutation_artifacts(path.parent().unwrap());
        assert_eq!(artifacts.len(), 1);
        assert_eq!(fs::read(&artifacts[0]).unwrap(), b"replacement");
    }

    #[test]
    fn replace_publishes_with_create_new_permissions_without_calling_file_atomics_fsync() {
        let f = Fixture::new();
        let (entry, path, _) = seed_encoded_comment(&f);
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let store =
            f.store
                .with_atomics(Arc::new(MoveHook::new(|source: &Path, target: &Path| {
                    RealFileAtomics.atomic_move(source, target)
                })));
        let expected = read_single_entry(&store, &entry).version;
        let replacement = b"replacement";

        assert_eq!(
            store
                .replace(&ROOT, &entry, &expected, replacement)
                .unwrap(),
            StoreWrite::Written(Written {
                versions: IndexMap::from([(
                    entry.name.clone(),
                    content_version(replacement, entry.name.cap())
                )]),
                tombstone: None,
            })
        );
        assert_eq!(fs::metadata(path).unwrap().permissions().mode(), mode);
    }

    #[test]
    fn purge_rehashes_and_restores_the_bytes_that_actually_moved() {
        let f = Fixture::new();
        let (entry, path, _) = seed_encoded_comment(&f);
        let store = f.store.with_hash_file(|path, cap| {
            let version = capped_sha256(path, cap)?;
            if !is_purge_tombstone(path) {
                write_bytes(File::create(path)?, b"new bytes")?;
            }
            Ok(version)
        });
        let expected = read_single_entry(&store, &entry).version;

        assert_eq!(
            store.purge(&ROOT, &entry, &expected).unwrap(),
            StoreWrite::Mismatch {
                current: Some(content_version(b"new bytes", entry.name.cap())),
            }
        );
        assert_eq!(fs::read(&path).unwrap(), b"new bytes");
        assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
    }

    #[test]
    fn purge_hash_unwind_restores_the_entry() {
        let f = Fixture::new();
        let (entry, path, bytes) = seed_encoded_comment(&f);
        let store = f.store.with_hash_file(|path, cap| {
            assert!(!is_purge_tombstone(path), "hash panicked");
            capped_sha256(path, cap)
        });
        let expected = read_single_entry(&store, &entry).version;

        assert_failed(
            store.purge(&ROOT, &entry, &expected).unwrap(),
            "hash panicked",
            false,
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(mutation_artifacts(path.parent().unwrap()).is_empty());
    }

    #[test]
    fn purge_parks_the_original_inode_under_a_canonical_tombstone_name() {
        let f = Fixture::new();
        let (entry, path, _) = seed_encoded_comment(&f);
        let bytes = vec![b'x'; entry.name.cap() + 1];
        write_bytes(File::create(&path).unwrap(), &bytes).unwrap();
        let before = fs::symlink_metadata(&path).unwrap();
        let expected = read_single_entry(&f.store, &entry).version;
        let result = f.store.purge(&ROOT, &entry, &expected).unwrap();

        let StoreWrite::Written(Written {
            versions,
            tombstone: Some(tombstone),
        }) = result
        else {
            panic!("expected a parked entry, got {result:?}");
        };
        assert!(versions.is_empty());
        assert_eq!(tombstone.entry, entry);
        let prefix = format!(".pbpurge.{}.", entry.name.file_name());
        let suffix = tombstone.file_name.strip_prefix(&prefix).unwrap();
        assert_eq!(suffix.len(), 16);
        assert!(
            suffix
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        assert_missing(&path);
        let parked = path.with_file_name(tombstone.file_name);
        let after = fs::symlink_metadata(&parked).unwrap();
        assert!(same_identity(&before, &after));
        assert_eq!(fs::read(parked).unwrap(), bytes);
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
        let store = f
            .store
            .with_hash_file(|_, _| panic!("read must not hash the file again"))
            .with_read_entry_bytes(move |path, maximum| {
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
        assert_eq!(raw.take().unwrap(), prefix);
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
        let store = f
            .store
            .with_hash_file(|_, _| panic!("read must not hash the file again"))
            .with_read_entry_bytes(move |path, maximum| {
                if path.file_name().unwrap() != MARKER_NAME
                    && observed.fetch_add(1, Ordering::Relaxed) == 0
                {
                    fs::write(path, vec![b'x'; maximum + 32])?;
                }
                read_bounded(path, maximum)
            });
        let mut read = store.read(&ROOT, &f.id, None).unwrap();
        assert!(matches!(read, EntriesRead::Present { .. }));
        let assembled =
            DiscussionAssembly::assemble(&f.id, &mut read, &|_| true, &mut |_| {}).unwrap();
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
            Ok(DiscussionRead::Incomplete { .. })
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
    fn stamp_framing_matches_persisted_stamps() {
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
