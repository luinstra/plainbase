//! Port of `server/src/test/kotlin/com/plainbase/frameworks/config/RootRankStabilityTest.kt`.

use std::error::Error;
use std::sync::Arc;

use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::root::{RootRegistry, RootedPageId};
use plainbase_domain::service::IndexBuilderSource;
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, local_root, write_page};

#[test]
fn d_a_newcomer_sharing_an_incumbents_frontmatter_id_is_not_a_contest_both_roots_keep_the_id_per_root_identity_c5()
-> Result<(), Box<dyn Error + Send + Sync>> {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
    let relative_path = "guides/doc.md";
    let page = format!("---\nid: {id}\ntitle: Doc\n---\n\n# Doc\n");

    let docs_dir = tempfile::tempdir()?;
    let incumbent_dir = tempfile::tempdir()?;
    let newcomer_dir = tempfile::tempdir()?;
    write_page(incumbent_dir.path(), relative_path, &page)?;
    write_page(newcomer_dir.path(), relative_path, &page)?;

    let docs = local_root("docs", docs_dir.path(), true)?;
    let incumbent = local_root("incumbent", incumbent_dir.path(), true)?;
    let newcomer = local_root("newcomer", newcomer_dir.path(), true)?;
    let incumbent_name = incumbent.name.clone();
    let newcomer_name = newcomer.name.clone();
    let registry = Arc::new(RootRegistry::of(vec![docs, incumbent, newcomer])?);
    let sources = registry
        .roots()
        .iter()
        .map(|root| {
            let path = root
                .local_path()
                .ok_or("rank fixture requires local roots")?;
            let store = LocalContentStore::new(path.to_owned())?.with_root_name(root.name.clone());
            Ok(IndexBuilderSource::new(
                root.clone(),
                Arc::new(store),
                Arc::new(NoOpHistoryProvider),
            ))
        })
        .collect::<Result<Vec<_>, Box<dyn Error + Send + Sync>>>()?;
    let harness = IndexHarness::with_options(
        docs_dir.path(),
        IndexHarnessOptions {
            root_registry: Some(registry),
            sources: Some(sources),
            ..IndexHarnessOptions::default()
        },
    )?;
    let snapshot = harness.builder.rebuild()?;

    // Each root owns its own permalink, even when both pages declare the same id.
    let expected_path = TreePath::require(relative_path)?;
    for root in [&incumbent_name, &newcomer_name] {
        let rooted = RootedPageId {
            root: root.clone(),
            id,
        };
        assert_eq!(
            snapshot.page_at(&rooted).map(|page| &page.path),
            Some(&expected_path),
            "{root} should keep the shared page id"
        );
    }

    // Rank still governs the order in which the index presents the roots' sections.
    let roots: Vec<_> = snapshot
        .sections()
        .iter()
        .map(|section| &section.root)
        .filter(|&root| root == &incumbent_name || root == &newcomer_name)
        .collect();
    assert_eq!(roots, [&incumbent_name, &newcomer_name]);
    harness.close()
}
