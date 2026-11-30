//! Ports of these tests in `server/src/test/kotlin/com/plainbase/domain/service/`:
//! - `TreeBuilderTest.kt`
//! - `IndexSnapshotAssemblerTest.kt`
//! - `IndexIdentityAssignmentsTest.kt`
//! - `IndexPublicationStateTest.kt`
//! - `IndexContentPolicyTest.kt`

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentFile, ContentPathPolicy, ContentRead, ContentStat,
    ContentStore, CreateResult, ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::kt;
use plainbase_domain::model::{
    DuplicateId, IdentityIssue, LinkOutcome, PathSlugCollision, RedirectConflict,
};
use plainbase_domain::page::{
    EntryKind, Frontmatter, IndexedPage, PageId, PageIndex, PageIndexView,
};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::render::{MarkdownRenderer, RenderedPage, RenderedSection};
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, IdBinding, IdMapRepository, PageCheckpointRepository,
    RetirementRepository, StoreError, Supersession,
};
use plainbase_domain::root::{
    AbsenceProof, BindingEpoch, BindingRef, GitCheckpointAdvance, ObservationEpoch, ObservationId,
    RetiredBinding, RootName, RootRegistry, RootedPageId, RootedPath, Witness,
};
use plainbase_domain::service::{
    BindingWitness, CanonicalUrlResult, CitationFactory, Diagram, Draft, Folder,
    FrontmatterPatcher, IdentityAssignmentError, IndexBuilder, IndexBuilderPorts,
    IndexBuilderSource, IndexIdentityAssignments, Page, PageService, PublicationListener,
    RendererFactory, RootStoreError, SectionSplitter, ServiceError, SourceScan, TreeBuilder,
    TreeNode,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_protocol::rest::PageHtmlResponse;
use plainbase_testkit::{
    IdMapDecorator, IndexHarness, IndexHarnessOptions, local_root, write_page,
};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

#[test]
fn html_uses_the_requested_snapshot_for_links_and_original_source_ranges() -> TestResult {
    let docs = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let extra = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let extra_name = RootName::require("extra")?;
    let prefix = b"---\nsummary: \xff\n---\n\n";
    let referring = [prefix.as_slice(), b"[Target](target.md)\n"].concat();
    fs::write(docs.path().join("referring.md"), &referring)?;
    fs::write(extra.path().join("referring.md"), &referring)?;
    fs::write(docs.path().join("lossy.md"), b"Broken \xff text.\n")?;
    write_page(
        docs.path(),
        "target.md",
        "---\nslug: before\n---\n# Target\n",
    )?;
    write_page(
        extra.path(),
        "target.md",
        "---\nslug: carry\n---\n# Target\n",
    )?;

    let extra_store = Arc::new(FaultingStore::new(
        LocalContentStore::new(extra.path().to_owned())?.with_root_name(extra_name.clone()),
        StoreFault::Unavailable,
    ));
    let harness = two_roots(
        docs.path(),
        extra.path(),
        extra_store.clone(),
        Arc::new(|view| Box::new(PulldownRenderer::new(view))),
        Vec::new(),
    )?;
    let service = PageService::new(
        Arc::clone(&harness.builder),
        Arc::clone(&harness.registry),
        CitationFactory,
    );
    let first = harness.builder.rebuild()?;
    write_page(
        docs.path(),
        "target.md",
        "---\nslug: after\n---\n# Target\n",
    )?;
    write_page(extra.path(), "referring.md", "Changed while unavailable.")?;
    extra_store.inject_fault();
    let second = harness.builder.rebuild()?;
    assert!(!harness.availability.current().is_available(&extra_name));

    let render_html = |snapshot: &PageIndex,
                       root: &RootName,
                       path: &str|
     -> Result<_, Box<dyn Error + Send + Sync>> {
        let path = RootedPath {
            root: root.clone(),
            path: TreePath::require(path)?,
        };
        let page = snapshot
            .by_path()
            .get(&path)
            .ok_or("missing indexed page")?;
        let payload = service
            .html_at(snapshot, &page.rooted())
            .ok_or("missing HTML payload")?;
        Ok(PageHtmlResponse::from(payload))
    };
    let raw_range = format!("data-pb-src=\"{}-{}\"", prefix.len(), referring.len());
    for (snapshot, root, slug) in [
        (&first, &RootName::PRIMARY, "before"),
        (&second, &RootName::PRIMARY, "after"),
        (&first, &extra_name, "carry"),
        (&second, &extra_name, "carry"),
    ] {
        let page = render_html(snapshot, root, "referring.md")?;
        assert!(
            page.html.contains(&format!("href=\"/{root}/{slug}\"")),
            "{}",
            page.html
        );
        assert!(page.html.contains(&raw_range), "{}", page.html);
        assert_eq!(page.content_hash, CitationFactory.content_hash(&referring));
    }
    let lossy = render_html(&second, &RootName::PRIMARY, "lossy.md")?;
    assert_eq!(lossy.html, "<p>Broken \u{fffd} text.</p>\n");
    harness.close()?;
    Ok(())
}

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

fn rebuild_tree(root: &Path) -> Result<Folder, Box<dyn Error + Send + Sync>> {
    let harness = IndexHarness::new(root)?;
    let snapshot = harness.builder.rebuild()?;
    let tree = primary_tree(&snapshot);
    harness.close()?;
    Ok(tree)
}

fn primary_tree(index: &PageIndex) -> Folder {
    TreeBuilder::build(index, &RootName::PRIMARY, &IndexMap::new())
}

fn only<T>(items: impl IntoIterator<Item = T>) -> T {
    let mut items = items.into_iter();
    let item = items.next().expect("expected one match");
    assert!(items.next().is_none(), "expected exactly one match");
    item
}

fn folders(parent: &Folder) -> impl Iterator<Item = &Folder> {
    parent.children.iter().filter_map(|child| match child {
        TreeNode::Folder(folder) => Some(folder),
        _ => None,
    })
}

fn folder<'a>(parent: &'a Folder, name: &str) -> &'a Folder {
    only(folders(parent).filter(|node| node.name == name))
}

fn pages(parent: &Folder) -> impl Iterator<Item = &Page> {
    parent.children.iter().filter_map(|child| match child {
        TreeNode::Page(page) => Some(page),
        _ => None,
    })
}

fn quoted(value: Option<&str>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| format!("'{value}'"))
}

fn shape_dump(node: &TreeNode, indent: &str) -> String {
    match node {
        TreeNode::Folder(folder) => {
            let line = format!(
                "{indent}folder name='{}' title={} description={} path={} url={} pageCount={}",
                folder.name,
                quoted(folder.title.as_deref()),
                quoted(folder.description.as_deref()),
                quoted(folder.path.as_ref().map(TreePath::value).as_deref()),
                quoted(folder.url.as_deref()),
                folder.page_count,
            );
            let child_indent = format!("{indent}  ");
            let mut children: Vec<_> = folder
                .children
                .iter()
                .map(|child| shape_dump(child, &child_indent))
                .collect();
            // The shape golden deliberately ignores child ordering by sorting with the JVM's UTF-16 order.
            // The separate navigation ordering test can be updated with review when collation changes.
            children.sort_by(|left, right| kt::cmp_utf16(left, right));
            std::iter::once(line)
                .chain(children)
                .collect::<Vec<_>>()
                .join("\n")
        }
        TreeNode::Page(page) => format!(
            "{indent}page path='{}' title='{}' slug='{}' url={} status='{}' updated={}",
            page.path,
            page.title,
            page.slug,
            quoted(page.url.as_deref()),
            page.status,
            quoted(page.updated.as_deref()),
        ),
        TreeNode::Diagram(diagram) => format!(
            "{indent}diagram path='{}' title='{}' url={} sourceUrl={}",
            diagram.path,
            diagram.title,
            quoted(Some(&diagram.url)),
            quoted(Some(&diagram.source_url)),
        ),
    }
}

#[test]
fn tree_shape_golden_types_membership_and_field_values_incl_url_match() -> TestResult {
    let golden = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../server/src/test/resources/golden/tree-shape.txt"
    ));
    let expected = kt::lines(golden)
        .filter(|line| !line.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(kt::lines(kt::trim(&expected)).count(), 54);
    let root = TreeNode::Folder(rebuild_tree(demo_docs())?);
    // Per-run page IDs stay out of the shape golden.
    assert_eq!(kt::trim(&shape_dump(&root, "")), kt::trim(&expected));
    Ok(())
}

#[test]
fn ordering_guides_first_order_1_api_second_order_2_the_rest_by_lowercased_title() -> TestResult {
    let root = rebuild_tree(demo_docs())?;
    let expected = [
        "guides",    // _folder.yaml order=1
        "api",       // _folder.yaml order=2
        "README.md", // No order key, so sort by title: 'about this tree'.
        "changelog",
        "infra",
        "notes",
        "scratch",
        "team",
        "index.md", // 'welcome to demo docs' sorts last.
    ];
    let names: Vec<_> = root
        .children
        .iter()
        .map(|child| match child {
            TreeNode::Folder(folder) => folder.name.as_str(),
            TreeNode::Page(page) => page.path.name(),
            TreeNode::Diagram(diagram) => diagram.path.name(),
        })
        .collect();
    assert_eq!(names, expected);
    Ok(())
}

#[test]
fn configured_folder_labels_override_sidecar_titles_without_changing_canonical_urls() -> TestResult
{
    let harness = IndexHarness::new(demo_docs())?;
    let snapshot = harness.builder.rebuild()?;
    let baseline = primary_tree(&snapshot);
    let labeled = TreeBuilder::build(
        &snapshot,
        &RootName::PRIMARY,
        &IndexMap::from([
            ("guides".to_owned(), "Planning".to_owned()),
            ("missing".to_owned(), "Inert".to_owned()),
        ]),
    );
    let baseline_guides = folder(&baseline, "guides");
    let labeled_guides = folder(&labeled, "guides");
    assert_eq!(baseline_guides.title.as_deref(), Some("Guides"));
    assert_eq!(labeled_guides.title.as_deref(), Some("Planning"));
    assert_eq!(labeled_guides.url, baseline_guides.url);
    assert!(folders(&labeled).all(|node| node.name != "missing"));
    harness.close()
}

#[test]
fn a_folder_containing_only_assets_is_omitted_infra_assets_and_empty_folders_never_appear()
-> TestResult {
    let root = rebuild_tree(demo_docs())?;
    assert!(folders(folder(&root, "infra")).next().is_none());
    Ok(())
}

#[test]
fn the_deeply_nested_page_sits_four_folders_down_with_its_full_url() -> TestResult {
    let root = rebuild_tree(demo_docs())?;
    let mut node = folder(&root, "notes");
    for name in ["deeply", "nested", "folder"] {
        node = folder(node, name);
    }
    // The folder owns its landing prefix, and the page owns the full canonical URL.
    assert_eq!(
        node.url.as_deref(),
        Some("/docs/notes/deeply/nested/folder")
    );
    assert_eq!(
        only(pages(node)).url.as_deref(),
        Some("/docs/notes/deeply/nested/folder/treasure")
    );
    Ok(())
}

