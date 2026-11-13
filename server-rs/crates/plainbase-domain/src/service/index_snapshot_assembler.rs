//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IndexSnapshotAssembler.kt`.

use std::sync::Arc;

use indexmap::IndexMap;

use crate::content::TreePath;
use crate::kt;
use crate::page::{IndexedPage, PageIndex, PageIndexError, PageIndexView, RootSection};
use crate::render::MarkdownRenderer;
use crate::root::{RootName, RootedPath};
use crate::service::{CitationFactory, Draft, Identity, SourceScan};

/// Builds a page renderer over one root's view of a snapshot: Kotlin's `(PageIndexView) -> MarkdownRenderer`.
///
/// The renderer may borrow the view it is given (the link resolver borrows its index), so it lives no longer than
/// that borrow; callers build one per render pass or per page.
pub type RendererFactory =
    Arc<dyn for<'v> Fn(&'v dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'v> + Send + Sync>;

/// Why [`IndexSnapshotAssembler::assemble`] could not build a snapshot. Every variant marks a broken builder.
// hazard 11: Kotlin throws both. `PageIndex`'s checks become `Err` for the reason its constructor gives, and the two
// `getValue` misses (IndexSnapshotAssembler.kt:30, :67) for the same one: they run only on the full rebuild
// (IndexBuilder.kt:242). RebuildScheduler.kt:84-89, WritePipeline.kt:234-269 (create) and
// GuardedMutatingFacade.kt:561-567 (asset) contain the throw and keep serving; the admin rescan
// (GuardedMutatingFacade.kt:621) lets it out to the edge.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SnapshotAssemblyError {
    #[error(transparent)]
    Index(#[from] PageIndexError),
    /// Kotlin `Map.getValue`'s `NoSuchElementException`, whose message names the key as Kotlin prints it.
    #[error("Key {0} is missing in the map.")]
    MissingKey(String),
}

/// Builds a render-complete snapshot from materialized scans and resolved identities.
pub struct IndexSnapshotAssembler {
    renderer_factory: RendererFactory,
    citations: CitationFactory,
}

impl std::fmt::Debug for IndexSnapshotAssembler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexSnapshotAssembler")
            .finish_non_exhaustive()
    }
}

impl IndexSnapshotAssembler {
    pub fn new(renderer_factory: RendererFactory, citations: CitationFactory) -> Self {
        IndexSnapshotAssembler {
            renderer_factory,
            citations,
        }
    }

    /// `roots` supplies the unique registered roots in publication order, including every scanned root.
    pub fn assemble(
        &self,
        scans: &[SourceScan],
        identities: &IndexMap<RootedPath, Identity>,
        roots: &[RootName],
        previous: &PageIndex,
    ) -> Result<PageIndex, SnapshotAssemblyError> {
        // Build the complete URL skeleton from resolved identities before rendering links between pages.
        let provisional_sections = scans
            .iter()
            .map(|scan| {
                let pages = scan
                    .drafts
                    .iter()
                    .map(|draft| {
                        let key = RootedPath {
                            root: scan.root.clone(),
                            path: draft.file.path.clone(),
                        };
                        let identity = identities.get(&key).ok_or_else(|| {
                            // hazard 13: Kotlin prints the data class `RootedPath` with its generated `toString`.
                            SnapshotAssemblyError::MissingKey(format!(
                                "RootedPath(root={}, path={})",
                                key.root, key.path
                            ))
                        })?;
                        Ok(Arc::new(self.provisional_page(scan, draft, identity)?))
                    })
                    .collect::<Result<Vec<_>, SnapshotAssemblyError>>()?;
                Ok(RootSection {
                    root: scan.root.clone(),
                    pages,
                    folders: scan.folders.clone(),
                    assets: scan.assets.clone(),
                })
            })
            .collect::<Result<Vec<_>, SnapshotAssemblyError>>()?;
        let provisional = PageIndex::new(provisional_sections.clone())?;
        let scanned: Vec<RootSection> = scans
            .iter()
            .zip(provisional_sections)
            .map(|(scan, section)| {
                let view = provisional.view(&scan.root);
                let renderer = (self.renderer_factory)(&*view);
                let pages = section
                    .pages
                    .iter()
                    .zip(&scan.drafts)
                    .map(|(page, draft)| {
                        let rendered = renderer.render(&page.path, &draft.bytes);
                        let title = draft
                            .frontmatter
                            .scalar("title")
                            .map(str::to_owned)
                            .or_else(|| {
                                rendered
                                    .headings
                                    .iter()
                                    .find(|heading| heading.level == 1)
                                    .map(|heading| heading.text.clone())
                            })
                            .unwrap_or_else(|| stem(&page.path).to_owned());
                        Arc::new(IndexedPage {
                            title,
                            html: rendered.html,
                            headings: rendered.headings,
                            links: rendered.links,
                            sections: rendered.sections,
                            ..(**page).clone()
                        })
                    })
                    .collect();
                RootSection { pages, ..section }
            })
            .collect();

        // Carry only when a root has no scanned section; even an incomplete scan takes precedence.
        // Scanned and carried roots are disjoint, so their rooted page ids cannot collide.
        let sections = roots
            .iter()
            .filter_map(|root| {
                scanned
                    .iter()
                    .find(|section| section.root == *root)
                    .or_else(|| {
                        previous
                            .sections()
                            .iter()
                            .find(|section| section.root == *root)
                    })
                    .cloned()
            })
            .collect();

        Ok(PageIndex::new(sections)?)
    }

