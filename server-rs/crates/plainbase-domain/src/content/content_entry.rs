//! Port of `server/src/main/kotlin/com/plainbase/domain/content/ContentEntry.kt`.

use crate::content::{FolderMeta, TreePath};

/// A non-ignored entry discovered by a content store scan.
///
/// Every entry is addressed by an NFC-normalized [`TreePath`]. The scan also retains, per file, the **raw
/// on-disk name** of the entry's final segment (the byte-form actually present on the filesystem) so a
/// later read goes through that retained name rather than re-deriving it from the NFC path. On a
/// normalization-preserving filesystem, re-deriving the on-disk name from the NFC [`TreePath`] would open
/// the collision *loser* (or nothing) when the winner's raw name is the non-NFC byte-form.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContentEntry {
    File(ContentFile),
    Folder(ContentFolder),
}

impl ContentEntry {
    /// The NFC-normalized, content-root-relative path of this entry.
    pub fn path(&self) -> &TreePath {
        match self {
            Self::File(file) => &file.path,
            Self::Folder(folder) => &folder.path,
        }
    }
}

/// A regular file in the content tree (a Markdown page, an asset, a `.meta.yaml` sidecar).
///
/// `raw_name` is the final on-disk path segment's exact byte-form (decoded as the platform's filename
/// charset, which is UTF-8 on the supported platforms). It is usually equal to `path.name()`, but differs
/// when the on-disk name is the non-NFC form of a precomposed character: reads use `raw_name`, never a name
/// re-derived from `path`.
// Open question, left to the filesystem adapter: Kotlin decodes names to a `String`, so a non-UTF-8 name
// arrives with replacement characters. A Rust adapter must choose how such a name reaches this `String`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentFile {
    pub path: TreePath,
    pub raw_name: String,
}

/// A directory in the content tree. `meta` carries the parsed `_folder.yaml`, if present.
///
/// `raw_name` is the final on-disk segment's exact byte-form, like [`ContentFile::raw_name`]: the
/// slug-collision tie-break compares raw on-disk name bytes, so folders must retain theirs too.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentFolder {
    pub path: TreePath,
    pub raw_name: String,
    pub meta: Option<FolderMeta>,
}

impl ContentFolder {
    /// The Kotlin constructor's defaults: `raw_name` is `path.name()` and `meta` is absent.
    pub fn new(path: TreePath) -> Self {
        let raw_name = path.name().to_owned();
        Self {
            path,
            raw_name,
            meta: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_defaults_its_raw_name_to_the_path_name_and_entries_expose_their_path() {
        let path = TreePath::require("guides/r\u{00e9}union").unwrap();
        let folder = ContentFolder::new(path.clone());
        assert_eq!(folder.raw_name, "r\u{00e9}union");
        assert_eq!(folder.meta, None);
        assert_eq!(ContentEntry::Folder(folder).path(), &path);
        let file = ContentFile {
            path: path.clone(),
            raw_name: "re\u{0301}union".to_owned(),
        };
        assert_eq!(ContentEntry::File(file).path(), &path);
    }
}