#[test]
fn page_count_counts_direct_child_pages_only_guides_6_excludes_advanced_s_3_advanced_3()
-> TestResult {
    let root = rebuild_tree(demo_docs())?;
    let guides = folder(&root, "guides");
    // The three nested pages count only toward their own folder.
    assert_eq!(guides.page_count, 6);
    assert_eq!(folder(guides, "advanced").page_count, 3);
    Ok(())
}

#[test]
fn updated_a_valid_frontmatter_date_passes_verbatim_absent_or_malformed_yields_null_no_other_frontmatter_leaks()
-> TestResult {
    let root = tempfile::tempdir()?;
    let cases = [
        // A valid date passes through verbatim.
        (
            "valid.md",
            Some("2026-05-30"),
            "---\ntitle: Valid\nupdated: 2026-05-30\n---\n# Valid\n",
        ),
        // An absent updated key yields None.
        ("absent.md", None, "---\ntitle: Absent\n---\n# Absent\n"),
        // The wrong shape yields None.
        (
            "garbage.md",
            None,
            "---\ntitle: Garbage\nupdated: not-a-date\n---\n# Garbage\n",
        ),
        // An out-of-range month or day yields None.
        (
            "range.md",
            None,
            "---\ntitle: Range\nupdated: 2026-13-45\n---\n# Range\n",
        ),
        // February 30 is impossible even though it has the right shape.
        (
            "impossible.md",
            None,
            "---\ntitle: Impossible\nupdated: 2026-02-30\n---\n# Impossible\n",
        ),
        // The fixed-width YYYY-MM-DD gate rejects expanded ISO years.
        (
            "expanded.md",
            None,
            "---\ntitle: Expanded\nupdated: +12020-08-30\n---\n# Expanded\n",
        ),
        // The same gate rejects signed ISO years.
        (
            "signed.md",
            None,
            "---\ntitle: Signed\nupdated: -2026-01-01\n---\n# Signed\n",
        ),
        // Unrelated frontmatter keys never surface as updated.
        (
            "extras.md",
            None,
            "---\ntitle: Extras\nowner: alice\ntags: [a, b]\nreview: pending\n---\n# Extras\n",
        ),
    ];
    for &(path, _, source) in &cases {
        write_page(root.path(), path, source)?;
    }
    let tree = rebuild_tree(root.path())?;
    for (path, expected, _) in cases {
        let page = only(pages(&tree).filter(|page| page.path.name() == path));
        assert_eq!(page.updated.as_deref(), expected, "{path}");
    }
    Ok(())
}

#[test]
fn the_api_overview_fixture_carries_its_editorial_updated_date_verbatim() -> TestResult {
    let root = rebuild_tree(demo_docs())?;
    let overview =
        only(pages(folder(&root, "api")).filter(|page| page.path.name() == "overview.md"));
    assert_eq!(overview.updated.as_deref(), Some("2026-05-30"));
    Ok(())
}

#[test]
fn folder_url_is_percent_encoded_on_emit_a_collision_loser_folder_and_its_subtree_carries_null()
-> TestResult {
    let root = tempfile::tempdir()?;
    write_page(root.path(), "café notes/page.md", "# Page\n")?;
    // Both siblings slugify to a-b. The space sorts before the hyphen in their raw names.
    write_page(root.path(), "a b/page.md", "# Winner\n")?;
    write_page(root.path(), "a-b/deep/page.md", "# Loser\n")?;
    let tree = rebuild_tree(root.path())?;
    assert_eq!(
        folder(&tree, "café notes").url.as_deref(),
        Some("/docs/caf%C3%A9-notes")
    );
    assert_eq!(folder(&tree, "a b").url.as_deref(), Some("/docs/a-b"));
    let loser = folder(&tree, "a-b");
    assert!(loser.url.is_none());
    assert!(only(folders(loser)).url.is_none());
    Ok(())
}

#[test]
fn lowercase_mmd_files_are_typed_leaves_retain_exact_source_paths_and_do_not_affect_page_count()
-> TestResult {
    let root = tempfile::tempdir()?;
    let source = "graph TD\n  A --> B\n";
    write_page(root.path(), "diagrams/flow.mmd", source)?;
    write_page(root.path(), "diagrams/flow.md", "# Flow\n")?;
    write_page(root.path(), "diagrams/ignored.MMD", "graph TD\n")?;
    let tree = rebuild_tree(root.path())?;
    let diagrams = folder(&tree, "diagrams");
    let leaf = only(diagrams.children.iter().filter_map(|child| match child {
        TreeNode::Diagram(diagram) => Some(diagram),
        _ => None,
    }));
    assert_eq!(
        *leaf,
        Diagram {
            title: "flow.mmd".to_owned(),
            path: TreePath::require("diagrams/flow.mmd")?,
            url: "/browse/docs/diagrams/flow.mmd".to_owned(),
            source_url: "/assets/docs/diagrams/flow.mmd".to_owned(),
        }
    );
    assert_eq!(
        fs::read_to_string(root.path().join(leaf.path.value()))?,
        source
    );
    assert_eq!(diagrams.page_count, 1);
    Ok(())
}

const UNREAD_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const PEER_ID: &str = "0197b555-1111-7222-8333-444455556666";
const EXTRA_A_ID: &str = "0197c666-1111-7222-8333-444455556666";
const EXTRA_Z_ID: &str = "0197d777-1111-7222-8333-444455556666";

fn identified_page(id: PageId, title: &str, body: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\n---\n\n{body}")
}

#[derive(Debug)]
enum StoreFault {
    None,
    Unreadable(TreePath),
    ShortWalk(TreePath),
    Unavailable,
}

#[derive(Debug)]
struct Walk {
    actual: HashSet<TreePath>,
    result: ScanResult,
}

struct FaultingStore {
    real: LocalContentStore,
    fault: StoreFault,
    enabled: AtomicBool,
    unread_reads: AtomicUsize,
    walks: Mutex<Vec<Walk>>,
}

impl FaultingStore {
    fn new(real: LocalContentStore, fault: StoreFault) -> Self {
        Self {
            real,
            fault,
            enabled: AtomicBool::new(false),
            unread_reads: AtomicUsize::new(0),
            walks: Mutex::new(Vec::new()),
        }
    }

    fn inject_fault(&self) {
        self.enabled.store(true, Ordering::Relaxed);
    }
}

impl ContentStore for FaultingStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        if self.enabled.load(Ordering::Relaxed) && matches!(self.fault, StoreFault::Unavailable) {
            return Ok(false);
        }
        self.real.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        let mut result = self.real.scan()?;
        let actual = result.files.iter().map(|file| file.path.clone()).collect();
        if self.enabled.load(Ordering::Relaxed)
            && let StoreFault::ShortWalk(path) = &self.fault
        {
            result.files.retain(|file| &file.path != path);
            result.complete = false;
        }
        self.walks.lock().unwrap().push(Walk {
            actual,
            result: result.clone(),
        });
        Ok(result)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        if self.enabled.load(Ordering::Relaxed)
            && let StoreFault::Unreadable(unreadable) = &self.fault
            && unreadable == path
        {
            self.unread_reads.fetch_add(1, Ordering::Relaxed);
            return Ok(StoreRead::NoBytes);
        }
        self.real.read_classified(path)
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.real.read(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.real.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.real.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.real.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.real
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.real.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.real.write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.real.watch(callbacks)
    }
}

#[derive(Default)]
struct Publications {
    // The listener is owned by the builder, so its handle back to the builder must be weak.
    builder: OnceLock<Weak<IndexBuilder>>,
    snapshots: Mutex<Vec<(Arc<PageIndex>, Arc<PageIndex>)>>,
    checkpoints: OnceLock<Arc<dyn PageCheckpointRepository>>,
    checkpoint_reads: Mutex<Vec<IndexMap<RootedPageId, Option<TreePath>>>>,
}

impl PublicationListener for Publications {
    fn published(&self, snapshot: &Arc<PageIndex>, _: &IndexSet<RootedPageId>) -> TestResult {
        let builder = self
            .builder
            .get()
            .and_then(Weak::upgrade)
            .ok_or("publication recorder is disconnected")?;
        self.snapshots
            .lock()
            .unwrap()
            .push((Arc::clone(snapshot), builder.current()));
        if let Some(checkpoints) = self.checkpoints.get() {
            self.checkpoint_reads
                .lock()
                .unwrap()
                .push(checkpoints.load());
        }
        Ok(())
    }
}

impl Publications {
    fn connect(&self, harness: &IndexHarness) {
        assert!(self.builder.set(Arc::downgrade(&harness.builder)).is_ok());
    }

    fn clear(&self) {
        self.snapshots.lock().unwrap().clear();
        self.checkpoint_reads.lock().unwrap().clear();
    }

    fn assert_current(&self, harness: &IndexHarness, expected: &Arc<PageIndex>, calls: usize) {
        let snapshots = self.snapshots.lock().unwrap();
        assert_eq!(snapshots.len(), calls);
        let (published, observed_current) = snapshots.last().unwrap();
        assert!(Arc::ptr_eq(published, expected));
        assert!(Arc::ptr_eq(observed_current, expected));
        assert!(Arc::ptr_eq(&harness.builder.current(), expected));
    }
}

fn materialized(path: RootedPath, id: PageId) -> IdBinding {
    IdBinding {
        path,
        id,
        materialized: true,
    }
}

fn assert_bindings(harness: &IndexHarness, expected: &[IdBinding]) -> TestResult {
    assert_eq!(
        harness
            .id_map
            .bindings()?
            .into_iter()
            .collect::<HashSet<_>>(),
        expected.iter().cloned().collect::<HashSet<_>>(),
    );
    Ok(())
}

fn assert_still_bound(harness: &IndexHarness, binding: &IdBinding) -> TestResult {
    let root = &binding.path.root;
    assert_eq!(
        harness.id_map.binding_in_root(root, binding.id)?.as_ref(),
        Some(binding),
    );
    assert!(harness.id_map.retired_at(root, binding.id)?.is_none());
    Ok(())
}

fn assert_fresh_peer(snapshot: &PageIndex, peer: &IndexedPage, marker: &str, source: &str) {
    assert_eq!(peer.title, "Peer");
    assert!(peer.markdown.contains(marker));
    assert_eq!(
        peer.content_hash,
        CitationFactory.content_hash(source.as_bytes())
    );
    assert!(snapshot.render_html(peer).contains(marker));
    assert!(
        only(snapshot.render_sections(peer).iter())
            .text
            .contains(marker)
    );
}

