//! Port of `server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionTransportSeed.kt`.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use plainbase_domain::discussion::{
    Actor, Anchor, Author, AuthorKind, COLLECTION_DIR, Comment, CommentId, CommentRecord,
    DiscussionCodec, DiscussionId, DiscussionRecord, DiscussionRecordFields, DiscussionStatus,
    EntryName, FrontmatterExtras, PageRef, RESERVED_COLLECTION_ROOT,
};
use plainbase_domain::page::IndexedPage;
use plainbase_domain::principal::SubjectKey;
use plainbase_fs::close_file;
use time::{Date, Month};

/// Seeds authoritative files even when the configured root's policy refuses discussion writes.
pub fn seed_transport_discussion(
    root: &Path,
    page: &IndexedPage,
    id: DiscussionId,
    comment: CommentId,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let directory = root
        .join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
        .join(id.value());
    fs::create_dir_all(&directory)?;
    let author = Author {
        actor: Actor {
            subject: SubjectKey::new("anonymous", "local")?,
            label: "Local".into(),
        },
        kind: AuthorKind::Anonymous,
    };
    let created = Date::from_calendar_date(2026, Month::September, 28)?
        .midnight()
        .assume_utc();
    let marker = DiscussionRecord::new(DiscussionRecordFields {
        id: id.clone(),
        page: PageRef {
            page_id: page.id,
            path: page.path.clone(),
        },
        status: DiscussionStatus::Open,
        created,
        started_by: author.clone(),
        status_change: None,
        anchor: Anchor::Page {
            content_hash: page.content_hash.clone(),
            commit: None,
        },
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })?;
    write_entry(
        &directory.join(EntryName::Marker.file_name()),
        &DiscussionCodec::encode_discussion(&marker)?,
    )?;
    let name = EntryName::Comment(Comment {
        id: comment.clone(),
    })
    .file_name();
    let record = CommentRecord {
        id: comment,
        discussion_id: id,
        author,
        created,
        edited_at: None,
        retraction: None,
        body: "Preserved comment\n".into(),
        extras: FrontmatterExtras::NONE,
    };
    write_entry(
        &directory.join(name),
        &DiscussionCodec::encode_comment(&record)?,
    )?;
    Ok(())
}

fn write_entry(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes).and(close_file(file))
}
