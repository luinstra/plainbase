//! Port of `server/src/main/kotlin/com/plainbase/frameworks/search/Fts5SearchProvider.kt`.

use std::collections::HashMap;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{RootName, RootedPageId};
use plainbase_domain::search::{
    Highlight, PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchHit,
    SearchProvider, SearchQuery, SearchResults,
};
use rusqlite::{Connection, OptionalExtension, Row, Statement, params};

use crate::search::{Fts5RebuildExclusions, SearchDb, transaction};
use crate::sqldelight::{self, store_error};

/// The embedded engine: SQLite FTS5 over [`SearchDb`]. What each port operation maps to:
///
/// - `index`: one transaction per nonempty call against the active generation. An error rolls back the whole call.
/// - `delete`: one transaction per page against the active generation.
/// - `rebuild`: generation swap as ONE write transaction: insert every generation-N+1 row, carry the rows no caller
///   has authority to delete (`carry_unretired`), flip `active_generation`, GC, commit. Under WAL, readers never
///   observe uncommitted writer rows, which buys three guarantees at once: an in-progress rebuild is invisible even
///   to FTS5's TABLE-WIDE bm25 statistics (concurrent scores cannot drift while a rebuild runs); a rebuild that dies
///   anywhere rolls back to nothing, so the next rebuild repairs for free (never a wedge on the
///   (generation, root, page_id) primary key); and partial or duplicate corpora are impossible. Explicit retirement
///   sets are staged in a writer-local TEMP table with bounded two-parameter statements before carry; an in-flight
///   read transaction holding the pre-swap WAL snapshot still sees its complete generation.
/// - `search`: hits and total run inside ONE deferred read transaction: the first SELECT establishes the WAL
///   snapshot, the count reads the SAME snapshot and the same `active_generation` subselect, so a hits/total pair can
///   never mix generations across a concurrent swap. When the primary MATCH yields zero hits, the trigram side-index
///   answers instead (substring semantics, the CJK rescue), inside the same transaction; the response shape is
///   identical and the fallback never fires when the primary has hits.
/// - `indexed_state`: the engine-truth diff base, read from `search_page` on the writer connection (it belongs to the
///   serialized sync path, like every write).
///
/// Scores are negated bm25 (FTS5 reports better-is-more-negative; the wire promises higher=better) with the
/// `WEIGHT_TITLE` to `WEIGHT_OWNER` column weights: pinned-but-reviewable values, tuned against the BM25 golden query
/// set, explicitly NOT frozen. Ordering is fully deterministic via the explicit tiebreak (score DESC, root, page_id,
/// heading_id).
// SQL failures and invalid or null stored values return Err. Each `SearchProvider` method describes its caller's
// error handling; `PageId::from_byte_array` describes it for stored page ids.
// `SearchDb::write` serializes every writer call, as the JVM server's writer monitor does.
pub struct Fts5SearchProvider {
    db: Arc<SearchDb>,
}

impl std::fmt::Debug for Fts5SearchProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fts5SearchProvider").finish_non_exhaustive()
    }
}

impl Fts5SearchProvider {
    // bm25 column weights (title, heading, body, tags, aliases, owner): pinned-but-reviewable, tuned against
    // golden/search/bm25-queries.tsv, NOT frozen.
    pub const WEIGHT_TITLE: f64 = 10.0;
    pub const WEIGHT_HEADING: f64 = 5.0;
    pub const WEIGHT_BODY: f64 = 1.0;
    pub const WEIGHT_TAGS: f64 = 2.0;
    pub const WEIGHT_ALIASES: f64 = 2.0;
    pub const WEIGHT_OWNER: f64 = 2.0;

    // The trigram side-index ranks its (rare) fallback answers with the same title-over-body bias.
    pub const WEIGHT_TRIGRAM_TITLE: f64 = 5.0;
    pub const WEIGHT_TRIGRAM_BODY: f64 = 1.0;

    /// Body-only excerpts avoid repeating a title already displayed above the result.
    pub const SNIPPET_TOKENS: i32 = 12;

    /// The provider shares `db` with its owner, which closes it at shutdown.
    pub fn new(db: Arc<SearchDb>) -> Self {
        Self { db }
    }
}

const FALLBACK_CHARACTERS: i32 = 240;

/// One fts table and its bm25 weight vector (positionally matching the table's columns).
struct FtsIndex {
    table: &'static str,
    weights: &'static [f64],
    body_column: i32,
}