#[test]
fn should_preserve_an_unread_incumbent_and_publish_a_fresh_peer_on_a_complete_walk() -> TestResult {
    let root = tempfile::tempdir()?;
    let unread_id = PageId::require(UNREAD_ID)?;
    let peer_id = PageId::require(PEER_ID)?;
    write_page(
        root.path(),
        "unread.md",
        &identified_page(unread_id, "Unread", "# Unread\n\nold unread body\n"),
    )?;
    write_page(
        root.path(),
        "peer.md",
        &identified_page(peer_id, "Peer", "# Peer\n\nold peer body\n"),
    )?;

    let primary = RootName::PRIMARY;
    let unread_path = RootedPath {
        root: primary.clone(),
        path: TreePath::require("unread.md")?,
    };
    let peer_path = RootedPath {
        root: primary.clone(),
        path: TreePath::require("peer.md")?,
    };
    let expected_paths = HashSet::from([unread_path.path.clone(), peer_path.path.clone()]);
    let bindings = [
        materialized(unread_path.clone(), unread_id),
        materialized(peer_path.clone(), peer_id),
    ];
    let store = Arc::new(FaultingStore::new(
        LocalContentStore::new(root.path().to_owned())?,
        StoreFault::Unreadable(unread_path.path.clone()),
    ));
    let publications = Arc::new(Publications::default());
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(store.clone()),
            listeners: vec![publications.clone()],
            ..IndexHarnessOptions::default()
        },
    )?;
    publications.connect(&harness);

    let first = harness.builder.rebuild()?;
    let incumbent = &first.by_path()[&unread_path];
    let first_peer = &first.by_path()[&peer_path];
    assert_bindings(&harness, &bindings)?;
    for binding in &bindings {
        assert_still_bound(&harness, binding)?;
    }
    assert_eq!(
        first
            .section(&primary)
            .pages
            .iter()
            .map(|page| page.path.clone())
            .collect::<HashSet<_>>(),
        expected_paths,
    );
    publications.assert_current(&harness, &first, 1);
    assert_eq!(
        harness.absence.classify(&unread_path, StoreRead::NoBytes)?,
        ContentRead::AbsenceUnknown
    );

    let new_peer = identified_page(peer_id, "Peer", "# Peer\n\nnew peer marker\n");
    write_page(root.path(), "peer.md", &new_peer)?;
    store.inject_fault();
    let second = harness.builder.rebuild()?;

    let walks = store.walks.lock().unwrap();
    let last = &walks.last().unwrap().result;
    assert!(last.complete);
    assert_eq!(
        last.files
            .iter()
            .map(|file| file.path.clone())
            .collect::<HashSet<_>>(),
        expected_paths
    );
    assert_eq!(store.unread_reads.load(Ordering::Relaxed), 1);
    assert_bindings(&harness, &bindings)?;
    assert!(!second.by_path().contains_key(&unread_path));
    for binding in &bindings {
        assert_still_bound(&harness, binding)?;
    }
    assert!(harness.limbo.holds(&primary, unread_id));
    let peer = &second.by_path()[&peer_path];
    assert_eq!(peer.id, peer_id);
    assert_fresh_peer(&second, peer, "new peer marker", &new_peer);
    assert_ne!(peer.content_hash, first_peer.content_hash);
    assert_ne!(peer, first_peer);
    assert_eq!(only(&second.section(&primary).pages).path, peer_path.path);
    assert_ne!(second.pages(), first.pages());
    assert_eq!(incumbent.id, unread_id);
    assert!(incumbent.markdown.contains("old unread body"));
    assert!(harness.availability.current().is_available(&primary));
    publications.assert_current(&harness, &second, 2);
    harness.close()
}

#[test]
fn should_publish_fresh_peer_content_while_omitting_an_incumbent_from_an_incomplete_walk()
-> TestResult {
    let root = tempfile::tempdir()?;
    let omitted_id = PageId::require(UNREAD_ID)?;
    let peer_id = PageId::require(PEER_ID)?;
    write_page(
        root.path(),
        "notes/omitted.md",
        &identified_page(omitted_id, "Omitted", "# Omitted\n\nold omitted body\n"),
    )?;
    write_page(
        root.path(),
        "peer.md",
        &identified_page(peer_id, "Peer", "# Peer\n\nold peer body\n"),
    )?;

    let primary = RootName::PRIMARY;
    let omitted_path = RootedPath {
        root: primary.clone(),
        path: TreePath::require("notes/omitted.md")?,
    };
    let peer_path = RootedPath {
        root: primary.clone(),
        path: TreePath::require("peer.md")?,
    };
    let expected_paths = HashSet::from([omitted_path.path.clone(), peer_path.path.clone()]);
    let bindings = [
        materialized(omitted_path.clone(), omitted_id),
        materialized(peer_path.clone(), peer_id),
    ];
    let store = Arc::new(FaultingStore::new(
        LocalContentStore::new(root.path().to_owned())?,
        StoreFault::ShortWalk(omitted_path.path.clone()),
    ));
    let publications = Arc::new(Publications::default());
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(store.clone()),
            listeners: vec![publications.clone()],
            ..IndexHarnessOptions::default()
        },
    )?;
    publications.connect(&harness);

    let first = harness.builder.rebuild()?;
    assert_bindings(&harness, &bindings)?;
    for binding in &bindings {
        assert_still_bound(&harness, binding)?;
    }
    assert_eq!(
        first
            .section(&primary)
            .pages
            .iter()
            .map(|page| page.path.clone())
            .collect::<HashSet<_>>(),
        expected_paths,
    );
    publications.assert_current(&harness, &first, 1);

    let new_peer = identified_page(peer_id, "Peer", "# Peer\n\nshort walk fresh marker\n");
    write_page(root.path(), "peer.md", &new_peer)?;
    store.inject_fault();
    let second = harness.builder.rebuild()?;

    let walks = store.walks.lock().unwrap();
    let last = walks.last().unwrap();
    assert_eq!(last.actual, expected_paths);
    assert_eq!(only(&last.result.files).path, peer_path.path);
    assert!(!last.result.complete);
    assert_bindings(&harness, &bindings)?;
    assert!(!second.by_path().contains_key(&omitted_path));
    for binding in &bindings {
        assert_still_bound(&harness, binding)?;
    }
    assert!(harness.limbo.holds(&primary, omitted_id));
    assert_eq!(only(&second.section(&primary).pages).path, peer_path.path);
    assert_fresh_peer(
        &second,
        &second.by_path()[&peer_path],
        "short walk fresh marker",
        &new_peer,
    );
    assert!(harness.availability.current().is_available(&primary));
    publications.assert_current(&harness, &second, 2);
    harness.close()
}

#[derive(Default)]
struct RenderLog {
    roots: Vec<RootName>,
    pages: IndexMap<RootedPath, Vec<RenderedPage>>,
}

impl RenderLog {
    fn count_for(&self, root: &RootName) -> usize {
        self.pages
            .iter()
            .filter(|(key, _)| &key.root == root)
            .map(|(_, renders)| renders.len())
            .sum()
    }
}

struct RecordingRenderer<'v> {
    delegate: PulldownRenderer<'v>,
    root: RootName,
    log: Arc<Mutex<RenderLog>>,
}

impl MarkdownRenderer for RecordingRenderer<'_> {
    fn render(&self, path: &TreePath, source: &[u8]) -> RenderedPage {
        let rendered = self.delegate.render(path, source);
        let key = RootedPath {
            root: self.root.clone(),
            path: path.clone(),
        };
        self.log
            .lock()
            .unwrap()
            .pages
            .entry(key)
            .or_default()
            .push(rendered.clone());
        rendered
    }

    fn render_fragment(&self, path: &TreePath, markdown: &str) -> String {
        self.delegate.render_fragment(path, markdown)
    }
}

fn recording_renderer<'v>(
    view: &'v dyn PageIndexView,
    root: RootName,
    log: &Arc<Mutex<RenderLog>>,
) -> Box<dyn MarkdownRenderer + 'v> {
    log.lock().unwrap().roots.push(root.clone());
    Box::new(RecordingRenderer {
        delegate: PulldownRenderer::new(view),
        root,
        log: Arc::clone(log),
    })
}

#[derive(Default)]
struct ReplayLog {
    renders: usize,
    sections: usize,
}

struct ReplayRecordingRenderer<'v> {
    view: RecordingView<'v>,
    log: Arc<Mutex<ReplayLog>>,
}

impl MarkdownRenderer for ReplayRecordingRenderer<'_> {
    fn supports_replay(&self) -> bool {
        true
    }

    fn render(&self, path: &TreePath, source: &[u8]) -> RenderedPage {
        self.log.lock().unwrap().renders += 1;
        PulldownRenderer::new(&self.view).render(path, source)
    }

    fn sections(&self, path: &TreePath, source: &[u8]) -> Vec<RenderedSection> {
        self.log.lock().unwrap().sections += 1;
        PulldownRenderer::new(&self.view).sections(path, source)
    }

    fn render_fragment(&self, path: &TreePath, markdown: &str) -> String {
        PulldownRenderer::new(&self.view).render_fragment(path, markdown)
    }
}

struct RecordingView<'v> {
    delegate: &'v dyn PageIndexView,
    lookups: Arc<AtomicUsize>,
}

impl PageIndexView for RecordingView<'_> {
    fn kind_of(&self, path: &TreePath) -> Option<EntryKind> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.delegate.kind_of(path)
    }

    fn page_url(&self, path: &TreePath) -> Option<String> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.delegate.page_url(path)
    }

    fn asset_url(&self, path: &TreePath) -> String {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.delegate.asset_url(path)
    }

    fn asset_display_url(&self, path: &TreePath) -> String {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.delegate.asset_display_url(path)
    }

    fn case_insensitive_matches(&self, path: &TreePath) -> Vec<TreePath> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.delegate.case_insensitive_matches(path)
    }

    fn case_insensitive_match_count(&self, path: &TreePath) -> usize {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.delegate.case_insensitive_match_count(path)
    }
}

fn two_roots(
    primary: &Path,
    extra: &Path,
    extra_store: Arc<dyn ContentStore>,
    renderer_factory: RendererFactory,
    listeners: Vec<Arc<dyn PublicationListener>>,
) -> Result<IndexHarness, Box<dyn Error + Send + Sync>> {
    let docs_root = local_root("docs", primary, true)?;
    let extra_root = local_root("extra", extra, true)?;
    let registry = RootRegistry::of(vec![docs_root.clone(), extra_root.clone()])?;
    let sources = vec![
        IndexBuilderSource::new(
            docs_root,
            Arc::new(LocalContentStore::new(primary.to_owned())?),
            Arc::new(NoOpHistoryProvider),
        ),
        IndexBuilderSource::new(extra_root, extra_store, Arc::new(NoOpHistoryProvider)),
    ];
    IndexHarness::with_options(
        primary,
        IndexHarnessOptions {
            root_registry: Some(Arc::new(registry)),
            sources: Some(sources),
            renderer_factory: Some(renderer_factory),
            listeners,
            ..IndexHarnessOptions::default()
        },
    )
}

