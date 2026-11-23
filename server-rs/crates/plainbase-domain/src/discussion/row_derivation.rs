//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/RowDerivation.kt`.

use time::OffsetDateTime;

use super::{
    Anchor, CommentRecord, DiscussionAssembly, DiscussionFiles, DiscussionId, DiscussionRead,
    DiscussionRowData, EntriesRead, EntryBytesConsumed, EntryName, EntryRowData, EntryVersion,
    IdentityDigest, IdentityDigestError, RowUpdate, Stored, Upsert,
};
use crate::service::RootStoreError;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RowDerivationError {
    #[error(transparent)]
    EntryBytesConsumed(#[from] EntryBytesConsumed),
    #[error(transparent)]
    IdentityDigest(#[from] IdentityDigestError),
    #[error("incomplete discussion comment name count exceeds 2147483647")]
    CommentCountOverflow,
}

impl From<RowDerivationError> for RootStoreError {
    fn from(failure: RowDerivationError) -> Self {
        Self::Other(Box::new(failure))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DerivedDiscussionRow {
    pub update: RowUpdate,
    pub comment_count: i32,
}

/// Derives the discussions.db row of one discussion from its raw entries.
#[derive(Debug)]
pub struct RowDerivation;

impl RowDerivation {
    const MAX_PAGE_PATH_BYTES: usize = 4_096;

    pub fn derive(
        id: &DiscussionId,
        read: &mut EntriesRead,
    ) -> Result<DerivedDiscussionRow, RowDerivationError> {
        let comment_count = match read {
            EntriesRead::Present { comment_count, .. } => *comment_count,
            EntriesRead::TooMany(too_many) => too_many.count,
            _ => 0,
        };
        let mut comments = CommentFold::default();
        // The assembly visitor cannot return an error, so keep the first failed fold.
        let mut comment_result = Ok(());
        let assembled = DiscussionAssembly::assemble(id, read, &|_| false, &mut |stored| {
            if comment_result.is_ok() {
                comment_result = comments.accept(stored);
            }
        });
        comment_result?;
        let update = match assembled? {
            DiscussionRead::Absent => RowUpdate::Delete,
            DiscussionRead::Failed { cause } => RowUpdate::Unknown { cause },
            DiscussionRead::Incomplete { comment_names } => data(DiscussionRowData {
                comment_count: incomplete_comment_count(comment_names.len())?,
                ..DiscussionRowData::new("incomplete")
            }),
            DiscussionRead::Unreadable(unreadable) => data(DiscussionRowData {
                reason: Some(format!("{}:{}", unreadable.reason.wire(), unreadable.entry)),
                page_id: unreadable.page_id,
                comment_count,
                ..DiscussionRowData::new("unreadable")
            }),
            DiscussionRead::Ok { files } => {
                RowUpdate::Upsert(Box::new(Self::derive_ok(&files, comments, comment_count)?))
            }
        };
        Ok(DerivedDiscussionRow {
            update,
            comment_count,
        })
    }

    fn derive_ok(
        files: &DiscussionFiles,
        comments: CommentFold,
        comment_count: i32,
    ) -> Result<Upsert, IdentityDigestError> {
        let marker = files.marker.value.fields();
        // Compare epoch milliseconds as signed 64-bit values, as the JVM server does.
        let updated = [
            Some(marker.created),
            marker.status_change.as_ref().map(|change| change.at),
            marker
                .reattachment
                .as_ref()
                .map(|reattachment| reattachment.at),
            comments.updated,
        ]
        .into_iter()
        .flatten()
        .map(to_epoch_milliseconds)
        .max();
        // Kotlin measures `encodeToByteArray().size`, the UTF-8 byte count, not `length`; that is `str::len`.
        // (Kotlin would encode a lone surrogate as one `?` byte; a Rust string cannot hold one.)
        let page_path = Some(marker.page.path.clone())
            .filter(|path| path.value().len() <= Self::MAX_PAGE_PATH_BYTES);
        let starter_key = IdentityDigest::of(&marker.started_by.actor.subject)?;
        let mut entries = vec![entry(
            &files.marker.name,
            &files.marker.version,
            starter_key.clone(),
        )];
        entries.extend(comments.entries);
        let quote_preview = match &marker.reattachment {
            Some(reattachment) => Some(&reattachment.anchor.capture),
            None => match &marker.anchor {
                Anchor::Quote(quote) => Some(&quote.capture),
                Anchor::Page { .. } => None,
            },
        }
        .map(|capture| Self::clip_utf8(&capture.fields().quote));
        Ok(Upsert {
            row: DiscussionRowData {
                page_id: Some(marker.page.page_id),
                page_path,
                status: Some(marker.status.wire().to_owned()),
                anchor_kind: Some(
                    match marker.anchor {
                        Anchor::Page { .. } => "page",
                        Anchor::Quote(_) => "quote",
                    }
                    .to_owned(),
                ),
                anchor_hash: Some(files.marker.version.token.clone()),
                starter_key: Some(starter_key),
                starter_kind: Some(marker.started_by.kind.wire().to_owned()),
                starter_label: Some(Self::clip_utf8(&marker.started_by.actor.label)),
                quote_preview,
                created: Some(to_epoch_milliseconds(marker.created)),
                updated,
                comment_count,
                ..DiscussionRowData::new("ok")
            },
            entries,
        })
    }

    /// The longest prefix of `value` that fits in 256 UTF-8 bytes, cut between characters.
    // Kotlin walks UTF-16 code points and cuts with `substring` at a UTF-16 index. The index never leaves
    // this function: the result is the same prefix whichever unit counts it, so this cuts at a byte index. Kotlin's
    // width table (1 to 4 bytes by code point) is `char::len_utf8` on every scalar value; only a lone surrogate, which a
    // Rust string cannot hold, would differ.
    pub fn clip_utf8(value: &str) -> String {
        let mut end = 0;
        for character in value.chars() {
            let width = character.len_utf8();
            if end + width > 256 {
                break;
            }
            end += width;
        }
        value[..end].to_owned()
    }
}

fn incomplete_comment_count(length: usize) -> Result<i32, RowDerivationError> {
    i32::try_from(length).map_err(|_| RowDerivationError::CommentCountOverflow)
}

fn data(row: DiscussionRowData) -> RowUpdate {
    RowUpdate::Upsert(Box::new(Upsert {
        row,
        entries: Vec::new(),
    }))
}

fn entry(name: &EntryName, version: &EntryVersion, author_key: String) -> EntryRowData {
    // Kotlin `removePrefix` strips only a present prefix, and `substringBefore` keeps the whole text without a colon.
    let token = &version.token;
    let digest = token.strip_prefix("sha256:").unwrap_or(token);
    let digest = digest.split_once(':').map_or(digest, |(before, _)| before);
    EntryRowData {
        name: name.clone(),
        sha256: digest.to_owned(),
        version: token.clone(),
        author_key,
    }
}

/// Kotlin `Instant.toEpochMilliseconds()`: floored, so an instant before 1970 rounds down.
fn to_epoch_milliseconds(instant: OffsetDateTime) -> i64 {
    // Even the largest year supported by OffsetDateTime fits in i64 after conversion to milliseconds.
    i64::try_from(instant.unix_timestamp_nanos().div_euclid(1_000_000))
        .expect("the time crate's year range fits in i64 milliseconds")
}

/// Folds each comment into its entry row and the latest of its timestamps, without keeping its body.
#[derive(Default)]
struct CommentFold {
    entries: Vec<EntryRowData>,
    updated: Option<OffsetDateTime>,
}

impl CommentFold {
    fn accept(&mut self, stored: &Stored<CommentRecord>) -> Result<(), IdentityDigestError> {
        let comment = &stored.value;
        let author_key = IdentityDigest::of(&comment.author.actor.subject)?;
        let timestamps = [
            Some(comment.created),
            comment.edited_at,
            comment.retraction.as_ref().map(|retraction| retraction.at),
        ];
        for timestamp in timestamps.into_iter().flatten() {
            // Compare instants by epoch second then nanosecond, matching the JVM server. is_none_or
            // handles an absent timestamp without an unwrap.
            if self.updated.is_none_or(|updated| timestamp > updated) {
                self.updated = Some(timestamp);
            }
        }
        self.entries
            .push(entry(&stored.name, &stored.version, author_key));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use time::{Date, Month};

    use super::*;
    use crate::content::TreePath;
    use crate::discussion::{
        Actor, AnchorSelection, Author, AuthorKind, Comment, CommentId, DiscussionCodec,
        DiscussionRecord, DiscussionRecordFields, DiscussionStatus, FrontmatterExtras, HeadingPath,
        PageRef, Quote, QuoteCapture, QuoteCaptureFields, RawEntry, Reattachment, Retraction,
        StatusChange, TooMany,
    };
    use crate::kt;
    use crate::page::PageId;
    use crate::principal::SubjectKey;

    const DISCUSSION_TEXT: &str = "01900000-0000-7000-8000-000000000001";
    const COMMENT_TEXT: &str = "01900000-0000-7000-8000-000000000002";
    const PAGE_TEXT: &str = "0190aaaa-0000-4000-8000-000000000003";

    #[test]
    fn oversized_incomplete_comment_count_returns_error() {
        assert_eq!(
            incomplete_comment_count(i32::MAX as usize + 1),
            Err(RowDerivationError::CommentCountOverflow)
        );
    }

    fn discussion_id() -> DiscussionId {
        DiscussionId::require(DISCUSSION_TEXT).unwrap()
    }

    fn comment_id() -> CommentId {
        CommentId::require(COMMENT_TEXT).unwrap()
    }

    fn page_id() -> PageId {
        PageId::require(PAGE_TEXT).unwrap()
    }

    fn page_hash() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    /// Kotlin `instant(hour)`: `2026-09-23T<hour>:00:00.000Z`.
    fn instant(hour: u8) -> OffsetDateTime {
        Date::from_calendar_date(2026, Month::September, 23)
            .unwrap()
            .with_hms(hour, 0, 0)
            .unwrap()
            .assume_utc()
    }

    /// The expected `toEpochMilliseconds()` of a whole-second instant, computed without the code under test.
    fn millis(instant: OffsetDateTime) -> i64 {
        instant.unix_timestamp() * 1_000
    }

    fn actor() -> Actor {
        Actor {
            subject: SubjectKey::new("builtin", "user").unwrap(),
            label: "Ada".to_owned(),
        }
    }

    fn marker_fields() -> DiscussionRecordFields {
        DiscussionRecordFields {
            id: discussion_id(),
            page: PageRef {
                page_id: page_id(),
                path: TreePath::require("guides/setup.md").unwrap(),
            },
            status: DiscussionStatus::Open,
            created: instant(1),
            started_by: Author {
                actor: actor(),
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor: Anchor::Page {
                content_hash: page_hash(),
                commit: None,
            },
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        }
    }

    fn record(fields: DiscussionRecordFields) -> DiscussionRecord {
        DiscussionRecord::new(fields).unwrap()
    }

    fn quote_anchor() -> Quote {
        let capture = QuoteCapture::new(QuoteCaptureFields {
            quote: "q".to_owned(),
            prefix: String::new(),
            suffix: String::new(),
            byte_start: 0,
            byte_end: 1,
            body_start: 0,
            line: 1,
            selection: AnchorSelection::Narrowed,
            heading_path: HeadingPath::EMPTY,
        })
        .unwrap();
        Quote {
            content_hash: page_hash(),
            commit: None,
            capture,
        }
    }

    fn comment_record() -> CommentRecord {
        CommentRecord {
            id: comment_id(),
            discussion_id: discussion_id(),
            author: Author {
                actor: actor(),
                kind: AuthorKind::Human,
            },
            created: instant(1),
            edited_at: None,
            retraction: None,
            body: "Hi\n".to_owned(),
            extras: FrontmatterExtras::NONE,
        }
    }

    fn marker_entry(record: &DiscussionRecord) -> RawEntry {
        raw(
            EntryName::Marker,
            DiscussionCodec::encode_discussion(record).unwrap(),
        )
    }

    fn comment_entry(record: &CommentRecord) -> RawEntry {
        raw(
            EntryName::Comment(Comment {
                id: record.id.clone(),
            }),
            DiscussionCodec::encode_comment(record).unwrap(),
        )
    }

    fn raw(name: EntryName, bytes: Vec<u8>) -> RawEntry {
        RawEntry::new(
            name,
            bytes,
            EntryVersion {
                token: format!("sha256:{}", "b".repeat(64)),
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

    fn upsert(update: RowUpdate) -> Upsert {
        match update {
            RowUpdate::Upsert(upsert) => *upsert,
            other => panic!("expected an upsert, got {other:?}"),
        }
    }

    #[test]
    fn updated_is_the_latest_of_every_timestamp() {
        let base_anchor = quote_anchor();
        let latest = instant(6);
        let marker = DiscussionRecordFields {
            anchor: Anchor::Quote(base_anchor.clone()),
            created: instant(1),
            status_change: Some(StatusChange {
                by: actor(),
                at: instant(2),
            }),
            reattachment: Some(Reattachment {
                by: actor(),
                at: instant(3),
                anchor: base_anchor.clone(),
            }),
            ..marker_fields()
        };
        let comment = CommentRecord {
            created: instant(4),
            edited_at: Some(instant(5)),
            retraction: Some(Retraction {
                by: actor(),
                at: instant(1),
            }),
            ..comment_record()
        };
        let cases = [
            (
                DiscussionRecordFields {
                    created: latest,
                    ..marker.clone()
                },
                comment.clone(),
            ),
            (
                DiscussionRecordFields {
                    status_change: Some(StatusChange {
                        by: actor(),
                        at: latest,
                    }),
                    ..marker.clone()
                },
                comment.clone(),
            ),
            (
                DiscussionRecordFields {
                    reattachment: Some(Reattachment {
                        by: actor(),
                        at: latest,
                        anchor: base_anchor,
                    }),
                    ..marker.clone()
                },
                comment.clone(),
            ),
            (
                marker.clone(),
                CommentRecord {
                    created: latest,
                    ..comment.clone()
                },
            ),
            (
                marker.clone(),
                CommentRecord {
                    edited_at: Some(latest),
                    ..comment.clone()
                },
            ),
            (
                marker,
                CommentRecord {
                    retraction: Some(Retraction {
                        by: actor(),
                        at: latest,
                    }),
                    ..comment
                },
            ),
        ];

        for (case_marker, case_comment) in cases {
            let mut read = present(
                vec![
                    marker_entry(&record(case_marker)),
                    comment_entry(&case_comment),
                ],
                1,
            );
            let result = upsert(
                RowDerivation::derive(&discussion_id(), &mut read)
                    .unwrap()
                    .update,
            );

            assert_eq!(result.row.updated, Some(millis(latest)));
        }
    }

    #[test]
    fn near_cap_comments_fold_timestamps_and_entry_metadata_without_retaining_bodies() {
        let comments: Vec<CommentRecord> = (1..=8u8)
            .map(|index| CommentRecord {
                id: CommentId::require(&format!("01900000-0000-7000-8000-{index:012}")).unwrap(),
                created: instant(index + 2),
                body: format!("body-{index}\n{}", "x".repeat(65_000)),
                ..comment_record()
            })
            .collect();
        let mut entries = vec![marker_entry(&record(marker_fields()))];
        for (index, comment) in comments.iter().enumerate() {
            let bytes = DiscussionCodec::encode_comment(comment).unwrap();
            entries.push(RawEntry::new(
                EntryName::Comment(Comment {
                    id: comment.id.clone(),
                }),
                bytes,
                EntryVersion {
                    token: format!("sha256:{index:064x}"),
                },
                true,
                None,
            ));
        }

        let mut read = present(entries, i32::try_from(comments.len()).unwrap());
        let result = upsert(
            RowDerivation::derive(&discussion_id(), &mut read)
                .unwrap()
                .update,
        );

        assert_eq!(
            result.row.comment_count,
            i32::try_from(comments.len()).unwrap()
        );
        assert_eq!(
            result.row.updated,
            Some(millis(comments.last().unwrap().created))
        );
        assert_eq!(result.entries.len(), comments.len() + 1);
        assert!(!format!("{result:?}").contains("body-1"));
    }

    #[test]
    fn a_failed_read_is_unknown_and_never_a_delete() {
        let mut read = EntriesRead::Failed {
            cause: "disk fault".to_owned(),
        };
        assert_eq!(
            RowDerivation::derive(&discussion_id(), &mut read)
                .unwrap()
                .update,
            RowUpdate::Unknown {
                cause: "disk fault".to_owned()
            }
        );
    }

    #[test]
    fn an_unreadable_marker_keeps_the_peeked_page_id_and_reason() {
        let bytes = kt::decode_to_string(
            &DiscussionCodec::encode_discussion(&record(marker_fields())).unwrap(),
        )
        .replace("status: \"open\"", "status: \"closed\"")
        .into_bytes();
        let mut read = present(vec![raw(EntryName::Marker, bytes)], 0);
        let update = upsert(
            RowDerivation::derive(&discussion_id(), &mut read)
                .unwrap()
                .update,
        );

        assert_eq!(update.row.state, "unreadable");
        assert_eq!(
            update.row.reason.as_deref(),
            Some("bad_value:discussion.md")
        );
        assert_eq!(update.row.page_id, Some(page_id()));
    }

    #[test]
    fn too_many_comments_is_unreadable_with_the_listing_count() {
        let mut read = EntriesRead::TooMany(TooMany {
            count: 1_001,
            marker: Some(marker_entry(&record(marker_fields()))),
        });
        let update = upsert(
            RowDerivation::derive(&discussion_id(), &mut read)
                .unwrap()
                .update,
        );

        assert_eq!(update.row.state, "unreadable");
        assert_eq!(
            update.row.reason,
            Some(format!("too_many_comments:{DISCUSSION_TEXT}/"))
        );
        assert_eq!(update.row.page_id, Some(page_id()));
        assert_eq!(update.row.comment_count, 1_001);
    }

    #[test]
    fn a_comment_mismatch_before_the_marker_keeps_the_marker_page_id() {
        let other_discussion =
            DiscussionId::require("01900000-0000-7000-8000-000000000009").unwrap();
        let comment = CommentRecord {
            discussion_id: other_discussion,
            ..comment_record()
        };
        let mut read = present(
            vec![
                comment_entry(&comment),
                marker_entry(&record(marker_fields())),
            ],
            1,
        );
        let update = upsert(
            RowDerivation::derive(&discussion_id(), &mut read)
                .unwrap()
                .update,
        );

        assert_eq!(
            update.row.reason,
            Some(format!("bad_value:{COMMENT_TEXT}.md"))
        );
        assert_eq!(update.row.page_id, Some(page_id()));
    }

    /// The Kotlin test then applies this update through `JdbcDiscussionRows` and reads the keys back; that half needs
    /// the store crate. The values it reads back are the ones this derivation produces, asserted here.
    #[test]
    fn identity_is_stored_as_a_digest_and_an_overlong_page_path_as_null()
    -> Result<(), IdentityDigestError> {
        let starter = SubjectKey::new("issuer-start", "user-start").unwrap();
        let commenter = SubjectKey::new("issuer-comment", "user-comment").unwrap();
        let marker = record(DiscussionRecordFields {
            page: PageRef {
                page_id: page_id(),
                path: TreePath::require(&"a".repeat(4_100)).unwrap(),
            },
            started_by: Author {
                actor: Actor {
                    subject: starter.clone(),
                    label: "Starter".to_owned(),
                },
                kind: AuthorKind::Human,
            },
            ..marker_fields()
        });
        let comment = CommentRecord {
            author: Author {
                actor: Actor {
                    subject: commenter.clone(),
                    label: "Commenter".to_owned(),
                },
                kind: AuthorKind::Human,
            },
            ..comment_record()
        };
        let mut read = present(vec![marker_entry(&marker), comment_entry(&comment)], 1);
        let update = upsert(
            RowDerivation::derive(&discussion_id(), &mut read)
                .unwrap()
                .update,
        );

        assert_eq!(update.row.page_path, None);
        assert_eq!(
            update.row.anchor_hash,
            Some(marker_entry(&marker).version.token)
        );

        let author_key = |name: &EntryName| {
            update
                .entries
                .iter()
                .find(|entry| entry.name == *name)
                .map(|entry| entry.author_key.clone())
        };
        let starter_key = IdentityDigest::of(&starter)?;
        assert_eq!(update.row.starter_key.as_ref(), Some(&starter_key));
        assert_eq!(author_key(&EntryName::Marker), Some(starter_key));
        assert_eq!(
            author_key(&EntryName::Comment(Comment { id: comment_id() })),
            Some(IdentityDigest::of(&commenter)?)
        );
        Ok(())
    }

    /// Kotlin's native test then writes the update through `JdbcDiscussionRows` and reads it back after reopening the
    /// database; that half needs the store crate. The clipped values it reads back are derived here.
    #[test]
    fn clipped_unicode_columns_survive_jdbc_reopen() {
        let id = discussion_id();
        let capture = QuoteCapture::new(QuoteCaptureFields {
            quote: "😀".repeat(100),
            prefix: String::new(),
            suffix: String::new(),
            byte_start: 0,
            byte_end: 400,
            body_start: 0,
            line: 1,
            selection: AnchorSelection::Narrowed,
            heading_path: HeadingPath::EMPTY,
        })
        .unwrap();
        let record = record(DiscussionRecordFields {
            id: id.clone(),
            page: PageRef {
                page_id: PageId::require("01900000-0000-4000-8000-000000000001").unwrap(),
                path: TreePath::require("guide.md").unwrap(),
            },
            status: DiscussionStatus::Open,
            created: Date::from_calendar_date(2026, Month::September, 26)
                .unwrap()
                .with_hms(10, 0, 0)
                .unwrap()
                .assume_utc(),
            started_by: Author {
                actor: Actor {
                    subject: SubjectKey::new("builtin", "u-1").unwrap(),
                    label: "é".repeat(200),
                },
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor: Anchor::Quote(Quote {
                content_hash: format!("sha256:{}", "a".repeat(64)),
                commit: None,
                capture,
            }),
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        });
        let bytes = DiscussionCodec::encode_discussion(&record).unwrap();
        let mut read = present(
            vec![RawEntry::new(
                EntryName::Marker,
                bytes,
                EntryVersion {
                    token: format!("sha256:{}", "b".repeat(64)),
                },
                true,
                None,
            )],
            0,
        );
        let row = upsert(RowDerivation::derive(&id, &mut read).unwrap().update).row;

        assert_eq!(row.starter_label, Some("é".repeat(128)));
        assert_eq!(row.quote_preview, Some("😀".repeat(64)));
        assert_eq!(row.starter_kind.as_deref(), Some("human"));
        assert!(row.starter_label.unwrap().len() <= 256);
    }

    // Not in the Kotlin suite. Expected values from the compiled Kotlin `RowDerivation.clipUtf8` on JDK 25.0.2.
    #[test]
    fn clip_utf8_keeps_whole_characters_within_256_bytes() {
        let cases = [
            (String::new(), String::new()),
            ("a".repeat(256), "a".repeat(256)),
            ("a".repeat(257), "a".repeat(256)),
            ("é".repeat(129), "é".repeat(128)),
            (
                format!("a{}", "€".repeat(85)),
                format!("a{}", "€".repeat(85)),
            ),
            (
                format!("aa{}", "€".repeat(85)),
                format!("aa{}", "€".repeat(84)),
            ),
            (
                format!("a{}", "😀".repeat(64)),
                format!("a{}", "😀".repeat(63)),
            ),
        ];
        for (value, expected) in cases {
            assert_eq!(RowDerivation::clip_utf8(&value), expected, "{value:?}");
        }
    }

    // Not in the Kotlin suite. Expected values from the compiled Kotlin `RowDerivation.derive` on JDK 25.0.2, read from
    // the marker entry's `sha256`.
    #[test]
    fn entry_digests_strip_only_a_present_prefix_and_stop_at_the_first_colon() {
        let digest = |token: &str| {
            entry(
                &EntryName::Marker,
                &EntryVersion {
                    token: token.to_owned(),
                },
                String::new(),
            )
            .sha256
        };
        assert_eq!(digest("sha256:abc"), "abc");
        assert_eq!(digest("sha256:abc:73728"), "abc");
        assert_eq!(digest("v1"), "v1");
        assert_eq!(digest("md5:abc"), "md5");
        assert_eq!(digest(""), "");
    }
}
