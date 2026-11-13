//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionAssembly.kt`.

use super::{
    Comment, CommentRecord, Decoded, DiscussionCodec, DiscussionId, DiscussionRecord, EntriesRead,
    EntryName, EntryVersion, MARKER_NAME, RawEntry, Unreadable, UnreadableReason,
};
use crate::kt;
use crate::page::{FrontmatterBlock, PageId};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiscussionRead {
    Absent,
    Incomplete { comment_names: Vec<String> },
    Unreadable(DiscussionReadUnreadable),
    Failed { cause: String },
    // Boxed because the records are far larger than the other variants (clippy `large_enum_variant`).
    Ok { files: Box<DiscussionFiles> },
}

/// Kotlin `DiscussionRead.Unreadable`, prefixed because the codec's `Unreadable` shares the package.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionReadUnreadable {
    pub reason: UnreadableReason,
    pub entry: String,
    pub page_id: Option<PageId>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionFiles {
    pub marker: Stored<DiscussionRecord>,
    pub comments: Vec<Stored<CommentRecord>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stored<T> {
    pub name: EntryName,
    pub version: EntryVersion,
    pub value: T,
}

/// Folds the raw entries of one discussion into what its files say.
#[derive(Debug)]
pub struct DiscussionAssembly;

impl DiscussionAssembly {
    /// Kotlin defaults `retain` to keep every comment and `on_comment` to do nothing.
    ///
    /// `read` stays the caller's, as in Kotlin, but every entry's bytes are taken from it.
    pub fn assemble(
        id: &DiscussionId,
        read: &mut EntriesRead,
        retain: &dyn Fn(&Comment) -> bool,
        on_comment: &mut dyn FnMut(&Stored<CommentRecord>),
    ) -> DiscussionRead {
        match read {
            EntriesRead::Absent => DiscussionRead::Absent,
            EntriesRead::Failed { cause } => DiscussionRead::Failed {
                cause: cause.clone(),
            },
            EntriesRead::Symlinked(symlinked) => unreadable(
                UnreadableReason::Symlink,
                symlinked.entry.clone(),
                None,
                None,
            ),
            EntriesRead::TooMany(too_many) => Self::too_many(id, too_many.marker.as_mut()),
            EntriesRead::Present { entries, .. } => Self::present(id, entries, retain, on_comment),
        }
    }

    fn too_many(id: &DiscussionId, marker: Option<&mut RawEntry>) -> DiscussionRead {
        let page_id = marker.and_then(|marker| {
            let marker_bytes = marker.take();
            let detection = FrontmatterBlock::detect(&marker_bytes);
            match DiscussionCodec::decode_discussion_detected(&marker_bytes, detection) {
                Decoded::Ok(record) => Some(record.fields().page.page_id),
                Decoded::Unreadable(_) => {
                    DiscussionCodec::peek_page_id_detected(&marker_bytes, detection)
                }
            }
        });
        unreadable(
            UnreadableReason::TooManyComments,
            format!("{}/", id.value()),
            page_id,
            None,
        )
    }

    fn present(
        id: &DiscussionId,
        raw_entries: &mut [RawEntry],
        retain: &dyn Fn(&Comment) -> bool,
        on_comment: &mut dyn FnMut(&Stored<CommentRecord>),
    ) -> DiscussionRead {
        let mut accumulator = Accumulator::new(id.clone(), retain, on_comment);
        // Kotlin's `sortedBy` orders a new list and leaves the caller's in place, so this sorts references.
        let mut sorted: Vec<&mut RawEntry> = raw_entries.iter_mut().collect();
        // Entry names are ASCII (the fixed marker name or a rendered UUID), so string order is also UTF-16 order.
        sorted.sort_by_cached_key(|entry| entry.name.file_name());
        for entry in sorted {
            accumulator.accept(entry);
        }
        accumulator.finish()
    }
}

/// Folds entries one at a time, in the order given, and remembers which failure the read reports.
pub struct Accumulator<'a> {
    id: DiscussionId,
    retain: &'a dyn Fn(&Comment) -> bool,
    on_comment: &'a mut dyn FnMut(&Stored<CommentRecord>),
    comments: Vec<Stored<CommentRecord>>,
    comment_names: Vec<String>,
    page_id: Option<PageId>,
    first_unreadable: Option<DiscussionReadUnreadable>,
    first_mismatch: Option<String>,
    marker: Option<Stored<DiscussionRecord>>,
    marker_present: bool,
}