#[test]
fn should_carry_every_skipped_root_page_instance_while_publishing_the_readable_root() -> TestResult
{
    let primary = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    let docs = RootName::PRIMARY;
    let extra_name = RootName::require("extra")?;
    let primary_path = RootedPath {
        root: docs.clone(),
        path: TreePath::require("primary.md")?,
    };
    let a_path = RootedPath {
        root: extra_name.clone(),
        path: TreePath::require("extra-a.md")?,
    };
    let z_path = RootedPath {
        root: extra_name.clone(),
        path: TreePath::require("extra-z.md")?,
    };
    let primary_id = PageId::require(PEER_ID)?;
    let a_id = PageId::require(EXTRA_A_ID)?;
    let z_id = PageId::require(EXTRA_Z_ID)?;
    write_page(
        primary.path(),
        "primary.md",
        &identified_page(primary_id, "Primary", "# Primary\n\nold primary\n"),
    )?;
    write_page(
        extra.path(),
        "extra-a.md",
        &identified_page(a_id, "Extra A", "# Extra A\n\nold extra a\n"),
    )?;
    write_page(
        extra.path(),
        "extra-z.md",
        &identified_page(z_id, "Extra Z", "# Extra Z\n\nold extra z\n"),
    )?;

    let extra_store = Arc::new(FaultingStore::new(
        LocalContentStore::new(extra.path().to_owned())?.with_root_name(extra_name.clone()),
        StoreFault::Unavailable,
    ));
    let publications = Arc::new(Publications::default());
    let log = Arc::new(Mutex::new(RenderLog::default()));
    let factory: RendererFactory = Arc::new({
        let log = Arc::clone(&log);
        let primary = primary_path.path.clone();
        let extra_a = a_path.path.clone();
        let extra_name = extra_name.clone();
        move |view| {
            let root = if view.page_url(&primary).is_some() {
                RootName::PRIMARY
            } else {
                assert!(view.page_url(&extra_a).is_some());
                extra_name.clone()
            };
            recording_renderer(view, root, &log)
        }
    });
    let harness = two_roots(
        primary.path(),
        extra.path(),
        extra_store.clone(),
        factory,
        vec![publications.clone()],
    )?;
    publications.connect(&harness);
    let bindings = [
        materialized(primary_path.clone(), primary_id),
        materialized(a_path.clone(), a_id),
        materialized(z_path.clone(), z_id),
    ];
    let first = harness.builder.rebuild()?;
    let carried = first.section(&extra_name);
    assert_bindings(&harness, &bindings)?;
    for binding in &bindings[1..] {
        assert_still_bound(&harness, binding)?;
    }
    assert_eq!(
        carried
            .pages
            .iter()
            .map(|page| &page.path)
            .collect::<HashSet<_>>(),
        HashSet::from([&a_path.path, &z_path.path]),
    );
    {
        let renders = log.lock().unwrap();
        assert_eq!(renders.roots, [docs.clone(), extra_name.clone()]);
        assert_eq!(renders.count_for(&docs), 1);
        assert_eq!(renders.count_for(&extra_name), 2);
    }
    assert_eq!(extra_store.walks.lock().unwrap().len(), 1);
    publications.assert_current(&harness, &first, 1);

    let new_primary = identified_page(primary_id, "Primary", "# Primary\n\nnew primary marker\n");
    write_page(primary.path(), "primary.md", &new_primary)?;
    write_page(
        extra.path(),
        "extra-a.md",
        &identified_page(a_id, "Extra A", "# Extra A\n\nchanged extra a\n"),
    )?;
    extra_store.inject_fault();
    let second = harness.builder.rebuild()?;

    assert_eq!(extra_store.walks.lock().unwrap().len(), 1);
    let renders = log.lock().unwrap();
    assert_eq!(
        renders.roots,
        [docs.clone(), extra_name.clone(), docs.clone()]
    );
    assert_eq!(renders.count_for(&docs), 2);
    assert_eq!(renders.count_for(&extra_name), 2);
    assert_bindings(&harness, &bindings)?;
    assert!(!harness.availability.current().is_available(&extra_name));
    for page in &carried.pages {
        let key = RootedPath {
            root: extra_name.clone(),
            path: page.path.clone(),
        };
        let carried_page = &second.by_path()[&key];
        // An unavailable root carries the very same page objects, even if its on-disk bytes changed.
        assert!(Arc::ptr_eq(carried_page, page));
        assert!(carried_page.markdown.contains("old extra"));
        let binding = only(bindings.iter().filter(|binding| binding.path == key));
        assert_still_bound(&harness, binding)?;
        assert!(harness.limbo.holds(&extra_name, page.id));
    }
    let section = second.section(&extra_name);
    assert_eq!(section.pages.len(), carried.pages.len());
    assert!(section.pages.iter().all(|page| page.root == extra_name));
    assert_eq!(
        second
            .sections()
            .iter()
            .map(|section| &section.root)
            .collect::<Vec<_>>(),
        [&docs, &extra_name],
    );
    let primary_page = &second.by_path()[&primary_path];
    assert_eq!(primary_page.id, primary_id);
    assert_eq!(primary_page.title, "Primary");
    assert!(primary_page.markdown.contains("new primary marker"));
    assert_eq!(
        primary_page.content_hash,
        CitationFactory.content_hash(new_primary.as_bytes())
    );
    assert!(!harness.limbo.holds(&docs, primary_id));
    assert!(harness.availability.current().is_available(&docs));
    publications.assert_current(&harness, &second, 2);
    harness.close()
}

fn write_two_root_render_fixture(
    primary: &Path,
    extra: &Path,
) -> Result<[PageId; 4], Box<dyn Error + Send + Sync>> {
    let primary_a_id = PageId::require("0197e888-1111-7222-8333-444455556666")?;
    let primary_z_id = PageId::require("0197f999-1111-7222-8333-444455556666")?;
    let extra_a_id = PageId::require("0197aaaa-1111-7222-8333-444455556666")?;
    let extra_z_id = PageId::require("0197bbbb-1111-7222-8333-444455556666")?;
    write_page(
        primary,
        "a.md",
        &format!(
            "---\nid: {primary_a_id}\ntitle: Scalar Docs\n---\n\n# A docs\n\n[target](z.md)\n"
        ),
    )?;
    write_page(
        primary,
        "z.md",
        &format!(
            "---\nid: {primary_z_id}\nslug: docs-target\n---\n\n# H1-only target\n\nTarget body.\n"
        ),
    )?;
    write_page(
        extra,
        "a.md",
        &format!("---\nid: {extra_a_id}\n---\n\n[target](z.md)\n\nplain body\n"),
    )?;
    write_page(
        extra,
        "z.md",
        &format!(
            "---\nid: {extra_z_id}\nslug: extra-target\n---\n\n# Extra target\n\nExtra body.\n"
        ),
    )?;
    Ok([primary_a_id, primary_z_id, extra_a_id, extra_z_id])
}

#[test]
fn deferred_search_sections_bypass_render_and_link_resolution() -> TestResult {
    let primary = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    write_two_root_render_fixture(primary.path(), extra.path())?;
    let extra_store = Arc::new(
        LocalContentStore::new(extra.path().to_owned())?
            .with_root_name(RootName::require("extra")?),
    );
    let log = Arc::new(Mutex::new(ReplayLog::default()));
    let lookups = Arc::new(AtomicUsize::new(0));
    let factory: RendererFactory = Arc::new({
        let log = Arc::clone(&log);
        let lookups = Arc::clone(&lookups);
        move |view| {
            Box::new(ReplayRecordingRenderer {
                view: RecordingView {
                    delegate: view,
                    lookups: Arc::clone(&lookups),
                },
                log: Arc::clone(&log),
            })
        }
    });
    let harness = two_roots(primary.path(), extra.path(), extra_store, factory, vec![])?;
    let snapshot = harness.builder.rebuild()?;
    assert_eq!(snapshot.pages().len(), 4);
    *log.lock().unwrap() = ReplayLog::default();
    lookups.store(0, Ordering::Relaxed);

    let mut calls = Vec::new();
    for page in snapshot.pages() {
        let sections = snapshot.render_sections(page);
        let ReplayLog {
            renders,
            sections: extracts,
        } = std::mem::take(&mut *log.lock().unwrap());
        calls.push((renders, extracts, lookups.swap(0, Ordering::Relaxed)));

        let view = snapshot.view(&page.root);
        let direct = PulldownRenderer::new(&*view).render(&page.path, page.markdown.as_bytes());
        assert_eq!(
            SectionSplitter.split(page, &sections)?,
            SectionSplitter.split(page, &direct.sections)?,
            "{} / {}",
            page.root,
            page.path
        );
    }
    assert_eq!(
        calls,
        vec![(0, 1, 0); snapshot.pages().len()],
        "each page must make zero render calls, one sections call, and zero view lookups"
    );
    harness.close()
}

#[test]
fn should_render_each_root_from_its_url_complete_view_and_copy_the_single_render_result()
-> TestResult {
    let primary = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    let [primary_a_id, primary_z_id, extra_a_id, extra_z_id] =
        write_two_root_render_fixture(primary.path(), extra.path())?;
    let a_path = TreePath::require("a.md")?;
    let z_path = TreePath::require("z.md")?;
    let docs = RootName::PRIMARY;
    let extra_name = RootName::require("extra")?;
    let extra_store = Arc::new(
        LocalContentStore::new(extra.path().to_owned())?.with_root_name(extra_name.clone()),
    );
    let log = Arc::new(Mutex::new(RenderLog::default()));
    let factory: RendererFactory = Arc::new({
        let log = Arc::clone(&log);
        let a_path = a_path.clone();
        let z_path = z_path.clone();
        let extra_name = extra_name.clone();
        move |view| {
            // Both roots have a.md and z.md, so both canonical URLs must come from the factory's own view.
            let (root, target_url, page_url) = match log.lock().unwrap().roots.len() {
                0 => (RootName::PRIMARY, "/docs/docs-target", "/docs/a"),
                1 => (extra_name.clone(), "/extra/extra-target", "/extra/a"),
                _ => panic!("unexpected renderer factory call"),
            };
            assert_eq!(view.page_url(&z_path).as_deref(), Some(target_url));
            assert_eq!(view.page_url(&a_path).as_deref(), Some(page_url));
            recording_renderer(view, root, &log)
        }
    });
    let harness = two_roots(primary.path(), extra.path(), extra_store, factory, vec![])?;
    let snapshot = harness.builder.rebuild()?;

    let renders = log.lock().unwrap();
    assert_eq!(renders.roots, [docs.clone(), extra_name.clone()]);
    assert_eq!(renders.pages.len(), 4);
    assert_eq!(
        snapshot
            .sections()
            .iter()
            .map(|section| &section.root)
            .collect::<Vec<_>>(),
        [&docs, &extra_name]
    );
    assert_eq!(snapshot.by_path().len(), 4);
    assert_eq!(snapshot.pages().len(), 4);
    for (root, a_id, z_id, target_url) in [
        (
            docs.clone(),
            primary_a_id,
            primary_z_id,
            "/docs/docs-target",
        ),
        (
            extra_name.clone(),
            extra_a_id,
            extra_z_id,
            "/extra/extra-target",
        ),
    ] {
        let a = RootedPath {
            root: root.clone(),
            path: a_path.clone(),
        };
        let z = RootedPath {
            root,
            path: z_path.clone(),
        };
        let a_page = &snapshot.by_path()[&a];
        assert_eq!(a_page.id, a_id);
        assert_eq!(snapshot.by_path()[&z].id, z_id);
        assert!(snapshot.render_html(a_page).contains(target_url));
        assert_eq!(
            only(&a_page.links).outcome,
            LinkOutcome::Page {
                page: z_path.clone(),
                url: target_url.to_owned()
            }
        );
        assert_eq!(renders.pages[&a].len(), 1);
        assert_eq!(renders.pages[&z].len(), 1);
    }
    for page in snapshot
        .sections()
        .iter()
        .flat_map(|section| &section.pages)
    {
        let key = RootedPath {
            root: page.root.clone(),
            path: page.path.clone(),
        };
        let render = only(&renders.pages[&key]);
        assert_eq!(snapshot.render_html(page), render.html);
        assert_eq!(page.headings, render.headings);
        assert_eq!(page.links, render.links);
        assert_eq!(&*snapshot.render_sections(page), render.sections.as_slice());
    }
    assert_eq!(
        snapshot.by_path()[&RootedPath {
            root: docs.clone(),
            path: a_path.clone()
        }]
            .title,
        "Scalar Docs"
    );
    assert_eq!(
        snapshot.by_path()[&RootedPath {
            root: docs,
            path: z_path
        }]
            .title,
        "H1-only target"
    );
    assert_eq!(
        snapshot.by_path()[&RootedPath {
            root: extra_name,
            path: a_path
        }]
            .title,
        "a"
    );
    harness.close()
}

