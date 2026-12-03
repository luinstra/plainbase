//! The discussion and entry rows that project the authoritative discussion files into SQLite.

use std::sync::Arc;

use plainbase_domain::content::TreePath;
use plainbase_domain::discussion::{
    Ambiguous, AnchorMatch, ApplicableUpdate, CachedMatch, DiscussionId,
    DiscussionPersistenceFailure, DiscussionRow, DiscussionRowWriter, DiscussionRows, EntryName,
    EntryRow, EntryRowData, MatchRange, Placement, RowReadError, RowUpdate, RowWriterBody, Stamp,
    Upsert,
};
use plainbase_domain::{compat, page::PageId, repository::StoreError, root::RootName};
use rusqlite::{Connection, Params, Row, params, types::ValueRef};

use super::DiscussionDb;
use crate::app_db::rows::{column_text, optional_long};
use crate::search::transaction;

/// SQLite projection of the authoritative discussion files.
#[derive(Debug)]
pub struct SqliteDiscussionRows {
    db: Arc<DiscussionDb>,
}

impl SqliteDiscussionRows {
    pub fn new(db: Arc<DiscussionDb>) -> Self {
        Self { db }
    }
}

impl DiscussionRows for SqliteDiscussionRows {
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        self.db.writing(|connection| {
            body(&mut Writer { connection });
            Ok(())
        })
    }

    fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
        self.db
            .try_writing(|connection| {
                body(&mut Writer { connection });
                Ok(())
            })
            .map(|result| result.is_some())
    }

    fn page_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionPersistenceFailure> {
        self.db.read(|c| (|| {
            c.prepare_cached("SELECT COUNT(*) FROM discussion WHERE root=? AND page_id=? AND state IN ('ok','unreadable','failed')")?
                .query_row(params![root.value(), page_id.value()], |row| row.get::<_, i64>(0))
                // The count narrows to its low 32 bits.
                .map(|count| count as i32)
        })().map_err(DiscussionPersistenceFailure::new))
    }

    fn row(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<DiscussionRow>, RowReadError> {
        self.db.read(|c| {
            let mut statement = c
                .prepare_cached("SELECT * FROM discussion WHERE root=? AND id=?")
                .map_err(persistence)?;
            let mut rows = statement
                .query(params![root.value(), id.value()])
                .map_err(persistence)?;
            rows.next()
                .map_err(persistence)?
                .map(|r| discussion_row(c, r))
                .transpose()
        })
    }

    fn entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<Option<EntryRow>, RowReadError> {
        self.db.read(|c| {
            let mut statement = c
                .prepare_cached("SELECT * FROM discussion_entry WHERE root=? AND id=? AND name=?")
                .map_err(persistence)?;
            let mut rows = statement
                .query(params![root.value(), id.value(), name.file_name()])
                .map_err(persistence)?;
            rows.next()
                .map_err(persistence)?
                .map(|r| entry_row(c, r))
                .transpose()
        })
    }

    fn on_page_raw(
        &self,
        root: &RootName,
        page_id: PageId,
        path: &TreePath,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.db.read(|c| read_discussion_rows(c,
            "SELECT * FROM discussion WHERE root=? AND (page_id=? OR page_path=?) AND state IN ('ok','unreadable','failed') AND (? IS NULL OR id>?) ORDER BY id LIMIT ?",
            params![root.value(), page_id.value(), path.value(), after.map(DiscussionId::value), after.map(DiscussionId::value), limit]))
    }

    fn ids(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionId>, RowReadError> {
        self.db.read(|c| {
            let mut statement = c.prepare_cached("SELECT id FROM discussion WHERE root=? AND (? IS NULL OR id>?) ORDER BY id LIMIT ?").map_err(persistence)?;
            let after = after.map(DiscussionId::value);
            let mut rows = statement.query(params![root.value(), after, after, limit]).map_err(persistence)?;
            let mut result = Vec::new();
            while let Some(row) = rows.next().map_err(persistence)? {
                result.push(DiscussionId::require(&column_text(c, row, "id").map_err(persistence)?)
                    .map_err(|error| RowReadError::Decode(Box::new(error)))?);
            }
            Ok(result)
        })
    }

    fn rows_after(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.db.read(|c| {
            let after = after.map(DiscussionId::value);
            read_discussion_rows(
                c,
                "SELECT * FROM discussion WHERE root=? AND (? IS NULL OR id>?) ORDER BY id LIMIT ?",
                params![root.value(), after, after, limit],
            )
        })
    }

    fn cached(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
        self.db.read(|c| (|| -> rusqlite::Result<Option<CachedMatch>> {
            let mut statement = c.prepare_cached("SELECT anchor_hash, page_hash, match, placement FROM anchor_match WHERE root=? AND id=?")?;
            let mut rows = statement.query(params![root.value(), id.value()])?;
            let Some(row) = rows.next()? else { return Ok(None) };
            let Some(r#match) = decode_match(&column_text(c, row, "match")?, optional_text(c, row, "placement")?.as_deref()) else { return Ok(None) };
            Ok(Some(CachedMatch {
                anchor_hash: column_text(c, row, "anchor_hash")?,
                page_hash: column_text(c, row, "page_hash")?,
                r#match,
            }))
        })().map_err(DiscussionPersistenceFailure::new))
    }
}

struct Writer<'a> {
    connection: &'a Connection,
}

// The shared transaction helper reports SQL cleanup errors through StoreError. Keep body SQL
// failures directly attached to the persistence failure, and retain cleanup errors' full source chain.
#[derive(Debug)]
struct TransactionFailure(DiscussionPersistenceFailure);

impl From<StoreError> for TransactionFailure {
    fn from(error: StoreError) -> Self {
        Self(DiscussionPersistenceFailure::new(error))
    }
}
impl From<rusqlite::Error> for TransactionFailure {
    fn from(error: rusqlite::Error) -> Self {
        Self(persistence(error))
    }
}

impl DiscussionRowWriter for Writer<'_> {
    fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
        transaction(self.connection, || {
            self.connection
                .prepare_cached("DELETE FROM anchor_match")?
                .execute([])?;
            self.connection
                .prepare_cached("DELETE FROM discussion_entry")?
                .execute([])?;
            self.connection
                .prepare_cached("DELETE FROM discussion")?
                .execute([])?;
            Ok::<_, TransactionFailure>(())
        })
        .map_err(|failure| failure.0)
    }

    fn apply(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        update: ApplicableUpdate<'_>,
        stamp: Option<&Stamp>,
        drop_match: bool,
    ) -> Result<(), DiscussionPersistenceFailure> {
        transaction(self.connection, || {
            match update.as_update() {
                RowUpdate::Delete => self.delete(root, id)?,
                RowUpdate::Failed { reason } => self.failed(root, id, reason)?,
                RowUpdate::Upsert(upsert) => self.upsert(root, id, upsert, stamp, drop_match)?,
                RowUpdate::Unknown { .. } => {
                    // ApplicableUpdate's field is private to the domain, and its only constructor, TryFrom, refuses Unknown.
                    unreachable!("ApplicableUpdate refuses unknown observations")
                }
            }
            Ok::<_, TransactionFailure>(())
        })
        .map_err(|failure| failure.0)
    }

    fn store_match(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        anchor_hash: &str,
        page_hash: &str,
        r#match: &AnchorMatch,
    ) -> Result<(), DiscussionPersistenceFailure> {
        let (encoded, placement) = encode_match(r#match);
        self.connection.prepare_cached(
            "INSERT INTO anchor_match(root,id,anchor_hash,page_hash,match,placement) SELECT ?,?,?,?,?,? WHERE EXISTS (SELECT 1 FROM discussion WHERE root=? AND id=?) ON CONFLICT(root,id) DO UPDATE SET anchor_hash=excluded.anchor_hash,page_hash=excluded.page_hash,match=excluded.match,placement=excluded.placement"
        ).and_then(|mut s| s.execute(params![root.value(), id.value(), anchor_hash, page_hash, encoded, placement, root.value(), id.value()]))
            .map(|_| ()).map_err(persistence)
    }
}