impl std::fmt::Debug for Accumulator<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Accumulator")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<'a> Accumulator<'a> {
    /// Kotlin defaults `retain` to keep every comment and `on_comment` to do nothing.
    pub fn new(
        id: DiscussionId,
        retain: &'a dyn Fn(&Comment) -> bool,
        on_comment: &'a mut dyn FnMut(&Stored<CommentRecord>),
    ) -> Self {
        Self {
            id,
            retain,
            on_comment,
            comments: Vec::new(),
            comment_names: Vec::new(),
            page_id: None,
            first_unreadable: None,
            first_mismatch: None,
            marker: None,
            marker_present: false,
        }
    }

    pub fn accept(&mut self, entry: &mut RawEntry) {
        if entry.name == EntryName::Marker {
            self.marker_present = true;
        }
        if let EntryName::Comment(comment) = &entry.name {
            self.comment_names.push(comment.file_name());
        }
        let bytes = entry.take();
        let incomplete = (!entry.complete).then(|| Unreadable {
            reason: UnreadableReason::BadValue,
            detail: entry
                .failure_detail
                .clone()
                .unwrap_or_else(|| "entry exceeds its size cap".to_owned()),
        });
        match &entry.name {
            EntryName::Marker => {
                let detection = FrontmatterBlock::detect(&bytes);
                let decoded = match incomplete {
                    Some(failure) => Decoded::Unreadable(failure),
                    None => DiscussionCodec::decode_discussion_detected(&bytes, detection),
                };
                match decoded {
                    Decoded::Unreadable(failure) => {
                        self.page_id = DiscussionCodec::peek_page_id_detected(&bytes, detection);
                        self.unreadable(&entry.name, failure);
                    }
                    Decoded::Ok(record) => {
                        let fields = record.fields();
                        self.page_id = Some(fields.page.page_id);
                        let mismatched = fields.id != self.id;
                        self.marker = Some(Stored {
                            name: EntryName::Marker,
                            version: entry.version.clone(),
                            value: record,
                        });
                        if mismatched {
                            self.mismatch(MARKER_NAME.to_owned());
                        }
                    }
                }
            }
            EntryName::Comment(name) => {
                let decoded = match incomplete {
                    Some(failure) => Decoded::Unreadable(failure),
                    None => DiscussionCodec::decode_comment(&bytes),
                };
                match decoded {
                    Decoded::Unreadable(failure) => self.unreadable(&entry.name, failure),
                    Decoded::Ok(comment) => {
                        let mismatched = comment.id != name.id || comment.discussion_id != self.id;
                        let stored = Stored {
                            name: entry.name.clone(),
                            version: entry.version.clone(),
                            value: comment,
                        };
                        (self.on_comment)(&stored);
                        if (self.retain)(name) {
                            self.comments.push(stored);
                        }
                        if mismatched {
                            self.mismatch(name.file_name());
                        }
                    }
                }
            }
        }
    }

    fn unreadable(&mut self, name: &EntryName, failure: Unreadable) {
        let file_name = name.file_name();
        // hazard 2: Kotlin's `<` on `String` is UTF-16 order, `kt::cmp_utf16` here.
        // hazard 11: Kotlin's `checkNotNull` sits behind its own null test and cannot throw; `is_none_or` has no
        // unwrap at all.
        if self
            .first_unreadable
            .as_ref()
            .is_none_or(|first| kt::cmp_utf16(&file_name, &first.entry) == std::cmp::Ordering::Less)
        {
            self.first_unreadable = Some(DiscussionReadUnreadable {
                reason: failure.reason,
                entry: file_name,
                page_id: self.page_id,
                detail: Some(failure.detail),
            });
        }
    }

    fn mismatch(&mut self, name: String) {
        // hazard 2: Kotlin's `<` on `String` is UTF-16 order, `kt::cmp_utf16` here.
        // hazard 11: Kotlin's `checkNotNull` sits behind its own null test and cannot throw; `is_none_or` has no
        // unwrap at all.
        if self
            .first_mismatch
            .as_ref()
            .is_none_or(|first| kt::cmp_utf16(&name, first) == std::cmp::Ordering::Less)
        {
            self.first_mismatch = Some(name);
        }
    }

    pub fn finish(self) -> DiscussionRead {
        if !self.marker_present {
            let mut comment_names = self.comment_names;
            // hazard 2: Kotlin `sorted()` on `String` is UTF-16 order.
            comment_names.sort_by(|a, b| kt::cmp_utf16(a, b));
            return DiscussionRead::Incomplete { comment_names };
        }
        // A comment that fails before the marker is read records no page id; the marker's, found later, wins.
        if let Some(failure) = self.first_unreadable {
            return DiscussionRead::Unreadable(DiscussionReadUnreadable {
                page_id: self.page_id.or(failure.page_id),
                ..failure
            });
        }
        if let Some(mismatch) = self.first_mismatch {
            return unreadable(UnreadableReason::BadValue, mismatch, self.page_id, None);
        }
        let Some(marker) = self.marker else {
            return unreadable(
                UnreadableReason::BadValue,
                MARKER_NAME.to_owned(),
                self.page_id,
                None,
            );
        };
        let mut comments = self.comments;
        // hazard 2: Kotlin `sortedBy` on a `String` key is a stable sort in UTF-16 order.
        comments.sort_by(|a, b| kt::cmp_utf16(&a.name.file_name(), &b.name.file_name()));
        DiscussionRead::Ok {
            files: Box::new(DiscussionFiles { marker, comments }),
        }
    }
}