fn docs_path(path: &str) -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require(path).unwrap(),
    }
}

fn identity_id(suffix: u8) -> PageId {
    PageId::require(&format!("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b{suffix:02x}")).unwrap()
}

fn write_identity_page(
    root: &Path,
    path: &str,
    id: PageId,
    title: &str,
    redirect_from: Option<&str>,
) -> std::io::Result<()> {
    let redirect =
        redirect_from.map_or_else(String::new, |path| format!("redirect_from: {path}\n"));
    write_page(
        root,
        path,
        &format!("---\nid: {id}\ntitle: {title}\n{redirect}---\n\n# {title}\n"),
    )
}

fn duplicate_issue(root: RootName, id: PageId, kept: &str, reassigned: &str) -> IdentityIssue {
    IdentityIssue::DuplicateId(DuplicateId {
        id,
        root,
        kept_path: TreePath::require(kept).unwrap(),
        reassigned_path: TreePath::require(reassigned).unwrap(),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum IdentityEvent {
    Bound(RootedPath),
    Recorded(IdentityIssue),
}

#[derive(Debug, Default)]
struct IdentityLog {
    attempts: Vec<(RootedPath, PageId)>,
    confirmations: Vec<Vec<IdBinding>>,
    events: Vec<IdentityEvent>,
    refusal: Option<(RootedPath, RootedPath)>,
    decline_confirmation: bool,
    durable_issues: Vec<Vec<IdentityIssue>>,
    check_committed_issues: bool,
}

struct RecordingIdMap {
    real: Arc<dyn IdMapRepository>,
    log: Arc<Mutex<IdentityLog>>,
}

fn record_id_map(log: &Arc<Mutex<IdentityLog>>) -> IdMapDecorator {
    let log = Arc::clone(log);
    Box::new(move |real| Arc::new(RecordingIdMap { real, log }))
}

impl IdMapRepository for RecordingIdMap {
    fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
        self.real.find(path)
    }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.real.roots_holding_id(id)
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.real.retired_roots_holding_id(id)
    }

    fn retired_at(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RetiredBinding>, StoreError> {
        self.real.retired_at(root, id)
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        self.real.binding_in_root(root, id)
    }

    fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
        self.real.retired_unbound_ids()
    }

    fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
        self.real.is_retired_unbound(rooted)
    }

    fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
        self.real.retired_bindings()
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        self.real.claimant_state(id)
    }

    fn bind(
        &self,
        path: &RootedPath,
        id: PageId,
        materialized: bool,
        supersession: &Supersession,
    ) -> Result<BindOutcome, StoreError> {
        let mut log = self.log.lock().unwrap();
        log.attempts.push((path.clone(), id));
        if let Some((target, holder)) = &log.refusal
            && target == path
        {
            return Ok(BindOutcome::Refused {
                id,
                held_by: holder.clone(),
                retired: false,
            });
        }
        let outcome = self.real.bind(path, id, materialized, supersession)?;
        if outcome == BindOutcome::Bound {
            log.events.push(IdentityEvent::Bound(path.clone()));
        }
        Ok(outcome)
    }

    fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
        let mut log = self.log.lock().unwrap();
        log.confirmations.push(expected.to_vec());
        if log.decline_confirmation {
            Ok(false)
        } else {
            self.real.confirm_unchanged_bindings(expected)
        }
    }

    fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
        self.real.mark_materialized(path)
    }

    fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
        self.real.bindings()
    }

    fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
        self.real.roots()
    }

    fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
        self.real.record(issue)?;
        let mut log = self.log.lock().unwrap();
        if log.check_committed_issues {
            log.durable_issues.push(self.real.issues()?);
        }
        log.events.push(IdentityEvent::Recorded(issue.clone()));
        Ok(())
    }

    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
        self.real.issues()
    }
}

#[test]
fn registered_but_unscanned_root_keeps_its_incumbent_and_reassigns_a_competing_claim() -> TestResult
{
    let primary = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    let primary_id = identity_id(0x51);
    let extra_id = identity_id(0x52);
    write_identity_page(primary.path(), "anchor.md", primary_id, "Primary", None)?;
    write_identity_page(extra.path(), "a.md", extra_id, "Incumbent", None)?;
    let docs = local_root("docs", primary.path(), true)?;
    let extra_root = local_root("extra", extra.path(), true)?;
    let extra_name = extra_root.name.clone();
    let incumbent = RootedPath {
        root: extra_name.clone(),
        path: TreePath::require("a.md")?,
    };
    let claimant = RootedPath {
        root: extra_name.clone(),
        path: TreePath::require("b.md")?,
    };
    let extra_store = Arc::new(FaultingStore::new(
        LocalContentStore::new(extra.path().to_owned())?.with_root_name(extra_name.clone()),
        StoreFault::ShortWalk(incumbent.path.clone()),
    ));
    let log = Arc::new(Mutex::new(IdentityLog::default()));
    let harness = IndexHarness::with_options(
        primary.path(),
        IndexHarnessOptions {
            root_registry: Some(Arc::new(RootRegistry::of(vec![
                docs.clone(),
                extra_root.clone(),
            ])?)),
            sources: Some(vec![
                IndexBuilderSource::new(
                    docs,
                    Arc::new(LocalContentStore::new(primary.path().to_owned())?),
                    Arc::new(NoOpHistoryProvider),
                ),
                IndexBuilderSource::new(
                    extra_root,
                    extra_store.clone(),
                    Arc::new(NoOpHistoryProvider),
                ),
            ]),
            decorate_id_map: Some(record_id_map(&log)),
            ..IndexHarnessOptions::default()
        },
    )?;
    harness.builder.rebuild()?;
    let incumbent_binding = materialized(incumbent.clone(), extra_id);
    assert_eq!(
        harness.id_map.bindings()?,
        [
            materialized(docs_path("anchor.md"), primary_id),
            incumbent_binding.clone()
        ]
    );

    write_identity_page(extra.path(), "b.md", extra_id, "Competing", None)?;
    extra_store.inject_fault();
    let snapshot = harness.builder.rebuild()?;
    {
        let walks = extra_store.walks.lock().unwrap();
        let scan = &walks.last().unwrap().result;
        assert!(!scan.complete);
        assert_eq!(only(&scan.files).path, claimant.path);
    }
    assert!(extra.path().join("a.md").exists());
    let page = &snapshot.by_path()[&claimant];
    assert_ne!(page.id, extra_id);
    assert_eq!(harness.id_map.find(&incumbent)?, Some(incumbent_binding));
    assert_eq!(
        harness.id_map.find(&claimant)?,
        Some(IdBinding {
            path: claimant,
            id: page.id,
            materialized: false
        })
    );
    assert!(!snapshot.by_path().contains_key(&incumbent));
    assert_eq!(
        harness.limbo.current()[&extra_name],
        IndexSet::from([BindingRef {
            path: incumbent.path,
            id: extra_id
        }])
    );
    let issue = duplicate_issue(extra_name, extra_id, "a.md", "b.md");
    let log = log.lock().unwrap();
    assert_eq!(
        log.events
            .iter()
            .filter_map(|event| match event {
                IdentityEvent::Recorded(issue) => Some(issue),
                IdentityEvent::Bound(_) => None,
            })
            .collect::<Vec<_>>(),
        [&issue]
    );
    assert_eq!(harness.id_map.issues()?, [issue]);
    harness.close()
}

#[test]
fn pre_pass_id_map_loser_keeps_its_duplicate_issue_while_binds_replay_in_order() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = identity_id(0x53);
    write_identity_page(root.path(), "a.md", id, "Warm", None)?;
    let log = Arc::new(Mutex::new(IdentityLog::default()));
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            decorate_id_map: Some(record_id_map(&log)),
            ..IndexHarnessOptions::default()
        },
    )?;
    let a = docs_path("a.md");
    let b = docs_path("b.md");
    harness.builder.rebuild()?;
    assert_eq!(harness.id_map.find(&a)?, Some(materialized(a.clone(), id)));
    *log.lock().unwrap() = IdentityLog::default();
    write_page(
        root.path(),
        "a.md",
        "---\ntitle: Stripped\n---\n\n# Stripped\n",
    )?;
    write_identity_page(root.path(), "b.md", id, "Claimant", None)?;

    let snapshot = harness.builder.rebuild()?;
    assert_eq!(snapshot.by_path()[&b].id, id);
    let reassigned = &snapshot.by_path()[&a];
    assert_ne!(reassigned.id, id);
    assert!(!reassigned.materialized);
    let duplicate = duplicate_issue(RootName::PRIMARY, id, "b.md", "a.md");
    let redirect = IdentityIssue::RedirectConflict(RedirectConflict {
        root: RootName::PRIMARY,
        path: TreePath::require("a")?,
        message: format!("move alias for page {id} dropped: shadowed by a live canonical path"),
    });
    assert_eq!(
        harness.id_map.issues()?,
        [duplicate.clone(), redirect.clone()]
    );
    {
        let log = log.lock().unwrap();
        assert_eq!(log.attempts, [(b.clone(), id), (a.clone(), reassigned.id)]);
        assert_eq!(
            log.events,
            [
                IdentityEvent::Bound(b),
                IdentityEvent::Bound(a),
                IdentityEvent::Recorded(duplicate),
                IdentityEvent::Recorded(redirect),
            ]
        );
    }
    harness.close()
}