impl Writer<'_> {
    fn delete(&self, root: &RootName, id: &DiscussionId) -> rusqlite::Result<()> {
        for table in ["anchor_match", "discussion_entry", "discussion"] {
            self.connection
                .prepare_cached(&format!("DELETE FROM {table} WHERE root=? AND id=?"))?
                .execute(params![root.value(), id.value()])?;
        }
        Ok(())
    }

    fn failed(&self, root: &RootName, id: &DiscussionId, reason: &str) -> rusqlite::Result<()> {
        let changed = self
            .connection
            .prepare_cached(
                "UPDATE discussion SET state='failed',reason=?,stamp=NULL WHERE root=? AND id=?",
            )?
            .execute(params![reason, root.value(), id.value()])?;
        if changed == 0 {
            self.connection.prepare_cached("INSERT INTO discussion(root,id,state,reason,stamp,comment_count) VALUES(?,?,'failed',?,NULL,0)")?
                .execute(params![root.value(), id.value(), reason])?;
        }
        Ok(())
    }

    fn upsert(
        &self,
        root: &RootName,
        id: &DiscussionId,
        update: &Upsert,
        stamp: Option<&Stamp>,
        drop_match: bool,
    ) -> rusqlite::Result<()> {
        let row = &update.row;
        let prior_anchor = {
            let mut statement = self
                .connection
                .prepare_cached("SELECT anchor_hash FROM discussion WHERE root=? AND id=?")?;
            let mut rows = statement.query(params![root.value(), id.value()])?;
            rows.next()?
                .map(|row| optional_text(self.connection, row, "anchor_hash"))
                .transpose()?
                .flatten()
        };
        if drop_match || prior_anchor != row.anchor_hash {
            self.connection
                .prepare_cached("DELETE FROM anchor_match WHERE root=? AND id=?")?
                .execute(params![root.value(), id.value()])?;
        }
        self.connection.prepare_cached(
            "INSERT INTO discussion(root,id,state,reason,stamp,page_id,page_path,status,anchor_kind,anchor_hash,starter_key,created,updated,comment_count,starter_kind,starter_label,quote_preview) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(root,id) DO UPDATE SET state=excluded.state,reason=excluded.reason,stamp=excluded.stamp,page_id=excluded.page_id,page_path=excluded.page_path,status=excluded.status,anchor_kind=excluded.anchor_kind,anchor_hash=excluded.anchor_hash,starter_key=excluded.starter_key,created=excluded.created,updated=excluded.updated,comment_count=excluded.comment_count,starter_kind=excluded.starter_kind,starter_label=excluded.starter_label,quote_preview=excluded.quote_preview"
        )?.execute(params![root.value(), id.value(), row.state, row.reason, stamp.filter(|s| !s.racy).map(|s| &s.value), row.page_id.map(PageId::value), row.page_path.as_ref().map(TreePath::value), row.status, row.anchor_kind, row.anchor_hash, row.starter_key, row.created, row.updated, row.comment_count, row.starter_kind, row.starter_label, row.quote_preview])?;
        self.connection
            .prepare_cached("DELETE FROM discussion_entry WHERE root=? AND id=?")?
            .execute(params![root.value(), id.value()])?;
        for entry in &update.entries {
            self.insert_entry(root, id, entry)?;
        }
        Ok(())
    }

    fn insert_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        row: &EntryRowData,
    ) -> rusqlite::Result<()> {
        self.connection.prepare_cached("INSERT INTO discussion_entry(root,id,name,sha256,version,author_key) VALUES(?,?,?,?,?,?)")?
            .execute(params![root.value(), id.value(), row.name.file_name(), row.sha256, row.version, row.author_key])?;
        Ok(())
    }
}

fn persistence(error: rusqlite::Error) -> DiscussionPersistenceFailure {
    DiscussionPersistenceFailure::new(error)
}

fn optional_text(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<Option<String>> {
    if row.get_ref(name)? == ValueRef::Null {
        Ok(None)
    } else {
        column_text(c, row, name).map(Some)
    }
}

fn read_discussion_rows(
    c: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Vec<DiscussionRow>, RowReadError> {
    let mut statement = c.prepare_cached(sql).map_err(persistence)?;
    let mut rows = statement.query(params).map_err(persistence)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(persistence)? {
        result.push(discussion_row(c, row)?);
    }
    Ok(result)
}

fn invalid_column(message: &str) -> DiscussionPersistenceFailure {
    persistence(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(message.to_owned()),
    ))
}

fn discussion_row(c: &Connection, row: &Row<'_>) -> Result<DiscussionRow, RowReadError> {
    // Stored identity validation is distinct from SQL failures so callers can retry it separately.
    let root = RootName::require(&column_text(c, row, "root").map_err(persistence)?)
        .map_err(|error| RowReadError::Decode(Box::new(error)))?;
    let id = DiscussionId::require(&column_text(c, row, "id").map_err(persistence)?)
        .map_err(|error| RowReadError::Decode(Box::new(error)))?;
    let text = |name| optional_text(c, row, name).map_err(persistence);
    let page_id = text("page_id")?
        .map(|value| {
            PageId::of(&value).ok_or_else(|| invalid_column("invalid page id in discussions.db"))
        })
        .transpose()?;
    let page_path = text("page_path")?
        .map(|value| {
            TreePath::of(&value)
                .ok_or_else(|| invalid_column("invalid page path in discussions.db"))
        })
        .transpose()?;
    Ok(DiscussionRow {
        root,
        id,
        state: column_text(c, row, "state").map_err(persistence)?,
        reason: text("reason")?,
        stamp: text("stamp")?.map(Stamp::new),
        page_id,
        page_path,
        status: text("status")?,
        anchor_kind: text("anchor_kind")?,
        anchor_hash: text("anchor_hash")?,
        starter_key: text("starter_key")?,
        created: optional_long(c, row, "created").map_err(persistence)?,
        updated: optional_long(c, row, "updated").map_err(persistence)?,
        // NULL reads as zero, and a stored integer narrows to its low 32 bits.
        comment_count: optional_long(c, row, "comment_count")
            .map_err(persistence)?
            .unwrap_or(0) as i32,
        starter_kind: text("starter_kind")?,
        starter_label: text("starter_label")?,
        quote_preview: text("quote_preview")?,
    })
}

fn entry_row(c: &Connection, row: &Row<'_>) -> Result<EntryRow, RowReadError> {
    Ok(EntryRow {
        root: RootName::require(&column_text(c, row, "root").map_err(persistence)?)
            .map_err(|error| RowReadError::Decode(Box::new(error)))?,
        id: DiscussionId::require(&column_text(c, row, "id").map_err(persistence)?)
            .map_err(|error| RowReadError::Decode(Box::new(error)))?,
        name: EntryName::parse(&column_text(c, row, "name").map_err(persistence)?)
            .ok_or_else(|| invalid_column("invalid entry name in discussions.db"))?,
        sha256: column_text(c, row, "sha256").map_err(persistence)?,
        version: column_text(c, row, "version").map_err(persistence)?,
        author_key: column_text(c, row, "author_key").map_err(persistence)?,
    })
}

fn encode_match(r#match: &AnchorMatch) -> (String, Option<String>) {
    match r#match {
        AnchorMatch::PageLevel => ("page_level".into(), None),
        AnchorMatch::Exact { range } => (
            format!("exact:{}-{}", range.byte_start, range.byte_end),
            None,
        ),
        AnchorMatch::Moved { range } => (
            format!("moved:{}-{}", range.byte_start, range.byte_end),
            None,
        ),
        AnchorMatch::Ambiguous(m) => {
            let ranges = m
                .candidates
                .iter()
                .take(20)
                .map(|r| format!("{}-{}", r.byte_start, r.byte_end))
                .collect::<Vec<_>>()
                .join(",");
            (
                format!(
                    "ambiguous:{}:{}:{ranges}",
                    m.count,
                    if m.truncated { 't' } else { 'f' }
                ),
                None,
            )
        }
        AnchorMatch::Changed { placement } => (
            "changed".into(),
            Some(match placement {
                Placement::Heading { id } => format!("heading:{id}"),
                Placement::Line { line } => format!("line:{line}"),
            }),
        ),
    }
}

