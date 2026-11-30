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

// SAFETY: Each operation forwards the original arguments to System and only counts successful allocations.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE_BYTES.fetch_add(layout.size() as isize, Relaxed);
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
            LIVE_BYTES.fetch_add(new_size as isize - layout.size() as isize, Relaxed);
        }
        ptr
    }
}

const ROOTS: [&str; 3] = ["docs", "guides", "notes"];
const PAGES_PER_ROOT: usize = 80;
const PAGE_COUNT: usize = ROOTS.len() * PAGES_PER_ROOT;
const SECTIONS_PER_PAGE: usize = 8;
const MIB: isize = 1024 * 1024;

#[test]
fn startup_keeps_a_bounded_live_heap_after_search_sync() -> TestResult {
    // Exercise a path containing an apostrophe without interpolating it into TOML.
    let dir = tempfile::Builder::new()
        .prefix(".tmp'")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let base = dir.path();
    let data = base.join("data");
    fs::create_dir(&data)?;
    let source_bytes = seed_corpus(base, &data)?;

    let cold = startup_live_bytes(base, &data, 0)?;
    let warm = startup_live_bytes(base, &data, PAGE_COUNT)?;
    eprintln!(
        "startup live Rust heap: cold {cold} bytes, warm {warm} bytes, source {source_bytes} bytes"
    );

    // Both starts can hold the published Markdown plus index metadata. The corpus's HTML and
    // search text would exhaust the extra 3 MiB even if both starts retained them equally.
    assert!(
        cold <= warm + MIB && cold.max(warm) <= source_bytes as isize + 3 * MIB,
        "cold {cold} bytes, warm {warm} bytes, source {source_bytes} bytes"
    );
    Ok(())
}

fn seed_corpus(base: &Path, data: &Path) -> TestResult<usize> {
    let mut config = String::new();
    let mut bytes = 0;
    let paragraphs = "The quick brown fox jumped over the lazy dog. This paragraph has **strong** text and `code`.\n\n".repeat(16);
    for root in ROOTS {
        let path = base.join(root);
        writeln!(config, "[roots.{root}]\npath = '{root}'\nhistory = 'off'\n")?;
        for page in 0..PAGES_PER_ROOT {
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

fn startup_live_bytes(base: &Path, data: &Path, indexed_before: usize) -> TestResult<isize> {
    let before = LIVE_BYTES.load(Relaxed);
    let mut resources = ServerResources::new();
    let result = (|| {
        let environment = IndexMap::from([(
            "DATA_DIR".into(),
            data.to_str().ok_or("non-UTF-8 test directory")?.into(),
        )]);
        let config = ConfigLoader::from_env_and_file(&environment, base, base)?;
        let search_path = config.search_database_path();
        assert_eq!(search_path.try_exists()?, indexed_before != 0);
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
        assert_eq!(indexed.len(), indexed_before);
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
        assert_eq!(
            data_version()? == version_before,
            indexed_before != 0,
            "only the cold run should commit search writes"
        );
        drop(search_reader);
        let snapshot = index.builder.current();
        assert_eq!(snapshot.pages().len(), PAGE_COUNT);
        if indexed_before != 0 {
            for page in snapshot.pages() {
                let state = &indexed[&page.rooted()];
                assert_eq!(state.path, page.path);
                assert_eq!(state.content_hash, page.content_hash);
            }
        }
        drop(indexed);
        drop(snapshot);
        let live = LIVE_BYTES.load(Relaxed) - before;
        assert_eq!(search.provider.indexed_state()?.len(), PAGE_COUNT);
        assert_eq!(
            search
                .provider
                .search(&SearchQuery::new("fox".into(), 1, 0))?
                .total,
            (PAGE_COUNT * SECTIONS_PER_PAGE) as i64,
            "each generated section must be searchable"
        );
        Ok(live)
    })();
    let cleanup = resources.shutdown();
    assert!(cleanup.is_clean(), "{:?}", cleanup.failures());
    result
}
