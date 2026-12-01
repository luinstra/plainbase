//! Keep this as a single-test binary because the global allocator counts allocations for the entire process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::error::Error;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

use indexmap::IndexMap;
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{
    IndexRuntimeInputs, ObservedIndexInputs, ServerOpeners, prepare_root_boot_inputs,
};
use plainbase_cli::{
    checkpoint_module, content_module, index_module, index_support, repository_module,
    search_module,
};
use plainbase_config::ConfigLoader;
use plainbase_domain::search::SearchQuery;
use plainbase_lifecycle::ServerResources;
use plainbase_testkit::write_page;
use rusqlite::{Connection, OpenFlags};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

struct CountingAllocator;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

static LIVE_BYTES: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

// SAFETY: Each operation forwards the original arguments to System and only counts successful allocations.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let size = layout.size() as isize;
            PEAK.fetch_max(LIVE_BYTES.fetch_add(size, Relaxed) + size, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size() as isize, Relaxed);
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !ptr.is_null() {
            let growth = new_size as isize - layout.size() as isize;
            PEAK.fetch_max(LIVE_BYTES.fetch_add(growth, Relaxed) + growth, Relaxed);
        }
        ptr
    }
}

const ROOTS: [&str; 3] = ["docs", "guides", "notes"];
const PAGES_PER_ROOT: usize = 80;
const PAGE_COUNT: usize = ROOTS.len() * PAGES_PER_ROOT;
const SECTIONS_PER_PAGE: usize = 8;
const MIB: isize = 1024 * 1024;

struct HeapPhase {
    before: isize,
    peak: isize,
    end: isize,
}

impl HeapPhase {
    fn print(&self, phase: &str, page_count: usize) {
        let Self { before, peak, end } = self;
        eprintln!("{phase} ({page_count} pages), bytes: before {before}, peak {peak}, end {end}");
    }

    fn transient(&self) -> isize {
        self.peak - self.end
    }

    fn growth(&self) -> isize {
        self.peak - self.before
    }

    fn retained(&self) -> isize {
        self.end - self.before
    }
}