impl FtsIndex {
    // Debug preserves the JVM server's floating-point SQL text ("10.0") for these weights;
    // Display would print "10".
    fn weights_sql(&self) -> String {
        self.weights
            .iter()
            .map(|weight| format!("{weight:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

const PRIMARY_INDEX: FtsIndex = FtsIndex {
    table: "section_fts",
    weights: &[
        Fts5SearchProvider::WEIGHT_TITLE,
        Fts5SearchProvider::WEIGHT_HEADING,
        Fts5SearchProvider::WEIGHT_BODY,
        Fts5SearchProvider::WEIGHT_TAGS,
        Fts5SearchProvider::WEIGHT_ALIASES,
        Fts5SearchProvider::WEIGHT_OWNER,
    ],
    body_column: 2,
};

const TRIGRAM_INDEX: FtsIndex = FtsIndex {
    table: "section_trigram",
    weights: &[
        Fts5SearchProvider::WEIGHT_TRIGRAM_TITLE,
        Fts5SearchProvider::WEIGHT_TRIGRAM_BODY,
    ],
    body_column: 1,
};

impl SearchProvider for Fts5SearchProvider {
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        self.db.write(|connection| {
            if pages.is_empty() {
                return Ok(());
            }
            transaction(connection, || {
                let generation = active_generation(connection)?;
                for page in pages {
                    delete_page(connection, generation, &page.root, page.page_id)?;
                    insert_page(connection, generation, page)?;
                }
                Ok(())
            })
        })
    }

    fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError> {
        self.db.write(|connection| {
            for rooted in ids {
                transaction(connection, || {
                    delete_page(
                        connection,
                        active_generation(connection)?,
                        &rooted.root,
                        rooted.id,
                    )
                })?;
            }
            Ok(())
        })
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchResults, StoreError> {
        let empty = || SearchResults {
            total: 0,
            hits: Vec::new(),
        };
        let Some(primary_match) = MatchExpression::primary(&query.text) else {
            return Ok(empty());
        };
        if query.status_filter.as_ref().is_some_and(IndexSet::is_empty) {
            return Ok(empty());
        }
        self.db.read(|connection| {
            transaction(connection, || {
                let primary = run_query(connection, &PRIMARY_INDEX, &primary_match, query)?;
                if primary.total > 0 {
                    return Ok(primary);
                }
                match MatchExpression::trigram(&query.text) {
                    Some(trigram) => run_query(connection, &TRIGRAM_INDEX, &trigram, query),
                    None => Ok(primary),
                }
            })
        })
    }

    fn rebuild(
        &self,
        pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        retired: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        self.db.write(|connection| {
            let published = transaction(connection, || {
                let active = active_generation(connection)?;
                // Belt-and-braces: rows outside the active generation can only be debris (a crash mid-commit, or a
                // database written by the historical multi-transaction rebuild). Clearing them first means the
                // (generation, root, page_id) key below can never collide.
                delete_generations(connection, "!= ?", active)?;
                // Match the JVM server's wrapping i64 addition; plain `+` would panic on overflow in a debug build.
                let next = active.wrapping_add(1);
                if let Some(retired) = &retired {
                    Fts5RebuildExclusions::stage(connection, retired)?;
                }
                // A failing page stream returns before the commit, so the transaction rolls the new generation back
                // and the old one stays active, as the Kotlin sequence's exception does.
                for page in pages {
                    insert_page(connection, next, &page.map_err(RebuildError::Producer)?)?;
                }
                if retired.is_some() {
                    carry_unretired(connection, active, next)?;
                }
                connection
                    .prepare_cached(
                        "UPDATE search_meta SET value = ? WHERE key = 'active_generation'",
                    )
                    .map_err(store_error)?
                    .execute([next.to_string()])
                    .map_err(store_error)?;
                // A two-step "GC deletes generations < N+1 afterwards" would leave a crash window between the flip and
                // the GC; folding the GC into the swap transaction keeps its intent (only the active generation
                // survives a rebuild) and closes that window.
                delete_generations(connection, "< ?", next)?;
                if retired.is_some() {
                    Fts5RebuildExclusions::clear(connection)?;
                }
                Ok::<_, RebuildError>(next)
            })?;
            tracing::debug!("search rebuild published generation {published}");
            Ok(())
        })
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        self.db.write(|connection| {
            let mut statement = connection
                .prepare_cached("SELECT page_id, content_hash, root, path FROM search_page WHERE generation = ?")
                .map_err(store_error)?;
            let mut rows = statement
                .query([active_generation(connection)?])
                .map_err(store_error)?;
            // Match the JVM server's query without ORDER BY, preserving SQLite's row order.
            // IndexMap retains the first position of a repeated key while replacing its value.
            let mut state = IndexMap::new();
            while let Some(row) = rows.next().map_err(store_error)? {
                let key = RootedPageId {
                    root: stored_root(connection, row)?,
                    id: stored_page_id(connection, row)?,
                };
                let value = PageSearchState {
                    content_hash: sqldelight::named_text(connection, row, "content_hash")?,
                    path: TreePath::require(&sqldelight::named_text(connection, row, "path")?)
                        .map_err(store_error)?,
                };
                state.insert(key, value);
            }
            Ok(state)
        })
    }
}

/// Carries every row the captured retirement set did NOT mark retired into the swap's new generation: the
/// absence-authority half of `rebuild`. The explicit set has already been staged in the writer-local TEMP exclusion
/// table in bounded statements; rooted `NOT EXISTS` predicates consult that table without expanding SQL parameters. A
/// carried row is RE-STAMPED, not copied: the generation column moves from `from` to `to`, so the
/// `section_fts`/`section_trigram` rows (keyed by `section_doc.doc_id`, which carries no generation of its own) follow
/// their document for free and the GC that runs after the flip no longer sees them. It is all inside the swap's ONE
/// transaction, so a concurrent reader still observes one complete generation, old or new.
///
/// ORDER MATTERS: `section_doc` re-stamps BEFORE `search_page`, because both ask "is this page already in the new
/// generation?" of `search_page@to`, which, until the second statement runs, holds exactly the pages the swap inserted
/// from the snapshot. A page whose section WAS carried into the snapshot is therefore skipped here (the freshly
/// inserted rows are the newer truth) and its stale generation is GC'd as usual. An explicit empty set leaves the TEMP
/// table empty, so the same rooted predicate carries every unsuperseded row.
fn carry_unretired(connection: &Connection, from: i64, to: i64) -> Result<(), StoreError> {
    for table in ["section_doc", "search_page"] {
        let not_retired = format!(
            " AND NOT EXISTS (SELECT 1 FROM temp.rebuild_exclusion AS excluded \
             WHERE excluded.root = {table}.root AND excluded.page_id = {table}.page_id)"
        );
        let not_superseded = format!(
            " AND NOT EXISTS (SELECT 1 FROM search_page AS next_page \
             WHERE next_page.generation = ? \
             AND next_page.root = {table}.root AND next_page.page_id = {table}.page_id)"
        );
        connection
            .prepare_cached(&format!("UPDATE {table} SET generation = ? WHERE generation = ?{not_retired}{not_superseded}"))
            .map_err(store_error)?
            .execute(params![to, from, to])
            .map_err(store_error)?;
    }
    Ok(())
}

fn run_query(
    connection: &Connection,
    index: &FtsIndex,
    matched: &str,
    query: &SearchQuery,
) -> Result<SearchResults, StoreError> {
    let status_predicate = query
        .status_filter
        .as_ref()
        .map(|statuses| format!("AND d.status IN ({})", vec!["?"; statuses.len()].join(", ")))
        .unwrap_or_default();
    let root_predicate = if query.root_filter.is_none() {
        ""
    } else {
        "AND d.root = ?"
    };
    let table = index.table;
    let from = format!("FROM {table} JOIN section_doc d ON d.doc_id = {table}.rowid");
    let where_clause = format!(
        "WHERE {table} MATCH ?\n  \
         AND d.generation = (SELECT CAST(value AS INTEGER) FROM search_meta WHERE key = 'active_generation')\n  \
         {status_predicate}\n  \
         {root_predicate}"
    );

    // `d.root` is part of the hit, not decoration: the row says which root's bytes produced this snippet, and assembly
    // can only tell a stale-root hit from an honest one by comparing it to the snapshot.
    // SQLite orders every tiebreak column, using BINARY collation for text, as in the JVM server.
    let mut statement = connection
        .prepare_cached(&format!(
            "SELECT d.page_id, d.heading_id,\n       \
             -bm25({table}, {weights}) AS score,\n       \
             snippet({table}, {body_column}, char(1), char(2), '…', {tokens}) AS snip,\n       \
             d.root\n\
             {from}\n\
             {where_clause}\n\
             ORDER BY score DESC, d.root, d.page_id, d.heading_id\n\
             LIMIT ? OFFSET ?",
            weights = index.weights_sql(),
            body_column = index.body_column,
            tokens = Fts5SearchProvider::SNIPPET_TOKENS,
        ))
        .map_err(store_error)?;
    let next = bind_predicates(&mut statement, matched, query)?;
    // Bind limit and offset as signed 32-bit integers without clamping, as the JVM server does.
    statement
        .raw_bind_parameter(next, query.limit)
        .map_err(store_error)?;
    statement
        .raw_bind_parameter(next + 1, query.offset)
        .map_err(store_error)?;
    let mut hits = Vec::new();
    let mut rows = statement.raw_query();
    while let Some(row) = rows.next().map_err(store_error)? {
        hits.push(read_hit(connection, row)?);
    }

    // Same transaction, same WAL snapshot, same generation subselect: total can never come from a different generation
    // than the hits above.
    let mut statement = connection
        .prepare_cached(&format!("SELECT count(*) {from}\n{where_clause}"))
        .map_err(store_error)?;
    bind_predicates(&mut statement, matched, query)?;
    // The SQL is built only from literals and placeholders and has no GROUP BY, so SQLite returns exactly one
    // aggregate row whatever the tables hold; SQL failures return through store_error first.
    let total = statement
        .raw_query()
        .next()
        .map_err(store_error)?
        .expect("count(*) without GROUP BY returns one row")
        .get::<_, i64>(0)
        .map_err(store_error)?;
    Ok(SearchResults {
        total,
        hits: with_body_fallbacks(connection, index, hits)?,
    })
}

fn read_hit(connection: &Connection, row: &Row<'_>) -> Result<SearchHit, StoreError> {
    // snippet() yields TEXT, or NULL only for a NULL body, which Kotlin refuses with a NullPointerException.
    let marked = row
        .get_ref("snip")
        .map_err(store_error)?
        .as_bytes()
        .map_err(store_error)?;
    let (snippet, highlights) = SnippetMarkers::to_highlights(&compat::decode_to_string(marked));
    Ok(SearchHit {
        page_id: stored_page_id(connection, row)?,
        root: stored_root(connection, row)?,
        heading_id: sqldelight::xerial_text(connection, row, "heading_id")?,
        snippet,
        highlights,
        // xerial getDouble reads NULL (SQLite's result for a NaN bm25) as 0.0; the negated bm25 is otherwise REAL.
        score: row
            .get::<_, Option<f64>>("score")
            .map_err(store_error)?
            .unwrap_or(0.0),
    })
}

/// Empty preambles borrow bounded body text from the same indexed page and read snapshot, never another root.
fn with_body_fallbacks(
    connection: &Connection,
    index: &FtsIndex,
    hits: Vec<SearchHit>,
) -> Result<Vec<SearchHit>, StoreError> {
    // Blank uses the JVM server's whitespace set: U+001C to U+001F count, U+0085 does not.
    // The SQL trim below deliberately strips only tab, newline and space.
    if !hits.iter().any(|hit| compat::is_blank(&hit.snippet)) {
        return Ok(hits);
    }
    let generation = active_generation(connection)?;
    let mut prefixes: HashMap<RootedPageId, String> = HashMap::new();
    // substr and length count code points in SQLite, for the Kotlin server and this one alike.
    let mut statement = connection
        .prepare_cached(&format!(
            "SELECT substr(f.body, 1, {FALLBACK_CHARACTERS}), length(f.body) > {FALLBACK_CHARACTERS}\n\
             FROM section_doc d JOIN {table} f ON f.rowid = d.doc_id\n\
             WHERE d.generation = ? AND d.root = ? AND d.page_id = ?\n  \
             AND length(trim(f.body, char(9) || char(10) || ' ')) > 0\n\
             ORDER BY d.doc_id LIMIT 1",
            table = index.table,
        ))
        .map_err(store_error)?;
    hits.into_iter()
        .map(|hit| {
            if !compat::is_blank(&hit.snippet) {
                return Ok(hit);
            }
            let key = RootedPageId {
                root: hit.root.clone(),
                id: hit.page_id,
            };
            let prefix = match prefixes.get(&key) {
                Some(prefix) => prefix.clone(),
                None => {
                    let prefix = fallback_prefix(&mut statement, generation, &key)?;
                    prefixes.insert(key, prefix.clone());
                    prefix
                }
            };
            Ok(SearchHit {
                snippet: prefix,
                highlights: Vec::new(),
                ..hit
            })
        })
        .collect()
}

fn fallback_prefix(
    statement: &mut Statement<'_>,
    generation: i64,
    page: &RootedPageId,
) -> Result<String, StoreError> {
    let mut rows = statement
        .query(params![
            generation,
            page.root.value(),
            page.id.to_byte_array()
        ])
        .map_err(store_error)?;
    let Some(row) = rows.next().map_err(store_error)? else {
        return Ok(String::new());
    };
    // substr yields TEXT or BLOB; the WHERE clause already refused a NULL body.
    let mut prefix = compat::decode_to_string(
        row.get_ref(0)
            .map_err(store_error)?
            .as_bytes()
            .map_err(store_error)?,
    );
    // xerial getBoolean is getInt != 0; the comparison yields only 0 or 1.
    if row
        .get::<_, Option<i64>>(1)
        .map_err(store_error)?
        .is_some_and(|truncated| truncated != 0)
    {
        prefix.push('…');
    }
    Ok(prefix)
}

/// Binds the shared predicate parameters; returns the next free parameter index.
fn bind_predicates(
    statement: &mut Statement<'_>,
    matched: &str,
    query: &SearchQuery,
) -> Result<usize, StoreError> {
    let mut next = 1;
    statement
        .raw_bind_parameter(next, matched)
        .map_err(store_error)?;
    next += 1;
    for status in query.status_filter.iter().flatten() {
        statement
            .raw_bind_parameter(next, status)
            .map_err(store_error)?;
        next += 1;
    }
    if let Some(root) = &query.root_filter {
        statement
            .raw_bind_parameter(next, root.value())
            .map_err(store_error)?;
        next += 1;
    }
    Ok(next)
}

fn active_generation(connection: &Connection) -> Result<i64, StoreError> {
    // xerial getLong reads NULL as 0, and Kotlin answers 0 for no row; the CAST leaves only INTEGER or NULL.
    Ok(connection
        .prepare_cached(
            "SELECT CAST(value AS INTEGER) FROM search_meta WHERE key = 'active_generation'",
        )
        .map_err(store_error)?
        .query_row([], |row| row.get::<_, Option<i64>>(0))
        .optional()
        .map_err(store_error)?
        .flatten()
        .unwrap_or(0))
}

fn insert_page(
    connection: &Connection,
    generation: i64,
    page: &PageDocuments,
) -> Result<(), StoreError> {
    // Bind the page id as its 16 msb||lsb bytes, a BLOB, as the JVM server does.
    let page_id = page.page_id.to_byte_array();
    let root = page.root.value();
    connection
        .prepare_cached("INSERT INTO search_page(generation, page_id, content_hash, root, path) VALUES (?, ?, ?, ?, ?)")
        .map_err(store_error)?
        .execute(params![generation, page_id, page.content_hash, root, page.path.value()])
        .map_err(store_error)?;
    let mut insert_doc = connection
        .prepare_cached("INSERT INTO section_doc(generation, page_id, root, heading_id, status) VALUES (?, ?, ?, ?, ?)")
        .map_err(store_error)?;
    let mut insert_fts = connection
        .prepare_cached("INSERT INTO section_fts(rowid, title, heading, body, tags, aliases, owner) VALUES (?, ?, ?, ?, ?, ?, ?)")
        .map_err(store_error)?;
    let mut insert_trigram = connection
        .prepare_cached("INSERT INTO section_trigram(rowid, title, body) VALUES (?, ?, ?)")
        .map_err(store_error)?;
    for section in &page.sections {
        insert_doc
            .execute(params![
                generation,
                page_id,
                root,
                section.heading_id,
                section.status
            ])
            .map_err(store_error)?;
        // xerial answers Kotlin's generated-key request with last_insert_rowid().
        let doc_id = connection.last_insert_rowid();
        // Lists collapse to newline-joined text: `\n` is a tokenizer separator and the only control character (with
        // \t) the indexed-text invariant lets through.
        insert_fts
            .execute(params![
                doc_id,
                section.title,
                section.heading,
                section.body,
                section.tags.join("\n"),
                section.aliases.join("\n"),
                section.owner,
            ])
            .map_err(store_error)?;
        insert_trigram
            .execute(params![doc_id, section.title, section.body])
            .map_err(store_error)?;
    }
    Ok(())
}

fn delete_page(
    connection: &Connection,
    generation: i64,
    root: &RootName,
    id: PageId,
) -> Result<(), StoreError> {
    let doc_filter =
        "(SELECT doc_id FROM section_doc WHERE generation = ? AND root = ? AND page_id = ?)";
    let statements = [
        format!("DELETE FROM section_fts WHERE rowid IN {doc_filter}"),
        format!("DELETE FROM section_trigram WHERE rowid IN {doc_filter}"),
        "DELETE FROM section_doc WHERE generation = ? AND root = ? AND page_id = ?".to_owned(),
        "DELETE FROM search_page WHERE generation = ? AND root = ? AND page_id = ?".to_owned(),
    ];
    for sql in statements {
        connection
            .prepare_cached(&sql)
            .map_err(store_error)?
            .execute(params![generation, root.value(), id.to_byte_array()])
            .map_err(store_error)?;
    }
    Ok(())
}

/// Deletes every generation matching `generation <comparison>` from all four tables: the GC (`"< ?"`, only the active
/// generation survives a swap) and the rebuild's defensive debris sweep (`"!= ?"`) share this shape.
fn delete_generations(
    connection: &Connection,
    comparison: &str,
    bound: i64,
) -> Result<(), StoreError> {
    let doc_filter = format!("(SELECT doc_id FROM section_doc WHERE generation {comparison})");
    let statements = [
        format!("DELETE FROM section_fts WHERE rowid IN {doc_filter}"),
        format!("DELETE FROM section_trigram WHERE rowid IN {doc_filter}"),
        format!("DELETE FROM section_doc WHERE generation {comparison}"),
        format!("DELETE FROM search_page WHERE generation {comparison}"),
    ];
    for sql in statements {
        connection
            .prepare_cached(&sql)
            .map_err(store_error)?
            .execute([bound])
            .map_err(store_error)?;
    }
    Ok(())
}

// The JVM server's xerial getBytes and getString coerce wrong storage classes, accepting a 16-byte TEXT page_id.
// Use the shared xerial readers before domain decoding to preserve that acceptance.
fn stored_page_id(connection: &Connection, row: &Row<'_>) -> Result<PageId, StoreError> {
    PageId::from_byte_array(&sqldelight::named_bytes(connection, row, "page_id")?)
        .map_err(store_error)
}

fn stored_root(connection: &Connection, row: &Row<'_>) -> Result<RootName, StoreError> {
    RootName::require(&sqldelight::named_text(connection, row, "root")?).map_err(store_error)
}

/// The MATCH builder: the engine half of the frozen promise that a bare query is PLAIN TEXT and no input ever surfaces
/// an engine syntax error. Every whitespace-separated token is wrapped in FTS5 double-quotes (internal `"` doubled),
/// neutralizing the entire operator grammar (quotes, parens, AND/OR/NOT/NEAR, `*^:`); tokens join with implicit AND
/// and the FINAL token is starred for prefix matching (`"deplo"*`). A token that tokenizes to nothing inside its
/// quotes (pure punctuation) is a no-op term to FTS5, not an error: verified engine behavior, and re-proven
/// continuously by the engine-as-oracle property test.
///
/// C0 control characters are stripped first: they carry no query meaning, and an embedded NUL in a bound string can
/// truncate the FTS5 query parser's view mid-phrase ("unterminated string", observed), which would be exactly the
/// engine error the plain-text promise bans.
pub struct MatchExpression;

impl MatchExpression {
    /// The primary (unicode61) MATCH expression, or `None` when the text holds no tokens.
    pub fn primary(text: &str) -> Option<String> {
        let tokens = Self::tokens(text)?;
        let last = tokens.len() - 1;
        Some(
            tokens
                .iter()
                .enumerate()
                .map(|(i, token)| {
                    if i == last {
                        format!("{}*", quote(token))
                    } else {
                        quote(token)
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    /// The trigram MATCH expression: same quoted tokens, NO prefix star. The trigram tokenizer already gives substring
    /// semantics, and sub-3-char phrases are no-op terms there.
    pub fn trigram(text: &str) -> Option<String> {
        Some(
            Self::tokens(text)?
                .iter()
                .map(|token| quote(token))
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    // Strip ALL C0 except \t/\n (the SectionSplitter policy), NOT just the non-whitespace ones: U+001C to U+001F are
    // Java-whitespace but not Unicode White_Space, so the splitter would leave them INSIDE a quoted token where
    // unicode61 reads them as phrase adjacency ("a b", not AND).
    fn tokens(text: &str) -> Option<Vec<String>> {
        // Filtering chars matches the JVM server's UTF-16 filtering: every unit below U+0020 is a whole BMP char,
        // and no surrogate unit is below U+0020.
        let stripped: String = text
            .chars()
            .filter(|&c| !(c < ' ' && c != '\t' && c != '\n'))
            .collect();
        let tokens: Vec<String> = stripped
            .split(is_unicode_white_space)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .collect();
        (!tokens.is_empty()).then_some(tokens)
    }
}

/// Unicode whitespace, Kotlin's `Regex("(?U)\\s+")`: `(?U)` because plain `\s` is ASCII-only and U+00A0 etc. must
/// split too. Java's `(?U)\s` is the White_Space property, which is neither `\s` nor Kotlin `isWhitespace`.
// This set includes U+0085 and excludes U+001C to U+001F, unlike `compat::is_whitespace`. It is JDK 25's set,
// read from the JDK by the oracle beside `tests/fixtures/fts5/unicode-whitespace.txt`.
fn is_unicode_white_space(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

fn quote(token: &str) -> String {
    format!("\"{}\"", token.replace('"', "\"\""))
}

/// Converts FTS5's sentinel-marked `snippet()` output (`char(1)`/`char(2)` delimiters, impossible in indexed text
/// because C0 is stripped before indexing) into the frozen highlight contract: plain text plus UTF-16 code-unit
/// offsets, half-open `[start, end)`, ascending, non-overlapping, never splitting a surrogate pair (touching ranges
/// merge). Unbalanced sentinels are defensive territory: the markers are stripped, the unpaired range is dropped, and
/// the page still serves, never a 500.
pub(crate) struct SnippetMarkers;

impl SnippetMarkers {
    pub(crate) fn to_highlights(marked: &str) -> (String, Vec<Highlight>) {
        let mut text = String::with_capacity(marked.len());
        // Offsets count UTF-16 code units, as the JVM server's StringBuilder length does, because they reach the
        // wire. Each char adds its whole UTF-16 width, so every offset is a code-point boundary. Kotlin also snaps an
        // offset that falls between a surrogate pair outward; that needs a lone surrogate around a sentinel, which a
        // `&str` cannot hold (and FTS5's UTF-8 output never puts a one-byte sentinel inside a code point), so there is
        // nothing to snap here.
        let mut length = 0;
        let mut ranges = Vec::new();
        let mut open: Option<usize> = None;
        let mut unbalanced = false;
        for ch in marked.chars() {
            match ch {
                '\u{1}' => {
                    if open.is_some() {
                        unbalanced = true;
                    }
                    open = Some(length);
                }
                '\u{2}' => {
                    match open {
                        None => unbalanced = true,
                        Some(start) if start < length => ranges.push((start, length)),
                        Some(_) => {}
                    }
                    open = None;
                }
                _ => {
                    text.push(ch);
                    length += ch.len_utf16();
                }
            }
        }
        if open.is_some() {
            unbalanced = true;
        }
        if unbalanced {
            // The only signal that a sentinel survived into indexed text, i.e. the upstream C0-strip invariant was
            // breached. Defensive behavior: log, serve, never a 500.
            tracing::warn!(
                "unbalanced snippet sentinels (upstream C0-strip invariant breached?); unpaired ranges dropped"
            );
        }
        (text, merge(ranges))
    }
}

/// Keeps the offset list ascending and non-overlapping (touching ranges coalesce).
fn merge(ranges: Vec<(usize, usize)>) -> Vec<Highlight> {
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
        .into_iter()
        .map(|(start, end)| Highlight {
            start: utf16_offset(start),
            end: utf16_offset(end),
        })
        .collect()
}

// The SQL caller gets snippets bounded by SQLite's 1,000,000,000-byte MAX_LENGTH.
// Their UTF-16 offsets fit in the wire format's signed 32-bit integers.
fn utf16_offset(units: usize) -> i32 {
    i32::try_from(units)
        .expect("a snippet under SQLite's MAX_LENGTH has fewer than 2^31 UTF-16 units")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use plainbase_domain::search::SectionDocument;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, TestCaseError, TestRunner};

    use super::*;

    const UNICODE_WHITESPACE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fts5/unicode-whitespace.txt"
    ));

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let directory = std::env::temp_dir().join(format!(
                "plainbase-fts5-provider-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&directory).unwrap();
            Self(directory)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A fresh file-backed SearchDb and provider in a temp dir; always closed and cleaned up.
    fn with_provider(block: impl FnOnce(&Fts5SearchProvider, &SearchDb)) {
        let fixture = Fixture::new();
        let db = Arc::new(SearchDb::new(&fixture.0.join("search.db")).unwrap());
        block(&Fts5SearchProvider::new(Arc::clone(&db)), &db);
        db.close().unwrap();
    }

    #[test]
    fn index_rolls_back_every_page_in_the_call_when_the_third_insert_fails() {
        with_provider(|provider, db| {
            let pages = [page(1).build(), page(2).build(), page(3).build()];
            db.write::<_, StoreError>(|connection| {
                connection
                    .execute_batch(
                        "CREATE TEMP TRIGGER reject_third_page BEFORE INSERT ON search_page
                     WHEN NEW.path = 'docs/page-3.md'
                     BEGIN SELECT RAISE(ABORT, 'rejected third page'); END;",
                    )
                    .map_err(store_error)
            })
            .unwrap();

            let error = provider.index(&pages).unwrap_err();
            assert!(error.to_string().contains("rejected third page"), "{error}");
            let state = provider.indexed_state().unwrap();
            assert!(state.is_empty(), "failed call left {} pages", state.len());
            db.write::<_, StoreError>(|connection| {
                for table in ["section_doc", "section_fts", "section_trigram"] {
                    let count: i64 = connection
                        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                            row.get(0)
                        })
                        .unwrap();
                    assert_eq!(count, 0, "{table} retained rows from the failed call");
                }
                connection
                    .execute_batch("DROP TRIGGER reject_third_page")
                    .map_err(store_error)
            })
            .unwrap();

            provider.index(&pages).unwrap();
            assert_eq!(provider.indexed_state().unwrap().len(), pages.len());
        });
    }

    #[test]
    fn repeated_page_inserts_reuse_statements() {
        with_provider(|provider, db| {
            provider.index(&[page(1).build(), page(2).build()]).unwrap();
            db.write::<_, StoreError>(|c| {
                for sql in [
                    "INSERT INTO search_page(generation, page_id, content_hash, root, path) VALUES (?, ?, ?, ?, ?)",
                    "INSERT INTO section_doc(generation, page_id, root, heading_id, status) VALUES (?, ?, ?, ?, ?)",
                    "INSERT INTO section_fts(rowid, title, heading, body, tags, aliases, owner) VALUES (?, ?, ?, ?, ?, ?, ?)",
                    "INSERT INTO section_trigram(rowid, title, body) VALUES (?, ?, ?)",
                ] {
                    assert_eq!(c.prepare_cached(sql).unwrap().get_status(rusqlite::StatementStatus::Run), 2, "cached {sql}");
                }
                Ok(())
            }).unwrap();
        });
    }

    /// Deterministic test ids: canonical-shape UUIDs whose last group carries `n` (byte order == numeric order).
    fn page_id(n: u32) -> PageId {
        PageId::require(&format!("0197aaaa-0000-7000-8000-{n:012x}")).unwrap()
    }

    /// The rooted key for page `n` under `root`: the shape `indexed_state` returns.
    fn rooted(n: u32, root: &RootName) -> RootedPageId {
        RootedPageId {
            root: root.clone(),
            id: page_id(n),
        }
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    /// One page whose sections are (heading id, body) pairs after the page-level document. `page(n)` fills the Kotlin
    /// fixture's defaults; tests override fields with struct update syntax.
    struct Page {
        n: u32,
        path: String,
        title: String,
        content_hash: String,
        root: RootName,
        tags: Vec<String>,
        aliases: Vec<String>,
        owner: Option<String>,
        status: String,
        preamble: String,
        sections: Vec<(String, String)>,
    }

    fn page(n: u32) -> Page {
        Page {
            n,
            path: format!("docs/page-{n}.md"),
            title: format!("Page {n}"),
            content_hash: format!("sha256:{n}"),
            root: RootName::PRIMARY,
            tags: Vec::new(),
            aliases: Vec::new(),
            owner: None,
            status: "active".to_owned(),
            preamble: String::new(),
            sections: Vec::new(),
        }
    }

    impl Page {
        fn build(self) -> PageDocuments {
            let id = page_id(self.n);
            let path = TreePath::require(&self.path).unwrap();
            let doc = |heading_id: Option<&str>, body: &str| SectionDocument {
                page_id: id,
                heading_id: heading_id.map(str::to_owned),
                title: self.title.clone(),
                heading: heading_id.map(str::to_owned),
                heading_path: heading_id
                    .map(|heading| vec![self.title.clone(), heading.to_owned()])
                    .unwrap_or_default(),
                body: body.to_owned(),
                tags: self.tags.clone(),
                owner: self.owner.clone(),
                aliases: self.aliases.clone(),
                path: path.clone(),
                status: self.status.clone(),
            };
            let mut sections = vec![doc(None, &self.preamble)];
            sections.extend(
                self.sections
                    .iter()
                    .map(|(heading_id, body)| doc(Some(heading_id), body)),
            );
            PageDocuments {
                page_id: id,
                content_hash: self.content_hash.clone(),
                root: self.root.clone(),
                path,
                sections,
            }
        }
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|&value| value.to_owned()).collect()
    }

    fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
        values
            .iter()
            .map(|&(heading, body)| (heading.to_owned(), body.to_owned()))
            .collect()
    }

    fn statuses(values: &[&str]) -> Option<IndexSet<String>> {
        Some(values.iter().map(|&value| value.to_owned()).collect())
    }

    fn query(text: &str) -> SearchQuery {
        SearchQuery::new(text.to_owned(), 20, 0)
    }

    fn rebuild(
        provider: &Fts5SearchProvider,
        pages: Vec<PageDocuments>,
        retired: Option<IndexSet<RootedPageId>>,
    ) {
        provider
            .rebuild(&mut pages.into_iter().map(Ok), retired)
            .unwrap();
    }

    fn search(provider: &Fts5SearchProvider, query: &SearchQuery) -> SearchResults {
        provider.search(query).unwrap()
    }

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// Kotlin `substring(start, end)`: UTF-16 offsets.
    fn substring(text: &str, highlight: &Highlight) -> String {
        String::from_utf16(&utf16(text)[highlight.start as usize..highlight.end as usize]).unwrap()
    }

    /// The well-formedness assertions shared by the snippet tests, over UTF-16 units.
    fn assert_well_formed_highlights(hit: &SearchHit) {
        assert!(
            !hit.snippet.contains(['\u{1}', '\u{2}']),
            "sentinel markers leaked into the snippet"
        );
        let units = utf16(&hit.snippet);
        let mut previous_end = 0;
        for h in &hit.highlights {
            assert!(h.start < h.end, "empty or inverted range {h:?}");
            assert!(
                h.start >= previous_end,
                "overlapping/descending ranges: {:?}",
                hit.highlights
            );
            assert!(
                h.end as usize <= units.len(),
                "range {h:?} exceeds snippet length {}",
                units.len()
            );
            assert!(
                !(0xDC00..=0xDFFF).contains(&units[h.start as usize]),
                "start of {h:?} splits a surrogate pair"
            );
            assert!(
                !(0xD800..=0xDBFF).contains(&units[h.end as usize - 1]),
                "end of {h:?} splits a surrogate pair"
            );
            previous_end = h.end;
        }
    }

    fn single(hits: &[SearchHit], predicate: impl Fn(&SearchHit) -> bool) -> &SearchHit {
        let matching: Vec<_> = hits.iter().filter(|hit| predicate(hit)).collect();
        assert_eq!(matching.len(), 1, "expected one matching hit in {hits:?}");
        matching[0]
    }

    fn keys(provider: &Fts5SearchProvider) -> IndexSet<RootedPageId> {
        provider.indexed_state().unwrap().into_keys().collect()
    }

    #[test]
    fn title_matches_show_indexed_body_text_and_empty_documents_fall_back_within_their_own_page() {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        title: "Needle".to_owned(),
                        sections: pairs(&[
                            ("z-first", "First actual body."),
                            ("a-later", "Later body."),
                        ]),
                        ..page(1)
                    }
                    .build(),
                    Page {
                        title: "Needle".to_owned(),
                        root: extra(),
                        sections: pairs(&[("intro", "Root B body.")]),
                        ..page(1)
                    }
                    .build(),
                    Page {
                        title: "Needle".to_owned(),
                        preamble: "Page preamble.".to_owned(),
                        ..page(2)
                    }
                    .build(),
                    Page {
                        title: "Needle".to_owned(),
                        ..page(3)
                    }
                    .build(),
                ],
                None,
            );
            for term in ["needle", "eed"] {
                let results = search(provider, &query(term));
                assert_eq!(results.total, 7);
                let page_hit = single(&results.hits, |hit| {
                    hit.page_id == page_id(1)
                        && hit.root == RootName::PRIMARY
                        && hit.heading_id.is_none()
                });
                assert_eq!(page_hit.snippet, "First actual body.");
                assert!(page_hit.highlights.is_empty());
                assert_eq!(
                    single(&results.hits, |hit| hit.page_id == page_id(2)).snippet,
                    "Page preamble."
                );
                assert_eq!(
                    single(&results.hits, |hit| hit.page_id == page_id(3)).snippet,
                    ""
                );
                for hit in results.hits.iter().filter(|hit| hit.root == extra()) {
                    assert_eq!(hit.snippet, "Root B body.");
                }
                assert_eq!(
                    single(&results.hits, |hit| hit.heading_id.as_deref()
                        == Some("a-later"))
                    .snippet,
                    "Later body."
                );
            }
        });
    }

    #[test]
    fn fallback_prefixes_are_bounded_by_unicode_code_points_and_replace_with_the_indexed_generation()
     {
        with_provider(|provider, _| {
            let body = "😀".repeat(245);
            let original = Page {
                title: "Needle".to_owned(),
                sections: pairs(&[("empty", ""), ("body", &body)]),
                ..page(1)
            }
            .build();
            provider.index(&[original]).unwrap();
            let page_hit = || {
                let results = search(provider, &query("needle"));
                single(&results.hits, |hit| hit.heading_id.is_none()).clone()
            };
            assert_eq!(page_hit().snippet, "😀".repeat(240) + "…");
            assert!(page_hit().highlights.is_empty());
            provider
                .index(&[Page {
                    title: "Needle".to_owned(),
                    sections: pairs(&[("body", "Replacement body.")]),
                    ..page(1)
                }
                .build()])
                .unwrap();
            assert_eq!(page_hit().snippet, "Replacement body.");
            rebuild(
                provider,
                vec![
                    Page {
                        title: "Needle".to_owned(),
                        sections: pairs(&[("body", "New generation body.")]),
                        ..page(1)
                    }
                    .build(),
                ],
                None,
            );
            assert_eq!(page_hit().snippet, "New generation body.");
        });
    }

    #[test]
    fn root_filtering_applies_to_count_and_windows_in_primary_and_trigram_queries() {
        with_provider(|provider, _| {
            let needle = |n, root: RootName, status: &str| {
                Page {
                    title: "Needle".to_owned(),
                    preamble: "coexistence".to_owned(),
                    root,
                    status: status.to_owned(),
                    ..page(n)
                }
                .build()
            };
            let mut pages: Vec<_> = (1..=24)
                .map(|n| needle(n, RootName::PRIMARY, "active"))
                .collect();
            pages.push(needle(1, extra(), "active"));
            pages.push(needle(2, extra(), "active"));
            pages.push(needle(3, extra(), "archived"));
            rebuild(provider, pages, None);
            for term in ["needle", "exist"] {
                let scoped = SearchQuery {
                    limit: 1,
                    offset: 1,
                    status_filter: statuses(&["active"]),
                    root_filter: Some(extra()),
                    ..query(term)
                };
                let result = search(provider, &scoped);
                assert_eq!(result.total, 2);
                let found: Vec<_> = result
                    .hits
                    .iter()
                    .map(|hit| (hit.root.clone(), hit.page_id))
                    .collect();
                assert_eq!(found, vec![(extra(), page_id(2))]);
                let past = SearchQuery {
                    offset: 20,
                    ..scoped.clone()
                };
                assert_eq!(search(provider, &past).total, 2);
                assert!(search(provider, &past).hits.is_empty());
                assert_eq!(search(provider, &query(term)).total, 27);
            }
        });
    }

    #[test]
    fn every_document_field_is_searchable_title_heading_body_tags_aliases_owner() {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        title: "Quarterly Report".to_owned(),
                        tags: strings(&["finance", "fiscal"]),
                        aliases: strings(&["q-report"]),
                        owner: Some("treasury".to_owned()),
                        preamble: "Numbers for the quarter.".to_owned(),
                        sections: pairs(&[("details", "Spreadsheets and forecasts.")]),
                        ..page(1)
                    }
                    .build(),
                ],
                None,
            );
            // Page metadata (title/tags/aliases/owner) repeats on BOTH documents of the page (any hit filters without
            // a join); heading/body live on their one section document.
            for (term, expected) in [
                ("quarterly", 2),
                ("fiscal", 2),
                ("q-report", 2),
                ("treasury", 2),
                ("details", 1),
                ("forecasts", 1),
            ] {
                assert_eq!(search(provider, &query(term)).total, expected, "{term}");
            }
        });
    }

    #[test]
    fn bm25_weights_a_title_hit_outranks_a_page_whose_body_repeats_the_term_scores_are_finite_and_descending_negated_bm25()
     {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        title: "Deploy Guide".to_owned(),
                        preamble: "Introduction to the knowledge base.".to_owned(),
                        ..page(1)
                    }
                    .build(),
                    Page {
                        title: "Welcome".to_owned(),
                        preamble: "deploy everywhere: deploy with kubernetes, deploy on metal"
                            .to_owned(),
                        ..page(2)
                    }
                    .build(),
                ],
                None,
            );
            let results = search(provider, &query("deploy"));
            assert_eq!(results.total, 2);
            assert_eq!(results.hits[0].page_id, page_id(1));
            assert!(results.hits.iter().all(|hit| hit.score.is_finite()));
            assert!(
                results
                    .hits
                    .windows(2)
                    .all(|pair| pair[0].score >= pair[1].score)
            );
        });
    }

    #[test]
    fn deterministic_tiebreak_equal_score_hits_order_by_page_id_then_heading_id_stably_across_runs()
    {
        with_provider(|provider, _| {
            // Identical content on five pages = identical bm25 scores; only the tiebreak orders them.
            let pages = (1..=5)
                .rev()
                .map(|n| {
                    Page {
                        title: "Clone".to_owned(),
                        preamble: "twin payload".to_owned(),
                        ..page(n)
                    }
                    .build()
                })
                .collect();
            rebuild(provider, pages, None);
            let ordering = || -> Vec<PageId> {
                search(provider, &query("twin"))
                    .hits
                    .iter()
                    .map(|hit| hit.page_id)
                    .collect()
            };
            let first = ordering();
            assert_eq!(first, (1..=5).map(page_id).collect::<Vec<_>>()); // page_id BLOB ascending
            for _ in 0..3 {
                assert_eq!(ordering(), first);
            }
        });
    }

    #[test]
    fn limit_offset_page_windows_tile_the_full_result_set_total_is_window_independent() {
        with_provider(|provider, _| {
            let pages = (1..=7)
                .map(|n| {
                    Page {
                        preamble: "needle haystack".to_owned(),
                        ..page(n)
                    }
                    .build()
                })
                .collect();
            rebuild(provider, pages, None);
            let full = search(
                provider,
                &SearchQuery {
                    limit: 100,
                    ..query("needle")
                },
            );
            assert_eq!(full.total, 7);
            let windows: Vec<PageId> = (0..7)
                .step_by(2)
                .flat_map(|offset| {
                    search(
                        provider,
                        &SearchQuery {
                            limit: 2,
                            offset,
                            ..query("needle")
                        },
                    )
                    .hits
                })
                .map(|hit| hit.page_id)
                .collect();
            assert_eq!(
                windows,
                full.hits.iter().map(|hit| hit.page_id).collect::<Vec<_>>()
            );
            let past = search(
                provider,
                &SearchQuery {
                    limit: 2,
                    offset: 100,
                    ..query("needle")
                },
            );
            assert!(past.hits.is_empty());
            assert_eq!(past.total, 7); // an empty window never loses the total
        });
    }

    #[test]
    fn status_filter_is_port_level_filtered_out_included_when_listed_empty_set_matches_nothing_null_matches_all()
     {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        status: "active".to_owned(),
                        preamble: "shared term".to_owned(),
                        ..page(1)
                    }
                    .build(),
                    Page {
                        status: "archived".to_owned(),
                        preamble: "shared term".to_owned(),
                        ..page(2)
                    }
                    .build(),
                ],
                None,
            );
            let filtered = |status_filter| SearchQuery {
                status_filter,
                ..query("shared")
            };
            assert_eq!(search(provider, &query("shared")).total, 2);
            let active: Vec<_> = search(provider, &filtered(statuses(&["active"])))
                .hits
                .iter()
                .map(|hit| hit.page_id)
                .collect();
            assert_eq!(active, vec![page_id(1)]);
            assert_eq!(
                search(provider, &filtered(statuses(&["active", "archived"]))).total,
                2
            );
            assert_eq!(search(provider, &filtered(statuses(&[]))).total, 0);
        });
    }

    #[test]
    fn a_query_with_no_tokens_empty_whitespace_control_characters_returns_zero_hits_never_an_error()
    {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        preamble: "content".to_owned(),
                        ..page(1)
                    }
                    .build(),
                ],
                None,
            );
            for text in ["", "   ", "\t\n", "\u{0}\u{1}\u{2}"] {
                assert_eq!(
                    search(provider, &query(text)),
                    SearchResults {
                        total: 0,
                        hits: Vec::new()
                    }
                );
            }
        });
    }

    #[test]
    fn indexed_state_is_engine_truth_tracks_index_per_page_replace_and_delete_exactly() {
        with_provider(|provider, _| {
            assert_eq!(provider.indexed_state().unwrap(), IndexMap::new());
            let one = Page {
                content_hash: "sha256:v1".to_owned(),
                ..page(1)
            }
            .build();
            let two = Page {
                content_hash: "sha256:v2".to_owned(),
                ..page(2)
            }
            .build();
            provider.index(&[one, two]).unwrap();
            let hashes: IndexMap<_, _> = provider
                .indexed_state()
                .unwrap()
                .into_iter()
                .map(|(key, state)| (key, state.content_hash))
                .collect();
            let expected: IndexMap<_, _> = [
                (rooted(1, &RootName::PRIMARY), "sha256:v1".to_owned()),
                (rooted(2, &RootName::PRIMARY), "sha256:v2".to_owned()),
            ]
            .into_iter()
            .collect();
            assert_eq!(hashes, expected);

            provider
                .index(&[Page {
                    content_hash: "sha256:v1b".to_owned(),
                    path: "moved/page-1.md".to_owned(),
                    ..page(1)
                }
                .build()])
                .unwrap();
            let state = provider.indexed_state().unwrap()[&rooted(1, &RootName::PRIMARY)].clone();
            assert_eq!(state.content_hash, "sha256:v1b");
            assert_eq!(state.path.value(), "moved/page-1.md");

            provider.delete(&[rooted(2, &RootName::PRIMARY)]).unwrap();
            assert_eq!(
                keys(provider),
                IndexSet::from([rooted(1, &RootName::PRIMARY)])
            );
        });
    }

    #[test]
    fn per_page_replace_semantics_a_removed_headings_document_disappears_with_the_replace() {
        with_provider(|provider, _| {
            let two_sections = pairs(&[("alpha", "first body"), ("beta", "second body")]);
            let replaced = |content_hash: &str, sections: Vec<(String, String)>| {
                Page {
                    path: "docs/p.md".to_owned(),
                    content_hash: content_hash.to_owned(),
                    preamble: "intro".to_owned(),
                    sections,
                    ..page(1)
                }
                .build()
            };
            let heading_ids = |term| -> Vec<Option<String>> {
                search(provider, &query(term))
                    .hits
                    .into_iter()
                    .map(|hit| hit.heading_id)
                    .collect()
            };
            provider
                .index(&[replaced("sha256:a", two_sections.clone())])
                .unwrap();
            assert_eq!(heading_ids("second"), vec![Some("beta".to_owned())]);

            provider
                .index(&[replaced("sha256:b", two_sections[..1].to_vec())])
                .unwrap();
            assert_eq!(search(provider, &query("second")).total, 0);
            assert_eq!(heading_ids("first"), vec![Some("alpha".to_owned())]);
        });
    }

    #[test]
    fn delete_removes_every_document_of_the_page_from_both_indexes() {
        with_provider(|provider, _| {
            provider
                .index(&[Page {
                    preamble: "unique marker".to_owned(),
                    sections: pairs(&[("h", "日本語ガイド")]),
                    ..page(1)
                }
                .build()])
                .unwrap();
            assert_eq!(search(provider, &query("unique")).total, 1);
            assert_eq!(search(provider, &query("ガイド")).total, 1); // trigram fallback leg
            provider.delete(&[rooted(1, &RootName::PRIMARY)]).unwrap();
            assert_eq!(search(provider, &query("unique")).total, 0);
            assert_eq!(search(provider, &query("ガイド")).total, 0);
            assert_eq!(provider.indexed_state().unwrap(), IndexMap::new());
        });
    }

    #[test]
    fn same_id_in_two_roots_both_indexed_both_searchable_multi_section_intact() {
        with_provider(|provider, _| {
            let main_docs = Page {
                root: RootName::PRIMARY,
                preamble: "shared".to_owned(),
                sections: pairs(&[("s1", "shared one"), ("s2", "shared two")]),
                ..page(1)
            }
            .build();
            let extra_docs = Page {
                root: extra(),
                preamble: "shared".to_owned(),
                sections: pairs(&[("s3", "shared three"), ("s4", "shared four")]),
                ..page(1)
            }
            .build();
            provider.index(&[main_docs, extra_docs]).unwrap();
            // RED (back-out): search_page PK -> (generation, page_id) AND delete_page -> bare (generation, page_id).
            // Indexing extra_docs then deletes main_docs's just-inserted rows for id 1 before inserting its own, so
            // one page survives: total 3 not 6 and a single key. Rooted PK + rooted delete_page green it.
            assert_eq!(search(provider, &query("shared")).total, 6);
            assert_eq!(
                keys(provider),
                IndexSet::from([rooted(1, &RootName::PRIMARY), rooted(1, &extra())])
            );
            assert_eq!(
                single(&search(provider, &query("one")).hits, |_| true).root,
                RootName::PRIMARY
            );
            assert_eq!(
                single(&search(provider, &query("three")).hits, |_| true).root,
                extra()
            );
        });
    }

    #[test]
    fn rebuild_retire_of_root_a_leaves_root_b_the_carry_exclusion_is_tuple_rooted() {
        with_provider(|provider, _| {
            let probe = |root| {
                Page {
                    root,
                    preamble: "carry probe".to_owned(),
                    ..page(1)
                }
                .build()
            };
            rebuild(
                provider,
                vec![probe(RootName::PRIMARY), probe(extra())],
                None,
            );
            rebuild(
                provider,
                Vec::new(),
                Some(IndexSet::from([rooted(1, &RootName::PRIMARY)])),
            );
            // RED (back-out): removing `excluded.root = <table>.root` from `not_retired` makes the exclusion
            // page-id-only; this rooted carry control is its falsifier.
            assert_eq!(keys(provider), IndexSet::from([rooted(1, &extra())]));
            assert_eq!(search(provider, &query("carry")).total, 1);
            assert_eq!(
                single(&search(provider, &query("carry")).hits, |_| true).root,
                extra()
            );
        });
    }

    #[test]
    fn a_fresh_cross_root_row_does_not_suppress_the_carry_the_not_superseded_clause_is_tuple_rooted()
     {
        with_provider(|provider, _| {
            let probe = |root| {
                Page {
                    root,
                    preamble: "supersede probe".to_owned(),
                    ..page(1)
                }
                .build()
            };
            rebuild(provider, vec![probe(extra())], None);
            // An explicit empty set, NOT None: None skips carry_unretired entirely, which would make this a false green.
            rebuild(
                provider,
                vec![probe(RootName::PRIMARY)],
                Some(IndexSet::new()),
            );
            // RED (back-out): removing `next_page.root = <table>.root` from `not_superseded` makes supersession
            // page-id-only; this cross-root carry control is its falsifier.
            assert_eq!(
                keys(provider),
                IndexSet::from([rooted(1, &RootName::PRIMARY), rooted(1, &extra())])
            );
            assert_eq!(search(provider, &query("supersede")).total, 2);
            let roots: IndexSet<RootName> = search(provider, &query("supersede"))
                .hits
                .into_iter()
                .map(|hit| hit.root)
                .collect();
            assert_eq!(roots, IndexSet::from([RootName::PRIMARY, extra()]));
        });
    }

    #[test]
    fn equal_score_cross_root_hits_order_by_root_before_page_id_deterministic_tiebreak() {
        with_provider(|provider, _| {
            // Page ids arranged OPPOSITE to root order (docs->1, extra->2) with every indexed field identical (title
            // "Twin", same body; the fixture default title "Page n" would skew the bm25 title weight), so the score
            // parity is by construction and the RED is deterministic on any machine.
            let twin = |n, root| {
                Page {
                    root,
                    title: "Twin".to_owned(),
                    preamble: "twin tiebreak".to_owned(),
                    ..page(n)
                }
                .build()
            };
            provider
                .index(&[twin(1, RootName::PRIMARY), twin(2, extra())])
                .unwrap();
            let roots = |limit, offset| -> Vec<RootName> {
                search(
                    provider,
                    &SearchQuery {
                        limit,
                        offset,
                        ..query("twin")
                    },
                )
                .hits
                .into_iter()
                .map(|hit| hit.root)
                .collect()
            };
            // RED (back-out): ORDER BY -> score DESC, d.page_id, d.heading_id. Equal score + different page_ids sorts
            // by page_id. "docs" < "extra" lexically, so adding d.root ahead of d.page_id greens it.
            assert_eq!(roots(2, 0), vec![RootName::PRIMARY, extra()]);
            assert_eq!(roots(1, 0), vec![RootName::PRIMARY]);
            assert_eq!(roots(1, 1), vec![extra()]);
        });
    }

    #[test]
    fn a3_snippet_contract_plain_text_no_sentinels_well_formed_offsets_that_extract_the_matched_term()
     {
        with_provider(|provider, _| {
            let body = "install kubectl before attempting a rolling deploy of the new release to the cluster";
            rebuild(
                provider,
                vec![
                    Page {
                        preamble: body.to_owned(),
                        ..page(1)
                    }
                    .build(),
                ],
                None,
            );
            let results = search(provider, &query("rolling"));
            let hit = single(&results.hits, |_| true);
            assert_well_formed_highlights(hit);
            assert!(!hit.highlights.is_empty());
            let terms: Vec<_> = hit
                .highlights
                .iter()
                .map(|h| compat::lowercase(&substring(&hit.snippet, h)))
                .collect();
            assert_eq!(terms, vec!["rolling"]);
        });
    }

    #[test]
    fn a3_surrogate_pair_invariant_offsets_over_a_non_bmp_snippet_always_land_on_code_point_boundaries()
     {
        with_provider(|provider, _| {
            // Astral characters crowd the match so the snippet window and offsets must cross them.
            let body = "🦑🦑 mark 𝕊𝕖𝕔𝕥𝕚𝕠𝕟 sentinel 🦑 mark 🦑𝄞 ending";
            rebuild(
                provider,
                vec![
                    Page {
                        preamble: body.to_owned(),
                        ..page(1)
                    }
                    .build(),
                ],
                None,
            );
            for term in ["mark", "sentinel", "ending"] {
                let results = search(provider, &query(term));
                let hit = single(&results.hits, |_| true);
                assert_well_formed_highlights(hit);
                for h in &hit.highlights {
                    assert_eq!(
                        compat::lowercase(&substring(&hit.snippet, h)),
                        term,
                        "term={term} snippet={}",
                        hit.snippet
                    );
                }
            }
        });
    }

    #[test]
    fn highlights_may_be_empty_when_the_engine_matched_a_field_the_snippet_does_not_show_legal_not_an_error()
     {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        tags: strings(&["metadata-only"]),
                        preamble: "body text without the tag term".to_owned(),
                        ..page(1)
                    }
                    .build(),
                ],
                None,
            );
            // The Kotlin assertion is only that the snippet is non-null, which a Rust `String` always is; the port
            // keeps the single matching hit with its legal empty highlights.
            let results = search(provider, &query("metadata-only"));
            assert!(single(&results.hits, |_| true).highlights.is_empty());
        });
    }

    #[test]
    fn pinned_tokens_are_double_quoted_joined_with_implicit_and_final_token_starred() {
        assert_eq!(
            MatchExpression::primary("rolling deploy").as_deref(),
            Some("\"rolling\" \"deploy\"*")
        );
        assert_eq!(
            MatchExpression::primary("deplo").as_deref(),
            Some("\"deplo\"*")
        );
        assert_eq!(
            MatchExpression::primary("  spaced \t out \n").as_deref(),
            Some("\"spaced\" \"out\"*")
        );
    }

    #[test]
    fn pinned_internal_double_quotes_are_doubled_operators_ride_inside_the_quotes_as_ordinary_text()
    {
        assert_eq!(
            MatchExpression::primary("he\"llo").as_deref(),
            Some("\"he\"\"llo\"*")
        );
        assert_eq!(
            MatchExpression::primary("NOT (a OR b)").as_deref(),
            Some("\"NOT\" \"(a\" \"OR\" \"b)\"*")
        );
        assert_eq!(
            MatchExpression::primary("title:secret^2 wild*").as_deref(),
            Some("\"title:secret^2\" \"wild*\"*")
        );
        assert_eq!(
            MatchExpression::primary("\"\"").as_deref(),
            Some("\"\"\"\"\"\"*")
        );
    }

    #[test]
    fn pinned_c0_control_characters_are_stripped_an_embedded_nul_can_derail_the_fts5_query_parser()
    {
        assert_eq!(
            MatchExpression::primary("a\u{0}bc").as_deref(),
            Some("\"abc\"*")
        );
        assert_eq!(MatchExpression::primary("\u{0}\u{1}\u{2}"), None);
        // U+001C-U+001F are Java-whitespace but NOT Unicode White_Space: the splitter ignores them, so leaving them
        // inside a token would hand unicode61 a phrase adjacency ("a b").
        assert_eq!(
            MatchExpression::primary("a\u{1C}b").as_deref(),
            Some("\"ab\"*")
        );
        assert_eq!(
            MatchExpression::primary("a\u{1D}b\u{1E}c\u{1F}d").as_deref(),
            Some("\"abcd\"*")
        );
    }

    #[test]
    fn pinned_no_tokens_null_zero_hits_not_an_engine_call_unicode_whitespace_splits_too() {
        assert_eq!(MatchExpression::primary(""), None);
        assert_eq!(MatchExpression::primary("   \t\n "), None);
        assert_eq!(
            MatchExpression::primary("a\u{A0}b").as_deref(),
            Some("\"a\" \"b\"*")
        ); // NBSP
        assert_eq!(
            MatchExpression::primary("a\u{3000}b").as_deref(),
            Some("\"a\" \"b\"*")
        ); // ideographic space
    }

    #[test]
    fn pinned_the_trigram_expression_quotes_identically_but_never_stars_substring_semantics_need_no_prefix()
     {
        assert_eq!(
            MatchExpression::trigram("日本語 ガイド").as_deref(),
            Some("\"日本語\" \"ガイド\"")
        );
        assert_eq!(MatchExpression::trigram("  "), None);
    }

    /// The adversarial generator: hostile fragments and raw code points, concatenated. Kotlin's lone surrogates
    /// cannot sit in a Rust string; each becomes `?`, the byte xerial binds for one (sqlite-jdbc 3.53.4.0
    /// `NativeDB.bind_text` encodes with `String.getBytes(UTF_8)`, which writes 0x3F for a lone surrogate on JDK 25),
    /// so a lone half reaches SQLite as the same byte. A Kotlin high half drawn right before a low half forms an astral
    /// character instead, which `?` cannot reproduce; the raw code-point branch covers astral input.
    fn adversarial_query() -> impl Strategy<Value = String> {
        const FRAGMENTS: &[&str] = &[
            "\"",
            "\"\"",
            "'",
            "(",
            ")",
            "((",
            "))",
            "*",
            "^",
            ":",
            "-",
            "+",
            "%",
            "_",
            "\\",
            "AND",
            "OR",
            "NOT",
            "NEAR",
            "NEAR(",
            "NEAR(a b, 1)",
            "title:",
            "body:",
            "{",
            "}",
            "deploy",
            "deplo*",
            "\"deploy\"",
            "-deploy",
            "ガイド",
            "日本語",
            "é",
            "ﬁ",
            "\u{301}",
            " ",
            "\t",
            "\n",
            "\u{A0}",
            "\u{3000}",
            "\u{0}",
            "\u{1}",
            "\u{2}",
            "\u{1F}",
            "\u{7F}",
            "😀",
            "🦑",
            "𝄞",
            "?",
            "?",
            "\u{FFFD}",
            "\u{FEFF}",
            "\u{200B}",
            "\u{202E}",
        ];
        let raw_codepoint = (0x20u32..=0x10FFFF)
            .prop_map(|code_point| char::from_u32(code_point).unwrap_or('\u{FFFD}').to_string());
        let piece = prop_oneof![
            1 => raw_codepoint,
            1 => Just("?".to_owned()),
            2 => proptest::sample::select(FRAGMENTS).prop_map(str::to_owned),
        ];
        proptest::collection::vec(piece, 0..=24).prop_map(|pieces| pieces.concat())
    }

    #[test]
    fn property_arbitrary_adversarial_strings_never_produce_an_engine_error_the_engine_is_the_oracle()
     {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        title: "Deploy Guide".to_owned(),
                        preamble: "rolling deploy with kubernetes".to_owned(),
                        sections: pairs(&[("notes", "café résumé naïve")]),
                        ..page(1)
                    }
                    .build(),
                    Page {
                        title: "日本語ガイド".to_owned(),
                        preamble: "これは 日本語ガイド のページです".to_owned(),
                        ..page(2)
                    }
                    .build(),
                ],
                None,
            );
            let mut runner = TestRunner::new(Config {
                cases: 500,
                failure_persistence: None,
                ..Config::default()
            });
            runner
                .run(&adversarial_query(), |text| {
                    // any SQL error here is a broken plain-text promise
                    let results = provider.search(&query(&text)).map_err(|failure| {
                        TestCaseError::fail(format!("{failure} for {text:?}"))
                    })?;
                    prop_assert!(
                        results.total >= 0 && results.hits.len() <= 20,
                        "malformed result for {text:?}"
                    );
                    Ok(())
                })
                .unwrap();
        });
    }

    #[test]
    fn balanced_sentinels_become_half_open_utf_16_ranges_over_the_cleaned_text() {
        let (text, highlights) =
            SnippetMarkers::to_highlights("…a \u{1}rolling\u{2} \u{1}deploy\u{2} z…");
        assert_eq!(text, "…a rolling deploy z…");
        assert_eq!(
            highlights,
            vec![
                Highlight { start: 3, end: 10 },
                Highlight { start: 11, end: 17 }
            ]
        );
        let terms: Vec<_> = highlights.iter().map(|h| substring(&text, h)).collect();
        assert_eq!(terms, vec!["rolling", "deploy"]);
    }

    #[test]
    fn r7_defensive_stray_markers_are_stripped_unpaired_ranges_dropped_text_intact() {
        assert_eq!(
            SnippetMarkers::to_highlights("a\u{2}b\u{1}c"),
            ("abc".to_owned(), Vec::new())
        );
        assert_eq!(
            SnippetMarkers::to_highlights("\u{1}\u{2}empty span dropped"),
            ("empty span dropped".to_owned(), Vec::new())
        );
    }

    // The tests below are not in the Kotlin suite.

    /// A sentinel beside an astral character: each counts two UTF-16 units, so the ranges are the ones Kotlin's
    /// surrogate-split tests expect after their snap, and touching ranges coalesce.
    #[test]
    fn snippet_offsets_count_utf_16_units_across_astral_characters_and_touching_ranges_merge() {
        assert_eq!(
            SnippetMarkers::to_highlights("a\u{1}b🦑\u{2}c"),
            ("ab🦑c".to_owned(), vec![Highlight { start: 1, end: 4 }])
        );
        assert_eq!(
            SnippetMarkers::to_highlights("a🦑\u{1}b\u{2}c"),
            ("a🦑bc".to_owned(), vec![Highlight { start: 3, end: 4 }])
        );
        assert_eq!(
            SnippetMarkers::to_highlights("\u{1}a\u{2}\u{1}b\u{2} \u{1}c\u{2}"),
            (
                "ab c".to_owned(),
                vec![
                    Highlight { start: 0, end: 2 },
                    Highlight { start: 3, end: 4 }
                ]
            )
        );
    }

    #[test]
    fn match_tokens_split_on_exactly_the_jdk_unicode_white_space_set() {
        let expected: IndexSet<char> = UNICODE_WHITESPACE
            .lines()
            .map(|line| char::from_u32(u32::from_str_radix(line, 16).unwrap()).unwrap())
            .collect();
        assert_eq!(expected.len(), 25);
        let actual: IndexSet<char> = (0..=u32::from(char::MAX))
            .filter_map(char::from_u32)
            .filter(|&c| is_unicode_white_space(c))
            .collect();
        assert_eq!(actual, expected);
        // U+0085 splits and U+001F is stripped as C0, where Kotlin isWhitespace would decide both the other way.
        assert_eq!(
            MatchExpression::trigram("a\u{85}b").as_deref(),
            Some("\"a\" \"b\"")
        );
    }

    #[test]
    fn weights_render_as_kotlin_double_text() {
        assert_eq!(PRIMARY_INDEX.weights_sql(), "10.0, 5.0, 1.0, 2.0, 2.0, 2.0");
        assert_eq!(TRIGRAM_INDEX.weights_sql(), "5.0, 1.0");
    }

    /// A U+001F snippet is blank to Kotlin isBlank and falls back to the page's first body; a U+0085 snippet is not
    /// blank and is served as is. The SQL trim keeps both, so only the blank test decides.
    #[test]
    fn a_blank_snippet_follows_kotlin_is_blank_not_the_sql_trim() {
        with_provider(|provider, _| {
            provider
                .index(&[Page {
                    title: "Needle".to_owned(),
                    preamble: "Intro.".to_owned(),
                    sections: pairs(&[("nel", "\u{85}"), ("unit", "\u{1F}")]),
                    ..page(1)
                }
                .build()])
                .unwrap();
            let results = search(provider, &query("needle"));
            let snippet = |heading: &str| {
                single(&results.hits, |hit| {
                    hit.heading_id.as_deref() == Some(heading)
                })
                .snippet
                .clone()
            };
            assert_eq!(snippet("nel"), "\u{85}");
            assert_eq!(snippet("unit"), "Intro.");
        });
    }

    #[test]
    fn rebuild_wraps_the_generation_past_i64_max_as_kotlin_long_does() {
        with_provider(|provider, db| {
            db.write(|connection| {
                connection
                    .execute_batch(&format!(
                        "UPDATE search_meta SET value = '{}' WHERE key = 'active_generation'",
                        i64::MAX
                    ))
                    .map_err(store_error)
            })
            .unwrap();
            rebuild(
                provider,
                vec![
                    Page {
                        preamble: "wrap probe".to_owned(),
                        ..page(1)
                    }
                    .build(),
                ],
                None,
            );
            assert_eq!(db.write(active_generation).unwrap(), i64::MIN);
            assert_eq!(search(provider, &query("wrap")).total, 1);
            assert_eq!(
                keys(provider),
                IndexSet::from([rooted(1, &RootName::PRIMARY)])
            );
        });
    }

    /// Stored values of the wrong storage class decode as xerial coerces them: a 16-byte TEXT page id and a 16-digit
    /// INTEGER page id are their text bytes, and a BLOB root is its UTF-8 text.
    #[test]
    fn wrong_storage_classes_decode_as_xerial_coerces_them() {
        with_provider(|provider, db| {
            db.write(|connection| {
                connection
                    .execute_batch(
                        "INSERT INTO search_page VALUES (0, 'abcdefghijklmnop', 'sha256:x', X'646f6373', 'a.md');
                         INSERT INTO search_page VALUES (0, 1234567890123456, 'sha256:y', 'docs', 'b.md');
                         INSERT INTO section_doc(doc_id, generation, page_id, root, heading_id, status)
                             VALUES (1, 0, 'abcdefghijklmnop', X'646f6373', NULL, 'active');
                         INSERT INTO section_fts(rowid, title, heading, body, tags, aliases, owner)
                             VALUES (1, 'Needle', NULL, 'body text', '', '', NULL);",
                    )
                    .map_err(store_error)
            })
            .unwrap();
            let text_id = PageId::from_byte_array(b"abcdefghijklmnop").unwrap();
            let integer_id = PageId::from_byte_array(b"1234567890123456").unwrap();
            let state = provider.indexed_state().unwrap();
            let docs = |id| RootedPageId {
                root: RootName::PRIMARY,
                id,
            };
            assert_eq!(state.len(), 2);
            assert_eq!(state[&docs(text_id)].content_hash, "sha256:x");
            assert_eq!(state[&docs(integer_id)].path.value(), "b.md");
            let results = search(provider, &query("needle"));
            let hit = single(&results.hits, |_| true);
            assert_eq!(
                (hit.page_id, hit.root.clone()),
                (text_id, RootName::PRIMARY)
            );
            assert_eq!(hit.snippet, "body text");
        });
    }

    fn fixture_pages(text: &str) -> Vec<PageDocuments> {
        let list = |value: &str| {
            if value == "-" {
                Vec::new()
            } else {
                value.split('|').map(str::to_owned).collect()
            }
        };
        let mut pages = Vec::new();
        let mut current: Option<Page> = None;
        for line in text
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let fields: Vec<_> = line.split('¦').collect();
            match fields[0] {
                "PAGE" => {
                    assert_eq!(fields.len(), 10);
                    if let Some(previous) = current.take() {
                        pages.push(previous.build());
                    }
                    current = Some(Page {
                        path: fields[3].to_owned(),
                        title: fields[4].to_owned(),
                        content_hash: fields[5].to_owned(),
                        status: fields[6].to_owned(),
                        tags: list(fields[7]),
                        aliases: list(fields[8]),
                        owner: (fields[9] != "-").then(|| fields[9].to_owned()),
                        root: RootName::require(fields[2]).unwrap(),
                        ..page(fields[1].parse().unwrap())
                    });
                }
                "SEC" => {
                    assert_eq!(fields.len(), 3);
                    let current = current.as_mut().unwrap();
                    if fields[1] == "-" {
                        current.preamble = fields[2].to_owned();
                    } else {
                        current
                            .sections
                            .push((fields[1].to_owned(), fields[2].to_owned()));
                    }
                }
                _ => panic!("unknown fixture record: {line}"),
            }
        }
        if let Some(current) = current {
            pages.push(current.build());
        }
        pages
    }

    #[test]
    fn the_golden_set_has_the_agreed_coverage() {
        let rows: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fts5-bm25/weight-queries.tsv"
        ))
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
        assert!(rows.len() >= 10);
        assert_eq!(rows.len(), 15);
        assert!(rows.iter().all(|row| row.split('\t').count() == 3));
    }

    #[test]
    fn bm25_scores_match_jvm_bits_exactly() {
        let pages = fixture_pages(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fts5-bm25/corpus.txt"
        )));
        assert_eq!(pages.len(), 5);
        assert_eq!(pages.iter().map(|p| p.sections.len()).sum::<usize>(), 10);
        let queries: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fts5-bm25/queries.txt"
        ))
        .lines()
        .collect();
        assert_eq!(queries.len(), 7);
        let expected: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fts5-bm25/scores.tsv"
        ))
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 4);
            (
                fields[0],
                PageId::require(fields[1]).unwrap(),
                fields[2],
                u64::from_str_radix(fields[3], 16).unwrap(),
            )
        })
        .collect();
        assert_eq!(expected.len(), 12);
        with_provider(|provider, _| {
            rebuild(provider, pages, None);
            let mut checked = 0;
            let mut mismatches = Vec::new();
            for text in queries {
                let results = search(provider, &query(text));
                let expected: Vec<_> = expected.iter().filter(|row| row.0 == text).collect();
                assert_eq!(results.total as usize, expected.len());
                assert_eq!(results.hits.len(), expected.len());
                for (hit, expected) in results.hits.iter().zip(expected) {
                    assert_eq!(hit.page_id, expected.1);
                    assert_eq!(hit.heading_id.as_deref().unwrap_or("-"), expected.2);
                    // Fused multiply-add changes SQLite's bm25 in the last bit; decimal tolerances hide it.
                    if hit.score.to_bits() != expected.3 {
                        mismatches.push(format!(
                            "{text}: {:?}, actual={:016x}, JVM={:016x}",
                            hit.heading_id,
                            hit.score.to_bits(),
                            expected.3
                        ));
                    }
                    checked += 1;
                }
            }
            assert_eq!(checked, 12);
            assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
        });
    }

    mod contract {
        use super::*;

        struct ContractHarness {
            fixture: Fixture,
            db: Arc<SearchDb>,
            provider: Fts5SearchProvider,
        }

        impl ContractHarness {
            fn new(reopen_on_open: bool) -> Self {
                let fixture = Fixture::new();
                let db = Arc::new(SearchDb::new(&fixture.0.join("search.db")).unwrap());
                let provider = Fts5SearchProvider::new(Arc::clone(&db));
                let mut harness = Self {
                    fixture,
                    db,
                    provider,
                };
                if reopen_on_open {
                    harness.reopen();
                }
                harness
            }

            fn reopen(&mut self) {
                self.db.close().unwrap();
                self.db = Arc::new(SearchDb::new(&self.fixture.0.join("search.db")).unwrap());
                self.provider = Fts5SearchProvider::new(Arc::clone(&self.db));
            }
        }

        fn with_contract(mut block: impl FnMut(&mut ContractHarness)) {
            // File-backed ephemeral and reopened-on-open stores must satisfy the identical contract.
            // The reopened leg also proves the existing-file open path: schema re-validation of a cycled store.
            for reopen_on_open in [false, true] {
                let mut harness = ContractHarness::new(reopen_on_open);
                block(&mut harness);
                harness.db.close().unwrap();
            }
        }

        fn contract_page_id(n: u32) -> PageId {
            PageId::require(&format!("0197bbbb-0000-7000-8000-{n:012x}")).unwrap()
        }

        fn contract_page(page: Page) -> PageDocuments {
            let id = contract_page_id(page.n);
            let mut page = page.build();
            page.page_id = id;
            for section in &mut page.sections {
                section.page_id = id;
            }
            page
        }

        fn contract_rooted(n: u32) -> RootedPageId {
            RootedPageId {
                root: RootName::PRIMARY,
                id: contract_page_id(n),
            }
        }

        fn contract_corpus() -> Vec<PageDocuments> {
            let mut pages = fixture_pages(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/fts5-contract/corpus.txt"
            )));
            assert_eq!(pages.len(), 7);
            for (n, page) in (1..).zip(&mut pages) {
                page.page_id = contract_page_id(n);
                for section in &mut page.sections {
                    section.page_id = page.page_id;
                }
            }
            pages
        }

        fn capture_contract(provider: &Fts5SearchProvider) -> Vec<SearchResults> {
            let queries: Vec<_> = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/fts5-contract/queries.txt"
            ))
            .lines()
            .collect();
            assert_eq!(queries.len(), 10);
            queries
                .into_iter()
                .map(|text| search(provider, &SearchQuery::new(text.to_owned(), 50, 0)))
                .collect()
        }

        fn contract_adversarial_corpus() -> Vec<String> {
            // A lone UTF-16 surrogate binds as '?' through xerial's UTF-8 encoder, which a Rust str cannot contain.
            let corpus: Vec<String> = serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/fts5-contract/adversarial.json"
            )))
            .unwrap();
            assert_eq!(corpus.len(), 44);
            corpus
        }

        #[test]
        fn indexing_every_document_field_is_searchable_title_heading_body_tags_aliases_owner() {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    vec![contract_page(Page {
                        title: "Quarterly Report".to_owned(),
                        tags: strings(&["fiscal"]),
                        aliases: strings(&["q-report"]),
                        owner: Some("treasury".to_owned()),
                        preamble: "Numbers for the quarter.".to_owned(),
                        sections: pairs(&[("details", "Spreadsheets and forecasts.")]),
                        ..page(1)
                    })],
                    None,
                );
                for term in [
                    "quarterly",
                    "fiscal",
                    "q-report",
                    "treasury",
                    "details",
                    "forecasts",
                ] {
                    let results = search(&h.provider, &query(term));
                    assert!(results.total > 0, "{term}");
                    assert_eq!(
                        results
                            .hits
                            .iter()
                            .map(|hit| hit.page_id)
                            .collect::<IndexSet<_>>(),
                        IndexSet::from([contract_page_id(1)])
                    );
                }
            });
        }

        #[test]
        fn indexing_a_multi_token_query_demands_every_token_a1_plain_text_and_semantics() {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    [
                        "rolling deploy of the release",
                        "rolling hills",
                        "deploy quickly",
                    ]
                    .into_iter()
                    .zip(1..)
                    .map(|(text, n)| {
                        contract_page(Page {
                            preamble: text.to_owned(),
                            ..page(n)
                        })
                    })
                    .collect(),
                    None,
                );
                assert_eq!(
                    search(&h.provider, &query("rolling deploy"))
                        .hits
                        .iter()
                        .map(|hit| hit.page_id)
                        .collect::<Vec<_>>(),
                    vec![contract_page_id(1)]
                );
            });
        }

        #[test]
        fn citation_payloads_a_hit_names_the_matched_page_and_section_a_page_level_hit_carries_a_null_heading_id()
         {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    vec![
                        contract_page(Page {
                            preamble: "the preamble mentions oxidation".to_owned(),
                            sections: pairs(&[("safety", "Wear gloves around reagents.")]),
                            ..page(1)
                        }),
                        contract_page(Page {
                            preamble: "unrelated filler".to_owned(),
                            ..page(2)
                        }),
                    ],
                    None,
                );
                let results = search(&h.provider, &query("reagents"));
                let hit = single(&results.hits, |_| true);
                assert_eq!(hit.page_id, contract_page_id(1));
                assert_eq!(hit.heading_id.as_deref(), Some("safety"));
                let results = search(&h.provider, &query("oxidation"));
                let hit = single(&results.hits, |_| true);
                assert_eq!(hit.page_id, contract_page_id(1));
                assert_eq!(hit.heading_id, None);
            });
        }

        #[test]
        fn citation_payloads_finite_descending_scores_plain_text_snippet_well_formed_offsets_a6_tier_3()
         {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    (1..=4)
                        .map(|n| {
                            contract_page(Page {
                                preamble: "the beacon flashes twice, then the beacon rests"
                                    .to_owned(),
                                ..page(n)
                            })
                        })
                        .collect(),
                    None,
                );
                let results = search(&h.provider, &query("beacon"));
                assert!(!results.hits.is_empty());
                assert!(
                    results
                        .hits
                        .windows(2)
                        .all(|pair| pair[0].score >= pair[1].score)
                );
                for hit in &results.hits {
                    assert!(hit.score.is_finite());
                    // Snippet selection is engine quality; a snippet without the matched term is legal.
                    assert_well_formed_highlights(hit);
                }
            });
        }

        #[test]
        fn zero_hit_behavior_an_unmatched_term_and_a_token_free_query_both_answer_0_never_an_error()
        {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    vec![contract_page(Page {
                        preamble: "ordinary content".to_owned(),
                        ..page(1)
                    })],
                    None,
                );
                for text in ["xyzzy-no-such-term", "", "   ", "\t\n"] {
                    assert_eq!(
                        search(&h.provider, &query(text)),
                        SearchResults {
                            total: 0,
                            hits: Vec::new()
                        }
                    );
                }
            });
        }

        #[test]
        fn deletion_every_document_of_a_deleted_page_disappears_and_the_engine_forgets_the_page_entirely()
         {
            with_contract(|h| {
                h.provider
                    .index(&[
                        contract_page(Page {
                            preamble: "vanishing preamble".to_owned(),
                            sections: pairs(&[("h", "vanishing section body")]),
                            ..page(1)
                        }),
                        contract_page(Page {
                            preamble: "survivor".to_owned(),
                            ..page(2)
                        }),
                    ])
                    .unwrap();
                h.provider.delete(&[contract_rooted(1)]).unwrap();
                assert_eq!(search(&h.provider, &query("vanishing")).total, 0);
                assert_eq!(search(&h.provider, &query("survivor")).total, 1);
                assert_eq!(keys(&h.provider), IndexSet::from([contract_rooted(2)]));
            });
        }

        #[test]
        fn per_page_replace_semantics_a_removed_headings_document_disappears_with_the_replace() {
            with_contract(|h| {
                let version = |hash: &str, sections| {
                    contract_page(Page {
                        content_hash: hash.to_owned(),
                        preamble: "intro".to_owned(),
                        sections,
                        ..page(1)
                    })
                };
                h.provider
                    .index(&[version(
                        "sha256:a",
                        pairs(&[("alpha", "first body"), ("beta", "second body")]),
                    )])
                    .unwrap();
                let headings = |text| {
                    search(&h.provider, &query(text))
                        .hits
                        .into_iter()
                        .map(|hit| hit.heading_id)
                        .collect::<Vec<_>>()
                };
                assert_eq!(headings("second"), vec![Some("beta".to_owned())]);
                h.provider
                    .index(&[version("sha256:b", pairs(&[("alpha", "first body")]))])
                    .unwrap();
                assert_eq!(search(&h.provider, &query("second")).total, 0);
                assert_eq!(headings("first"), vec![Some("alpha".to_owned())]);
            });
        }

        #[test]
        fn rebuild_semantics_full_corpus_replacement_the_old_corpus_is_unfindable_indexed_state_mirrors_the_new_corpus_exactly()
         {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    (1..=3)
                        .map(|n| {
                            contract_page(Page {
                                preamble: "ancient relic".to_owned(),
                                ..page(n)
                            })
                        })
                        .collect(),
                    None,
                );
                rebuild(
                    &h.provider,
                    (11..=12)
                        .map(|n| {
                            contract_page(Page {
                                preamble: "fresh artifact".to_owned(),
                                ..page(n)
                            })
                        })
                        .collect(),
                    None,
                );
                assert_eq!(search(&h.provider, &query("relic")).total, 0);
                assert_eq!(search(&h.provider, &query("artifact")).total, 2);
                assert_eq!(
                    keys(&h.provider),
                    (11..=12).map(contract_rooted).collect::<IndexSet<_>>()
                );
                rebuild(&h.provider, Vec::new(), None);
                assert_eq!(search(&h.provider, &query("artifact")).total, 0);
                assert!(h.provider.indexed_state().unwrap().is_empty());
            });
        }

        #[test]
        fn filtering_port_level_status_filter_filtered_out_included_when_listed_empty_set_matches_nothing_null_matches_all()
         {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    vec![
                        contract_page(Page {
                            preamble: "shared term".to_owned(),
                            ..page(1)
                        }),
                        contract_page(Page {
                            status: "archived".to_owned(),
                            preamble: "shared term".to_owned(),
                            ..page(2)
                        }),
                    ],
                    None,
                );
                assert_eq!(search(&h.provider, &query("shared")).total, 2);
                let filtered = |values: &[&str]| SearchQuery {
                    status_filter: statuses(values),
                    ..query("shared")
                };
                assert_eq!(
                    search(&h.provider, &filtered(&["active"]))
                        .hits
                        .iter()
                        .map(|hit| hit.page_id)
                        .collect::<Vec<_>>(),
                    vec![contract_page_id(1)]
                );
                assert_eq!(
                    search(&h.provider, &filtered(&["active", "archived"])).total,
                    2
                );
                assert_eq!(search(&h.provider, &filtered(&[])).total, 0);
            });
        }

        #[test]
        fn indexed_state_truthfulness_empty_engine_then_index_per_page_replace_hash_path_delete_are_tracked_exactly()
         {
            with_contract(|h| {
                assert!(h.provider.indexed_state().unwrap().is_empty());
                h.provider
                    .index(&[
                        contract_page(Page {
                            content_hash: "sha256:v1".to_owned(),
                            ..page(1)
                        }),
                        contract_page(Page {
                            content_hash: "sha256:v2".to_owned(),
                            ..page(2)
                        }),
                    ])
                    .unwrap();
                assert_eq!(
                    h.provider
                        .indexed_state()
                        .unwrap()
                        .into_iter()
                        .map(|(key, value)| (key, value.content_hash))
                        .collect::<IndexMap<_, _>>(),
                    IndexMap::from([
                        (contract_rooted(1), "sha256:v1".to_owned()),
                        (contract_rooted(2), "sha256:v2".to_owned())
                    ])
                );
                h.provider
                    .index(&[contract_page(Page {
                        content_hash: "sha256:v1b".to_owned(),
                        path: "moved/page-1.md".to_owned(),
                        ..page(1)
                    })])
                    .unwrap();
                let state = h.provider.indexed_state().unwrap();
                assert_eq!(state[&contract_rooted(1)].content_hash, "sha256:v1b");
                assert_eq!(state[&contract_rooted(1)].path.value(), "moved/page-1.md");
                h.provider.delete(&[contract_rooted(2)]).unwrap();
                assert_eq!(keys(&h.provider), IndexSet::from([contract_rooted(1)]));
            });
        }

        #[test]
        fn ordering_is_deterministic_the_same_query_answers_the_same_ordered_hit_sequence_every_time_ties_included()
         {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    (1..=5)
                        .rev()
                        .map(|n| {
                            contract_page(Page {
                                title: "Clone".to_owned(),
                                preamble: "twin payload".to_owned(),
                                ..page(n)
                            })
                        })
                        .collect(),
                    None,
                );
                let q = SearchQuery::new("twin".to_owned(), 50, 0);
                let first = search(&h.provider, &q).hits;
                assert_eq!(
                    first.iter().map(|hit| hit.page_id).collect::<IndexSet<_>>(),
                    (1..=5).map(contract_page_id).collect::<IndexSet<_>>()
                );
                for _ in 0..3 {
                    assert_eq!(search(&h.provider, &q).hits, first);
                }
            });
        }

        #[test]
        fn paging_limit_offset_windows_tile_the_full_ordered_result_set_an_empty_window_past_the_end_keeps_the_true_total()
         {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    (1..=7)
                        .map(|n| {
                            contract_page(Page {
                                preamble: "needle haystack".to_owned(),
                                ..page(n)
                            })
                        })
                        .collect(),
                    None,
                );
                let full = search(&h.provider, &SearchQuery::new("needle".to_owned(), 50, 0));
                assert_eq!(full.total, 7);
                let tiled: Vec<_> = (0..7)
                    .step_by(2)
                    .flat_map(|offset| {
                        search(
                            &h.provider,
                            &SearchQuery::new("needle".to_owned(), 2, offset),
                        )
                        .hits
                    })
                    .collect();
                assert_eq!(
                    tiled.iter().map(|hit| hit.page_id).collect::<Vec<_>>(),
                    full.hits.iter().map(|hit| hit.page_id).collect::<Vec<_>>()
                );
                let past = search(&h.provider, &SearchQuery::new("needle".to_owned(), 2, 100));
                assert!(past.hits.is_empty());
                assert_eq!(past.total, 7);
            });
        }

        #[test]
        fn adversarial_query_corpus_hostile_inputs_never_error_every_answer_is_shape_valid() {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    vec![contract_page(Page {
                        title: "Deploy Guide".to_owned(),
                        preamble: "rolling deploy with kubernetes".to_owned(),
                        ..page(1)
                    })],
                    None,
                );
                for text in contract_adversarial_corpus() {
                    let results = search(&h.provider, &query(&text));
                    assert!(results.total >= 0 && results.hits.len() <= 20, "{text:?}");
                    for hit in &results.hits {
                        assert_well_formed_highlights(hit);
                    }
                }
            });
        }

        #[test]
        fn property_arbitrary_adversarial_strings_never_produce_an_engine_error() {
            with_contract(|h| {
                rebuild(
                    &h.provider,
                    vec![
                        contract_page(Page {
                            title: "Deploy Guide".to_owned(),
                            preamble: "rolling deploy with kubernetes".to_owned(),
                            sections: pairs(&[("notes", "café résumé")]),
                            ..page(1)
                        }),
                        contract_page(Page {
                            preamble: "plain filler text".to_owned(),
                            ..page(2)
                        }),
                    ],
                    None,
                );
                let mut fragments = contract_adversarial_corpus();
                fragments.extend(strings(&[
                    " ",
                    "\t",
                    "\n",
                    "deploy",
                    "deplo*",
                    "\"deploy\"",
                ]));
                let raw = (0x20u32..=0x10FFFF)
                    .prop_map(|cp| char::from_u32(cp).unwrap_or('\u{FFFD}').to_string());
                // xerial replaces lone surrogates with '?'; raw code points still exercise valid astral pairs.
                let piece = prop_oneof![1 => raw, 1 => Just("?".to_owned()), 2 => proptest::sample::select(fragments)];
                let strategy =
                    proptest::collection::vec(piece, 0..=16).prop_map(|pieces| pieces.concat());
                let mut runner = TestRunner::new(Config {
                    cases: 200,
                    failure_persistence: None,
                    ..Config::default()
                });
                runner
                    .run(&strategy, |text| {
                        // Any engine error here breaks the promise that every plain-text query answers.
                        let results = h
                            .provider
                            .search(&query(&text))
                            .map_err(|error| TestCaseError::fail(format!("{error}: {text:?}")))?;
                        prop_assert!(results.total >= 0 && results.hits.len() <= 20);
                        Ok(())
                    })
                    .unwrap();
            });
        }

        struct StopReaders(Arc<std::sync::atomic::AtomicBool>);

        impl Drop for StopReaders {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        pub(super) fn read_during_writes(
            provider: &Fts5SearchProvider,
            text: &str,
            readers: usize,
            consistent: impl Fn(&SearchResults) -> bool + Send + Sync + 'static,
            write: impl FnOnce(),
        ) {
            use std::sync::{atomic::AtomicBool, mpsc};
            use std::time::Duration;
            let stop = Arc::new(AtomicBool::new(false));
            let consistent = Arc::new(consistent);
            let (ready, started) = mpsc::channel();
            let (done, finished) = mpsc::channel();
            let handles: Vec<_> = (0..readers)
                .map(|_| {
                    let ready = ready.clone();
                    let done = done.clone();
                    let stop = Arc::clone(&stop);
                    let consistent = Arc::clone(&consistent);
                    let provider = Fts5SearchProvider::new(Arc::clone(&provider.db));
                    let text = text.to_owned();
                    std::thread::spawn(move || {
                        let mut count = 0;
                        let mut failure = None;
                        loop {
                            match provider.search(&SearchQuery::new(text.clone(), 50, 0)) {
                                Ok(results) if consistent(&results) => {}
                                other => {
                                    failure =
                                        Some(format!("inconsistent concurrent answer: {other:?}"));
                                }
                            }
                            count += 1;
                            if count == 1 {
                                let _ = ready.send(());
                            }
                            if failure.is_some() || stop.load(Ordering::Acquire) {
                                break;
                            }
                        }
                        let _ = done.send((count, failure));
                    })
                })
                .collect();
            drop(ready);
            drop(done);
            // Owned workers let a timeout fail without a scoped join blocking unwinding.
            let stop_readers = StopReaders(stop);
            for _ in 0..readers {
                started
                    .recv_timeout(Duration::from_secs(10))
                    .expect("reader did not start within 10 s");
            }
            write();
            drop(stop_readers);
            for _ in 0..readers {
                let (count, failure) = finished
                    .recv_timeout(Duration::from_secs(10))
                    .expect("reader did not finish within 10 s");
                assert!(count > 0);
                assert_eq!(failure, None);
            }
            for handle in handles {
                handle.join().unwrap();
            }
        }

        #[test]
        fn a_stalled_contract_reader_fails_within_ten_seconds() {
            use std::sync::{Mutex, mpsc};
            use std::time::{Duration, Instant};
            let (blocked, entered) = mpsc::channel();
            let (release, resumed) = mpsc::channel();
            let (done, finished) = mpsc::channel();
            let resumed = Mutex::new(resumed);
            let calls = std::sync::atomic::AtomicUsize::new(0);
            with_provider(|provider, _| {
                let started = Instant::now();
                let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    read_during_writes(
                        provider,
                        "",
                        1,
                        move |_| {
                            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                                blocked.send(()).unwrap();
                                let _ = resumed
                                    .lock()
                                    .unwrap()
                                    .recv_timeout(Duration::from_secs(20));
                                let _ = done.send(());
                            }
                            true
                        },
                        || entered.recv_timeout(Duration::from_secs(10)).unwrap(),
                    );
                }));
                let elapsed = started.elapsed();
                let _ = release.send(());
                finished.recv_timeout(Duration::from_secs(10)).unwrap();
                let panic = panic.expect_err("a stalled reader must fail the test");
                let message = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap();
                assert!(
                    message.contains("reader did not finish within 10 s"),
                    "{message}"
                );
                assert!(elapsed < Duration::from_secs(15), "{elapsed:?}");
            });
        }

        pub(super) fn swaps_are_consistent(provider: &Fts5SearchProvider, contract: bool) {
            let text = if contract { "tornprobe" } else { "genprobe" };
            let corpus = |range: std::ops::RangeInclusive<u32>, payload| {
                range
                    .map(|n| {
                        let page = Page {
                            preamble: format!("{text} {payload} payload"),
                            ..page(n)
                        };
                        if contract {
                            contract_page(page)
                        } else {
                            page.build()
                        }
                    })
                    .collect::<Vec<_>>()
            };
            let a = corpus(1..=3, "alpha");
            let b = corpus(11..=15, "beta");
            let ids = |pages: &[PageDocuments]| {
                pages
                    .iter()
                    .map(|page| page.page_id)
                    .collect::<IndexSet<_>>()
            };
            let ids_a = ids(&a);
            let ids_b = ids(&b);
            rebuild(provider, a.clone(), None);
            // Different match counts are essential: equal-sized corpora would hide a torn hits/total pair.
            read_during_writes(
                provider,
                text,
                3,
                move |results| {
                    let pages: IndexSet<_> = results.hits.iter().map(|hit| hit.page_id).collect();
                    (results.total == 3 && pages == ids_a) || (results.total == 5 && pages == ids_b)
                },
                || {
                    for round in 0..8 {
                        rebuild(
                            provider,
                            if round % 2 == 0 { b.clone() } else { a.clone() },
                            None,
                        );
                    }
                },
            );
        }

        #[test]
        fn criterion_6_concurrent_searches_during_rebuilds_never_error_and_never_see_a_torn_hit_set_total_pair()
         {
            with_contract(|h| swaps_are_consistent(&h.provider, true));
        }

        #[test]
        fn reopen_durability_the_indexed_corpus_survives_an_engine_reopen_answers_and_indexed_state_intact()
         {
            with_contract(|h| {
                let corpus = contract_corpus();
                let expected: IndexSet<_> = corpus
                    .iter()
                    .map(|page| RootedPageId {
                        root: page.root.clone(),
                        id: page.page_id,
                    })
                    .collect();
                rebuild(&h.provider, corpus, None);
                let before = capture_contract(&h.provider);
                h.reopen();
                assert_eq!(capture_contract(&h.provider), before);
                assert_eq!(keys(&h.provider), expected);
            });
        }

        #[test]
        fn criterion_4_the_fixed_query_set_answers_equivalently_after_a_reindex_and_on_a_freshly_built_engine()
         {
            for reopen_on_open in [false, true] {
                let before = {
                    let h = ContractHarness::new(reopen_on_open);
                    rebuild(&h.provider, contract_corpus(), None);
                    let before = capture_contract(&h.provider);
                    rebuild(&h.provider, contract_corpus(), None);
                    assert_eq!(capture_contract(&h.provider), before);
                    h.db.close().unwrap();
                    before
                };
                // Derived state is fully rebuildable: a brand-new engine fed the same corpus is equivalent.
                let h = ContractHarness::new(reopen_on_open);
                rebuild(&h.provider, contract_corpus(), None);
                assert_eq!(capture_contract(&h.provider), before);
                h.db.close().unwrap();
            }
        }
    }

    use contract::{read_during_writes, swaps_are_consistent};

    fn probe_generations(db: &SearchDb, table: &str) -> Vec<i64> {
        db.read(|connection| {
            let mut statement = connection
                .prepare_cached(&format!("SELECT DISTINCT generation FROM {table}"))
                .map_err(store_error)?;
            statement
                .query_map([], |row| row.get(0))
                .map_err(store_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(store_error)
        })
        .unwrap()
    }

    #[test]
    fn concurrent_queries_across_generation_swaps_never_an_error_never_a_torn_hits_total_pair_gc_leaves_one_generation()
     {
        with_provider(|provider, db| {
            swaps_are_consistent(provider, false);
            let active = db.read(active_generation).unwrap();
            // Both tables must retain only the published generation after garbage collection.
            for table in ["section_doc", "search_page"] {
                assert_eq!(probe_generations(db, table), vec![active]);
            }
        });
    }

    #[test]
    fn per_page_atomicity_a_concurrent_reader_never_sees_a_mixed_old_new_document_set_for_one_page()
    {
        with_provider(|provider, _| {
            let version = |new| {
                Page {
                    content_hash: format!("sha256:{}", if new { "new" } else { "old" }),
                    preamble: "atomprobe preamble".to_owned(),
                    sections: (1..=6)
                        .map(|n| {
                            let prefix = if new { "new" } else { "old" };
                            (
                                format!("{prefix}-{n}"),
                                format!("atomprobe {prefix} body {n}"),
                            )
                        })
                        .collect(),
                    ..page(1)
                }
                .build()
            };
            let old = version(false);
            let new = version(true);
            let headings = |page: &PageDocuments| {
                page.sections
                    .iter()
                    .map(|s| s.heading_id.clone())
                    .collect::<IndexSet<_>>()
            };
            let old_ids = headings(&old);
            let new_ids = headings(&new);
            provider.index(std::slice::from_ref(&old)).unwrap();
            read_during_writes(
                provider,
                "atomprobe",
                1,
                move |results| {
                    let ids: IndexSet<_> = results
                        .hits
                        .iter()
                        .map(|hit| hit.heading_id.clone())
                        .collect();
                    results.total == 7 && (ids == old_ids || ids == new_ids)
                },
                || {
                    for round in 0..25 {
                        provider
                            .index(std::slice::from_ref(if round % 2 == 0 {
                                &new
                            } else {
                                &old
                            }))
                            .unwrap();
                    }
                },
            );
        });
    }

    #[test]
    fn an_aborted_rebuild_rolls_back_to_nothing_queries_keep_the_old_corpus_the_next_rebuild_succeeds_no_wedge()
     {
        with_provider(|provider, db| {
            let corpus = |range: std::ops::RangeInclusive<u32>, payload| {
                range
                    .map(|n| {
                        Page {
                            preamble: format!("genprobe {payload} payload"),
                            ..page(n)
                        }
                        .build()
                    })
                    .collect::<Vec<_>>()
            };
            let a = corpus(1..=3, "alpha");
            let b = corpus(11..=15, "beta");
            rebuild(provider, a.clone(), None);
            // Fail the lazy producer after two inserts, while the replacement transaction is still open.
            let mut stream = b[..2]
                .iter()
                .cloned()
                .map(Ok)
                .chain(std::iter::once(Err(Box::new(std::io::Error::other(
                    "disk full / process kill stand-in",
                )) as PageStreamError)));
            let failure = provider.rebuild(&mut stream, None).unwrap_err();
            assert!(
                matches!(failure, RebuildError::Producer(source) if source.to_string() == "disk full / process kill stand-in")
            );
            let ids = |results: SearchResults| {
                results
                    .hits
                    .into_iter()
                    .map(|hit| hit.page_id)
                    .collect::<IndexSet<_>>()
            };
            // Rolled back to nothing: the old corpus answers and no partial rows linger.
            assert_eq!(
                ids(search(
                    provider,
                    &SearchQuery::new("genprobe".to_owned(), 50, 0)
                )),
                a.iter().map(|p| p.page_id).collect::<IndexSet<_>>()
            );
            assert_eq!(probe_generations(db, "section_doc").len(), 1);
            // Rollback must leave no duplicate primary keys that could wedge the next rebuild.
            rebuild(provider, b.clone(), None);
            let healed = search(provider, &SearchQuery::new("genprobe".to_owned(), 50, 0));
            assert_eq!(healed.total, 5);
            assert_eq!(
                ids(healed),
                b.iter().map(|p| p.page_id).collect::<IndexSet<_>>()
            );
        });
    }

    #[test]
    fn debris_rows_outside_the_active_generation_are_swept_at_rebuild_start_crash_shaped_databases_self_repair()
     {
        with_provider(|provider, db| {
            let a: Vec<_> = (1..=3)
                .map(|n| {
                    Page {
                        preamble: "genprobe alpha payload".to_owned(),
                        ..page(n)
                    }
                    .build()
                })
                .collect();
            rebuild(provider, a.clone(), None);
            db.write(|connection| {
                let active = active_generation(connection)?;
                // A historical partial commit left next-generation keys that collide with the next rebuild.
                for table in ["search_page", "section_doc"] {
                    let columns = if table == "search_page" { "page_id, content_hash, root, path" } else { "page_id, root, heading_id, status" };
                    connection.prepare_cached(&format!("INSERT INTO {table}(generation, {columns}) SELECT ?, {columns} FROM {table} WHERE generation = ?"))
                        .map_err(store_error)?.execute(params![active + 1, active]).map_err(store_error)?;
                }
                Ok::<_, StoreError>(())
            }).unwrap();
            // Without the sweep at rebuild start, this rebuild hits the (generation, root, page_id) primary key.
            rebuild(provider, a.clone(), None);
            let results = search(provider, &SearchQuery::new("genprobe".to_owned(), 50, 0));
            assert_eq!(results.total, 3);
            assert_eq!(
                results
                    .hits
                    .iter()
                    .map(|hit| hit.page_id)
                    .collect::<IndexSet<_>>(),
                a.iter().map(|p| p.page_id).collect::<IndexSet<_>>()
            );
        });
    }

    #[test]
    fn an_in_progress_rebuild_never_shifts_live_scores_uncommitted_rows_are_invisible_to_fts5s_table_wide_bm25_statistics()
     {
        use std::sync::mpsc;
        use std::time::Duration;
        with_provider(|provider, _| {
            rebuild(
                provider,
                (1..=3)
                    .map(|n| {
                        Page {
                            preamble: "genprobe alpha payload".to_owned(),
                            ..page(n)
                        }
                        .build()
                    })
                    .collect(),
                None,
            );
            let b: Vec<_> = (11..=40)
                .map(|n| {
                    Page {
                        preamble: "genprobe beta payload word salad of considerable length"
                            .to_owned(),
                        ..page(n)
                    }
                    .build()
                })
                .collect();
            let q = SearchQuery::new("genprobe".to_owned(), 50, 0);
            let baseline = search(provider, &q);
            std::thread::scope(|scope| {
                let (midpoint, reached) = mpsc::channel();
                let (resume, resumed) = mpsc::channel();
                let rebuilder = scope.spawn(move || {
                    let mut pages = b.into_iter().enumerate().map(|(index, page)| {
                        if index == 20 {
                            midpoint.send(()).unwrap();
                            resumed.recv_timeout(Duration::from_secs(10)).unwrap();
                        }
                        Ok(page)
                    });
                    provider.rebuild(&mut pages, None)
                });
                reached.recv_timeout(Duration::from_secs(10)).unwrap();
                // Table-wide FTS5 statistics must stay unchanged while twenty replacement pages are uncommitted.
                let during = provider.search(&q);
                let _ = resume.send(());
                rebuilder.join().unwrap().unwrap();
                // Identical hits and identical scores, not merely the same hit set.
                assert_eq!(during.unwrap(), baseline);
            });
            assert_eq!(search(provider, &q).total, 30);
        });
    }

    fn native_page(id: &str, path: &str, title: &str, body: &str, root: RootName) -> PageDocuments {
        let mut page = Page {
            path: path.to_owned(),
            title: title.to_owned(),
            content_hash: format!("sha256:{title}"),
            preamble: body.to_owned(),
            root,
            ..page(1)
        }
        .build();
        page.page_id = PageId::require(id).unwrap();
        for section in &mut page.sections {
            section.page_id = page.page_id;
        }
        page
    }

    #[test]
    fn body_snippets_and_bounded_unicode_fallback_stay_within_the_indexed_root() {
        with_provider(|provider, _| {
            let original = native_page(
                "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
                "body.md",
                "Needle",
                "",
                RootName::PRIMARY,
            );
            let with_body = |body: String, root| {
                let mut page = original.clone();
                page.root = root;
                let mut section = page.sections[0].clone();
                section.heading_id = Some("intro".to_owned());
                section.heading = Some("Introduction".to_owned());
                section.body = body;
                page.sections.push(section);
                page
            };
            rebuild(
                provider,
                vec![
                    with_body("😀".repeat(245), RootName::PRIMARY),
                    with_body("Other body.".to_owned(), extra()),
                ],
                None,
            );
            for term in ["needle", "eed"] {
                let results = search(provider, &SearchQuery::new(term.to_owned(), 10, 0));
                let primary = single(&results.hits, |hit| {
                    hit.root == RootName::PRIMARY && hit.heading_id.is_none()
                });
                // The fallback cap counts code points, while the wire's highlight offsets count UTF-16 units.
                assert_eq!(primary.snippet, format!("{}…", "😀".repeat(240)));
                assert!(primary.highlights.is_empty());
                assert_eq!(
                    single(&results.hits, |hit| hit.root == extra()
                        && hit.heading_id.is_none())
                    .snippet,
                    "Other body."
                );
            }
            let results = search(provider, &SearchQuery::new("Other".to_owned(), 10, 0));
            let hit = single(&results.hits, |_| true);
            assert_eq!(hit.root, extra());
            assert_eq!(
                hit.highlights
                    .iter()
                    .map(|h| substring(&hit.snippet, h))
                    .collect::<Vec<_>>(),
                vec!["Other"]
            );
        });
    }

    #[test]
    fn file_db_index_search_bm25_ordering_and_snippet_offsets_work_natively() {
        with_provider(|provider, _| {
            let id = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
            provider
                .index(&[
                    native_page(
                        id,
                        "guides/deploy.md",
                        "Deploy Guide",
                        "intro to the cluster",
                        RootName::PRIMARY,
                    ),
                    native_page(
                        "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01",
                        "index.md",
                        "Welcome",
                        "deploy the deploy of deploys",
                        RootName::PRIMARY,
                    ),
                ])
                .unwrap();
            let results = search(provider, &SearchQuery::new("deploy".to_owned(), 10, 0));
            assert_eq!(results.total, 2);
            // Title weight must outrank repeated body terms.
            assert_eq!(results.hits[0].page_id.value(), id);
            assert!(
                results
                    .hits
                    .windows(2)
                    .all(|pair| pair[0].score >= pair[1].score)
            );
            let results = search(provider, &SearchQuery::new("cluster".to_owned(), 10, 0));
            let cluster = single(&results.hits, |_| true);
            assert!(!cluster.snippet.contains(['\u{1}', '\u{2}']));
            assert!(!cluster.highlights.is_empty());
            for h in &cluster.highlights {
                assert_eq!(
                    compat::lowercase(&substring(&cluster.snippet, h)),
                    "cluster"
                );
            }
            let state = provider.indexed_state().unwrap();
            assert_eq!(state.len(), 2);
            // The rooted key round-trips through the engine's own state.
            assert!(state.keys().all(|key| key.root == RootName::PRIMARY));
            // A full replacement proves two roots sharing one id survive the native SQLite boundary.
            rebuild(
                provider,
                vec![
                    native_page(id, "a.md", "Twin", "coexist body", RootName::PRIMARY),
                    native_page(id, "b.md", "Twin", "coexist body", extra()),
                ],
                None,
            );
            assert_eq!(
                keys(provider),
                [RootName::PRIMARY, extra()]
                    .into_iter()
                    .map(|root| RootedPageId {
                        root,
                        id: PageId::require(id).unwrap()
                    })
                    .collect::<IndexSet<_>>()
            );
            let results = search(provider, &SearchQuery::new("coexist".to_owned(), 10, 0));
            assert_eq!(results.hits.len(), 2);
            assert_eq!(
                results
                    .hits
                    .iter()
                    .map(|hit| hit.root.clone())
                    .collect::<IndexSet<_>>(),
                IndexSet::from([RootName::PRIMARY, extra()])
            );
            for term in ["coexist", "exist"] {
                let scoped = SearchQuery {
                    status_filter: statuses(&["active"]),
                    root_filter: Some(extra()),
                    ..SearchQuery::new(term.to_owned(), 1, 0)
                };
                let results = search(provider, &scoped);
                assert_eq!(results.total, 1);
                assert_eq!(single(&results.hits, |_| true).root, extra());
                let past = search(
                    provider,
                    &SearchQuery {
                        offset: 1,
                        ..scoped
                    },
                );
                assert!(past.hits.is_empty());
                assert_eq!(past.total, 1);
            }
        });
    }

    #[test]
    fn schema_version_mismatch_on_open_every_table_is_dropped_and_recreated_index_state_gone() {
        let fixture = Fixture::new();
        let path = fixture.0.join("search.db");
        let db = Arc::new(SearchDb::new(&path).unwrap());
        Fts5SearchProvider::new(Arc::clone(&db))
            .index(&[Page {
                preamble: "survivor probe".to_owned(),
                ..page(1)
            }
            .build()])
            .unwrap();
        db.close().unwrap();
        let raw = Connection::open(&path).unwrap();
        raw.prepare_cached("UPDATE search_meta SET value='999' WHERE key='schema_version'")
            .unwrap()
            .execute([])
            .unwrap();
        raw.close().unwrap();
        let db = Arc::new(SearchDb::new(&path).unwrap());
        let provider = Fts5SearchProvider::new(Arc::clone(&db));
        assert!(provider.indexed_state().unwrap().is_empty());
        assert_eq!(search(&provider, &query("survivor")).total, 0);
        db.close().unwrap();
        let raw = Connection::open(&path).unwrap();
        let version: String = raw
            .prepare_cached("SELECT value FROM search_meta WHERE key='schema_version'")
            .unwrap()
            .query_row([], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SearchDb::SCHEMA_VERSION.to_string());
        raw.close().unwrap();
    }

    #[test]
    fn a_matching_schema_version_on_open_preserves_the_index_no_gratuitous_drop() {
        let fixture = Fixture::new();
        let path = fixture.0.join("search.db");
        let db = Arc::new(SearchDb::new(&path).unwrap());
        Fts5SearchProvider::new(Arc::clone(&db))
            .index(&[Page {
                preamble: "persistent probe".to_owned(),
                ..page(1)
            }
            .build()])
            .unwrap();
        db.close().unwrap();
        let db = Arc::new(SearchDb::new(&path).unwrap());
        assert_eq!(
            search(
                &Fts5SearchProvider::new(Arc::clone(&db)),
                &query("persistent")
            )
            .total,
            1
        );
        db.close().unwrap();
    }

    #[test]
    fn the_fallback_never_fires_when_the_primary_match_has_hits_substring_only_matches_stay_invisible()
     {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        preamble: "alphabet soup recipe".to_owned(),
                        ..page(1)
                    }
                    .build(),
                    // Only the substring index can match this page for 'alphabet'.
                    Page {
                        preamble: "xalphabety camouflage".to_owned(),
                        ..page(2)
                    }
                    .build(),
                ],
                None,
            );
            let primary = search(provider, &query("alphabet"));
            assert_eq!(primary.total, 1);
            assert_eq!(
                primary
                    .hits
                    .iter()
                    .map(|hit| hit.page_id)
                    .collect::<Vec<_>>(),
                vec![page_id(1)]
            );
        });
    }

    #[test]
    fn zero_primary_hits_fall_back_to_substring_semantics_non_cjk_too_ranked_by_the_trigram_bm25() {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        preamble: "alphabet soup recipe".to_owned(),
                        ..page(1)
                    }
                    .build(),
                    Page {
                        preamble: "xalphabety camouflage".to_owned(),
                        ..page(2)
                    }
                    .build(),
                ],
                None,
            );
            // 'lphabe' is not a token prefix, so the primary index cannot answer it.
            let fallback = search(provider, &query("lphabe"));
            assert_eq!(fallback.total, 2);
            assert_eq!(
                fallback
                    .hits
                    .iter()
                    .map(|hit| hit.page_id)
                    .collect::<IndexSet<_>>(),
                IndexSet::from([page_id(1), page_id(2)])
            );
            for hit in &fallback.hits {
                assert!(hit.snippet.contains("lphabe"));
            }
        });
    }

    #[test]
    fn the_fallback_respects_the_same_status_filter_and_page_window() {
        with_provider(|provider, _| {
            rebuild(
                provider,
                vec![
                    Page {
                        preamble: "xalphabety one".to_owned(),
                        ..page(1)
                    }
                    .build(),
                    Page {
                        status: "archived".to_owned(),
                        preamble: "xalphabety two".to_owned(),
                        ..page(2)
                    }
                    .build(),
                ],
                None,
            );
            let filtered = search(
                provider,
                &SearchQuery {
                    status_filter: statuses(&["active"]),
                    ..query("lphabe")
                },
            );
            assert_eq!(
                filtered
                    .hits
                    .iter()
                    .map(|hit| hit.page_id)
                    .collect::<Vec<_>>(),
                vec![page_id(1)]
            );
            let window = search(provider, &SearchQuery::new("lphabe".to_owned(), 1, 1));
            assert_eq!(window.total, 2);
            assert_eq!(window.hits.len(), 1);
        });
    }
}