fn unreadable(
    reason: UnreadableReason,
    entry: String,
    page_id: Option<PageId>,
    detail: Option<String>,
) -> DiscussionRead {
    DiscussionRead::Unreadable(DiscussionReadUnreadable {
        reason,
        entry,
        page_id,
        detail,
    })
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use time::{Date, Month, OffsetDateTime};

    use super::*;
    use crate::content::TreePath;
    use crate::discussion::{
        Actor, Anchor, Author, AuthorKind, CommentId, DiscussionRecordFields, DiscussionStatus,
        FrontmatterExtras, PageRef, TooMany,
    };
    use crate::principal::SubjectKey;

    const DISCUSSION_TEXT: &str = "01900000-0000-7000-8000-000000000001";
    const COMMENT_TEXT: &str = "01900000-0000-7000-8000-000000000002";
    const PAGE_TEXT: &str = "0190aaaa-0000-4000-8000-000000000003";

    fn discussion_id() -> DiscussionId {
        DiscussionId::require(DISCUSSION_TEXT).unwrap()
    }

    fn comment_id() -> CommentId {
        CommentId::require(COMMENT_TEXT).unwrap()
    }

    fn page_id() -> PageId {
        PageId::require(PAGE_TEXT).unwrap()
    }

    fn comment_name(id: CommentId) -> EntryName {
        EntryName::Comment(Comment { id })
    }

    /// Kotlin `Instant.parse("2026-09-23T10:00:00.000Z")`.
    fn when() -> OffsetDateTime {
        Date::from_calendar_date(2026, Month::September, 23)
            .unwrap()
            .with_hms(10, 0, 0)
            .unwrap()
            .assume_utc()
    }

    fn ada() -> Author {
        Author {
            actor: Actor {
                subject: SubjectKey::new("builtin", "u-1").unwrap(),
                label: "Ada".to_owned(),
            },
            kind: AuthorKind::Human,
        }
    }

    fn marker_record() -> DiscussionRecord {
        DiscussionRecord::new(DiscussionRecordFields {
            id: discussion_id(),
            page: PageRef {
                page_id: page_id(),
                path: TreePath::require("guides/setup.md").unwrap(),
            },
            status: DiscussionStatus::Open,
            created: when(),
            started_by: ada(),
            status_change: None,
            anchor: Anchor::Page {
                content_hash: format!("sha256:{}", "a".repeat(64)),
                commit: None,
            },
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })
        .unwrap()
    }

    /// Kotlin `commentRecord(discussionId = DISCUSSION_ID)`.
    fn comment_record(discussion_id: DiscussionId) -> CommentRecord {
        CommentRecord {
            id: comment_id(),
            discussion_id,
            author: ada(),
            created: when(),
            edited_at: None,
            retraction: None,
            body: "Hi\n".to_owned(),
            extras: FrontmatterExtras::NONE,
        }
    }

    fn marker_entry() -> RawEntry {
        raw(
            EntryName::Marker,
            DiscussionCodec::encode_discussion(&marker_record()).unwrap(),
        )
    }

    fn comment_entry() -> RawEntry {
        raw(
            comment_name(comment_id()),
            DiscussionCodec::encode_comment(&comment_record(discussion_id())).unwrap(),
        )
    }

    fn raw(name: EntryName, bytes: Vec<u8>) -> RawEntry {
        RawEntry::new(
            name,
            bytes,
            EntryVersion {
                token: "v1".to_owned(),
            },
            true,
            None,
        )
    }

    fn present(entries: Vec<RawEntry>, comment_count: i32) -> EntriesRead {
        EntriesRead::Present {
            entries,
            comment_count,
        }
    }

    /// `assemble` with Kotlin's default `retain` and `on_comment`.
    fn assemble(id: &DiscussionId, read: &mut EntriesRead) -> DiscussionRead {
        DiscussionAssembly::assemble(id, read, &|_| true, &mut |_| {})
    }

    fn ok_files(read: DiscussionRead) -> DiscussionFiles {
        match read {
            DiscussionRead::Ok { files } => *files,
            other => panic!("expected an ok read, got {other:?}"),
        }
    }

    fn unreadable_of(read: DiscussionRead) -> DiscussionReadUnreadable {
        match read {
            DiscussionRead::Unreadable(unreadable) => unreadable,
            other => panic!("expected an unreadable read, got {other:?}"),
        }
    }

    fn entries_of(read: &mut EntriesRead) -> &mut [RawEntry] {
        match read {
            EntriesRead::Present { entries, .. } => entries,
            other => panic!("expected a present read, got {other:?}"),
        }
    }

    /// Kotlin `shouldThrow<IllegalStateException> { entry.take() }`: the second take is the `checkNotNull` panic.
    fn assert_taken(entry: &mut RawEntry) {
        let failure = catch_unwind(AssertUnwindSafe(|| entry.take()))
            .expect_err("a taken entry must refuse a second take");
        let message = failure
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| failure.downcast_ref::<&str>().copied());
        assert_eq!(message, Some("entry bytes were already consumed"));
    }

    #[test]
    fn unknown_entries_leave_a_discussion_ok() {
        let mut read = present(vec![marker_entry(), comment_entry()], 1);
        let files = ok_files(assemble(&discussion_id(), &mut read));
        let names: Vec<EntryName> = files
            .comments
            .iter()
            .map(|comment| comment.name.clone())
            .collect();
        assert_eq!(names, vec![comment_name(comment_id())]);
    }

    #[test]
    fn only_unknown_entries_is_incomplete() {
        let mut read = present(Vec::new(), 0);
        assert_eq!(
            assemble(&discussion_id(), &mut read),
            DiscussionRead::Incomplete {
                comment_names: Vec::new()
            }
        );
    }

    #[test]
    fn cross_check_failures_carry_the_marker_page_id() {
        let other_id = DiscussionId::require("01900000-0000-7000-8000-000000000009").unwrap();
        let mut read = present(vec![marker_entry()], 0);
        let wrong_discussion_id = unreadable_of(assemble(&other_id, &mut read));
        assert_eq!(wrong_discussion_id.reason, UnreadableReason::BadValue);
        assert_eq!(wrong_discussion_id.entry, "discussion.md");
        assert_eq!(wrong_discussion_id.page_id, Some(page_id()));

        let wrong_comment = comment_record(other_id);
        let mut entries = present(
            vec![
                marker_entry(),
                raw(
                    comment_name(comment_id()),
                    DiscussionCodec::encode_comment(&wrong_comment).unwrap(),
                ),
            ],
            1,
        );
        let read = unreadable_of(assemble(&discussion_id(), &mut entries));
        assert_eq!(read.reason, UnreadableReason::BadValue);
        assert_eq!(read.entry, format!("{COMMENT_TEXT}.md"));
        assert_eq!(read.page_id, Some(page_id()));
    }

    #[test]
    fn accumulator_prefers_a_malformed_comment_over_a_marker_identity_mismatch() {
        let other_id = DiscussionId::require("01900000-0000-7000-8000-000000000009").unwrap();
        let name = comment_name(comment_id());
        let mut on_comment =
            |_: &Stored<CommentRecord>| panic!("a malformed comment must not reach the callback");
        let mut accumulator = Accumulator::new(other_id, &|_| true, &mut on_comment);
        accumulator.accept(&mut raw(name.clone(), vec![0xff]));
        accumulator.accept(&mut marker_entry());

        let result = unreadable_of(accumulator.finish());
        assert_eq!(result.reason, UnreadableReason::BadValue);
        assert_eq!(result.entry, name.file_name());
        assert_eq!(result.page_id, Some(page_id()));
        assert_eq!(result.detail.as_deref(), Some("frontmatter is absent"));
    }

    #[test]
    fn the_first_malformed_entry_in_name_order_decides() {
        let first =
            comment_name(CommentId::require("01900000-0000-7000-8000-000000000003").unwrap());
        let second =
            comment_name(CommentId::require("01900000-0000-7000-8000-000000000004").unwrap());
        let mut read = present(
            vec![
                marker_entry(),
                raw(second, vec![0xff]),
                raw(first.clone(), vec![0xfe]),
            ],
            2,
        );
        let result = unreadable_of(assemble(&discussion_id(), &mut read));
        assert_eq!(result.entry, first.file_name());
    }

    #[test]
    fn a_failed_read_assembles_to_failed() {
        let mut read = EntriesRead::Failed {
            cause: "disk fault".to_owned(),
        };
        assert_eq!(
            assemble(&discussion_id(), &mut read),
            DiscussionRead::Failed {
                cause: "disk fault".to_owned()
            }
        );
    }

    #[test]
    fn too_many_entries_assemble_unreadable_with_the_page_id() {
        let mut read = EntriesRead::TooMany(TooMany {
            count: 1_001,
            marker: Some(marker_entry()),
        });
        let result = unreadable_of(assemble(&discussion_id(), &mut read));
        assert_eq!(result.reason, UnreadableReason::TooManyComments);
        assert_eq!(result.entry, format!("{DISCUSSION_TEXT}/"));
        assert_eq!(result.page_id, Some(page_id()));
    }

    #[test]
    fn unreadable_marker_reuses_detection_for_page_id_fallback() {
        for ending in ["\n", "\r\n", "\r"] {
            let text = format!(
                "\u{feff}---{ending}page_id: \"{}\"{ending}...{ending}",
                page_id().value()
            );
            let mut read = present(vec![raw(EntryName::Marker, text.into_bytes())], 0);
            let failure = unreadable_of(assemble(&discussion_id(), &mut read));
            assert_eq!(failure.page_id, Some(page_id()));
        }
    }

    #[test]
    fn an_escaped_page_id_survives_the_over_limit_path() {
        let marker_bytes =
            kt::decode_to_string(&DiscussionCodec::encode_discussion(&marker_record()).unwrap())
                .replace(PAGE_TEXT, &format!("\\u0030{}", &PAGE_TEXT[1..]))
                .into_bytes();
        let marker = RawEntry::new(
            EntryName::Marker,
            marker_bytes,
            EntryVersion {
                token: "v1".to_owned(),
            },
            true,
            None,
        );

        let mut read = EntriesRead::TooMany(TooMany {
            count: 1_001,
            marker: Some(marker),
        });
        let result = unreadable_of(assemble(&discussion_id(), &mut read));

        assert_eq!(result.reason, UnreadableReason::TooManyComments);
        assert_eq!(result.page_id, Some(page_id()));
    }

    #[test]
    fn assembly_releases_each_raw_entry() {
        let mut read = present(vec![marker_entry(), comment_entry()], 1);
        assemble(&discussion_id(), &mut read);
        entries_of(&mut read).iter_mut().for_each(assert_taken);
    }

    #[test]
    fn retain_keeps_only_the_window_and_assembly_precedence_is_unchanged() {
        let ids = vec![
            CommentId::require("01900000-0000-7000-8000-000000000003").unwrap(),
            CommentId::require("01900000-0000-7000-8000-000000000004").unwrap(),
            CommentId::require("01900000-0000-7000-8000-000000000005").unwrap(),
        ];
        let mut entries = vec![marker_entry()];
        entries.extend(ids.iter().map(|id| {
            let record = CommentRecord {
                id: id.clone(),
                ..comment_record(discussion_id())
            };
            raw(
                comment_name(id.clone()),
                DiscussionCodec::encode_comment(&record).unwrap(),
            )
        }));
        let mut read = present(entries, 3);
        let mut seen = Vec::new();
        let result = ok_files(DiscussionAssembly::assemble(
            &discussion_id(),
            &mut read,
            &|_| false,
            &mut |stored| match &stored.name {
                EntryName::Comment(comment) => seen.push(comment.id.clone()),
                EntryName::Marker => panic!("only comments reach on_comment"),
            },
        ));

        assert_eq!(result.comments, Vec::new());
        assert_eq!(seen, ids);
        entries_of(&mut read).iter_mut().for_each(assert_taken);

        let incomplete_id = DiscussionId::require("01900000-0000-7000-8000-000000000006").unwrap();
        let bad_comment = raw(
            comment_name(comment_id()),
            DiscussionCodec::encode_comment(&comment_record(discussion_id())).unwrap(),
        );
        let mut read = present(vec![bad_comment], 1);
        assert_eq!(
            DiscussionAssembly::assemble(&incomplete_id, &mut read, &|_| false, &mut |_| {}),
            DiscussionRead::Incomplete {
                comment_names: vec![comment_name(comment_id()).file_name()]
            }
        );
        assert_taken(&mut entries_of(&mut read)[0]);
    }

    // Not in the Kotlin suite. Expected values from the compiled Kotlin `DiscussionAssembly.assemble` on JDK 25.0.2.
    #[test]
    fn an_incomplete_entry_is_bad_value_with_its_failure_detail_or_the_size_cap_detail() {
        for (detail, expected) in [
            (None, "entry exceeds its size cap"),
            (Some("short read"), "short read"),
        ] {
            let comment = RawEntry::new(
                comment_name(comment_id()),
                DiscussionCodec::encode_comment(&comment_record(discussion_id())).unwrap(),
                EntryVersion {
                    token: "v1".to_owned(),
                },
                false,
                detail.map(str::to_owned),
            );
            let mut read = present(vec![marker_entry(), comment], 1);
            assert_eq!(
                assemble(&discussion_id(), &mut read),
                unreadable(
                    UnreadableReason::BadValue,
                    format!("{COMMENT_TEXT}.md"),
                    Some(page_id()),
                    Some(expected.to_owned()),
                )
            );
        }
        // An incomplete marker still lends the page id its first lines name.
        let marker = RawEntry::new(
            EntryName::Marker,
            DiscussionCodec::encode_discussion(&marker_record()).unwrap(),
            EntryVersion {
                token: "v1".to_owned(),
            },
            false,
            None,
        );
        let mut read = present(vec![marker], 0);
        assert_eq!(
            assemble(&discussion_id(), &mut read),
            unreadable(
                UnreadableReason::BadValue,
                "discussion.md".to_owned(),
                Some(page_id()),
                Some("entry exceeds its size cap".to_owned()),
            )
        );
    }
}