#[test]
fn startup_keeps_a_bounded_live_heap_after_search_sync() -> TestResult {
    // Exercise a path containing an apostrophe without interpolating it into TOML.
    let dir = tempfile::Builder::new()
        .prefix(".tmp'")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let base = dir.path();
    let data = base.join("data");
    fs::create_dir(&data)?;
    let source_bytes = seed_corpus(base, &data, PAGE_COUNT)?;
    let mut failures = Vec::new();
    let (cold, reindex) = startup_live_bytes(base, &data, PAGE_COUNT, 0, &mut failures)?;
    let (warm, _) = startup_live_bytes(base, &data, PAGE_COUNT, PAGE_COUNT, &mut failures)?;

    let doubled = tempfile::Builder::new()
        .prefix(".tmp'")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let doubled_data = doubled.path().join("data");
    fs::create_dir(&doubled_data)?;
    seed_corpus(doubled.path(), &doubled_data, 2 * PAGE_COUNT)?;
    let (cold_doubled, reindex_doubled) = startup_live_bytes(
        doubled.path(),
        &doubled_data,
        2 * PAGE_COUNT,
        0,
        &mut failures,
    )?;

    let cold_transient = cold.transient();
    let warm_transient = warm.transient();
    let doubled_transient = cold_doubled.transient();
    let transient_growth = doubled_transient - cold_transient;
    let reindex_growth = reindex.ok_or("missing cold reindex measurement")?.growth();
    let doubled_reindex_growth = reindex_doubled
        .ok_or("missing doubled cold reindex measurement")?
        .growth();
    let reindex_scaling = doubled_reindex_growth - reindex_growth;
    let transient_limit = 2 * MIB;
    let scaling_limit = 4 * 1024 * PAGE_COUNT as isize;
    let startup_transient_passed = cold_transient.max(warm_transient) <= transient_limit;
    let transient_scaling_passed = transient_growth <= scaling_limit;
    let reindex_growth_passed =
        reindex_growth <= transient_limit && reindex_scaling <= scaling_limit;
    let status = |passed| if passed { "PASS" } else { "FAIL" };
    eprintln!(
        "startup transient {}: cold {cold_transient}, warm {warm_transient}, limit {transient_limit} bytes",
        status(startup_transient_passed)
    );
    eprintln!(
        "transient scaling {}: cold {cold_transient} to {doubled_transient}, growth {transient_growth}, limit {scaling_limit} bytes",
        status(transient_scaling_passed)
    );
    eprintln!(
        "reindex growth {}: reindex {reindex_growth} to {doubled_reindex_growth}, limit at N {transient_limit}, growth {reindex_scaling}, growth limit {scaling_limit} bytes",
        status(reindex_growth_passed)
    );

    // Both starts can hold the published Markdown plus index metadata. The corpus's HTML and
    // search text would exhaust the extra 3 MiB even if both starts retained them equally.
    let cold_retained = cold.retained();
    let warm_retained = warm.retained();
    if cold_retained > warm_retained + MIB
        || cold_retained.max(warm_retained) > source_bytes as isize + 3 * MIB
    {
        failures.push(format!(
            "retained Rust heap: cold {cold_retained} bytes, warm {warm_retained} bytes, source {source_bytes} bytes"
        ));
    }
    for (label, passed) in [
        ("startup transient", startup_transient_passed),
        ("transient scaling", transient_scaling_passed),
        ("reindex growth", reindex_growth_passed),
    ] {
        if !passed {
            failures.push(format!("{label} exceeded its limit"));
        }
    }
    assert!(transient_limit < source_bytes as isize);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn seed_corpus(base: &Path, data: &Path, page_count: usize) -> TestResult<usize> {
    let mut config = String::new();
    let mut bytes = 0;
    let paragraphs = "The quick brown fox jumped over the lazy dog. This paragraph has **strong** text and `code`.\n\n".repeat(16);
    for (root_index, root) in ROOTS.into_iter().enumerate() {
        let path = base.join(root);
        writeln!(config, "[roots.{root}]\npath = '{root}'\nhistory = 'off'\n")?;
        for (page, _) in (root_index..page_count).step_by(ROOTS.len()).enumerate() {
            let mut markdown = format!("# {root} page {page}\n\n");
            for section in 0..SECTIONS_PER_PAGE {
                write!(markdown, "## Section {section}\n\n{paragraphs}")?;
            }
            write_page(&path, &format!("page-{page}.md"), &markdown)?;
            bytes += markdown.len();
        }
    }
    fs::write(data.join("plainbase.toml"), config)?;
    Ok(bytes)
}

fn startup_live_bytes(
    base: &Path,
    data: &Path,
    page_count: usize,
    indexed_before: usize,
    failures: &mut Vec<String>,
) -> TestResult<(HeapPhase, Option<HeapPhase>)> {
    let before = LIVE_BYTES.load(Relaxed);
    PEAK.store(before, Relaxed);
    let mut resources = ServerResources::new();
    let result = (|| {
        let environment = IndexMap::from([(
            "DATA_DIR".into(),
            data.to_str().ok_or("non-UTF-8 test directory")?.into(),
        )]);
        let config = ConfigLoader::from_env_and_file(&environment, base, base)?;
        let search_path = config.search_database_path();
        let warm = indexed_before != 0;
        let search_exists = search_path.try_exists()?;
        let openers = ServerOpeners::new();
        let boot = prepare_root_boot_inputs(
            &config,
            &*openers.open_local,
            Arc::new(GitMaintenanceTasks::inert()),
        )?;
        let repositories = repository_module(&config, &mut resources)?;
        let records = repositories.content_repositories();
        let content = content_module(
            &config,
            &boot,
            records,
            &*openers.open_object,
            &mut resources,
        )?;
        let search = search_module(
            &config,
            &mut resources,
            Arc::clone(&records.id_map),
            boot.policies.clone(),
        )?;
        let indexed = search.provider.indexed_state()?;
        let indexed_count = indexed.len();
        let search_reader =
            Connection::open_with_flags(search_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let data_version =
            || search_reader.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0));
        let version_before = data_version()?;
        let index = index_module(
            IndexRuntimeInputs {
                registry: Arc::new(boot.registry),
                policies: boot.policies,
                stores: content.stores,
                support: index_support(records)?,
                retirements: Arc::clone(&records.retirements),
                search_indexer: Some(Arc::clone(&search.indexer)),
            },
            ObservedIndexInputs {
                histories: boot
                    .history
                    .by_root
                    .iter()
                    .map(|(root, history)| (root.clone(), history.provider()))
                    .collect(),
                availability: content.availability,
                convergence: content.convergence,
                limbo: content.limbo,
                epochs: content.epoch,
                bindings: content.binding_latch,
                listeners: Vec::new(),
                page_listeners: Vec::new(),
            },
            Some(checkpoint_module(Arc::clone(&records.checkpoints))),
            None,
        )?;
        index.builder.rebuild()?;
        let peak = PEAK.load(Relaxed);
        let search_committed = data_version()? != version_before;
        drop(search_reader);
        let snapshot = index.builder.current();
        let snapshot_count = snapshot.pages().len();
        let warm_state_matches = !warm
            || snapshot.pages().iter().all(|page| {
                indexed.get(&page.rooted()).is_some_and(|state| {
                    state.path == page.path && state.content_hash == page.content_hash
                })
            });
        drop(indexed);
        drop(snapshot);
        let end = LIVE_BYTES.load(Relaxed);
        let startup = HeapPhase { before, peak, end };
        let phase = if warm { "warm startup" } else { "cold startup" };
        startup.print(phase, page_count);
        let indexed_after = search.provider.indexed_state()?.len();
        let hits = search
            .provider
            .search(&SearchQuery::new("fox".into(), 1, 0))?
            .total;
        for (passed, message) in [
            (
                search_exists == warm,
                "only warm startup should find a search database",
            ),
            (
                indexed_count == indexed_before,
                "unexpected initial indexed page count",
            ),
            (
                search_committed != warm,
                "only cold startup should commit search writes",
            ),
            (
                snapshot_count == page_count,
                "unexpected snapshot page count",
            ),
            (
                warm_state_matches,
                "warm indexed paths and hashes must match the snapshot",
            ),
            (
                indexed_after == page_count,
                "unexpected final indexed page count",
            ),
            (
                hits == (page_count * SECTIONS_PER_PAGE) as i64,
                "each generated section must be searchable",
            ),
        ] {
            if !passed {
                failures.push(format!("{phase} ({page_count} pages): {message}"));
            }
        }
        let reindex = if warm {
            None
        } else {
            let before = LIVE_BYTES.load(Relaxed);
            PEAK.store(before, Relaxed);
            let rebuilt = index.builder.rebuild_search_index()?;
            let peak = PEAK.load(Relaxed);
            let end = LIVE_BYTES.load(Relaxed);
            let phase = HeapPhase { before, peak, end };
            phase.print("reindex", page_count);
            if rebuilt != page_count {
                failures.push(format!(
                    "reindex rebuilt {rebuilt} pages, expected {page_count}"
                ));
            }
            Some(phase)
        };
        Ok((startup, reindex))
    })();
    let cleanup = resources.shutdown();
    if !cleanup.is_clean() {
        failures.push(format!("resource shutdown: {:?}", cleanup.failures()));
    }
    result
}