#[must_use]
fn decode_match(raw: &str, raw_placement: Option<&str>) -> Option<AnchorMatch> {
    if raw == "page_level" {
        return Some(AnchorMatch::PageLevel);
    }
    if raw == "changed" {
        let placement = raw_placement?;
        if let Some(id) = placement.strip_prefix("heading:") {
            return Some(AnchorMatch::Changed {
                placement: Placement::Heading { id: id.to_owned() },
            });
        }
        // This field was parsed as a signed long, accepting a leading plus and Unicode digits.
        let line = compat::to_long_or_null(placement.strip_prefix("line:")?)?;
        return (line > 0).then_some(AnchorMatch::Changed {
            placement: Placement::Line { line },
        });
    }
    if let Some(range) = raw.strip_prefix("exact:") {
        return parse_range(range).map(|range| AnchorMatch::Exact { range });
    }
    if let Some(range) = raw.strip_prefix("moved:") {
        return parse_range(range).map(|range| AnchorMatch::Moved { range });
    }
    let mut parts = raw.strip_prefix("ambiguous:")?.splitn(3, ':');
    let count = ascii_int(parts.next()?)?;
    if count == 0 {
        return None;
    }
    let truncated = match parts.next()? {
        "t" => true,
        "f" => false,
        _ => return None,
    };
    let mut candidates = Vec::new();
    for part in parts.next()?.split(',') {
        if candidates.len() == 20 {
            return None;
        }
        candidates.push(parse_range(part)?);
    }
    Some(AnchorMatch::Ambiguous(Ambiguous {
        count,
        candidates,
        truncated,
    }))
}

#[must_use]
fn ascii_int(value: &str) -> Option<usize> {
    // Cache ranges and counts used whole-string [0-9]+ matches, unlike line placement numbers.
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    usize::try_from(compat::to_int_or_null(value)?).ok()
}