struct IdentityRefusal {
    log: Arc<Mutex<IdentityLog>>,
    publications: Arc<Publications>,
    harness: IndexHarness,
    warm: Arc<PageIndex>,
    checkpoint: IndexMap<RootedPageId, Option<TreePath>>,
}

impl IdentityRefusal {
    fn warm(root: &Path) -> Result<Self, Box<dyn Error + Send + Sync>> {
        write_identity_page(root, "a.md", identity_id(0x54), "A", None)?;
        write_identity_page(root, "z-anchor.md", identity_id(0x55), "Anchor", None)?;
        let log = Arc::new(Mutex::new(IdentityLog::default()));
        let publications = Arc::new(Publications::default());
        let harness = IndexHarness::with_options(
            root,
            IndexHarnessOptions {
                decorate_id_map: Some(record_id_map(&log)),
                listeners: vec![publications.clone()],
                ..IndexHarnessOptions::default()
            },
        )?;
        publications.connect(&harness);
        assert!(
            publications
                .checkpoints
                .set(harness.checkpoints.clone())
                .is_ok()
        );
        let warm = harness.builder.rebuild()?;
        let checkpoint = harness.checkpoints.load();
        publications.clear();
        *log.lock().unwrap() = IdentityLog {
            refusal: Some((docs_path("b.md"), docs_path("z-anchor.md"))),
            ..IdentityLog::default()
        };
        Ok(Self {
            log,
            publications,
            harness,
            warm,
            checkpoint,
        })
    }

    fn assert_refusal(&self, error: ServiceError) -> TestResult {
        let log = self.log.lock().unwrap();
        let [(first, _), (refused, id)] = log.attempts.as_slice() else {
            panic!("expected exactly two bind attempts: {:?}", log.attempts);
        };
        assert_eq!(first, &docs_path("a.md"));
        assert_eq!(refused, &docs_path("b.md"));
        let ServiceError::Internal(error) = error else {
            panic!("unexpected failure: {error}")
        };
        assert_eq!(
            error.to_string(),
            format!(
                "identity resolution awarded {id} to b.md in 'docs', and the bind REFUSED it: \
             held by RootedPath(root=docs, path=z-anchor.md). The resolver and the bind gate disagree about who owns that id \
             - no supersession is safe under that."
            )
        );
        drop(log);

        let a = docs_path("a.md");
        assert_eq!(
            self.harness.id_map.find(&a)?,
            Some(materialized(a.clone(), identity_id(0x56)))
        );
        assert_eq!(
            self.harness
                .id_map
                .retired_at(&RootName::PRIMARY, identity_id(0x54))?
                .unwrap()
                .path,
            a
        );
        assert!(self.harness.id_map.find(&docs_path("b.md"))?.is_none());
        assert!(self.harness.id_map.find(&docs_path("c.md"))?.is_none());
        assert!(Arc::ptr_eq(&self.harness.builder.current(), &self.warm));
        assert_eq!(self.harness.checkpoints.load(), self.checkpoint);
        assert!(self.publications.snapshots.lock().unwrap().is_empty());
        assert!(
            self.publications
                .checkpoint_reads
                .lock()
                .unwrap()
                .is_empty()
        );
        Ok(())
    }
}

#[test]
fn later_bind_refusal_leaves_earlier_durable_effects_and_the_old_publication_holder() -> TestResult
{
    let root = tempfile::tempdir()?;
    let fixture = IdentityRefusal::warm(root.path())?;
    write_identity_page(
        root.path(),
        "a.md",
        identity_id(0x56),
        "A re-identified",
        None,
    )?;
    write_identity_page(
        root.path(),
        "b.md",
        identity_id(0x55),
        "Copied anchor",
        None,
    )?;
    write_identity_page(root.path(), "c.md", identity_id(0x57), "C", None)?;
    fixture.assert_refusal(fixture.harness.builder.rebuild().unwrap_err())?;

    *fixture.log.lock().unwrap() = IdentityLog::default();
    let harness = fixture.harness;
    let retried = harness.builder.rebuild()?;
    fixture.publications.assert_current(&harness, &retried, 1);
    assert_eq!(
        *fixture.publications.checkpoint_reads.lock().unwrap(),
        [harness.checkpoints.load()]
    );
    let a = docs_path("a.md");
    let b = docs_path("b.md");
    let c = docs_path("c.md");
    let anchor = docs_path("z-anchor.md");
    assert_eq!(
        retried.by_path().keys().cloned().collect::<HashSet<_>>(),
        HashSet::from([a.clone(), b.clone(), c.clone(), anchor.clone(),])
    );
    let retry_b = retried.by_path()[&b].id;
    assert_ne!(retry_b, identity_id(0x55));
    assert_eq!(
        harness.id_map.find(&a)?,
        Some(materialized(a.clone(), identity_id(0x56)))
    );
    assert_eq!(
        harness.id_map.find(&b)?,
        Some(IdBinding {
            path: b,
            id: retry_b,
            materialized: false
        })
    );
    assert_eq!(
        harness.id_map.find(&c)?,
        Some(materialized(c, identity_id(0x57)))
    );
    assert_eq!(
        harness.id_map.find(&anchor)?,
        Some(materialized(anchor, identity_id(0x55)))
    );
    assert_eq!(
        harness
            .id_map
            .retired_at(&RootName::PRIMARY, identity_id(0x54))?
            .unwrap()
            .path,
        a
    );
    assert_eq!(
        harness.id_map.issues()?,
        [duplicate_issue(
            RootName::PRIMARY,
            identity_id(0x55),
            "z-anchor.md",
            "b.md"
        )]
    );
    harness.close()
}

#[test]
fn eligible_create_confirmation_refusal_preserves_ordered_fallback_and_old_publication()
-> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = IdentityRefusal::warm(root.path())?;
    write_identity_page(
        root.path(),
        "a.md",
        identity_id(0x56),
        "A re-identified",
        None,
    )?;
    write_identity_page(root.path(), "b.md", identity_id(0x57), "B", None)?;
    write_identity_page(root.path(), "c.md", identity_id(0x5b), "C", None)?;
    fixture.log.lock().unwrap().decline_confirmation = true;
    let target = docs_path("b.md");
    fixture.assert_refusal(
        fixture
            .harness
            .builder
            .rebuild_after_create(&target)
            .unwrap_err(),
    )?;
    assert_eq!(
        fixture.log.lock().unwrap().confirmations,
        [vec![
            materialized(docs_path("a.md"), identity_id(0x56)),
            materialized(target, identity_id(0x57)),
            materialized(docs_path("c.md"), identity_id(0x5b)),
            materialized(docs_path("z-anchor.md"), identity_id(0x55)),
        ]]
    );
    fixture.harness.close()
}

#[derive(Clone)]
struct IdentityWarnings {
    thread: std::thread::ThreadId,
    messages: Arc<Mutex<Vec<String>>>,
}

impl tracing::Subscriber for IdentityWarnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN && std::thread::current().id() == self.thread
    }

    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        // Other tests can hit the same warning callsite without this subscriber.
        tracing::subscriber::Interest::sometimes()
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut messages = self.messages.lock().unwrap();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                if field.name() == "message" {
                    messages.push(format!("{value:?}"));
                }
            },
        );
    }
}

#[test]
fn mixed_scan_identity_and_alias_issues_retain_their_exact_persisted_order() -> TestResult {
    let root = tempfile::tempdir()?;
    let anchor_id = identity_id(0x58);
    write_identity_page(root.path(), "anchor.md", anchor_id, "Anchor", None)?;
    let log = Arc::new(Mutex::new(IdentityLog::default()));
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            decorate_id_map: Some(record_id_map(&log)),
            ..IndexHarnessOptions::default()
        },
    )?;
    harness.builder.rebuild()?;
    *log.lock().unwrap() = IdentityLog::default();
    write_identity_page(root.path(), "a b.md", identity_id(0x59), "Spaced", None)?;
    write_identity_page(root.path(), "a-b.md", identity_id(0x5a), "Hyphenated", None)?;
    write_identity_page(
        root.path(),
        "copy-a.md",
        anchor_id,
        "Copy A",
        Some("anchor.md"),
    )?;
    write_identity_page(root.path(), "copy-b.md", anchor_id, "Copy B", None)?;

    let warnings = IdentityWarnings {
        thread: std::thread::current().id(),
        messages: Arc::default(),
    };
    // A stable process-wide registration keeps parallel rebuilds from racing a scoped callsite cache.
    tracing::subscriber::set_global_default(warnings.clone())?;
    let snapshot = harness.builder.rebuild()?;
    let copy_a = &snapshot.by_path()[&docs_path("copy-a.md")];
    let copy_b = &snapshot.by_path()[&docs_path("copy-b.md")];
    assert_ne!(copy_a.id, anchor_id);
    assert_ne!(copy_b.id, anchor_id);
    assert_ne!(copy_a.id, copy_b.id);
    assert!(!copy_a.materialized);
    assert!(!copy_b.materialized);

    let scan = IdentityIssue::PathSlugCollision(PathSlugCollision {
        root: RootName::PRIMARY,
        kept_path: TreePath::require("a b.md")?,
        loser_path: TreePath::require("a-b.md")?,
    });
    let first = duplicate_issue(RootName::PRIMARY, anchor_id, "anchor.md", "copy-a.md");
    let second = duplicate_issue(RootName::PRIMARY, anchor_id, "anchor.md", "copy-b.md");
    let redirect = IdentityIssue::RedirectConflict(RedirectConflict {
        root: RootName::PRIMARY,
        path: TreePath::require("anchor")?,
        message: "redirect_from of copy-a.md ignored: a live canonical path claims it".to_owned(),
    });
    let persisted = harness.id_map.issues()?;
    assert_eq!(persisted.len(), 4);
    assert_eq!(
        persisted.into_iter().collect::<HashSet<_>>(),
        HashSet::from([
            scan.clone(),
            first.clone(),
            second.clone(),
            redirect.clone()
        ]),
    );
    assert_eq!(
        log.lock().unwrap().events,
        [
            IdentityEvent::Recorded(scan),
            IdentityEvent::Bound(docs_path("a b.md")),
            IdentityEvent::Bound(docs_path("a-b.md")),
            IdentityEvent::Bound(docs_path("anchor.md")),
            IdentityEvent::Bound(docs_path("copy-a.md")),
            IdentityEvent::Recorded(first),
            IdentityEvent::Bound(docs_path("copy-b.md")),
            IdentityEvent::Recorded(second),
            IdentityEvent::Recorded(redirect),
        ]
    );
    {
        let messages = warnings.messages.lock().unwrap();
        let matching: Vec<_> = messages
            .iter()
            .filter(|message| {
                message.contains("identity issue(s) this pass, unresolved until the tree changes")
            })
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "expected one identity warning in {messages:?}"
        );
        let warning = matching[0];
        assert!(
            warning.contains("4 identity issue(s) this pass"),
            "{warning}"
        );
        assert!(!warning.contains("(+"), "{warning}");
        let summaries = [
            "path_slug_collision docs:a b.md owns the URL, a-b.md is id-only".to_owned(),
            format!("duplicate_id {anchor_id}: docs:anchor.md resolved first, copy-a.md reassigned"),
            format!("duplicate_id {anchor_id}: docs:anchor.md resolved first, copy-b.md reassigned"),
            "redirect_conflict docs:anchor: redirect_from of copy-a.md ignored: a live canonical path claims it".to_owned(),
        ];
        let positions = summaries.map(|summary| {
            warning
                .find(&summary)
                .unwrap_or_else(|| panic!("missing {summary:?} in {warning:?}"))
        });
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "{warning}"
        );
    }
    harness.close()
}