    /// The URL-complete, render-empty skeleton page for one draft.
    fn provisional_page(
        &self,
        scan: &SourceScan,
        draft: &Draft,
        identity: &Identity,
    ) -> Result<IndexedPage, SnapshotAssemblyError> {
        let assignment = scan
            .urls
            .by_page
            .get(&draft.file.path)
            .ok_or_else(|| SnapshotAssemblyError::MissingKey(draft.file.path.value()))?;
        Ok(IndexedPage {
            id: identity.id,
            root: scan.root.clone(),
            path: draft.file.path.clone(),
            slug: assignment.slug.clone(),
            url_path: assignment.url_path.clone(),
            title: stem(&draft.file.path).to_owned(),
            frontmatter: draft.frontmatter.clone(),
            materialized: identity.materialized,
            // Keep the served payload derived from the same read as frontmatter and the hash.
            // Kotlin `String(bytes, Charsets.UTF_8)`: the JDK's replacing decoder, as `decodeToString`.
            markdown: kt::decode_to_string(&draft.bytes),
            content_hash: self.citations.content_hash(&draft.bytes),
            commit: scan
                .commits
                .get(&draft.file.path)
                .map(|commit| commit.sha.clone()),
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        })
    }
}

/// Kotlin `name.removeSuffix(".md")`.
fn stem(path: &TreePath) -> &str {
    let name = path.name();
    name.strip_suffix(".md").unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use indexmap::IndexSet;

    use super::*;
    use crate::content::{ContentFile, ContentFolder};
    use crate::history::{Commit, CommitIdentity};
    use crate::model::{LinkOutcome, PageLink};
    use crate::page::{Frontmatter, FrontmatterValue, Heading, PageId, Scalar};
    use crate::render::{RenderedPage, RenderedSection};
    use crate::service::{CanonicalUrlBuilder, LinkContext, LinkResolver, PageInput};

    /// Every render, as (root of the view, page path, the outcome of the page's `z.md` link).
    type Renders = Arc<Mutex<Vec<(String, String, LinkOutcome)>>>;

    /// A renderer that BORROWS its view through the real link resolver, as the Markdown adapter does. It resolves one
    /// `z.md` link per page and turns each `# ` line into an H1.
    struct ResolvingRenderer<'v> {
        root: String,
        links: LinkResolver<'v>,
        renders: Renders,
    }

    impl MarkdownRenderer for ResolvingRenderer<'_> {
        fn render(&self, source_path: &TreePath, source: &[u8]) -> RenderedPage {
            let text = kt::decode_to_string(source);
            let headings = kt::lines(&text)
                .filter_map(|line| line.strip_prefix("# "))
                .map(|heading| Heading {
                    id: heading.to_owned(),
                    level: 1,
                    text: heading.to_owned(),
                    byte_start: None,
                    byte_end: None,
                })
                .collect();
            let outcome = self
                .links
                .resolve(source_path, "z.md", LinkContext::Ordinary);
            self.renders.lock().unwrap().push((
                self.root.clone(),
                source_path.value(),
                outcome.clone(),
            ));
            RenderedPage {
                html: format!("<p>{}</p>", source_path.value()),
                headings,
                links: vec![PageLink {
                    target: "z.md".to_owned(),
                    text: "target".to_owned(),
                    outcome,
                }],
                sections: vec![RenderedSection {
                    heading_id: None,
                    text,
                }],
                blocks: Vec::new(),
            }
        }

        fn render_fragment(&self, _: &TreePath, markdown: &str) -> String {
            markdown.to_owned()
        }
    }

    /// Pins the factory's higher-ranked signature on the closure, which inference alone does not give it.
    fn factory_of<F>(make: F) -> RendererFactory
    where
        F: for<'v> Fn(&'v dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'v>
            + Send
            + Sync
            + 'static,
    {
        Arc::new(make)
    }

    /// The assembler over a factory that records each view it is given by the asset URL the view builds, which names
    /// the view's root.
    fn assembler(renders: &Renders) -> IndexSnapshotAssembler {
        let renders = renders.clone();
        IndexSnapshotAssembler::new(
            factory_of(move |view| {
                Box::new(ResolvingRenderer {
                    root: view.asset_url(&path("x.png")),
                    links: LinkResolver::new(view),
                    renders: renders.clone(),
                })
            }),
            CitationFactory,
        )
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn id(n: u8) -> PageId {
        PageId::require(&format!("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b{n:02x}")).unwrap()
    }

    fn titled(title: &str) -> Frontmatter {
        let mut frontmatter = Frontmatter::empty();
        frontmatter.values.insert(
            "title".to_owned(),
            FrontmatterValue::Scalar(Scalar {
                value: title.to_owned(),
            }),
        );
        frontmatter
    }

    fn draft(raw: &str, bytes: &[u8], frontmatter: Frontmatter) -> Draft {
        Draft {
            file: ContentFile {
                path: path(raw),
                raw_name: path(raw).name().to_owned(),
            },
            bytes: bytes.to_vec(),
            frontmatter,
        }
    }

    fn commit(sha: &str) -> Commit {
        let who = CommitIdentity {
            name: "Ada".to_owned(),
            email: "ada@example.com".to_owned(),
        };
        Commit {
            sha: sha.to_owned(),
            author: who.clone(),
            committer: who,
            author_time: time::OffsetDateTime::UNIX_EPOCH,
            committer_time: time::OffsetDateTime::UNIX_EPOCH,
            message: "save".to_owned(),
        }
    }

    fn scan(root: RootName, drafts: Vec<Draft>) -> SourceScan {
        let inputs: Vec<PageInput> = drafts
            .iter()
            .map(|d| PageInput {
                path: d.file.path.clone(),
                raw_name: d.file.raw_name.clone(),
                slug_override: None,
            })
            .collect();
        let urls = CanonicalUrlBuilder::build(&root, &inputs, &[]);
        SourceScan {
            root,
            drafts,
            folders: vec![ContentFolder::new(path("guide"))],
            assets: IndexSet::from([path("img.png")]),
            urls,
            commits: IndexMap::new(),
            issues: Vec::new(),
            complete: true,
            page_reads_complete: true,
            unread: IndexSet::new(),
        }
    }

    /// One identity per draft, numbered in scan order; even numbers are materialized.
    fn identities(scans: &[SourceScan]) -> IndexMap<RootedPath, Identity> {
        scans
            .iter()
            .flat_map(|scan| {
                scan.drafts.iter().map(|draft| RootedPath {
                    root: scan.root.clone(),
                    path: draft.file.path.clone(),
                })
            })
            .zip(1u8..)
            .map(|(key, n)| {
                let identity = Identity {
                    id: id(n),
                    materialized: n % 2 == 0,
                };
                (key, identity)
            })
            .collect()
    }

    fn resolved(page: &str, url: &str) -> LinkOutcome {
        LinkOutcome::Page {
            page: path(page),
            url: url.to_owned(),
        }
    }

    // Not in the Kotlin suite. IndexSnapshotAssembler.kt:25-53: each root renders through its own URL-complete view,
    // with a renderer that borrows the view, and the single render's output is what the page keeps; the title falls
    // back from frontmatter to the first H1 to the file stem; the payload is the lossy decode of the read bytes.
    #[test]
    fn each_root_renders_from_its_own_url_complete_view_and_keeps_that_render() {
        let renders = Renders::default();
        let mut primary = scan(
            RootName::PRIMARY,
            vec![
                draft("a.md", b"# Alpha\n", titled("Scalar")),
                draft("z.md", b"# Zed\n", Frontmatter::empty()),
            ],
        );
        primary.commits.insert(path("z.md"), commit("abc123"));
        let other = scan(
            extra(),
            vec![
                draft("a.md", b"plain body\n", Frontmatter::empty()),
                draft("z.md", b"\xFFbad\n", Frontmatter::empty()),
            ],
        );
        let scans = vec![primary, other];

        let snapshot = assembler(&renders)
            .assemble(
                &scans,
                &identities(&scans),
                &[RootName::PRIMARY, extra()],
                &PageIndex::empty(),
            )
            .unwrap();

        let docs = "/assets/docs/x.png".to_owned();
        let more = "/assets/extra/x.png".to_owned();
        assert_eq!(
            *renders.lock().unwrap(),
            vec![
                (docs.clone(), "a.md".to_owned(), resolved("z.md", "/docs/z")),
                (docs, "z.md".to_owned(), resolved("z.md", "/docs/z")),
                (
                    more.clone(),
                    "a.md".to_owned(),
                    resolved("z.md", "/extra/z")
                ),
                (more, "z.md".to_owned(), resolved("z.md", "/extra/z")),
            ]
        );
        let page = |root: RootName, raw: &str| {
            Arc::clone(
                &snapshot.by_path()[&RootedPath {
                    root,
                    path: path(raw),
                }],
            )
        };
        let a = page(RootName::PRIMARY, "a.md");
        assert_eq!(a.title, "Scalar");
        assert_eq!(a.html, "<p>a.md</p>");
        assert_eq!(a.headings[0].text, "Alpha");
        assert_eq!(a.links[0].outcome, resolved("z.md", "/docs/z"));
        assert_eq!(a.sections[0].text, "# Alpha\n");
        assert_eq!(a.id, id(1));
        assert!(!a.materialized);
        assert_eq!(a.slug, "a");
        assert_eq!(a.url_path, Some(path("a")));
        assert_eq!(a.frontmatter, titled("Scalar"));
        assert_eq!(a.markdown, "# Alpha\n");
        assert_eq!(a.content_hash, CitationFactory.content_hash(b"# Alpha\n"));
        assert_eq!(a.commit, None);
        let z = page(RootName::PRIMARY, "z.md");
        assert_eq!(z.title, "Zed");
        assert_eq!(z.commit.as_deref(), Some("abc123"));
        assert!(z.materialized);
        assert_eq!(page(extra(), "a.md").title, "a");
        // The JDK's lossy decode: one U+FFFD for the bad byte.
        assert_eq!(page(extra(), "z.md").markdown, "\u{FFFD}bad\n");
        let roots: Vec<RootName> = snapshot.sections().iter().map(|s| s.root.clone()).collect();
        assert_eq!(roots, [RootName::PRIMARY, extra()]);
        let section = &snapshot.sections()[0];
        assert_eq!(section.folders, vec![ContentFolder::new(path("guide"))]);
        assert_eq!(section.assets, IndexSet::from([path("img.png")]));
    }

    // Not in the Kotlin suite. IndexSnapshotAssembler.kt:55-60: a root with no scanned section carries the previous
    // snapshot's section, page instances and all; a scanned section wins even when its scan is incomplete and empty;
    // a root in neither is left out; sections follow `roots`, not scan order. The factory still runs for an empty scan.
    #[test]
    fn a_skipped_root_carries_its_previous_section_and_a_scan_always_wins() {
        let renders = Renders::default();
        let assembler = assembler(&renders);
        let first_scans = vec![
            scan(
                RootName::PRIMARY,
                vec![draft("old.md", b"# Old\n", Frontmatter::empty())],
            ),
            scan(
                extra(),
                vec![draft("kept.md", b"# Kept\n", Frontmatter::empty())],
            ),
        ];
        let previous = assembler
            .assemble(
                &first_scans,
                &identities(&first_scans),
                &[RootName::PRIMARY, extra()],
                &PageIndex::empty(),
            )
            .unwrap();
        renders.lock().unwrap().clear();

        let mut incomplete = scan(RootName::PRIMARY, Vec::new());
        incomplete.complete = false;
        let ghost = RootName::require("ghost").unwrap();
        let next = assembler
            .assemble(
                &[incomplete],
                &IndexMap::new(),
                &[extra(), ghost, RootName::PRIMARY],
                &previous,
            )
            .unwrap();

        let roots: Vec<RootName> = next.sections().iter().map(|s| s.root.clone()).collect();
        assert_eq!(roots, [extra(), RootName::PRIMARY]);
        assert!(next.sections()[1].pages.is_empty());
        assert!(Arc::ptr_eq(
            &next.sections()[0].pages[0],
            &previous.sections()[1].pages[0]
        ));
        assert!(renders.lock().unwrap().is_empty());
    }

    // Not in the Kotlin suite. IndexSnapshotAssembler.kt:30 and :67: a draft with no resolved identity, or no URL
    // assignment, is the stdlib `getValue` failure, returned as `Err` with its message, before anything renders.
    #[test]
    fn a_missing_identity_or_url_assignment_is_the_get_value_failure() {
        let renders = Renders::default();
        let scans = vec![scan(
            extra(),
            vec![draft("a.md", b"# A\n", Frontmatter::empty())],
        )];
        assert_eq!(
            assembler(&renders)
                .assemble(&scans, &IndexMap::new(), &[extra()], &PageIndex::empty())
                .unwrap_err()
                .to_string(),
            "Key RootedPath(root=extra, path=a.md) is missing in the map."
        );

        let mut unassigned = scans.clone();
        unassigned[0].urls.by_page.clear();
        let failure = assembler(&renders)
            .assemble(
                &unassigned,
                &identities(&unassigned),
                &[extra()],
                &PageIndex::empty(),
            )
            .unwrap_err();
        assert_eq!(
            failure,
            SnapshotAssemblyError::MissingKey("a.md".to_owned())
        );
        assert_eq!(failure.to_string(), "Key a.md is missing in the map.");
        assert!(renders.lock().unwrap().is_empty());
    }

    // Not in the Kotlin suite. IndexSnapshotAssembler.kt:36: a skeleton `PageIndex` refuses is returned as its `Err`.
    #[test]
    fn a_skeleton_the_page_index_refuses_is_returned_as_its_error() {
        let renders = Renders::default();
        let scans = vec![
            scan(extra(), vec![draft("a.md", b"# A\n", Frontmatter::empty())]),
            scan(extra(), vec![draft("b.md", b"# B\n", Frontmatter::empty())]),
        ];
        assert_eq!(
            assembler(&renders)
                .assemble(&scans, &identities(&scans), &[extra()], &PageIndex::empty())
                .unwrap_err(),
            SnapshotAssemblyError::Index(PageIndexError::DuplicateRootSection)
        );
        assert!(renders.lock().unwrap().is_empty());
    }
}