#[must_use]
fn parse_range(value: &str) -> Option<MatchRange> {
    let (start, end) = value.split_once('-')?;
    let byte_start = ascii_int(start)?;
    let byte_end = ascii_int(end)?;
    // Offsets are byte positions in the page, not character or UTF-16 indices.
    (byte_start <= byte_end).then_some(MatchRange {
        byte_start,
        byte_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use base64::{Engine, engine::general_purpose::STANDARD};
    use indexmap::IndexSet;
    use plainbase_domain::discussion::{Comment, CommentId, DiscussionRowData, PageAttachment};
    use plainbase_domain::page::{Frontmatter, IndexedPage, PageIndex, RootSection};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("pb-discussion-rows-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> PathBuf {
            self.0.join("discussions.db")
        }
        fn open(&self) -> SqliteDiscussionRows {
            SqliteDiscussionRows::new(Arc::new(DiscussionDb::new(&self.path()).unwrap()))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn id(n: u32) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{n:012x}")).unwrap()
    }
    fn page_id(n: u32) -> PageId {
        PageId::require(&format!("01900000-0000-4000-8000-{n:012x}")).unwrap()
    }
    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }
    fn writing<T>(
        rows: &SqliteDiscussionRows,
        block: impl FnOnce(&mut dyn DiscussionRowWriter) -> Result<T, DiscussionPersistenceFailure>,
    ) -> Result<T, plainbase_domain::discussion::RowWriteError<DiscussionPersistenceFailure>> {
        let rows: &dyn DiscussionRows = rows;
        rows.writing(block)
    }
    fn apply(
        writer: &mut dyn DiscussionRowWriter,
        current: &DiscussionId,
        update: &RowUpdate,
        stamp: Option<&Stamp>,
        drop_match: bool,
    ) -> Result<(), DiscussionPersistenceFailure> {
        writer.apply(
            &RootName::PRIMARY,
            current,
            ApplicableUpdate::try_from(update).unwrap(),
            stamp,
            drop_match,
        )
    }
    fn entry(name: EntryName, version: &str) -> EntryRowData {
        EntryRowData {
            name,
            sha256: version.into(),
            version: version.into(),
            author_key: "sha256:author".into(),
        }
    }
    fn update(page: PageId, hash: &str, entries: Vec<EntryRowData>) -> RowUpdate {
        RowUpdate::Upsert(Box::new(Upsert {
            row: DiscussionRowData {
                page_id: Some(page),
                page_path: Some(path(&format!(
                    "guide/{}.md",
                    page.value().chars().last().unwrap()
                ))),
                status: Some("open".into()),
                anchor_kind: Some("quote".into()),
                anchor_hash: Some(hash.into()),
                starter_key: Some("sha256:starter".into()),
                created: Some(1),
                updated: Some(2),
                comment_count: 1,
                ..DiscussionRowData::new("ok")
            },
            entries,
        }))
    }
    fn native_update() -> RowUpdate {
        let RowUpdate::Upsert(mut upsert) = update(
            page_id(2),
            "anchor-hash",
            vec![EntryRowData {
                name: EntryName::Marker,
                sha256: "version".into(),
                version: "sha256:version".into(),
                author_key: "sha256:author".into(),
            }],
        ) else {
            unreachable!()
        };
        upsert.row.page_path = Some(path("guide/native.md"));
        RowUpdate::Upsert(upsert)
    }
    fn save(
        rows: &SqliteDiscussionRows,
        n: u32,
        state: &str,
        page: Option<PageId>,
        page_path: Option<TreePath>,
        comment_count: i32,
    ) {
        let current = id(n);
        let update = RowUpdate::Upsert(Box::new(Upsert {
            row: DiscussionRowData {
                page_id: page,
                page_path,
                status: Some("open".into()),
                anchor_kind: Some("quote".into()),
                anchor_hash: Some(format!("anchor-{current}")),
                starter_key: Some(format!("starter-{current}")),
                created: Some(1),
                updated: Some(2),
                comment_count,
                ..DiscussionRowData::new(state)
            },
            entries: Vec::new(),
        }));
        writing(rows, |w| {
            apply(
                w,
                &current,
                &update,
                Some(&Stamp::new(format!("stamp-{current}"))),
                false,
            )
        })
        .unwrap();
    }
    fn sql(rows: &SqliteDiscussionRows, command: &str) {
        rows.db
            .writing(|c| c.execute_batch(command).map_err(persistence))
            .unwrap();
    }
    fn corrupt_match(rows: &SqliteDiscussionRows, raw: &str, placement: Option<&str>) {
        rows.db
            .writing(|c| {
                c.prepare_cached(
                    "UPDATE anchor_match SET match=?,placement=? WHERE root=? AND id=?",
                )
                .and_then(|mut s| {
                    s.execute(params![
                        raw,
                        placement,
                        RootName::PRIMARY.value(),
                        id(1).value()
                    ])
                })
                .map_err(persistence)
            })
            .unwrap();
    }
    fn cached(rows: &SqliteDiscussionRows) -> Option<AnchorMatch> {
        rows.cached(&RootName::PRIMARY, &id(1))
            .unwrap()
            .map(|m| m.r#match)
    }

    #[test]
    fn a_schema_version_mismatch_drops_and_recreates() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 1, "ok", Some(page_id(1)), Some(path("guide.md")), 1);
        rows.db.close().unwrap();
        Connection::open(fixture.path())
            .unwrap()
            .execute_batch("UPDATE discussion_meta SET value='0' WHERE key='schema_version'")
            .unwrap();
        let rows = fixture.open();
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), None);
        let version: String = rows
            .db
            .read(|c| {
                c.query_row(
                    "SELECT value FROM discussion_meta WHERE key='schema_version'",
                    [],
                    |r| r.get(0),
                )
                .map_err(persistence)
            })
            .unwrap();
        assert_eq!(version, DiscussionDb::SCHEMA_VERSION.to_string());
    }

    #[test]
    fn the_page_cap_counts_ok_unreadable_and_failed_rows_with_that_page_id() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 1, "ok", Some(page_id(1)), None, 14);
        save(&rows, 2, "unreadable", Some(page_id(1)), None, 14);
        save(&rows, 3, "failed", Some(page_id(1)), None, 14);
        save(&rows, 4, "incomplete", Some(page_id(1)), None, 14);
        assert_eq!(rows.page_count(&RootName::PRIMARY, page_id(1)).unwrap(), 3);
        assert_eq!(
            rows.page_count(&RootName::require("other").unwrap(), page_id(1))
                .unwrap(),
            0
        );
    }

    fn page(n: u32, raw: &str) -> IndexedPage {
        let name = raw.rsplit('/').next().unwrap();
        IndexedPage {
            id: page_id(n),
            root: RootName::PRIMARY,
            path: path(raw),
            slug: name.rsplit_once('.').map_or(name, |(stem, _)| stem).into(),
            url_path: Some(path(raw)),
            title: name.into(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash: format!("content-{}", page_id(n)),
            commit: None,
            headings: Vec::new(),
            links: Vec::new(),
            render: Default::default(),
        }
    }
    fn snapshot(pages: Vec<IndexedPage>) -> PageIndex {
        PageIndex::new(vec![RootSection {
            root: RootName::PRIMARY,
            pages: pages.into_iter().map(Arc::new).collect(),
            folders: Vec::new(),
            assets: IndexSet::new(),
        }])
        .unwrap()
    }

    #[test]
    fn a_moved_page_never_hides_the_new_pages_discussions_on_sqlite() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        for n in 1..=200 {
            save(
                &rows,
                n,
                "ok",
                Some(page_id(10)),
                Some(path("guide/old.md")),
                1,
            );
        }
        save(
            &rows,
            201,
            "ok",
            Some(page_id(20)),
            Some(path("guide/old.md")),
            1,
        );
        let moved = page(10, "guide/new.md");
        let new_page = page(20, "guide/old.md");
        let index = snapshot(vec![moved.clone(), new_page.clone()]);
        let new_rows =
            PageAttachment::rows(&rows, &RootName::PRIMARY, &new_page, &index, None, 200).unwrap();
        assert_eq!(
            new_rows.rows.iter().map(|r| &r.id).collect::<Vec<_>>(),
            vec![&id(201)]
        );
        assert_eq!(new_rows.next, None);
        assert_eq!(
            PageAttachment::rows(&rows, &RootName::PRIMARY, &moved, &index, None, 200)
                .unwrap()
                .rows
                .len(),
            200
        );
    }

    #[test]
    fn a_page_lists_in_keyset_pages_of_200_on_sqlite() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        let page = page(1, "guide.md");
        for n in 1..=250 {
            save(&rows, n, "ok", Some(page.id), Some(page.path.clone()), 1);
        }
        let index = snapshot(vec![page.clone()]);
        let first =
            PageAttachment::rows(&rows, &RootName::PRIMARY, &page, &index, None, 200).unwrap();
        assert_eq!(first.rows.len(), 200);
        assert_eq!(first.next.as_ref(), first.rows.last().map(|r| &r.id));
        let second = PageAttachment::rows(
            &rows,
            &RootName::PRIMARY,
            &page,
            &index,
            first.next.as_ref(),
            200,
        )
        .unwrap();
        assert_eq!(second.rows.len(), 50);
        assert_eq!(second.next, None);
        assert!(
            PageAttachment::rows(
                &rows,
                &RootName::PRIMARY,
                &page,
                &index,
                second.rows.last().map(|r| &r.id),
                200
            )
            .unwrap()
            .rows
            .is_empty()
        );
    }

    #[test]
    fn apply_replaces_entries_and_drops_a_stale_match() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        let comment = EntryName::Comment(Comment {
            id: CommentId::require("01900000-0000-7000-8000-000000000002").unwrap(),
        });
        let exact = AnchorMatch::Exact {
            range: MatchRange {
                byte_start: 10,
                byte_end: 14,
            },
        };
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &update(page_id(1), "hash-a", vec![entry(comment.clone(), "one")]),
                Some(&Stamp::new("s1")),
                false,
            )?;
            w.store_match(&RootName::PRIMARY, &id(1), "hash-a", "page-a", &exact)?;
            apply(
                w,
                &id(1),
                &update(page_id(1), "hash-a", vec![entry(EntryName::Marker, "two")]),
                Some(&Stamp::new("s2")),
                false,
            )
        })
        .unwrap();
        assert_eq!(
            rows.entry(&RootName::PRIMARY, &id(1), &comment).unwrap(),
            None
        );
        assert_eq!(
            rows.entry(&RootName::PRIMARY, &id(1), &EntryName::Marker)
                .unwrap()
                .unwrap()
                .version,
            "two"
        );
        assert_eq!(cached(&rows), Some(exact));
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &update(page_id(1), "hash-b", Vec::new()),
                Some(&Stamp::new("s3")),
                false,
            )
        })
        .unwrap();
        assert_eq!(cached(&rows), None);
    }

    #[test]
    fn a_failed_apply_keeps_the_last_known_page() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &update(page_id(2), "hash", vec![entry(EntryName::Marker, "v1")]),
                Some(&Stamp::new("old")),
                false,
            )?;
            apply(
                w,
                &id(1),
                &RowUpdate::Failed {
                    reason: "EIO".into(),
                },
                Some(&Stamp::new("ignored")),
                true,
            )
        })
        .unwrap();
        let row = rows.row(&RootName::PRIMARY, &id(1)).unwrap().unwrap();
        assert_eq!(row.state, "failed");
        assert_eq!(row.reason.as_deref(), Some("EIO"));
        assert_eq!(row.stamp, None);
        assert_eq!(row.page_id, Some(page_id(2)));
        assert_eq!(row.page_path, Some(path("guide/2.md")));
        assert_eq!(row.anchor_hash.as_deref(), Some("hash"));
        assert_eq!(
            rows.entry(&RootName::PRIMARY, &id(1), &EntryName::Marker)
                .unwrap()
                .unwrap()
                .version,
            "v1"
        );
    }

    #[test]
    fn a_match_that_does_not_decode_is_a_miss() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 1, "ok", Some(page_id(1)), None, 1);
        writing(&rows, |w| {
            w.store_match(
                &RootName::PRIMARY,
                &id(1),
                "anchor",
                "page",
                &AnchorMatch::PageLevel,
            )
        })
        .unwrap();
        corrupt_match(&rows, "unknown", None);
        assert_eq!(cached(&rows), None);
    }
    fn reversed(valid: AnchorMatch, reversed: &str) {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 1, "ok", Some(page_id(1)), None, 1);
        writing(&rows, |w| {
            w.store_match(&RootName::PRIMARY, &id(1), "anchor", "page", &valid)
        })
        .unwrap();
        assert_eq!(cached(&rows), Some(valid));
        corrupt_match(&rows, reversed, None);
        assert_eq!(cached(&rows), None);
    }
    #[test]
    fn a_reversed_exact_cache_range_is_a_miss() {
        reversed(
            AnchorMatch::Exact {
                range: MatchRange {
                    byte_start: 4,
                    byte_end: 8,
                },
            },
            "exact:8-4",
        );
    }
    #[test]
    fn a_reversed_moved_cache_range_is_a_miss() {
        reversed(
            AnchorMatch::Moved {
                range: MatchRange {
                    byte_start: 8,
                    byte_end: 8,
                },
            },
            "moved:8-4",
        );
    }
    #[test]
    fn a_reversed_ambiguous_cache_range_is_a_miss() {
        reversed(
            AnchorMatch::Ambiguous(Ambiguous {
                count: 2,
                candidates: vec![
                    MatchRange {
                        byte_start: 4,
                        byte_end: 8,
                    },
                    MatchRange {
                        byte_start: 8,
                        byte_end: 8,
                    },
                ],
                truncated: false,
            }),
            "ambiguous:2:f:4-8,9-8",
        );
    }

    #[test]
    fn a_late_match_write_cannot_recreate_a_deleted_discussion_cache_row() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 1, "ok", Some(page_id(1)), None, 1);
        save(&rows, 2, "ok", Some(page_id(1)), None, 1);
        writing(&rows, |w| apply(w, &id(1), &RowUpdate::Delete, None, false)).unwrap();
        writing(&rows, |w| {
            w.store_match(
                &RootName::PRIMARY,
                &id(1),
                "anchor",
                "page",
                &AnchorMatch::PageLevel,
            )?;
            w.store_match(
                &RootName::PRIMARY,
                &id(2),
                "anchor",
                "page",
                &AnchorMatch::PageLevel,
            )
        })
        .unwrap();
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), None);
        assert_eq!(cached(&rows), None);
        assert_eq!(
            rows.cached(&RootName::PRIMARY, &id(2))
                .unwrap()
                .unwrap()
                .r#match,
            AnchorMatch::PageLevel
        );
    }

    #[test]
    fn try_writing_returns_null_while_the_lock_is_held() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        thread::scope(|scope| {
            let (entered, wait_entered) = mpsc::channel();
            let (release, wait_release) = mpsc::channel();
            let rows = &rows;
            let writer = scope.spawn(move || {
                writing(rows, |_| {
                    entered.send(()).unwrap();
                    wait_release.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(())
                })
                .unwrap()
            });
            wait_entered.recv_timeout(Duration::from_secs(5)).unwrap();
            let result = scope
                .spawn(|| {
                    let rows: &dyn DiscussionRows = rows;
                    rows.try_writing(|_| Ok::<_, DiscussionPersistenceFailure>(1))
                        .unwrap()
                })
                .join()
                .unwrap();
            // Release even if the assertion fails, so a failing test cannot strand the writer.
            let _ = release.send(());
            writer.join().unwrap();
            assert_eq!(result, None);
        });
    }

    #[test]
    fn schema_version_mismatch_drops_and_recreates_tables() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &native_update(),
                Some(&Stamp::new("before")),
                false,
            )
        })
        .unwrap();
        rows.db.close().unwrap();
        Connection::open(fixture.path())
            .unwrap()
            .execute_batch("UPDATE discussion_meta SET value='0' WHERE key='schema_version'")
            .unwrap();
        let rows = fixture.open();
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), None);
        let version: String = rows
            .db
            .read(|c| {
                c.query_row(
                    "SELECT value FROM discussion_meta WHERE key='schema_version'",
                    [],
                    |r| r.get(0),
                )
                .map_err(persistence)
            })
            .unwrap();
        assert_eq!(version, DiscussionDb::SCHEMA_VERSION.to_string());
    }
    #[test]
    fn upsert_then_page_count_round_trips_under_wal() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &native_update(),
                Some(&Stamp::new("stamp")),
                false,
            )
        })
        .unwrap();
        let row = rows.row(&RootName::PRIMARY, &id(1)).unwrap().unwrap();
        assert_eq!(row.page_id, Some(page_id(2)));
        assert_eq!(row.state, "ok");
        assert_eq!(rows.page_count(&RootName::PRIMARY, page_id(2)).unwrap(), 1);
        let journal: String = rows
            .db
            .read(|c| {
                c.query_row("PRAGMA journal_mode", [], |r| r.get(0))
                    .map_err(persistence)
            })
            .unwrap();
        assert_eq!(journal, "wal");
    }
    #[test]
    fn injected_trigger_failure_surfaces_as_persistence_failure() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        sql(
            &rows,
            "CREATE TRIGGER reject_discussion BEFORE INSERT ON discussion BEGIN SELECT RAISE(ABORT, 'injected trigger failure'); END",
        );
        let failure = writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &native_update(),
                Some(&Stamp::new("stamp")),
                false,
            )
        })
        .unwrap_err();
        assert_eq!(failure.to_string(), "discussion persistence failed");
        let source = failure.source().unwrap();
        assert!(source.is::<rusqlite::Error>(), "{source:?}");
        assert!(source.to_string().contains("injected trigger failure"));
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), None);
    }
    #[test]
    fn deleted_discussion_rejects_late_match_write() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &native_update(),
                Some(&Stamp::new("before-delete")),
                false,
            )?;
            apply(
                w,
                &id(2),
                &native_update(),
                Some(&Stamp::new("live")),
                false,
            )?;
            apply(w, &id(1), &RowUpdate::Delete, None, false)?;
            w.store_match(
                &RootName::PRIMARY,
                &id(1),
                "anchor",
                "page",
                &AnchorMatch::PageLevel,
            )?;
            w.store_match(
                &RootName::PRIMARY,
                &id(2),
                "anchor",
                "page",
                &AnchorMatch::PageLevel,
            )
        })
        .unwrap();
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), None);
        assert_eq!(cached(&rows), None);
        assert_eq!(
            rows.cached(&RootName::PRIMARY, &id(2))
                .unwrap()
                .unwrap()
                .r#match,
            AnchorMatch::PageLevel
        );
    }
    #[test]
    fn reversed_cached_ranges_are_misses() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &native_update(),
                Some(&Stamp::new("stamp")),
                false,
            )
        })
        .unwrap();
        for ((_, reversed), valid) in include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-rows/reversed.tsv"
        ))
        .split_terminator('\n')
        .map(|line| line.split_once('\t').unwrap())
        .zip([
            AnchorMatch::Exact {
                range: MatchRange {
                    byte_start: 4,
                    byte_end: 8,
                },
            },
            AnchorMatch::Moved {
                range: MatchRange {
                    byte_start: 8,
                    byte_end: 8,
                },
            },
            AnchorMatch::Ambiguous(Ambiguous {
                count: 2,
                candidates: vec![
                    MatchRange {
                        byte_start: 4,
                        byte_end: 8,
                    },
                    MatchRange {
                        byte_start: 8,
                        byte_end: 8,
                    },
                ],
                truncated: false,
            }),
        ]) {
            writing(&rows, |w| {
                w.store_match(&RootName::PRIMARY, &id(1), "anchor", "page", &valid)
            })
            .unwrap();
            assert_eq!(cached(&rows), Some(valid));
            corrupt_match(&rows, reversed, None);
            assert_eq!(cached(&rows), None);
        }
        assert_eq!(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/discussion-rows/reversed.tsv"
            ))
            .split_terminator('\n')
            .count(),
            3
        );
    }

    #[test]
    fn cache_decoding_matches_the_recorded_corpus_and_round_trips_on_sqlite() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 1, "ok", Some(page_id(1)), None, 1);
        writing(&rows, |w| {
            w.store_match(
                &RootName::PRIMARY,
                &id(1),
                "anchor",
                "page",
                &AnchorMatch::PageLevel,
            )
        })
        .unwrap();
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-rows/matches.tsv"
        ));
        let field = |raw: &str| {
            (raw != "-").then(|| String::from_utf8(STANDARD.decode(raw).unwrap()).unwrap())
        };
        let mut count = 0;
        for line in corpus.split_terminator('\n') {
            let mut fields = line.split('\t');
            let raw = field(fields.next().unwrap()).unwrap();
            let placement = field(fields.next().unwrap());
            let expected = field(fields.next().unwrap());
            assert_eq!(fields.next(), None);
            corrupt_match(&rows, &raw, placement.as_deref());
            let decoded = cached(&rows);
            let normalized = decoded.as_ref().map(|m| {
                let (raw, placement) = encode_match(m);
                placement.map_or_else(|| raw.clone(), |p| format!("{raw}|{p}"))
            });
            assert_eq!(normalized, expected, "raw={raw:?}, placement={placement:?}");
            if let Some(decoded) = decoded {
                writing(&rows, |w| {
                    w.store_match(&RootName::PRIMARY, &id(1), "anchor", "page", &decoded)
                })
                .unwrap();
                assert_eq!(cached(&rows), Some(decoded));
            }
            count += 1;
        }
        assert_eq!(count, 50);
    }

    #[test]
    fn racy_stamps_explicit_invalidation_and_new_failed_rows() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        let update = update(page_id(1), "hash", Vec::new());
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &update,
                Some(&Stamp {
                    value: "racy".into(),
                    racy: true,
                }),
                false,
            )?;
            w.store_match(
                &RootName::PRIMARY,
                &id(1),
                "hash",
                "page",
                &AnchorMatch::PageLevel,
            )
        })
        .unwrap();
        assert_eq!(
            rows.row(&RootName::PRIMARY, &id(1)).unwrap().unwrap().stamp,
            None
        );
        assert_eq!(cached(&rows), Some(AnchorMatch::PageLevel));
        writing(&rows, |w| {
            apply(w, &id(1), &update, None, true)?;
            apply(
                w,
                &id(2),
                &RowUpdate::Failed {
                    reason: "EIO".into(),
                },
                Some(&Stamp::new("ignored")),
                true,
            )
        })
        .unwrap();
        assert_eq!(cached(&rows), None);
        let failed = rows.row(&RootName::PRIMARY, &id(2)).unwrap().unwrap();
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.reason.as_deref(), Some("EIO"));
        assert_eq!(failed.stamp, None);
        assert_eq!(failed.page_id, None);
        assert_eq!(failed.comment_count, 0);
    }

    #[test]
    fn entry_failure_rolls_back_row_entries_and_cache_then_truncate_removes_all() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &update(page_id(1), "old", vec![entry(EntryName::Marker, "before")]),
                Some(&Stamp::new("before")),
                false,
            )?;
            w.store_match(
                &RootName::PRIMARY,
                &id(1),
                "old",
                "page",
                &AnchorMatch::PageLevel,
            )
        })
        .unwrap();
        let before = rows.row(&RootName::PRIMARY, &id(1)).unwrap();
        sql(
            &rows,
            "CREATE TRIGGER reject_entry BEFORE INSERT ON discussion_entry BEGIN SELECT RAISE(ABORT, 'entry failure'); END",
        );
        let failure = writing(&rows, |w| {
            apply(
                w,
                &id(1),
                &update(page_id(2), "new", vec![entry(EntryName::Marker, "after")]),
                None,
                false,
            )
        })
        .unwrap_err();
        assert!(failure.source().unwrap().is::<rusqlite::Error>());
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), before);
        assert_eq!(
            rows.entry(&RootName::PRIMARY, &id(1), &EntryName::Marker)
                .unwrap()
                .unwrap()
                .version,
            "before"
        );
        assert_eq!(cached(&rows), Some(AnchorMatch::PageLevel));
        sql(
            &rows,
            "CREATE TRIGGER reject_delete BEFORE DELETE ON discussion BEGIN SELECT RAISE(ABORT, 'delete failure'); END",
        );
        assert!(writing(&rows, |w| w.truncate()).is_err());
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), before);
        assert!(
            rows.entry(&RootName::PRIMARY, &id(1), &EntryName::Marker)
                .unwrap()
                .is_some()
        );
        assert_eq!(cached(&rows), Some(AnchorMatch::PageLevel));
        assert!(writing(&rows, |w| apply(w, &id(1), &RowUpdate::Delete, None, false)).is_err());
        assert_eq!(cached(&rows), Some(AnchorMatch::PageLevel));
        sql(&rows, "DROP TRIGGER reject_delete");
        writing(&rows, |w| w.truncate()).unwrap();
        assert_eq!(rows.row(&RootName::PRIMARY, &id(1)).unwrap(), None);
        assert_eq!(
            rows.entry(&RootName::PRIMARY, &id(1), &EntryName::Marker)
                .unwrap(),
            None
        );
        assert_eq!(cached(&rows), None);
    }

    #[test]
    fn ambiguous_encoding_limits_candidates_to_twenty_without_changing_count_or_flag() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 1, "ok", Some(page_id(1)), None, 1);
        let candidates: Vec<_> = (0..21)
            .map(|n| MatchRange {
                byte_start: n,
                byte_end: n + 1,
            })
            .collect();
        let mut ambiguous = Ambiguous {
            count: 42,
            candidates,
            truncated: false,
        };
        writing(&rows, |w| {
            w.store_match(
                &RootName::PRIMARY,
                &id(1),
                "anchor",
                "page",
                &AnchorMatch::Ambiguous(ambiguous.clone()),
            )
        })
        .unwrap();
        ambiguous.candidates.truncate(20);
        assert_eq!(cached(&rows), Some(AnchorMatch::Ambiguous(ambiguous)));
    }

    #[test]
    fn ids_and_rows_after_keep_sql_order_cursor_limit_and_root_isolation() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        save(&rows, 3, "incomplete", None, None, 1);
        save(&rows, 1, "ok", None, None, 1);
        save(&rows, 2, "failed", None, None, 1);
        writing(&rows, |w| {
            w.apply(
                &RootName::require("other").unwrap(),
                &id(4),
                ApplicableUpdate::try_from(&native_update()).unwrap(),
                None,
                false,
            )
        })
        .unwrap();
        assert_eq!(
            rows.ids(&RootName::PRIMARY, None, -1).unwrap(),
            (1..=3).map(id).collect::<Vec<_>>()
        );
        assert_eq!(
            rows.ids(&RootName::PRIMARY, Some(&id(1)), 1).unwrap(),
            vec![id(2)]
        );
        assert_eq!(
            rows.rows_after(&RootName::PRIMARY, Some(&id(1)), 1)
                .unwrap()
                .iter()
                .map(|r| &r.id)
                .collect::<Vec<_>>(),
            vec![&id(2)]
        );
        assert!(rows.ids(&RootName::PRIMARY, None, 0).unwrap().is_empty());
        assert!(
            rows.rows_after(&RootName::PRIMARY, Some(&id(3)), 2)
                .unwrap()
                .is_empty()
        );
        assert_eq!(rows.row(&RootName::PRIMARY, &id(4)).unwrap(), None);
    }

    #[test]
    fn stored_values_use_storage_class_coercion_and_invalid_identities_keep_decode_errors() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| apply(w, &id(1), &native_update(), None, false)).unwrap();
        sql(
            &rows,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/discussion-rows/coercions.sql"
            )),
        );
        let row = rows.row(&RootName::PRIMARY, &id(1)).unwrap().unwrap();
        assert_eq!(row.reason.as_deref(), Some("42"));
        assert_eq!(row.created, Some(123));
        assert_eq!(row.updated, None);
        assert_eq!(row.comment_count, 1);
        assert_eq!(row.starter_label.as_deref(), Some("�"));
        let entry = rows
            .entry(&RootName::PRIMARY, &id(1), &EntryName::Marker)
            .unwrap()
            .unwrap();
        assert_eq!(entry.sha256, "42");
        assert_eq!(entry.version, "version");
        sql(
            &rows,
            "UPDATE discussion SET id='bad'; UPDATE discussion_entry SET id='bad'",
        );
        let failure = rows.ids(&RootName::PRIMARY, None, 200).unwrap_err();
        assert!(matches!(failure, RowReadError::Decode(_)));
        assert!(matches!(
            rows.rows_after(&RootName::PRIMARY, None, 200),
            Err(RowReadError::Decode(_))
        ));
        assert!(matches!(
            rows.on_page_raw(
                &RootName::PRIMARY,
                page_id(2),
                &path("guide/native.md"),
                None,
                200
            ),
            Err(RowReadError::Decode(_))
        ));
        // Corrupt roots cannot be selected through RootName, so exercise both decoders directly.
        sql(
            &rows,
            "UPDATE discussion SET id='01900000-0000-7000-8000-000000000001',root='INVALID'; UPDATE discussion_entry SET id='01900000-0000-7000-8000-000000000001',root='INVALID'",
        );
        rows.db
            .read(|c| {
                let mut s = c.prepare_cached("SELECT * FROM discussion").unwrap();
                let mut result = s.query([]).unwrap();
                assert!(matches!(
                    discussion_row(c, result.next().unwrap().unwrap()),
                    Err(RowReadError::Decode(_))
                ));
                let mut s = c.prepare_cached("SELECT * FROM discussion_entry").unwrap();
                let mut result = s.query([]).unwrap();
                assert!(matches!(
                    entry_row(c, result.next().unwrap().unwrap()),
                    Err(RowReadError::Decode(_))
                ));
                Ok::<_, DiscussionPersistenceFailure>(())
            })
            .unwrap();
    }

    #[test]
    fn invalid_stored_page_ids_paths_and_entry_names_are_sql_failures() {
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| apply(w, &id(1), &native_update(), None, false)).unwrap();
        sql(&rows, "UPDATE discussion SET page_id='bad'");
        let failure = rows.row(&RootName::PRIMARY, &id(1)).unwrap_err();
        assert!(matches!(failure, RowReadError::Persistence(_)));
        assert!(
            failure
                .source()
                .unwrap()
                .to_string()
                .contains("invalid page id in discussions.db")
        );
        sql(
            &rows,
            "UPDATE discussion SET page_id=NULL,page_path='../bad'",
        );
        let failure = rows.row(&RootName::PRIMARY, &id(1)).unwrap_err();
        assert!(matches!(failure, RowReadError::Persistence(_)));
        assert!(
            failure
                .source()
                .unwrap()
                .to_string()
                .contains("invalid page path in discussions.db")
        );
        sql(&rows, "UPDATE discussion_entry SET name='bad'");
        rows.db
            .read(|c| {
                let mut s = c.prepare_cached("SELECT * FROM discussion_entry").unwrap();
                let mut result = s.query([]).unwrap();
                let failure = entry_row(c, result.next().unwrap().unwrap()).unwrap_err();
                assert!(matches!(failure, RowReadError::Persistence(_)));
                assert!(
                    failure
                        .source()
                        .unwrap()
                        .to_string()
                        .contains("invalid entry name in discussions.db")
                );
                Ok::<_, DiscussionPersistenceFailure>(())
            })
            .unwrap();
        sql(&rows, "DROP TABLE anchor_match");
        assert!(
            rows.cached(&RootName::PRIMARY, &id(1))
                .unwrap_err()
                .source()
                .unwrap()
                .is::<rusqlite::Error>()
        );
        sql(&rows, "DROP TABLE discussion");
        assert!(
            rows.page_count(&RootName::PRIMARY, page_id(2))
                .unwrap_err()
                .source()
                .unwrap()
                .is::<rusqlite::Error>()
        );
    }

    #[test]
    fn clipped_unicode_columns_survive_a_database_reopen() {
        use plainbase_domain::discussion::{
            Actor, Anchor, AnchorSelection, Author, AuthorKind, DiscussionCodec, DiscussionRecord,
            DiscussionRecordFields, DiscussionStatus, EntriesRead, EntryVersion, FrontmatterExtras,
            HeadingPath, PageRef, Quote, QuoteCapture, QuoteCaptureFields, RawEntry, RowDerivation,
        };
        use plainbase_domain::principal::SubjectKey;

        let root = RootName::require("docs").unwrap();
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
        let record = DiscussionRecord::new(DiscussionRecordFields {
            id: id(1),
            page: PageRef {
                page_id: page_id(1),
                path: path("guide.md"),
            },
            status: DiscussionStatus::Open,
            created: time::Date::from_calendar_date(2026, time::Month::September, 26)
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
        })
        .unwrap();
        let mut read = EntriesRead::Present {
            entries: vec![RawEntry::new(
                EntryName::Marker,
                DiscussionCodec::encode_discussion(&record).unwrap(),
                EntryVersion {
                    token: format!("sha256:{}", "b".repeat(64)),
                },
                true,
                None,
            )],
            comment_count: 0,
        };
        let update = RowDerivation::derive(&id(1), &mut read).unwrap().update;
        assert!(matches!(update, RowUpdate::Upsert(_)));
        let fixture = Fixture::new();
        {
            let rows = fixture.open();
            writing(&rows, |w| {
                w.apply(
                    &root,
                    &id(1),
                    ApplicableUpdate::try_from(&update).unwrap(),
                    None,
                    false,
                )
            })
            .unwrap();
            rows.db.close().unwrap();
        }
        let rows = fixture.open();
        let row = rows.row(&root, &id(1)).unwrap().unwrap();
        assert_eq!(row.starter_label, Some("é".repeat(128)));
        assert_eq!(row.quote_preview, Some("😀".repeat(64)));
        assert_eq!(row.starter_kind.as_deref(), Some("human"));
        assert!(row.starter_label.unwrap().len() <= 256);
        rows.db.close().unwrap();
    }

    #[test]
    fn identity_is_stored_as_a_digest_and_an_overlong_page_path_as_null_on_sqlite()
    -> Result<(), plainbase_domain::discussion::IdentityDigestError> {
        use plainbase_domain::discussion::{
            Actor, Anchor, Author, AuthorKind, CommentRecord, DiscussionCodec, DiscussionRecord,
            DiscussionRecordFields, DiscussionStatus, EntriesRead, EntryVersion, FrontmatterExtras,
            IdentityDigest, PageRef, RawEntry, RowDerivation,
        };
        use plainbase_domain::principal::SubjectKey;
        let starter = SubjectKey::new("issuer-start", "user-start").unwrap();
        let commenter = SubjectKey::new("issuer-comment", "user-comment").unwrap();
        let created = time::Date::from_calendar_date(2026, time::Month::September, 23)
            .unwrap()
            .with_hms(1, 0, 0)
            .unwrap()
            .assume_utc();
        let marker = DiscussionRecord::new(DiscussionRecordFields {
            id: id(1),
            page: PageRef {
                page_id: PageId::require("0190aaaa-0000-4000-8000-000000000003").unwrap(),
                path: path(&"a".repeat(4_100)),
            },
            status: DiscussionStatus::Open,
            created,
            started_by: Author {
                actor: Actor {
                    subject: starter.clone(),
                    label: "Starter".into(),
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
        .unwrap();
        let comment_id = CommentId::require("01900000-0000-7000-8000-000000000002").unwrap();
        let comment = CommentRecord {
            id: comment_id.clone(),
            discussion_id: id(1),
            author: Author {
                actor: Actor {
                    subject: commenter.clone(),
                    label: "Commenter".into(),
                },
                kind: AuthorKind::Human,
            },
            created,
            edited_at: None,
            retraction: None,
            body: "Hi\n".into(),
            extras: FrontmatterExtras::NONE,
        };
        let version = format!("sha256:{}", "b".repeat(64));
        let mut read = EntriesRead::Present {
            entries: vec![
                RawEntry::new(
                    EntryName::Marker,
                    DiscussionCodec::encode_discussion(&marker).unwrap(),
                    EntryVersion {
                        token: version.clone(),
                    },
                    true,
                    None,
                ),
                RawEntry::new(
                    EntryName::Comment(Comment {
                        id: comment_id.clone(),
                    }),
                    DiscussionCodec::encode_comment(&comment).unwrap(),
                    EntryVersion {
                        token: version.clone(),
                    },
                    true,
                    None,
                ),
            ],
            comment_count: 1,
        };
        let update = RowDerivation::derive(&id(1), &mut read).unwrap().update;
        let RowUpdate::Upsert(upsert) = &update else {
            panic!("expected upsert")
        };
        assert_eq!(upsert.row.page_path, None);
        assert_eq!(upsert.row.anchor_hash.as_deref(), Some(version.as_str()));
        let fixture = Fixture::new();
        let rows = fixture.open();
        writing(&rows, |w| {
            apply(w, &id(1), &update, Some(&Stamp::new("fixture")), false)
        })
        .unwrap();
        assert_eq!(
            rows.row(&RootName::PRIMARY, &id(1))
                .unwrap()
                .unwrap()
                .starter_key,
            Some(IdentityDigest::of(&starter)?)
        );
        assert_eq!(
            rows.entry(&RootName::PRIMARY, &id(1), &EntryName::Marker)
                .unwrap()
                .unwrap()
                .author_key,
            IdentityDigest::of(&starter)?
        );
        assert_eq!(
            rows.entry(
                &RootName::PRIMARY,
                &id(1),
                &EntryName::Comment(Comment { id: comment_id })
            )
            .unwrap()
            .unwrap()
            .author_key,
            IdentityDigest::of(&commenter)?
        );
        Ok(())
    }
}