fn first_segment_policy(admitted: Arc<Mutex<HashSet<&'static str>>>) -> Arc<ContentPathPolicy> {
    let eligible = move |path: &TreePath| {
        path.segments()
            .first()
            .is_some_and(|segment| admitted.lock().unwrap().contains(segment.as_str()))
    };
    let traversal = eligible.clone();
    Arc::new(ContentPathPolicy::create(
        eligible.clone(),
        move |path| path.is_none_or(&traversal),
        eligible,
    ))
}

fn policy_harness(
    root: &Path,
    admitted: &Arc<Mutex<HashSet<&'static str>>>,
) -> Result<IndexHarness, Box<dyn Error + Send + Sync>> {
    let membership = first_segment_policy(admitted.clone());
    let store = LocalContentStore::with_options(
        root.to_owned(),
        Default::default(),
        &[],
        membership.clone(),
    )?;
    IndexHarness::with_options(
        root,
        IndexHarnessOptions {
            content_store: Some(Arc::new(store)),
            policies: Some(IndexMap::from([(RootName::PRIMARY, membership)])),
            ..IndexHarnessOptions::default()
        },
    )
}

#[test]
fn a_visible_duplicate_cannot_displace_a_hidden_materialized_incumbent_and_reinclude_restores_it()
-> TestResult {
    let root = tempfile::tempdir()?;
    let id = identity_id(0x71);
    let original = docs_path("hidden/original.md");
    let copy = docs_path("visible/copy.md");
    write_page(
        root.path(),
        "hidden/original.md",
        &format!("---\nid: {id}\n---\noriginal\n"),
    )?;
    let admitted = Arc::new(Mutex::new(HashSet::from(["hidden"])));
    let harness = policy_harness(root.path(), &admitted)?;
    assert_eq!(only(harness.builder.rebuild()?.pages()).id, id);
    write_page(
        root.path(),
        "visible/copy.md",
        &format!("---\nid: {id}\n---\ncopy\n"),
    )?;

    *admitted.lock().unwrap() = HashSet::from(["visible"]);
    let visible_only = harness.builder.rebuild()?;
    let claimant = only(visible_only.pages());
    assert_eq!(claimant.path, copy.path);
    assert_ne!(claimant.id, id);
    assert_eq!(
        harness
            .id_map
            .binding_in_root(&RootName::PRIMARY, id)?
            .unwrap()
            .path,
        original
    );

    admitted.lock().unwrap().insert("hidden");
    let re_included = harness.builder.rebuild()?;
    assert_eq!(re_included.by_path()[&original].id, id);
    assert_eq!(re_included.by_path()[&copy].id, claimant.id);
    harness.close()
}

#[test]
fn an_all_hidden_root_stays_healthy_and_reinclude_keeps_the_durable_id() -> TestResult {
    let root = tempfile::tempdir()?;
    write_page(root.path(), "docs/page.md", "# Page\n")?;
    let admitted = Arc::new(Mutex::new(HashSet::from(["docs"])));
    let harness = policy_harness(root.path(), &admitted)?;
    let id = only(harness.builder.rebuild()?.pages()).id;

    admitted.lock().unwrap().clear();
    assert!(harness.builder.rebuild()?.pages().is_empty());
    assert!(
        harness
            .availability
            .current()
            .is_available(&RootName::PRIMARY)
    );
    assert_eq!(
        harness
            .id_map
            .binding_in_root(&RootName::PRIMARY, id)?
            .unwrap()
            .path,
        docs_path("docs/page.md")
    );

    admitted.lock().unwrap().insert("docs");
    assert_eq!(only(harness.builder.rebuild()?.pages()).id, id);
    harness.close()
}

struct ObservationProbe {
    real: Arc<dyn RetirementRepository>,
    plural_calls: AtomicUsize,
    singular_calls: AtomicUsize,
    fail_plural: AtomicBool,
    singular_failure: Mutex<Option<Arc<std::io::Error>>>,
}

impl RetirementRepository for ObservationProbe {
    fn apply_proofs(
        &self,
        proofs: &[AbsenceProof],
        witnessed: &HashSet<RootedPageId>,
        unavailable_now: &dyn Fn() -> HashSet<RootName>,
        advances: &[GitCheckpointAdvance],
    ) -> Result<IndexSet<RootedPageId>, StoreError> {
        self.real
            .apply_proofs(proofs, witnessed, unavailable_now, advances)
    }

    fn git_head(&self, root: &RootName) -> Result<Option<String>, StoreError> {
        self.real.git_head(root)
    }

    fn observation(&self, root: &RootName) -> Result<ObservationId, StoreError> {
        self.singular_calls.fetch_add(1, Ordering::Relaxed);
        if let Some(failure) = self.singular_failure.lock().unwrap().as_ref() {
            return Err(StoreError::caused_by(
                failure.to_string(),
                Arc::clone(failure),
            ));
        }
        self.real.observation(root)
    }

    fn binding_epoch(&self, root: &RootName) -> Result<BindingEpoch, StoreError> {
        self.real.binding_epoch(root)
    }

    fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError> {
        self.plural_calls.fetch_add(1, Ordering::Relaxed);
        if self.fail_plural.load(Ordering::Relaxed) {
            return Err(StoreError::new(
                "late plural observation read must be obsolete",
            ));
        }
        self.real.observations()
    }

    fn revoke(&self, root: &RootName) -> Result<ObservationId, StoreError> {
        self.real.revoke(root)
    }
}

struct SaveCheckpoint(Arc<dyn PageCheckpointRepository>);

impl PublicationListener for SaveCheckpoint {
    fn published(&self, snapshot: &Arc<PageIndex>, retired: &IndexSet<RootedPageId>) -> TestResult {
        self.0.replace_from(snapshot, retired)?;
        Ok(())
    }
}

struct PublicationFixture {
    harness: IndexHarness,
    builder: Arc<IndexBuilder>,
    store: Arc<FaultingStore>,
    observations: Arc<ObservationProbe>,
    renders: Arc<Mutex<RenderLog>>,
    publications: Arc<Publications>,
}

impl PublicationFixture {
    fn new(root: &Path) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let store = Arc::new(FaultingStore::new(
            LocalContentStore::new(root.to_owned())?,
            StoreFault::None,
        ));
        let harness = IndexHarness::with_options(
            root,
            IndexHarnessOptions {
                content_store: Some(store.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        let observations = Arc::new(ObservationProbe {
            real: harness.retirements.clone(),
            plural_calls: 0.into(),
            singular_calls: 0.into(),
            fail_plural: false.into(),
            singular_failure: Mutex::default(),
        });
        let renders = Arc::new(Mutex::new(RenderLog::default()));
        let publications = Arc::new(Publications::default());
        // Reuse the harness's real repositories and replace only the observation and publication wiring.
        let builder = Arc::new(IndexBuilder::new(
            harness.actual_sources().to_vec(),
            &|_| 0,
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(FrontmatterReader),
                renderer_factory: Arc::new({
                    let renders = renders.clone();
                    move |view| recording_renderer(view, RootName::PRIMARY, &renders)
                }),
                identity: harness.identity.clone(),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: harness.id_map.clone(),
                alias_registry: harness.registry.clone(),
                checkpoint: harness.checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: HashSet::from([RootName::PRIMARY]),
                listeners: vec![
                    Arc::new(SaveCheckpoint(harness.checkpoints.clone())),
                    publications.clone(),
                ],
                page_listeners: Vec::new(),
                search_indexer: None,
                availability: harness.availability.clone(),
                retirements: observations.clone(),
                limbo: harness.limbo.clone(),
                epochs: Arc::new(ObservationEpoch::new(
                    observations.clone(),
                    harness.convergence.clone(),
                )),
                bindings: harness.bindings.clone(),
                policies: harness.policies.clone(),
            },
        )?);
        assert!(publications.builder.set(Arc::downgrade(&builder)).is_ok());
        Ok(Self {
            harness,
            builder,
            store,
            observations,
            renders,
            publications,
        })
    }

    fn clear(&self) {
        self.observations.singular_calls.store(0, Ordering::Relaxed);
        self.observations.plural_calls.store(0, Ordering::Relaxed);
        self.observations
            .fail_plural
            .store(false, Ordering::Relaxed);
        *self.observations.singular_failure.lock().unwrap() = None;
        self.store.walks.lock().unwrap().clear();
        *self.renders.lock().unwrap() = RenderLog::default();
        self.publications.clear();
    }

    fn assert_observations(&self) {
        assert_eq!(self.observations.singular_calls.load(Ordering::Relaxed), 1);
        assert_eq!(self.observations.plural_calls.load(Ordering::Relaxed), 0);
    }

    fn assert_work(&self, calls: usize) {
        assert_eq!(self.store.walks.lock().unwrap().len(), calls);
        assert_eq!(
            self.renders.lock().unwrap().count_for(&RootName::PRIMARY),
            calls
        );
    }

    fn assert_published(&self, snapshot: &Arc<PageIndex>) {
        let records = self.publications.snapshots.lock().unwrap();
        let (published, current_in_listener) = only(&*records);
        assert!(Arc::ptr_eq(snapshot, published));
        assert!(Arc::ptr_eq(snapshot, current_in_listener));
        assert!(Arc::ptr_eq(snapshot, &self.builder.current()));
    }

    fn assert_checkpoint(&self, rooted_id: &RootedPageId, slug: &str) {
        assert_eq!(
            self.harness.checkpoints.load(),
            IndexMap::from([(rooted_id.clone(), Some(TreePath::require(slug).unwrap()))])
        );
    }

    fn close(self) -> TestResult {
        drop(self.builder);
        self.harness.close()
    }
}

fn publication_page(id: PageId, title: &str, slug: &str, body: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\nslug: {slug}\n---\n\n# {title}\n\n{body}\n")
}

#[test]
fn should_publish_updated_content_without_an_obsolete_plural_observation_read() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = PublicationFixture::new(root.path())?;
    let startup = PageIndex::empty();
    // Equal contents cannot distinguish a published empty tree from the startup sentinel.
    assert!(Arc::ptr_eq(&fixture.builder.current(), &startup));
    let empty = fixture.builder.rebuild()?;
    assert!(empty.pages().is_empty());
    assert!(empty.by_rooted_id().is_empty());
    assert!(empty.by_path().is_empty());
    assert!(empty.by_url_path().is_empty());
    fixture.assert_published(&empty);
    assert!(!Arc::ptr_eq(&empty, &startup));

    let id = PageId::require("01900000-0000-7000-8000-000000000101")?;
    let path = docs_path("article.md");
    let rooted_id = RootedPageId {
        root: RootName::PRIMARY,
        id,
    };
    let binding = materialized(path.clone(), id);
    write_page(
        root.path(),
        "article.md",
        &publication_page(id, "Old title", "old-slug", "old body"),
    )?;
    let warm = fixture.builder.rebuild()?;
    let old_page = &warm.by_path()[&path];
    assert_eq!(old_page.rooted(), rooted_id);
    assert_eq!(
        fixture.harness.id_map.bindings()?.as_slice(),
        std::slice::from_ref(&binding),
    );
    fixture.assert_checkpoint(&rooted_id, "old-slug");

    fixture.clear();
    fixture
        .observations
        .fail_plural
        .store(true, Ordering::Relaxed);
    let bytes = publication_page(id, "New title", "new-slug", "new body");
    write_page(root.path(), "article.md", &bytes)?;

    let published = fixture.builder.rebuild()?;
    let updated = &published.by_path()[&path];
    fixture.assert_published(&published);
    fixture.assert_observations();
    fixture.assert_work(1);
    assert_eq!(updated.id, id);
    assert_eq!(updated.rooted(), rooted_id);
    assert_eq!(updated.id, old_page.id);
    assert_eq!(updated.title, "New title");
    assert_eq!(updated.markdown, bytes);
    assert_eq!(
        updated.content_hash,
        CitationFactory.content_hash(bytes.as_bytes())
    );
    assert!(published.render_html(updated).contains("new body"));
    assert_eq!(updated.url().as_deref(), Some("/docs/new-slug"));
    assert_eq!(
        fixture.harness.registry.find(&docs_path("old-slug")),
        Some(rooted_id.clone())
    );
    fixture.assert_checkpoint(&rooted_id, "new-slug");
    assert_eq!(fixture.harness.id_map.bindings()?, [binding]);
    assert!(fixture.harness.id_map.retired_bindings()?.is_empty());
    fixture.close()
}

#[test]
fn should_propagate_required_singular_observation_failure_and_recover_on_retry() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = PageId::require("01900000-0000-7000-8000-000000000101")?;
    let path = docs_path("article.md");
    let rooted_id = RootedPageId {
        root: RootName::PRIMARY,
        id,
    };
    let binding = materialized(path.clone(), id);
    write_page(
        root.path(),
        "article.md",
        &publication_page(id, "Old title", "old-slug", "old body"),
    )?;
    let fixture = PublicationFixture::new(root.path())?;
    let warm = fixture.builder.rebuild()?;
    assert_eq!(warm.by_path()[&path].rooted(), rooted_id);
    assert_eq!(
        fixture.harness.id_map.bindings()?.as_slice(),
        std::slice::from_ref(&binding),
    );
    fixture.assert_checkpoint(&rooted_id, "old-slug");
    let aliases = fixture.harness.registry.all();
    let previous = fixture.builder.current();
    fixture.clear();

    let failure = Arc::new(std::io::Error::other(
        "required singular capture read failed",
    ));
    *fixture.observations.singular_failure.lock().unwrap() = Some(Arc::clone(&failure));
    write_page(
        root.path(),
        "article.md",
        &publication_page(id, "New title", "new-slug", "new body"),
    )?;

    let ServiceError::Internal(error) = fixture.builder.rebuild().unwrap_err() else {
        panic!("expected the singular observation error");
    };
    let store = error
        .downcast_ref::<StoreError>()
        .expect("the store failure must propagate");
    assert_eq!(store.to_string(), failure.to_string());
    let cause = store
        .source()
        .and_then(|error| error.downcast_ref::<Arc<std::io::Error>>())
        .unwrap();
    assert!(Arc::ptr_eq(cause, &failure));
    assert!(Arc::ptr_eq(&fixture.builder.current(), &previous));
    fixture.assert_checkpoint(&rooted_id, "old-slug");
    assert_eq!(
        fixture.harness.id_map.bindings()?.as_slice(),
        std::slice::from_ref(&binding),
    );
    assert_eq!(fixture.harness.registry.all(), aliases);
    assert!(fixture.publications.snapshots.lock().unwrap().is_empty());
    fixture.assert_work(0);
    fixture.assert_observations();

    fixture.clear();
    let retried = fixture.builder.rebuild()?;
    let updated = &retried.by_path()[&path];
    fixture.assert_published(&retried);
    fixture.assert_observations();
    assert_eq!(fixture.harness.id_map.bindings()?, [binding]);
    assert_eq!(updated.rooted(), rooted_id);
    assert_eq!(updated.title, "New title");
    assert_eq!(updated.url().as_deref(), Some("/docs/new-slug"));
    assert_eq!(
        fixture.harness.registry.find(&docs_path("old-slug")),
        Some(rooted_id.clone())
    );
    fixture.assert_checkpoint(&rooted_id, "new-slug");
    fixture.close()
}

#[test]
fn direct_helper_identity_issues_are_persisted_before_immediate_ordered_append() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = identity_id(0x58);
    let anchor = docs_path("anchor.md");
    let first_copy = docs_path("copy-a.md");
    let second_copy = docs_path("copy-b.md");
    let paths = [&anchor, &first_copy, &second_copy];
    let scan_issue = IdentityIssue::PathSlugCollision(PathSlugCollision {
        root: RootName::PRIMARY,
        kept_path: anchor.path.clone(),
        loser_path: first_copy.path.clone(),
    });
    let first = duplicate_issue(RootName::PRIMARY, id, "anchor.md", "copy-a.md");
    let second = duplicate_issue(RootName::PRIMARY, id, "anchor.md", "copy-b.md");
    let scan = SourceScan {
        root: RootName::PRIMARY,
        drafts: paths
            .iter()
            .map(|path| Draft {
                file: ContentFile {
                    path: path.path.clone(),
                    raw_name: path.path.value(),
                },
                bytes: format!("---\nid: {id}\n---\n").into_bytes(),
                frontmatter: Frontmatter::empty(),
            })
            .collect(),
        folders: Vec::new(),
        assets: IndexSet::new(),
        urls: CanonicalUrlResult {
            by_page: IndexMap::new(),
            issues: Vec::new(),
        },
        commits: IndexMap::new(),
        issues: Vec::new(),
        complete: true,
        page_reads_complete: true,
        unread: IndexSet::new(),
    };
    let roots = HashSet::from([RootName::PRIMARY]);
    let witness = BindingWitness::for_tests(
        paths
            .iter()
            .map(|&path| {
                (
                    path.clone(),
                    Witness {
                        observed_id: Some(id),
                    },
                )
            })
            .collect(),
    );
    let resolver = |harness: &IndexHarness| {
        IndexIdentityAssignments::new(
            harness.id_map.clone(),
            harness.identity.clone(),
            Arc::new(FrontmatterPatcher::default()),
            Arc::new(|_| true),
        )
    };

    let log = Arc::new(Mutex::new(IdentityLog {
        check_committed_issues: true,
        ..IdentityLog::default()
    }));
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            decorate_id_map: Some(record_id_map(&log)),
            ..IndexHarnessOptions::default()
        },
    )?;
    let mut raised = vec![scan_issue.clone()];
    let resolved = resolver(&harness).resolve_identities(
        std::slice::from_ref(&scan),
        &witness,
        &roots,
        &roots,
        &mut raised,
        false,
    )?;
    assert_eq!(raised, [scan_issue.clone(), first.clone(), second.clone()]);
    assert_eq!(harness.id_map.issues()?, [first.clone(), second.clone()]);
    assert_eq!(
        resolved.keys().collect::<HashSet<_>>(),
        HashSet::from(paths)
    );
    assert_eq!(resolved[&anchor].id, id);
    assert_ne!(resolved[&first_copy].id, id);
    assert_ne!(resolved[&second_copy].id, id);
    assert_ne!(resolved[&first_copy].id, resolved[&second_copy].id);
    {
        let log = log.lock().unwrap();
        assert_eq!(
            log.durable_issues,
            [vec![first.clone()], vec![first.clone(), second.clone()]]
        );
        assert_eq!(
            log.events,
            [
                IdentityEvent::Bound(anchor.clone()),
                IdentityEvent::Bound(first_copy.clone()),
                IdentityEvent::Recorded(first.clone()),
                IdentityEvent::Bound(second_copy.clone()),
                IdentityEvent::Recorded(second),
            ]
        );
    }
    harness.close()?;

    // Each failed SQL write must leave exactly the previously committed prefix in the caller's accumulator.
    // This exposes the append timing without instrumenting a Vec while it is exclusively borrowed.
    for (refused, prior) in [(&first_copy, None), (&second_copy, Some(&first))] {
        let harness = IndexHarness::new(root.path())?;
        let db = rusqlite::Connection::open(harness.data_dir().join("plainbase.db"))?;
        db.execute_batch(&format!(
            "CREATE TRIGGER refuse_issue BEFORE INSERT ON identity_issue
             WHEN NEW.other_path = '{}' BEGIN SELECT RAISE(ABORT, 'issue write refused'); END;",
            refused.path
        ))?;
        drop(db);
        let mut raised = vec![scan_issue.clone()];
        let error = resolver(&harness)
            .resolve_identities(
                std::slice::from_ref(&scan),
                &witness,
                &roots,
                &roots,
                &mut raised,
                false,
            )
            .unwrap_err();
        assert!(
            matches!(error, IdentityAssignmentError::Store(_)),
            "{error}"
        );
        assert!(
            std::iter::successors(Some(&error as &dyn Error), |error| (*error).source())
                .any(|error| error.to_string().contains("issue write refused"))
        );
        assert_eq!(
            raised.iter().collect::<Vec<_>>(),
            std::iter::once(&scan_issue)
                .chain(prior)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            harness.id_map.issues()?.iter().collect::<Vec<_>>(),
            prior.into_iter().collect::<Vec<_>>()
        );
        assert_eq!(
            harness.id_map.find(&second_copy)?.is_some(),
            prior.is_some()
        );
        harness.close()?;
    }

    // A refusal at the next bind leaves the earlier issue appended as well as committed.
    let log = Arc::new(Mutex::new(IdentityLog {
        refusal: Some((second_copy.clone(), anchor)),
        ..IdentityLog::default()
    }));
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            decorate_id_map: Some(record_id_map(&log)),
            ..IndexHarnessOptions::default()
        },
    )?;
    let mut raised = vec![scan_issue.clone()];
    let error = resolver(&harness)
        .resolve_identities(&[scan], &witness, &roots, &roots, &mut raised, false)
        .unwrap_err();
    assert!(
        matches!(error, IdentityAssignmentError::BindRefused(_)),
        "{error}"
    );
    assert_eq!(raised, [scan_issue, first.clone()]);
    assert_eq!(harness.id_map.issues()?, [first]);
    assert!(harness.id_map.find(&second_copy)?.is_none());
    harness.close()
}
