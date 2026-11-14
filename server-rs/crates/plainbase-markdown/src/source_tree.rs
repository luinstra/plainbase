//! Markdown parsed into a tree of blocks with exact source byte ranges.

use plainbase_domain::{kt, render::SourceBlockKind};
use pulldown_cmark::{BrokenLink, CowStr, Event, LinkType, Options, Parser, Tag};
use std::collections::HashMap;

use std::ops::Range;

/// Classification used by source-span and text collectors; parser details remain on each node.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Document,
    Paragraph {
        synthetic: bool,
    },
    Heading(u8),
    Blockquote,
    List,
    Item,
    Code {
        fenced: bool,
    },
    HtmlBlock,
    Table,
    TableRow,
    TableCell,
    ThematicBreak,
    Subscript,
    Inline,
    Link {
        image: bool,
        ty: LinkType,
        dest: String,
        label: String,
    },
    Text(String),
    CodeSpan,
    Html,
    SoftBreak,
    HardBreak,
    Task,
}

impl NodeKind {
    /// A source-bearing block, before list-paragraph filtering.
    #[must_use]
    pub fn block_kind(&self) -> Option<SourceBlockKind> {
        Some(match self {
            Self::Heading(_) => SourceBlockKind::Heading,
            Self::Paragraph { .. } => SourceBlockKind::Paragraph,
            Self::Blockquote => SourceBlockKind::Blockquote,
            Self::List => SourceBlockKind::List,
            Self::Item => SourceBlockKind::ListItem,
            Self::Code { .. } => SourceBlockKind::Code,
            Self::HtmlBlock => SourceBlockKind::HtmlBlock,
            Self::Table => SourceBlockKind::Table,
            Self::ThematicBreak => SourceBlockKind::ThematicBreak,
            _ => return None,
        })
    }

    fn is_block(&self) -> bool {
        matches!(
            self,
            NodeKind::Paragraph { .. }
                | NodeKind::Heading(_)
                | NodeKind::Blockquote
                | NodeKind::List
                | NodeKind::Item
                | NodeKind::Code { .. }
                | NodeKind::HtmlBlock
                | NodeKind::Table
                | NodeKind::ThematicBreak
        )
    }
}

/// An arena node whose children and parent are node indices in its owning tree.
#[derive(Debug, Clone)]
pub struct SourceNode {
    pub kind: NodeKind,
    pub range: Range<usize>,
    pub children: Vec<usize>,
    pub parent: usize,
    /// Owned start/code/HTML/task metadata for rendering after the parse buffer is released.
    pub event: Option<Event<'static>>,
}

/// One body parse shared by source mapping, rendering, headings, links and search text.
#[derive(Debug)]
pub struct SourceTree<'a> {
    pub source: &'a str,
    pub nodes: Vec<SourceNode>,
    /// Reference definitions: normalized label lookup to the definition's source span.
    defs: HashMap<String, Range<usize>>,
    def_spans: Vec<Range<usize>>,
    /// Bracket bytes of undefined references that flexmark's text collection omits.
    drop: std::collections::HashSet<usize>,
    index: SourceIndex,
    facts: Vec<NodeFacts>,
    definition_targets: HashMap<usize, String>,
    /// Flexmark's collected text for multi-line code spans, whose continuation lines lose their container
    /// prefixes.
    continued: HashMap<usize, String>,
}

#[derive(Debug, Clone, Default)]
struct NodeFacts {
    block_range: Range<usize>,
    has_heading: bool,
    quote_depth: usize,
    quote_end: usize,
}

/// A blockquote or list item, with the source columns its continuation lines consume.
#[derive(Debug, Clone, Copy, Default)]
struct Prefix {
    quote: bool,
    /// Start of the physical line holding the container's marker.
    line: usize,
    /// Byte position and column where its content begins on that line.
    content: (usize, usize),
    /// Columns of indentation a list item's continuation lines need.
    width: usize,
}

/// Sparse source indexes avoid rescanning shared container prefixes and suffixes.
#[derive(Debug)]
struct SourceIndex {
    eols: Vec<usize>,
    quotes: Vec<usize>,
    brackets: Vec<usize>,
    blanks: Vec<Range<usize>>,
    whitespace: Vec<Range<usize>>,
}

impl SourceIndex {
    fn new(src: &str) -> Self {
        let mut index = Self {
            eols: vec![],
            quotes: vec![],
            brackets: vec![],
            blanks: vec![],
            whitespace: vec![],
        };
        for (i, b) in src.bytes().enumerate() {
            if is_eol(b) {
                index.eols.push(i);
            }
            if b == b'>' {
                index.quotes.push(i);
            }
            if b == b'[' {
                index.brackets.push(i);
            }
            for (runs, matches) in [
                (&mut index.blanks, matches!(b, b' ' | b'\t')),
                (
                    &mut index.whitespace,
                    matches!(b, b' ' | b'\t' | b'\r' | b'\n'),
                ),
            ] {
                if matches {
                    if let Some(last) = runs.last_mut().filter(|r| r.end == i) {
                        last.end += 1;
                    } else {
                        runs.push(i..i + 1);
                    }
                }
            }
        }
        index
    }

    fn line_start(&self, pos: usize) -> usize {
        let i = self.eols.partition_point(|&eol| eol < pos);
        i.checked_sub(1).map_or(0, |i| self.eols[i] + 1)
    }

    fn past_eol(&self, src: &str, pos: usize) -> usize {
        let b = src.as_bytes();
        if pos > 0 && is_eol(b[pos - 1]) {
            return pos + usize::from(b[pos - 1] == b'\r' && b.get(pos) == Some(&b'\n'));
        }
        let i = self.eols.partition_point(|&eol| eol < pos);
        self.eols.get(i).map_or(b.len(), |&end| {
            end + 1 + usize::from(b[end] == b'\r' && b.get(end + 1) == Some(&b'\n'))
        })
    }

    fn skip(runs: &[Range<usize>], pos: usize, end: usize) -> usize {
        let i = runs.partition_point(|r| r.end <= pos);
        runs.get(i)
            .filter(|r| r.start <= pos)
            .map_or(pos, |r| r.end.min(end))
    }

    fn skip_blanks(&self, pos: usize, end: usize) -> usize {
        Self::skip(&self.blanks, pos, end)
    }

    fn trim_end_ws(&self, start: usize, end: usize) -> usize {
        let i = self.whitespace.partition_point(|r| r.start < end);
        i.checked_sub(1)
            .map(|i| &self.whitespace[i])
            .filter(|r| r.end >= end)
            .map_or(end, |r| r.start.max(start))
    }
}

impl<'a> SourceTree<'a> {
    /// Collects heading, link or body text from this same parse.
    #[must_use]
    pub fn collect_text(&self, id: usize) -> Option<String> {
        self.nodes.get(id)?;
        Some(Collector::collect(self, id))
    }

    /// Body-relative UTF-8 bytes; the page renderer adds the detected body start once.
    /// List paragraphs are not attributed because their list item owns the rendered element.
    #[must_use]
    pub fn block_range(&self, id: usize) -> Option<Range<usize>> {
        let node = self.nodes.get(id)?;
        node.kind.block_kind()?;
        if matches!(node.kind, NodeKind::Paragraph { .. })
            && self.nodes[node.parent].kind == NodeKind::Item
        {
            return None;
        }
        let range = self.facts[id].block_range.clone();
        (range.start < range.end).then_some(range)
    }

    /// Occurrence bytes, including the empty second label of a collapsed reference.
    #[must_use]
    pub fn link_range(&self, id: usize) -> Option<Range<usize>> {
        let node = self.nodes.get(id)?;
        let NodeKind::Link { ty, .. } = node.kind else {
            return None;
        };
        // An undefined reference is literal text; routing it would report a phantom broken link.
        if self.is_undefined_ref(id) {
            return None;
        }
        let mut range = node.range.clone();
        // The parser stops before `[]`, but clients select the complete reference occurrence.
        if ty == LinkType::Collapsed && self.source[range.end..].starts_with("[]") {
            range.end += 2;
        }
        Some(range)
    }

    /// The destination exactly as authored, so the resolver sees escapes and entities unchanged.
    #[must_use]
    pub fn raw_target(&self, id: usize) -> Option<String> {
        self.link_range(id)?;
        Some(raw_target(self, id))
    }

    /// A heading node opens a new slice at any depth. Its own text stays outside the body slice.
    /// Containers without headings are collected whole, avoiding duplicate text in ancestors.
    pub fn sections(&self) -> Vec<SourceSection> {
        let mut collector = SectionCollector {
            tree: self,
            sections: Vec::new(),
            chunks: Vec::new(),
            open: None,
        };
        collector.descend(0);
        collector.close();
        collector.sections
    }

    /// Parses a body only: frontmatter detection belongs to the page renderer.
    pub fn parse(src: &'a str) -> SourceTree<'a> {
        let mut opts = Options::empty();
        opts.insert(Options::ENABLE_TABLES);
        opts.insert(Options::ENABLE_STRIKETHROUGH);
        opts.insert(Options::ENABLE_TASKLISTS);
        // With subscript on, `~x~` is Subscript and only `~~x~~` is Strikethrough (flexmark's rule).
        opts.insert(Options::ENABLE_SUBSCRIPT);
        // Undefined references stay literal text (returning a link here would change the parse). Their spans are
        // recorded so the text layer can drop the brackets the way flexmark's undefined LinkRef node does.
        let broken = std::cell::RefCell::new(vec![]);
        let mut cb = |b: BrokenLink<'_>| {
            broken.borrow_mut().push((b.span, b.link_type));
            None::<(CowStr<'_>, CowStr<'_>)>
        };
        // pulldown-cmark mis-handles a lone CR line ending in places (fence lines, setext underlines). Parse a copy
        // with each lone CR replaced by LF: a 1-byte for 1-byte swap, so every offset still indexes `src`.
        let norm: String = src
            .char_indices()
            .map(|(i, c)| {
                if c == '\r' && src.as_bytes().get(i + 1) != Some(&b'\n') {
                    '\n'
                } else {
                    c
                }
            })
            .collect();
        let parser = Parser::new_with_broken_link_callback(&norm, opts, Some(&mut cb));
        let mut t = SourceTree {
            source: src,
            nodes: vec![SourceNode {
                kind: NodeKind::Document,
                range: 0..src.len(),
                children: vec![],
                parent: 0,
                event: None,
            }],
            defs: HashMap::new(),
            def_spans: vec![],
            drop: Default::default(),
            index: SourceIndex::new(src),
            facts: vec![],
            definition_targets: HashMap::new(),
            continued: HashMap::new(),
        };
        let mut stack = vec![0usize];
        let mut atx = None;
        // Whether each open tag is an inline image or emphasis, whose text flexmark parses again inside an
        // undefined reference's literal text, and the starts of the open ones.
        let mut scopes = vec![];
        let mut scope_starts = vec![];
        // Text inside such a tag, with the innermost one's start.
        let mut scoped_texts: Vec<(Range<usize>, usize)> = vec![];
        let mut iter = parser.into_offset_iter();
        for (ev, r) in iter.by_ref() {
            let top = stack.last().copied().unwrap_or(0);
            match ev {
                Event::Start(tag) => {
                    let scope = matches!(
                        tag,
                        Tag::Emphasis
                            | Tag::Strong
                            | Tag::Strikethrough
                            | Tag::Image {
                                link_type: LinkType::Inline,
                                ..
                            }
                    );
                    scopes.push(scope);
                    if scope {
                        scope_starts.push(r.start);
                    }
                    let k = match &tag {
                        Tag::Paragraph => NodeKind::Paragraph { synthetic: false },
                        Tag::Heading { level, .. } => {
                            atx = atx_text_range(src, r.clone());
                            NodeKind::Heading(*level as u8)
                        }
                        Tag::BlockQuote(_) => NodeKind::Blockquote,
                        Tag::CodeBlock(kind) => NodeKind::Code {
                            fenced: matches!(kind, pulldown_cmark::CodeBlockKind::Fenced(_)),
                        },
                        Tag::HtmlBlock => NodeKind::HtmlBlock,
                        Tag::List(_) => NodeKind::List,
                        Tag::Item => NodeKind::Item,
                        Tag::Table(_) => NodeKind::Table,
                        Tag::TableHead | Tag::TableRow => NodeKind::TableRow,
                        Tag::TableCell => NodeKind::TableCell,
                        Tag::Subscript => NodeKind::Subscript,
                        Tag::Link {
                            link_type,
                            dest_url,
                            id,
                            ..
                        } => NodeKind::Link {
                            image: false,
                            ty: *link_type,
                            dest: dest_url.to_string(),
                            label: id.to_string(),
                        },
                        Tag::Image {
                            link_type,
                            dest_url,
                            id,
                            ..
                        } => NodeKind::Link {
                            image: true,
                            ty: *link_type,
                            dest: dest_url.to_string(),
                            label: id.to_string(),
                        },
                        _ => NodeKind::Inline,
                    };
                    let id = t.push(top, k, r);
                    t.nodes[id].event = Some(Event::Start(tag.into_static()));
                    stack.push(id);
                }
                Event::End(tag) => {
                    if matches!(tag, pulldown_cmark::TagEnd::Heading(_)) {
                        atx = None;
                    }
                    if scopes.pop() == Some(true) {
                        scope_starts.pop();
                    }
                    stack.pop();
                }
                Event::Text(s) => {
                    let mut r = r;
                    // verbatim text is re-read from the original so a lone CR stays a CR
                    let text = if *s == norm[r.clone()] {
                        // ATX heading text excludes trailing blanks and a closing sequence after a tab,
                        // which pulldown-cmark keeps
                        if let Some(atx) = &atx {
                            r = r.start.clamp(atx.start, atx.end)..r.end.clamp(atx.start, atx.end);
                        }
                        src[r.clone()].to_string()
                    } else {
                        s.to_string()
                    };
                    if let Some(&scope) = scope_starts.last() {
                        scoped_texts.push((r.clone(), scope));
                    }
                    t.push(top, NodeKind::Text(text), r);
                }
                Event::Code(value) => {
                    // pulldown-cmark extends a final ATX code span over the trailing blanks
                    let r = r.start..atx.as_ref().map_or(r.end, |atx| r.end.min(atx.end));
                    let id = t.push(top, NodeKind::CodeSpan, r);
                    t.nodes[id].event = Some(Event::Code(value.into_static()));
                }
                event @ (Event::Html(_) | Event::InlineHtml(_)) => {
                    let id = t.push(top, NodeKind::Html, r);
                    t.nodes[id].event = Some(event.into_static());
                }
                Event::SoftBreak => {
                    t.push(top, NodeKind::SoftBreak, r);
                }
                Event::HardBreak => {
                    t.push(top, NodeKind::HardBreak, r);
                }
                Event::Rule => {
                    t.push(top, NodeKind::ThematicBreak, r);
                }
                Event::TaskListMarker(checked) => {
                    let id = t.push(top, NodeKind::Task, r);
                    t.nodes[id].event = Some(Event::TaskListMarker(checked));
                }
                _ => {
                    t.push(top, NodeKind::Inline, r);
                }
            }
        }
        let refs = iter.reference_definitions();
        for node in &t.nodes {
            if let NodeKind::Link { label, .. } = &node.kind
                && let Some(span) = refs.get(label).map(|d| d.span.clone())
            {
                t.defs.insert(label.clone(), span);
            }
        }
        t.def_spans = refs.iter().map(|(_, d)| d.span.clone()).collect();
        t.def_spans.sort_by_key(|r| r.start);
        for span in &t.def_spans {
            let def = &src[span.clone()];
            let b = def.as_bytes();
            let mut i = 1;
            while i < b.len() && b[i] != b']' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            let line_start = t.index.line_start(span.start);
            let first = t.index.quotes.partition_point(|&q| q < line_start);
            let last = t.index.quotes.partition_point(|&q| q < span.start);
            t.definition_targets.insert(
                span.start,
                scan_destination(&def[i + 2..], false, last - first),
            );
        }
        drop(iter);
        let mut link_starts: Vec<usize> = t
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Link { image: false, .. }))
            .map(|n| n.range.start)
            .collect();
        link_starts.sort_unstable();
        let mut broken = broken.into_inner();
        broken.sort_by_key(|(span, _)| (span.start, std::cmp::Reverse(span.end)));
        // Flexmark keeps an undefined full reference's text literal, so references nested in it keep their
        // brackets, unless an inline image or emphasis within that text holds them.
        let mut literal = 0..0;
        for (span, ty) in broken {
            if span.end <= literal.end {
                let text = scoped_texts.partition_point(|(text, _)| text.start <= span.start);
                let scope = text
                    .checked_sub(1)
                    .map(|i| &scoped_texts[i])
                    .filter(|(text, _)| span.start < text.end)
                    .map(|&(_, scope)| scope);
                if !scope.is_some_and(|scope| scope > literal.start) {
                    continue;
                }
            }
            // A failed `[foo][bar]` whose `[bar]...` became a real link stays literal in flexmark too. A link
            // that encloses the reference does not: its text decides that through the collector.
            let inner = link_starts.partition_point(|&start| start <= span.start);
            if link_starts
                .get(inner)
                .is_some_and(|&start| start < span.end)
            {
                continue;
            }
            if ty == LinkType::Reference && span.end > literal.end {
                literal = span.clone();
            }
            // an undefined image reference also drops its `!`
            let open = span.start..span.start + 1 + usize::from(src.as_bytes()[span.start] == b'!');
            match ty {
                // undefined `[x][y]` collects as `x`: drop `[`, and `][y]`
                LinkType::Reference => {
                    let bracket = t.index.brackets.partition_point(|&p| p < span.end);
                    if let Some(&p) = bracket.checked_sub(1).map(|i| &t.index.brackets[i]) {
                        t.drop.extend(open);
                        t.drop.extend(p - 1..span.end);
                    }
                }
                LinkType::Shortcut => {
                    t.drop.extend(open);
                    t.drop.insert(span.end - 1);
                }
                // the reported span of an undefined `[x][]` stops before the `[]`
                LinkType::Collapsed if src[span.end..].starts_with("[]") => {
                    t.drop.extend(open);
                    t.drop.extend([span.end - 1, span.end, span.end + 1]);
                }
                _ => {}
            }
        }
        t.drop_blank_bracket_pairs();
        t.wrap_tight_items();
        t.prepare_facts();
        t
    }

    /// flexmark collects an undefined `[ ]` (blank label) as nothing; pulldown-cmark never reports it as a reference.
    fn drop_blank_bracket_pairs(&mut self) {
        let b = self.source.as_bytes();
        let mut found = vec![];
        for n in self.nodes.iter() {
            let kids: Vec<&SourceNode> = n.children.iter().map(|&k| &self.nodes[k]).collect();
            for (i, k) in kids.iter().enumerate() {
                if !matches!(&k.kind, NodeKind::Text(s) if s == "[") {
                    continue;
                }
                let mut j = i + 1;
                if matches!(kids.get(j), Some(m) if matches!(&m.kind, NodeKind::Text(s) if !s.is_empty() && s.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))))
                {
                    j += 1;
                }
                let Some(close) = kids.get(j) else { continue };
                let contiguous = kids[i..=j]
                    .windows(2)
                    .all(|w| w[0].range.end == w[1].range.start);
                if matches!(&close.kind, NodeKind::Text(s) if s == "]")
                    && contiguous
                    && !matches!(b.get(close.range.end), Some(b'(' | b'['))
                {
                    found.push(k.range.start..close.range.end);
                }
            }
        }
        for r in found {
            self.drop.extend(r);
        }
    }

    fn push(&mut self, parent: usize, kind: NodeKind, range: Range<usize>) -> usize {
        let id = self.nodes.len();
        self.nodes.push(SourceNode {
            kind,
            range,
            children: vec![],
            parent,
            event: None,
        });
        self.nodes[parent].children.push(id);
        id
    }

    /// pulldown-cmark omits the paragraph inside a tight list item; flexmark keeps it. Wrap runs of inline children.
    fn wrap_tight_items(&mut self) {
        for item in 0..self.nodes.len() {
            if self.nodes[item].kind != NodeKind::Item {
                continue;
            }
            let kids = std::mem::take(&mut self.nodes[item].children);
            let mut out = vec![];
            let mut run: Vec<usize> = vec![];
            let flush = |run: &mut Vec<usize>, out: &mut Vec<usize>, n: &mut Vec<SourceNode>| {
                if run.is_empty() {
                    return;
                }
                let (Some(&first), Some(&last)) = (run.first(), run.last()) else {
                    return;
                };
                let r = n[first].range.start..n[last].range.end;
                let id = n.len();
                for &c in run.iter() {
                    n[c].parent = id;
                }
                n.push(SourceNode {
                    kind: NodeKind::Paragraph { synthetic: true },
                    range: r,
                    children: std::mem::take(run),
                    parent: item,
                    event: None,
                });
                out.push(id);
                run.clear();
            };
            for c in kids {
                // flexmark has no paragraph for an item holding only a task marker
                if self.nodes[c].kind == NodeKind::Task && run.is_empty() {
                    out.push(c);
                    continue;
                }
                if self.nodes[c].kind.is_block() {
                    flush(&mut run, &mut out, &mut self.nodes);
                    out.push(c);
                } else {
                    run.push(c);
                }
            }
            flush(&mut run, &mut out, &mut self.nodes);
            self.nodes[item].children = out;
        }
    }

    /// Whether a reference definition starts in the half-open UTF-8 byte range.
    #[must_use]
    pub fn has_definition_start_in(&self, range: Range<usize>) -> bool {
        let first = self
            .def_spans
            .partition_point(|span| span.start < range.start);
        self.def_spans
            .get(first)
            .is_some_and(|span| span.start < range.end)
    }

    #[must_use]
    pub fn is_defined_ref(&self, id: usize) -> bool {
        matches!(
            self.nodes.get(id).map(|n| &n.kind),
            Some(NodeKind::Link {
                ty: LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut,
                ..
            })
        )
    }

    /// Whether flexmark's text collection omits this source byte, an undefined reference bracket.
    #[must_use]
    pub fn omits(&self, offset: usize) -> bool {
        self.drop.contains(&offset)
    }

    /// Source span of the reference definition a link label resolved to.
    #[must_use]
    pub fn definition_span(&self, label: &str) -> Option<Range<usize>> {
        self.defs.get(label).cloned()
    }

    /// Start of the physical line holding `pos`.
    #[must_use]
    pub fn line_start(&self, pos: usize) -> usize {
        self.index.line_start(pos)
    }

    #[must_use]
    pub fn is_undefined_ref(&self, id: usize) -> bool {
        matches!(
            self.nodes.get(id).map(|n| &n.kind),
            Some(NodeKind::Link {
                ty: LinkType::ReferenceUnknown
                    | LinkType::CollapsedUnknown
                    | LinkType::ShortcutUnknown,
                ..
            })
        )
    }

    pub fn preorder(&self) -> Vec<usize> {
        let mut out = vec![];
        let mut stack = vec![0usize];
        while let Some(id) = stack.pop() {
            out.push(id);
            for &c in self.nodes[id].children.iter().rev() {
                stack.push(c);
            }
        }
        out
    }

    /// Block starts follow flexmark's column model of container prefixes: a tab that a prefix consumes
    /// only partly stays in the block, so the block starts at that tab.
    fn prepare_facts(&mut self) {
        let order = self.preorder();
        let n = self.nodes.len();
        self.facts = vec![NodeFacts::default(); n];
        let src = self.source;
        let mut prefixes = vec![Prefix::default(); n];
        let mut depths = vec![0; n];
        let mut starts = vec![0; n];
        let mut containers: Vec<usize> = vec![];
        for &id in &order {
            let node = &self.nodes[id];
            let parent = node.parent;
            containers.truncate(depths[parent]);
            depths[id] = depths[parent];
            self.facts[id].quote_depth = self.facts[parent].quote_depth;
            self.facts[id].quote_end = if id == 0 {
                src.len()
            } else {
                self.facts[parent].quote_end
            };
            match node.kind {
                NodeKind::Blockquote
                | NodeKind::Item
                | NodeKind::List
                | NodeKind::ThematicBreak
                | NodeKind::HtmlBlock => {
                    // A nested list's range can start at the line ending or quote marker before a partly
                    // consumed tab, ahead of its marker line.
                    let first =
                        SourceIndex::skip(&self.index.whitespace, node.range.start, node.range.end);
                    let line = self.index.line_start(first);
                    let at = match containers.last() {
                        Some(&container) if prefixes[container].line == line => {
                            prefixes[container].content
                        }
                        _ => continuation(src.as_bytes(), line, &containers, &prefixes),
                    };
                    starts[id] =
                        if matches!(node.kind, NodeKind::ThematicBreak | NodeKind::HtmlBlock) {
                            at.0.min(first)
                        } else {
                            advance(src.as_bytes(), at, usize::MAX).0
                        };
                    let prefix = match node.kind {
                        NodeKind::Blockquote => {
                            self.facts[id].quote_depth += 1;
                            self.facts[id].quote_end = self.facts[id].quote_end.min(node.range.end);
                            Some((true, quote_marker(src.as_bytes(), at).unwrap_or(at), 0))
                        }
                        NodeKind::Item => {
                            let (content, width) = item_marker(src.as_bytes(), at);
                            Some((false, content, width))
                        }
                        _ => None,
                    };
                    if let Some((quote, content, width)) = prefix {
                        prefixes[id] = Prefix {
                            quote,
                            line,
                            content,
                            width,
                        };
                        containers.push(id);
                        depths[id] += 1;
                    }
                }
                NodeKind::CodeSpan => {
                    let raw = &src[node.range.clone()];
                    if raw.contains(['\r', '\n']) {
                        let ticks = raw.len() - raw.trim_start_matches('`').len();
                        let span = node.range.start + ticks..node.range.end - ticks;
                        let text = paragraph_text(src, span, &containers, &prefixes);
                        self.continued.insert(id, text);
                    }
                }
                _ => {}
            }
        }
        let mut definitions_by_line = HashMap::new();
        for span in &self.def_spans {
            definitions_by_line.insert(self.index.past_eol(self.source, span.end), span.start);
        }
        for &id in order.iter().rev() {
            self.facts[id].has_heading = self.nodes[id].children.iter().any(|&child| {
                matches!(self.nodes[child].kind, NodeKind::Heading(_))
                    || self.facts[child].has_heading
            });
            self.facts[id].block_range =
                adjusted_block_range(self, id, starts[id], &definitions_by_line);
        }
    }
}

struct Collector<'t, 'a> {
    t: &'t SourceTree<'a>,
    out: String,
    in_link: usize,
    /// Link depths saved on entering each open node that `reparses_link_text`.
    scopes: Vec<usize>,
}

/// Plain text between headings; `heading` is the opening heading's node identity.
/// Empty heading slices are retained, while an empty preamble is omitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSection {
    pub heading: Option<usize>,
    pub text: String,
}

struct SectionCollector<'t, 'a> {
    tree: &'t SourceTree<'a>,
    sections: Vec<SourceSection>,
    chunks: Vec<String>,
    open: Option<usize>,
}

impl SectionCollector<'_, '_> {
    fn close(&mut self) {
        let text = self.chunks.join("\n");
        if self.open.is_some() || !text.is_empty() {
            self.sections.push(SourceSection {
                heading: self.open,
                text,
            });
        }
        self.chunks.clear();
    }

    fn descend(&mut self, id: usize) {
        let mut stack: Vec<_> = self.tree.nodes[id].children.iter().rev().copied().collect();
        while let Some(child) = stack.pop() {
            if matches!(self.tree.nodes[child].kind, NodeKind::Heading(_)) {
                self.close();
                self.open = Some(child);
            } else if self.tree.facts[child].has_heading {
                stack.extend(self.tree.nodes[child].children.iter().rev().copied());
            } else {
                let text = Collector::collect(self.tree, child);
                // Search text follows the JVM whitespace set: file separators trim, NEL stays.
                let text = kt::trim_end(&text);
                // A block without text, such as a thematic break, is dropped rather than joined as noise.
                if !text.is_empty() {
                    self.chunks.push(text.to_owned());
                }
            }
        }
    }
}

impl Collector<'_, '_> {
    fn collect(t: &SourceTree, id: usize) -> String {
        let mut c = Collector {
            t,
            out: String::new(),
            in_link: 0,
            scopes: Vec::new(),
        };
        c.visit(id);
        c.out.replace('\0', "\u{FFFD}")
    }

    fn visit(&mut self, id: usize) {
        let mut stack = vec![(id, false)];
        while let Some((id, exiting)) = stack.pop() {
            let n = &self.t.nodes[id];
            if exiting {
                if n.kind == NodeKind::Subscript {
                    self.out.push('~');
                } else {
                    if reparses_link_text(n) {
                        self.in_link = self.scopes.pop().unwrap_or_default();
                    } else if matches!(n.kind, NodeKind::Link { .. }) {
                        self.in_link -= 1;
                    }
                    if matches!(n.kind, NodeKind::Paragraph { .. })
                        && trailing_blank_line(self.t, id)
                    {
                        self.out.push('\n');
                    }
                    // flexmark ends every table row with an EOL unless the text already ends with one
                    if n.kind == NodeKind::TableRow
                        && !self.out.is_empty()
                        && !self.out.ends_with(['\n', '\r'])
                    {
                        self.out.push('\n');
                    }
                }
                continue;
            }
            if n.kind.is_block() && !self.out.is_empty() {
                self.out.push('\n');
            }
            match &n.kind {
                NodeKind::Text(s) => {
                    // flexmark parses an undefined `[x]` or `[x][]` as a LinkRef node whose text is `x`: drop the
                    // bracket bytes. Only verbatim text nodes are filtered (positions are source offsets).
                    let start = n.range.start;
                    let verbatim = self.t.source[n.range.clone()] == **s;
                    let in_code = matches!(self.t.nodes[n.parent].kind, NodeKind::Code { .. });
                    if in_code {
                        // pulldown-cmark drops the CR of a CRLF inside code blocks; flexmark keeps the source EOL
                        if s.starts_with('\n')
                            && n.range.start > 0
                            && self.t.source.as_bytes()[n.range.start - 1] == b'\r'
                        {
                            self.out.push('\r');
                        }
                        self.out.push_str(s);
                    } else if self.in_link == 0 && verbatim && !self.t.drop.is_empty() {
                        for (i, ch) in s.char_indices() {
                            if !self.t.drop.contains(&(start + i)) {
                                self.out.push(ch);
                            }
                        }
                    } else {
                        self.out.push_str(s);
                    }
                }
                NodeKind::CodeSpan => {
                    if let Some(text) = self.t.continued.get(&id) {
                        self.out.push_str(text);
                    } else {
                        let raw = &self.t.source[n.range.clone()];
                        let ticks = raw.len() - raw.trim_start_matches('`').len();
                        self.out.push_str(&raw[ticks..raw.len() - ticks]);
                    }
                }
                NodeKind::SoftBreak => {
                    let start = self.t.source[..n.range.start].trim_end_matches('\t').len();
                    self.out.push_str(&self.t.source[start..n.range.end]);
                }
                // Break syntax and skipped container content do not belong to collected text.
                NodeKind::HardBreak => {
                    let end = n.range.end;
                    self.out.push_str(&self.t.source[end - 1..end]);
                }
                // flexmark's AutoLink and MailLink carry no child text nodes, so they contribute nothing.
                NodeKind::Html
                | NodeKind::Task
                | NodeKind::Link {
                    ty: LinkType::Autolink | LinkType::Email,
                    ..
                } => {}
                // flexmark's strikethrough needs `~~`; a single-tilde pair stays literal text
                NodeKind::Subscript => {
                    self.out.push('~');
                    stack.push((id, true));
                    stack.extend(n.children.iter().rev().map(|&c| (c, false)));
                }
                _ => {
                    match n.kind {
                        _ if reparses_link_text(n) => {
                            self.scopes.push(std::mem::take(&mut self.in_link));
                        }
                        // inside link or image-reference text flexmark keeps `[x]` as plain text
                        NodeKind::Link { .. } => self.in_link += 1,
                        // flexmark keeps a blank cell's first source character; a padded cell has none
                        NodeKind::TableCell if n.children.is_empty() => {
                            self.out
                                .extend(self.t.source[n.range.clone()].chars().next());
                        }
                        _ => {}
                    }
                    stack.push((id, true));
                    stack.extend(n.children.iter().rev().map(|&c| (c, false)));
                }
            }
        }
    }
}

/// Flexmark turns only a link's direct undefined references back into text: an inline image or emphasis inside
/// the link parses its own text again.
fn reparses_link_text(n: &SourceNode) -> bool {
    match &n.kind {
        NodeKind::Link {
            image: true,
            ty: LinkType::Inline,
            ..
        } => true,
        NodeKind::Inline => matches!(
            n.event,
            Some(Event::Start(
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough
            ))
        ),
        _ => false,
    }
}

/// ATX syntax trims source blanks and closing hashes, without trimming spaces inside inline code or references.
fn atx_text_range(src: &str, r: Range<usize>) -> Option<Range<usize>> {
    if src.as_bytes()[r.start] != b'#' {
        return None;
    }
    let mut start = r.start;
    while start < r.end && src.as_bytes()[start] == b'#' {
        start += 1;
    }
    if start - r.start > 6
        || start < r.end && !matches!(src.as_bytes()[start], b' ' | b'\t' | b'\r' | b'\n')
    {
        return None;
    }
    start = skip_blanks(src, start, r.end);
    let mut end = trim_end_ws(src, start, r.end);
    let hashes = src[start..end].trim_end_matches('#').len() + start;
    if hashes < end && (hashes == start || matches!(src.as_bytes()[hashes - 1], b' ' | b'\t')) {
        end = trim_end_ws(src, start, hashes);
    }
    Some(start..end)
}

fn is_eol(b: u8) -> bool {
    b == b'\n' || b == b'\r'
}

/// flexmark's Paragraph.trailingBlankLine, approximated from source: the next line holds only blanks and `>` markers.
fn trailing_blank_line(t: &SourceTree, id: usize) -> bool {
    let b = t.source.as_bytes();
    let start = t.index.past_eol(t.source, t.nodes[id].range.end);
    if start >= b.len() || start == t.nodes[id].range.end && !(start > 0 && is_eol(b[start - 1])) {
        return false;
    }
    if start >= t.facts[id].quote_end {
        return false;
    }
    let mut i = start;
    while i < b.len() && !is_eol(b[i]) {
        if !matches!(b[i], b' ' | b'\t' | b'>') {
            return false;
        }
        i += 1;
    }
    i < b.len()
}

fn skip_blanks(src: &str, mut i: usize, end: usize) -> usize {
    let b = src.as_bytes();
    while i < end && matches!(b[i], b' ' | b'\t') {
        i += 1;
    }
    i
}

fn trim_end_ws(src: &str, start: usize, mut end: usize) -> usize {
    let b = src.as_bytes();
    while end > start && matches!(b[end - 1], b' ' | b'\t' | b'\r' | b'\n') {
        end -= 1;
    }
    end
}

/// The position and column after the open containers' prefixes on a line, outermost first.
fn continuation(
    src: &[u8],
    line: usize,
    containers: &[usize],
    prefixes: &[Prefix],
) -> (usize, usize) {
    let mut at = (line, 0);
    for &container in containers {
        let prefix = &prefixes[container];
        let next = if prefix.quote {
            quote_marker(src, at)
        } else {
            let target = at.1 + prefix.width;
            Some(advance(src, at, target)).filter(|&(_, column)| column == target)
        };
        // A lazy continuation line keeps the rest as paragraph text.
        let Some(next) = next else { break };
        at = next;
    }
    at
}

/// Consumes blank columns up to `target`, leaving a partly consumed tab in place.
fn advance(src: &[u8], (mut pos, mut column): (usize, usize), target: usize) -> (usize, usize) {
    while column < target {
        match src.get(pos) {
            Some(b' ') => {
                pos += 1;
                column += 1;
            }
            Some(b'\t') => {
                let stop = (column / 4 + 1) * 4;
                if stop > target {
                    return (pos, target);
                }
                pos += 1;
                column = stop;
            }
            _ => break,
        }
    }
    (pos, column)
}

/// Up to three columns of indentation, `>`, then one optional column of space.
fn quote_marker(src: &[u8], at: (usize, usize)) -> Option<(usize, usize)> {
    let (pos, column) = advance(src, at, at.1 + 3);
    (src.get(pos) == Some(&b'>')).then(|| advance(src, (pos + 1, column + 1), column + 2))
}

/// A list item's content start and the indentation its continuation lines need.
fn item_marker(src: &[u8], at: (usize, usize)) -> ((usize, usize), usize) {
    let (pos, column) = advance(src, at, usize::MAX);
    let digits = src
        .get(pos..)
        .unwrap_or_default()
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let marker = ((pos + digits + 1).min(src.len()), column + digits + 1);
    let content = advance(src, marker, usize::MAX);
    // A blank first line or indented code leaves the content one column after the marker.
    if matches!(src.get(content.0), None | Some(b'\r' | b'\n')) || content.1 - marker.1 > 4 {
        (advance(src, marker, marker.1 + 1), marker.1 + 1 - at.1)
    } else {
        (content, content.1 - at.1)
    }
}

/// Source text as flexmark's paragraph content holds it: each continuation line loses its container
/// prefixes and keeps its remaining indentation, with tabs expanded to spaces.
fn paragraph_text(
    src: &str,
    span: Range<usize>,
    containers: &[usize],
    prefixes: &[Prefix],
) -> String {
    let mut value = String::new();
    let mut start = span.start;
    loop {
        let end = src[start..span.end]
            .find(['\r', '\n'])
            .map_or(span.end, |i| start + i);
        value.push_str(&src[start..end]);
        if end == span.end {
            return value;
        }
        let next = span
            .end
            .min(end + if src[end..].starts_with("\r\n") { 2 } else { 1 });
        value.push_str(&src[end..next]);
        let at = continuation(src.as_bytes(), next, containers, prefixes);
        let content = advance(src.as_bytes(), at, usize::MAX);
        value.extend(std::iter::repeat_n(' ', content.1 - at.1));
        start = content.0.min(span.end);
    }
}

fn has_closing_fence(tree: &SourceTree<'_>, id: usize) -> bool {
    let node = &tree.nodes[id];
    let text = &tree.source[node.range.clone()];
    let body = text.trim_end_matches(['\r', '\n']);
    let Some(last_start) = body.rfind(['\r', '\n']).map(|i| node.range.start + i + 1) else {
        return false;
    };
    // A real closer is outside every code-content event. Let the parser decide indentation and
    // nested container prefixes, rather than mistaking an indented fence in the content for a closer.
    node.children
        .iter()
        .all(|&child| tree.nodes[child].range.end <= last_start)
}

fn trim_one_eol(src: &str, start: usize, mut end: usize) -> usize {
    let b = src.as_bytes();
    if end > start && b[end - 1] == b'\n' {
        end -= 1;
    }
    if end > start && b[end - 1] == b'\r' {
        end -= 1;
    }
    end
}

/// The project-owned span convention (flexmark's): the parser's range, adjusted per block kind.
fn adjusted_block_range(
    t: &SourceTree,
    id: usize,
    start: usize,
    definitions_by_line: &HashMap<usize, usize>,
) -> Range<usize> {
    let n = &t.nodes[id];
    let r = n.range.clone();
    let src = t.source;
    match n.kind {
        NodeKind::Heading(_) => {
            // pulldown starts a setext heading at a reference definition that precedes it in the same paragraph
            let mut start = r.start;
            let first = t.def_spans.partition_point(|d| d.start < start);
            for d in &t.def_spans[first..] {
                if d.start == start {
                    start = d.end;
                    start = SourceIndex::skip(&t.index.whitespace, start, r.end);
                } else {
                    break;
                }
            }
            // an empty ATX heading keeps its trailing blanks (`## ` spans 3 bytes)
            let end = if n.children.is_empty() {
                trim_one_eol(src, start, r.end)
            } else {
                t.index.trim_end_ws(start, r.end)
            };
            start..end
        }
        // flexmark starts these after the container prefixes (extra indentation included) and keeps trailing
        // blanks
        NodeKind::ThematicBreak => start..trim_one_eol(src, r.start, r.end),
        NodeKind::HtmlBlock => start..r.end,
        // a closed fence ends before its EOL; an unclosed one runs to the end of its content, EOL included
        NodeKind::Code { fenced: true } => {
            r.start..if has_closing_fence(t, id) {
                t.index.trim_end_ws(r.start, r.end)
            } else {
                r.end
            }
        }
        NodeKind::Code { fenced: false } => {
            let line_start = t.index.line_start(r.start);
            // The walk back to the physical line start never escapes the enclosing blockquote or list item.
            let p = &t.nodes[n.parent].range;
            let container = if n.parent == 0 {
                0
            } else {
                t.index.skip_blanks(p.start, p.end)
            };
            line_start.max(container)..r.end
        }
        // a blockquote ends with its last child (a heading child leaves the EOL out) unless trailing blank `>`
        // lines follow, which flexmark keeps
        NodeKind::Blockquote => {
            let last_end = n
                .children
                .last()
                .map_or(r.end, |&last| t.facts[last].block_range.end);
            let quote = t.index.quotes.partition_point(|&q| q < last_end.min(r.end));
            r.start..if t.index.quotes.get(quote).is_some_and(|&q| q < r.end) {
                r.end
            } else {
                last_end
            }
        }
        NodeKind::List | NodeKind::Item => {
            // flexmark starts at the marker and ends with its last child; trailing blank lines are not included
            let mut end = match n.children.last() {
                Some(&last) => t.facts[last].block_range.end,
                None => t.index.trim_end_ws(start, r.end),
            };
            // a reference definition is a child block in flexmark but has no event in pulldown-cmark
            if n.kind == NodeKind::Item {
                let last = t.def_spans.partition_point(|d| d.end <= r.end);
                if let Some(d) = last.checked_sub(1).map(|i| &t.def_spans[i])
                    && d.start >= r.start
                {
                    end = end.max(t.index.past_eol(src, d.end));
                }
            }
            start..end
        }
        NodeKind::Paragraph { synthetic: false }
            if t.nodes[n.parent].kind == NodeKind::Blockquote =>
        {
            let line_start = t.index.line_start(r.start);
            let after_definition = definitions_by_line
                .get(&line_start)
                .is_some_and(|&start| start >= t.nodes[n.parent].range.start);
            if after_definition {
                line_start..r.end
            } else {
                r
            }
        }
        // flexmark keeps a tight item's paragraph, ending after the EOL of its last line
        NodeKind::Paragraph { synthetic: true } => r.start..t.index.past_eol(src, r.end),
        _ => r,
    }
}

/// flexmark's link `url`: the destination exactly as written (no unescaping), read back from source.
fn raw_target(t: &SourceTree, id: usize) -> String {
    let n = &t.nodes[id];
    let NodeKind::Link {
        ty,
        dest,
        label,
        image,
    } = &n.kind
    else {
        return String::new();
    };
    let src = t.source;
    match ty {
        LinkType::Autolink => dest.clone(),
        // A mail autolink carries only the address; its link is `mailto:`, so the scheme check sees that scheme.
        LinkType::Email => format!("mailto:{dest}"),
        LinkType::Inline => {
            let text_end = n
                .children
                .iter()
                .map(|&c| t.nodes[c].range.end)
                .max()
                .unwrap_or(n.range.start + if *image { 2 } else { 1 });
            let Some(tail) = src.get(text_end..n.range.end) else {
                return String::new();
            };
            let Some(close) = tail.find("](") else {
                return String::new();
            };
            scan_destination(&tail[close + 2..], true, t.facts[id].quote_depth)
        }
        _ => match t.defs.get(label) {
            Some(span) => t
                .definition_targets
                .get(&span.start)
                .cloned()
                .unwrap_or_default(),
            None => String::new(),
        },
    }
}

fn scan_destination(mut s: &str, inline: bool, quotes: usize) -> String {
    loop {
        s = s.trim_start_matches([' ', '\t']);
        let Some(rest) = s
            .strip_prefix("\r\n")
            .or_else(|| s.strip_prefix(['\r', '\n']))
        else {
            break;
        };
        s = rest;
        for _ in 0..quotes {
            s = s.trim_start_matches([' ', '\t']);
            let Some(rest) = s.strip_prefix('>') else {
                break;
            };
            s = rest;
        }
    }
    let b = s.as_bytes();
    if b.first() == Some(&b'<') {
        let mut i = 1;
        while i < b.len() && b[i] != b'>' {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        return s[1..i.min(b.len())].to_string();
    }
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' | b'\r' | b'\n' => break,
            b'\\' => i += 1,
            b'(' => depth += 1,
            b')' if inline && depth == 0 => break,
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    s[..i.min(b.len())].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    fn hex(s: &str) -> String {
        s.bytes().map(|b| format!("{b:02x}")).collect()
    }

    fn unhex(s: &str) -> String {
        let bytes: Vec<u8> = s
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let text = std::str::from_utf8(pair).unwrap();
                u8::from_str_radix(text, 16).unwrap()
            })
            .collect();
        String::from_utf8(bytes).unwrap()
    }

    fn snapshot(tree: &SourceTree<'_>) -> String {
        let mut out = String::new();
        let mut headings = HashMap::new();
        for id in tree.preorder() {
            let node = &tree.nodes[id];
            if let Some(range) = tree.block_range(id) {
                writeln!(
                    out,
                    "B\t{:?}\t{}\t{}",
                    node.kind.block_kind().unwrap(),
                    range.start,
                    range.end
                )
                .unwrap();
            }
            if let NodeKind::Heading(level) = node.kind {
                headings.insert(id, headings.len());
                let range = tree.block_range(id).unwrap();
                writeln!(
                    out,
                    "H\t{level}\t{}\t{}\t{}",
                    range.start,
                    range.end,
                    hex(&tree.collect_text(id).unwrap())
                )
                .unwrap();
            }
            if let NodeKind::Link { image, .. } = node.kind
                && let Some(range) = tree.link_range(id)
            {
                writeln!(
                    out,
                    "L\t{image}\t{}\t{}\t{}\t{}",
                    range.start,
                    range.end,
                    hex(&tree.raw_target(id).unwrap()),
                    hex(&tree.collect_text(id).unwrap())
                )
                .unwrap();
            }
        }
        for section in tree.sections() {
            let heading = section
                .heading
                .map(|id| headings[&id].to_string())
                .unwrap_or_else(|| "-".to_owned());
            writeln!(out, "S\t{heading}\t{}", hex(&section.text)).unwrap();
        }
        out
    }

    fn oracle_corpus() -> &'static str {
        concat!(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/source-tree/oracle-0.tsv"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/source-tree/oracle-1.tsv"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/source-tree/oracle-2.tsv"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/source-tree/oracle-3.tsv"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/source-tree/oracle-4.tsv"
            )),
        )
    }

    fn ruled_snapshot(fields: &[&str]) -> String {
        static CORRECTIONS: std::sync::OnceLock<HashMap<&str, Vec<&str>>> =
            std::sync::OnceLock::new();
        let corrected = CORRECTIONS.get_or_init(|| {
            concat!(
                include_str!("../tests/fixtures/source-tree/corrected-text.tsv"),
                include_str!("../tests/fixtures/source-tree/pulldown-departures.tsv"),
            )
            .lines()
            .filter(|row| !row.starts_with('#'))
            .map(|row| {
                let fields: Vec<_> = row.split('\t').collect();
                (fields[0], fields)
            })
            .collect()
        });
        if let Some(correction) = corrected.get(fields[0]) {
            assert_eq!(correction[1], fields[1], "{} input", fields[0]);
            assert_eq!(correction[3], fields[2], "{} flexmark value", fields[0]);
            unhex(correction[2])
        } else {
            unhex(fields[2])
        }
    }

    fn assert_oracle_case(name: &str) {
        static CASES: std::sync::OnceLock<HashMap<&str, Vec<&str>>> = std::sync::OnceLock::new();
        let fields = &CASES.get_or_init(|| {
            oracle_corpus()
                .lines()
                .filter(|row| !row.starts_with('#'))
                .map(|row| {
                    let fields: Vec<_> = row.split('\t').collect();
                    (fields[0], fields)
                })
                .collect()
        })[name];
        let source = unhex(fields[1]);
        assert_eq!(
            snapshot(&SourceTree::parse(&source)),
            ruled_snapshot(fields),
            "{name}"
        );
    }

    macro_rules! source_syntax_case {
        ($test:ident, $case:literal) => {
            #[test]
            fn $test() {
                assert_oracle_case(concat!("source-syntax:", $case));
            }
        };
    }

    source_syntax_case!(source_syntax_atx_tab, "atx-tab");
    source_syntax_case!(source_syntax_atx_close_tab, "atx-close-tab");
    source_syntax_case!(source_syntax_atx_code_tab, "atx-code-tab");
    source_syntax_case!(source_syntax_atx_space_tab, "atx-space-tab");
    source_syntax_case!(source_syntax_atx_quote_tab, "atx-quote-tab");
    source_syntax_case!(source_syntax_atx_item_tab, "atx-item-tab");
    source_syntax_case!(source_syntax_list_rule, "list-rule");
    source_syntax_case!(source_syntax_list_html, "list-html");
    source_syntax_case!(source_syntax_ordered_rule, "ordered-rule");
    source_syntax_case!(source_syntax_ordered_html, "ordered-html");
    source_syntax_case!(source_syntax_quote_rule, "quote-rule");
    source_syntax_case!(source_syntax_quote_html, "quote-html");
    source_syntax_case!(source_syntax_fence_blanks, "fence-blanks");
    source_syntax_case!(source_syntax_quote_fence_blanks, "quote-fence-blanks");
    source_syntax_case!(source_syntax_list_fence_blanks, "list-fence-blanks");
    source_syntax_case!(source_syntax_quote_ref_paragraph, "quote-ref-paragraph");
    source_syntax_case!(source_syntax_quote_ref_title, "quote-ref-title");
    source_syntax_case!(source_syntax_quote_ref_crlf, "quote-ref-crlf");
    source_syntax_case!(source_syntax_nul_heading, "nul-heading");
    source_syntax_case!(source_syntax_nul_code_span, "nul-code-span");
    source_syntax_case!(source_syntax_nul_code_block, "nul-code-block");
    source_syntax_case!(source_syntax_blank_space, "blank-space");
    source_syntax_case!(source_syntax_blank_tab, "blank-tab");
    source_syntax_case!(source_syntax_blank_ideographic, "blank-ideographic");
    source_syntax_case!(source_syntax_blank_control, "blank-control");
    source_syntax_case!(source_syntax_trailing_quote, "trailing-quote");
    source_syntax_case!(source_syntax_trailing_nested, "trailing-nested");
    source_syntax_case!(source_syntax_soft_tab, "soft-tab");
    source_syntax_case!(source_syntax_cr_fence, "cr-fence");
    source_syntax_case!(source_syntax_cr_setext, "cr-setext");

    source_syntax_case!(source_syntax_atx_ref_tab, "atx-ref-tab");

    source_syntax_case!(source_syntax_atx_leading_tabs, "atx-leading-tabs");

    source_syntax_case!(source_syntax_atx_quote_close_tab, "atx-quote-close-tab");

    source_syntax_case!(source_syntax_atx_quote_code_tab, "atx-quote-code-tab");

    source_syntax_case!(source_syntax_atx_quote_space_tab, "atx-quote-space-tab");

    source_syntax_case!(source_syntax_atx_item_close_tab, "atx-item-close-tab");

    source_syntax_case!(source_syntax_atx_item_code_tab, "atx-item-code-tab");

    source_syntax_case!(source_syntax_atx_item_space_tab, "atx-item-space-tab");

    source_syntax_case!(source_syntax_atx_escaped_hash, "atx-escaped-hash");

    source_syntax_case!(source_syntax_setext_hash_prefix, "setext-hash-prefix");
    source_syntax_case!(source_syntax_setext_seven_hashes, "setext-seven-hashes");

    fn assert_source_syntax_cases(cases: &[&str]) {
        for case in cases {
            assert_oracle_case(&format!("source-syntax:{case}"));
        }
    }

    #[test]
    fn tab_indented_nested_lists_start_at_their_marker() {
        assert_source_syntax_cases(&["list-sub-tab", "list-sub-tab-crlf", "list-sub-tab-blank"]);
    }

    #[test]
    fn blocks_after_a_partly_consumed_tab_start_where_flexmark_starts_them() {
        assert_source_syntax_cases(&[
            "quote-tab-list",
            "quote-tab-list-title-cr",
            "quote-tab-comment",
            "quote-tab-div",
            "quote-tab-rule",
            "item-tab-html",
            "item-space-tab-html",
            "quote-item-tab-html",
            "nested-tab-rule-cr",
        ]);
    }

    #[test]
    fn undefined_references_drop_their_brackets_inside_an_image_or_emphasis_within_link_text() {
        assert_source_syntax_cases(&[
            "link-image-undefined",
            "link-image-nested",
            "link-image-blank",
            "link-emphasis-undefined",
            "image-ref-emphasis-undefined",
            "image-inside-undefined-ref",
            "emphasis-inside-undefined-ref",
        ]);
    }

    #[test]
    fn code_spans_across_lines_drop_container_prefixes_and_expand_indentation() {
        assert_source_syntax_cases(&[
            "quote-code-span",
            "list-code-span",
            "code-span-tab",
            "quote-code-span-indent",
        ]);
    }

    #[test]
    fn link_like_text_keeps_the_brackets_of_directly_nested_undefined_references() {
        assert_source_syntax_cases(&["image-ref-undefined", "undefined-ref-nested"]);
    }

    #[test]
    fn undefined_image_references_drop_their_opening_bracket() {
        assert_source_syntax_cases(&[
            "undefined-image-full",
            "undefined-image-collapsed",
            "undefined-image-shortcut",
            "undefined-image-heading",
        ]);
    }

    #[test]
    fn empty_table_cells_keep_their_first_source_character() {
        assert_source_syntax_cases(&["table-empty-cell"]);
    }

    #[test]
    fn hard_break_syntax_is_corrected_in_paragraphs_with_container_prefixes_or_indentation() {
        assert_source_syntax_cases(&[
            "quote-hard-break",
            "hard-break-indent",
            "quote-backslash-break",
            "list-backslash-break",
            "quote-hard-break-cr",
            "quote-backslash-break-lazy",
            "quote-leading-break",
            "backslash-break-delimiter",
            "backslash-break-split-tilde",
            "backslash-break-after-indent",
        ]);
    }

    #[test]
    fn unprefixed_crlf_hard_breaks_match_jvm_text() {
        let mut mismatches = Vec::new();
        let mut count = 0;
        for row in oracle_corpus().lines().filter(|row| {
            row.starts_with("source-syntax:break-unprefixed-crlf\t")
                || row.starts_with("source-syntax:break-unprefixed-backslash-crlf\t")
        }) {
            let fields: Vec<_> = row.split('\t').collect();
            let source = unhex(fields[1]);
            let actual = snapshot(&SourceTree::parse(&source));
            let expected = unhex(fields[2]);
            count += 1;
            if actual != expected {
                mismatches.push(format!(
                    "{}: actual {actual:?}, JVM {expected:?}",
                    fields[0]
                ));
            }
        }
        assert_eq!(count, 2);
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    #[test]
    fn hard_breaks_collect_only_their_last_source_character() {
        for row in oracle_corpus()
            .lines()
            .filter(|row| row.starts_with("source-syntax:break-"))
        {
            let fields: Vec<_> = row.split('\t').collect();
            let source = unhex(fields[1]);
            assert_eq!(
                snapshot(&SourceTree::parse(&source)),
                ruled_snapshot(&fields),
                "{}",
                fields[0]
            );
        }
    }

    fn collect_on_small_stack(source: String) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let tree = SourceTree::parse(&source);
                assert_eq!(tree.collect_text(0).as_deref(), Some("a"));
                assert_eq!(tree.sections()[0].text, "a");
                check_all_ranges(&tree);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn check_all_ranges(tree: &SourceTree<'_>) {
        for id in tree.preorder() {
            let node = &tree.nodes[id];
            let attributed = node.kind.block_kind().is_some()
                && !(matches!(node.kind, NodeKind::Paragraph { .. })
                    && tree.nodes[node.parent].kind == NodeKind::Item);
            let range = tree.block_range(id);
            assert_eq!(range.is_some(), attributed);
            if let Some(range) = range {
                assert!(range.start < range.end && range.end <= tree.source.len());
            }
            let _ = tree.link_range(id);
            let _ = tree.raw_target(id);
            let _ = tree.is_defined_ref(id);
            let _ = tree.is_undefined_ref(id);
        }
    }

    #[test]
    fn deeply_nested_lists_collect_on_a_two_mib_stack() {
        collect_on_small_stack(format!("{}a\n", "- ".repeat(25_000)));
    }

    fn within_two_seconds(work: impl FnOnce() + Send + 'static) {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                work();
                send.send(()).unwrap();
            })
            .unwrap();
        receive
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("whole-document work must finish within two seconds");
    }

    #[test]
    fn mixed_defined_and_broken_references_are_linear() {
        within_two_seconds(|| {
            let source = "[a](u) [x] ".repeat(40_000);
            let tree = SourceTree::parse(&source);
            assert_eq!(tree.collect_text(0).unwrap().len(), 159_999);
            assert_eq!(tree.sections()[0].text.len(), 159_999);
            check_all_ranges(&tree);
        });
    }

    #[test]
    fn nested_headings_and_trailing_blanks_are_linear() {
        within_two_seconds(|| {
            let source = format!("{}# a{}\n", ">".repeat(25_000), " ".repeat(25_000));
            let tree = SourceTree::parse(&source);
            assert_eq!(tree.sections().len(), 1);
            assert_eq!(tree.collect_text(0).as_deref(), Some("a"));
            check_all_ranges(&tree);
        });
    }

    #[test]
    fn many_definitions_and_blocks_are_linear() {
        within_two_seconds(|| {
            let mut source = String::new();
            for i in 0..15_000 {
                writeln!(source, "[r{i}]: /u\n\n# a\n\n- a\n\n> a\n").unwrap();
            }
            let tree = SourceTree::parse(&source);
            assert_eq!(tree.sections().len(), 15_000);
            check_all_ranges(&tree);
        });
    }

    #[test]
    fn deeply_quoted_links_and_shared_definitions_are_linear() {
        within_two_seconds(|| {
            let quotes = ">".repeat(50_000);
            let links = "[a](u) [r][r] ".repeat(20_000);
            for source in [
                format!("[r]: /u\n\n{quotes}{links}\n"),
                format!("{quotes}[r]: /u\n\n{links}\n"),
            ] {
                let tree = SourceTree::parse(&source);
                assert!(tree.collect_text(0).is_some());
                assert_eq!(tree.sections().len(), 1);
                let mut count = 0;
                for id in tree.preorder() {
                    if let Some(target) = tree.raw_target(id) {
                        let inline = matches!(
                            tree.nodes[id].kind,
                            NodeKind::Link {
                                ty: LinkType::Inline,
                                ..
                            }
                        );
                        assert_eq!(target, if inline { "u" } else { "/u" });
                        count += 1;
                    }
                }
                assert_eq!(count, 40_000);
                check_all_ranges(&tree);
            }
        });
    }

    #[test]
    fn many_heading_snapshots_are_linear() {
        within_two_seconds(|| {
            let source = "# a\n".repeat(60_000);
            assert_eq!(
                snapshot(&SourceTree::parse(&source)).lines().count(),
                180_000
            );
        });
    }

    #[test]
    fn deep_container_prefixes_are_linear() {
        within_two_seconds(|| {
            for (prefix, continuation) in [("> ", "> "), ("> - ", ">   ")] {
                let source = format!(
                    "{}a\n{}***\n\n<div>\n",
                    prefix.repeat(10_000),
                    continuation.repeat(10_000),
                );
                let tree = SourceTree::parse(&source);
                assert_eq!(slices(&tree, SourceBlockKind::ThematicBreak), ["***"]);
                assert_eq!(slices(&tree, SourceBlockKind::HtmlBlock), ["<div>\n"]);
                assert!(tree.collect_text(0).is_some());
                assert_eq!(tree.sections().len(), 1);
                check_all_ranges(&tree);
            }
        });
    }

    #[test]
    fn hard_breaks_and_code_spans_across_deep_container_prefixes_are_linear() {
        within_two_seconds(|| {
            let prefix = "> ".repeat(100);
            let source = format!("{prefix}a\\\n{prefix}  `b\n{prefix}c` d\n").repeat(2_000);
            let tree = SourceTree::parse(&source);
            let text = tree.collect_text(0).unwrap();
            assert_eq!(text.matches("a\nb\nc d").count(), 2_000);
            assert_eq!(tree.sections()[0].text, text);
            // Repeated breaks require no paragraph or container-prefix scan.
            let source = "a\\\n".repeat(50_000) + "b\n";
            let tree = SourceTree::parse(&source);
            assert_eq!(tree.collect_text(0).unwrap(), "a\n".repeat(50_000) + "b");
        });
    }

    #[test]
    fn numeric_reference_link_and_image_text_use_decoded_characters() {
        assert_oracle_case("numeric-reference:link");
        assert_oracle_case("numeric-reference:image");
    }

    #[test]
    fn deeply_nested_blockquotes_collect_on_a_two_mib_stack() {
        collect_on_small_stack(format!("{}a\n", ">".repeat(50_000)));
    }

    #[test]
    fn deeply_nested_emphasis_collects_on_a_two_mib_stack() {
        let emphasis = "*".repeat(30_000);
        collect_on_small_stack(format!("{emphasis}a{emphasis}\n"));
    }

    #[test]
    fn deeply_nested_headings_split_sections_on_a_two_mib_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let source = format!("{}# a\n", ">".repeat(5_000));
                let tree = SourceTree::parse(&source);
                assert_eq!(tree.collect_text(0).as_deref(), Some("a"));
                let sections = tree.sections();
                assert_eq!(sections.len(), 1);
                assert!(sections[0].heading.is_some());
                assert!(sections[0].text.is_empty());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn undefined_reference_collection_is_linear() {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let source = "[x] ".repeat(50_000);
            let tree = SourceTree::parse(&source);
            send.send(tree.collect_text(0).unwrap()).unwrap();
        });
        let text = receive
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("200 KB of undefined references must parse and collect within 2 seconds");
        assert_eq!(text.len(), 99_999);
        assert!(text.split(' ').eq(std::iter::repeat_n("x", 50_000)));
    }

    #[test]
    fn flexmark_spike_corpus_matches_spans_raw_targets_and_ruled_text() {
        let mut count = 0;
        for line in oracle_corpus()
            .split('\n')
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let fields: Vec<_> = line.split('\t').collect();
            let source = unhex(fields[1]);
            let tree = SourceTree::parse(&source);
            assert_eq!(snapshot(&tree), ruled_snapshot(&fields), "{}", fields[0]);
            count += 1;
        }
        assert_eq!(count, 2024);
    }

    #[test]
    fn code_spans_keep_raw_padding_and_embedded_eols() {
        assert_oracle_case("test:heading-code");
        assert_oracle_case("test:heading-code-multiline#crlf");
    }

    #[test]
    fn soft_and_hard_breaks_keep_their_source_eol_semantics() {
        assert_oracle_case("test:setext-soft#cr");
        assert_oracle_case("test:setext-hard#crlf");
        assert_oracle_case("test:setext-backslash#mixed");
    }

    #[test]
    fn undefined_references_drop_brackets_without_creating_routes() {
        assert_oracle_case("test:heading-undefined-ref");
        assert_oracle_case("test:link-image-alt");
        assert_oracle_case("test:link-nested");
    }

    #[test]
    fn entities_nul_html_and_autolinks_keep_the_collector_rules() {
        assert_oracle_case("test:heading-entities");
        assert_oracle_case("test:heading-nul");
        assert_oracle_case("test:heading-html");
        assert_oracle_case("test:heading-autolink");
    }

    #[test]
    fn raw_link_targets_preserve_escapes_entities_and_empty_destinations() {
        assert_oracle_case("rust:raw-inline-targets");
        assert_oracle_case("test:link-ref-escapes");
        assert_oracle_case("test:link-autolinks");
    }

    #[test]
    fn raw_destinations_skip_only_enclosing_continuation_prefixes() {
        for case in [
            "quote-link",
            "quote-image",
            "list-link",
            "list-image",
            "list-definition",
            "nested-quote-list-link",
            "literal-angle-link",
            "quote-link-crlf",
            "quote-image-cr",
            "quote-link-no-space",
            "quote-list-raw-target",
        ] {
            assert_oracle_case(&format!("rust:continuation-{case}"));
        }
    }

    #[test]
    fn reference_destinations_skip_definition_containers() {
        for source in [
            "> [a]:\n> /u\n>\n> [a]\n",
            "> [a]:\n> /u\n\n[a]\n",
            "> > [a]:\n> > /u\n\n[a]\n",
            "> [a]:\r\n> /u\r\n>\r\n> [a]\r\n",
            "> - [a]:\n>   /u\n>\n>   [a]\n",
            "- [a]:\n  /u\n\n  [a]\n",
        ] {
            let tree = SourceTree::parse(source);
            let targets: Vec<_> = tree
                .preorder()
                .into_iter()
                .filter_map(|id| tree.raw_target(id))
                .collect();
            assert_eq!(targets, ["/u"], "{source}");
        }
    }

    #[test]
    fn task_only_items_and_single_tildes_keep_their_text_shape() {
        assert_oracle_case("test:tasks-edge");
        assert_oracle_case("rust:single-tilde");
    }

    #[test]
    fn fences_respect_nested_containers_closure_and_literal_code() {
        assert_oracle_case("rust:nested-closed-fence");
        assert_oracle_case("rust:unclosed-fence-like-content");
        assert_oracle_case("rust:code-entity-unescape");
    }

    macro_rules! fixture {
        ($name:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/source-tree/",
                $name
            ))
        };
    }

    #[test]
    fn corrected_text_lists_commonmark_values_beside_flexmark_values() {
        let rows: Vec<_> = fixture!("corrected-text.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .collect();
        assert_eq!(rows.len(), 95);
        for row in rows {
            let fields: Vec<_> = row.split('\t').collect();
            assert!((4..=5).contains(&fields.len()));
            if fields.len() == 5 {
                assert!(fields[4].contains(r"[\uD83D, \uDE00]"));
            }
            assert_oracle_case(fields[0]);
        }
    }

    #[test]
    fn pulldown_departures_keep_the_parser_dialect() {
        assert_oracle_case("source-syntax:dialect-fence-tab");
        assert_oracle_case("source-syntax:dialect-nul-target");
        assert_oracle_case("source-syntax:atx-ref-tab");
    }

    #[test]
    fn excluded_cases_retain_inputs_and_individual_reason_classes() {
        let inputs = [
            ("excluded-inputs-0.tsv", fixture!("excluded-inputs-0.tsv")),
            ("excluded-inputs-1.tsv", fixture!("excluded-inputs-1.tsv")),
            ("excluded-inputs-2.tsv", fixture!("excluded-inputs-2.tsv")),
            ("excluded-inputs-3.tsv", fixture!("excluded-inputs-3.tsv")),
            ("inputs-2.tsv", fixture!("inputs-2.tsv")),
            ("inputs-4.tsv", fixture!("inputs-4.tsv")),
        ];
        let inputs: HashMap<_, _> = inputs
            .iter()
            .flat_map(|&(file, data)| {
                data.lines()
                    .filter(|l| !l.starts_with('#'))
                    .map(move |line| {
                        let (name, input) = line.split_once('\t').unwrap();
                        ((file, name), input)
                    })
            })
            .collect();
        let mut count = 0;
        let mut classes = HashMap::new();
        for row in fixture!("excluded.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
        {
            let f: Vec<_> = row.split('\t').collect();
            assert_eq!(f.len(), 4);
            let (file, name) = f[1].split_once('#').unwrap();
            assert_eq!(name, f[0]);
            let input = inputs[&(file, name)];
            assert!(!unhex(input).is_empty());
            assert!(matches!(
                f[2],
                "dialect" | "corrected-defect" | "pulldown-departure"
            ));
            assert!(!f[3].is_empty());
            *classes.entry(f[2]).or_insert(0) += 1;
            count += 1;
        }
        assert_eq!(count, 302);
        assert_eq!(
            classes,
            HashMap::from([
                ("corrected-defect", 163),
                ("dialect", 132),
                ("pulldown-departure", 7),
            ])
        );
    }

    #[test]
    fn kotlin_source_blocks_match_flexmark_spans_in_preorder() {
        let mut count = 0;
        for row in fixture!("span-oracle.tsv")
            .split_terminator('\n')
            .filter(|row| !row.starts_with('#'))
        {
            let fields: Vec<_> = row.split('\t').collect();
            let source = unhex(fields[1]);
            let tree = SourceTree::parse(&source);
            let actual = snapshot(&tree)
                .split_terminator('\n')
                .filter(|line| line.starts_with("B\t"))
                .map(|line| format!("{line}\n"))
                .collect::<String>();
            assert_eq!(actual, unhex(fields[2]), "{}", fields[0]);
            count += 1;
        }
        assert_eq!(count, 5);
    }

    fn body(source: &str) -> (usize, SourceTree<'_>) {
        let start =
            plainbase_domain::page::FrontmatterBlock::detect(source.as_bytes()).body_start();
        (start, SourceTree::parse(&source[start..]))
    }

    fn slices<'a>(tree: &SourceTree<'a>, kind: SourceBlockKind) -> Vec<&'a str> {
        tree.preorder()
            .into_iter()
            .filter_map(|id| {
                (tree.nodes[id].kind.block_kind() == Some(kind))
                    .then(|| tree.block_range(id))
                    .flatten()
                    .map(|range| &tree.source[range])
            })
            .collect()
    }

    #[test]
    fn broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition()
     {
        let source = fixture!("broken-link-ranges.md");
        let (start, tree) = body(source);
        let actual: Vec<_> = tree
            .preorder()
            .into_iter()
            .filter_map(|id| tree.link_range(id))
            .map(|range| &source[start + range.start..start + range.end])
            .collect();
        let expected: Vec<_> = fixture!("link-occurrences.txt")
            .split_terminator('\n')
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes() {
        let source = fixture!("source-ranges.md");
        let (start, tree) = body(source);
        assert!(start > 3);
        let mut duplicates = 0;
        for id in tree.preorder() {
            if let Some(range) = tree.block_range(id) {
                assert!(range.start < range.end);
                assert!(start + range.end <= source.len());
                assert_eq!(
                    &source[start + range.start..start + range.end],
                    &tree.source[range.clone()]
                );
                if matches!(tree.nodes[id].kind, NodeKind::Heading(_)) {
                    let text = tree.collect_text(id).unwrap();
                    assert!(tree.source[range].contains(&text));
                    duplicates += usize::from(text == "Duplicate");
                }
            }
        }
        assert_eq!(duplicates, 2);
        assert_eq!(slices(&tree, SourceBlockKind::Code).len(), 2);
    }

    #[test]
    fn each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus() {
        let tree = SourceTree::parse(fixture!("block-corpus.md"));
        // The same preorder is consumed by the writer and the source-block list.
        let ids: Vec<_> = tree
            .preorder()
            .into_iter()
            .filter(|&id| tree.block_range(id).is_some())
            .collect();
        assert!(!ids.is_empty());
        assert_eq!(slices(&tree, SourceBlockKind::ListItem).len(), 7);
        assert_eq!(slices(&tree, SourceBlockKind::HtmlBlock).len(), 2);
        assert!(
            tree.nodes
                .iter()
                .filter(|n| matches!(n.kind, NodeKind::Paragraph { .. })
                    && tree.nodes[n.parent].kind == NodeKind::Item)
                .all(|n| n.range.start < n.range.end)
        );
        for id in tree.preorder() {
            if matches!(tree.nodes[id].kind, NodeKind::Paragraph { .. })
                && tree.nodes[tree.nodes[id].parent].kind == NodeKind::Item
            {
                assert!(tree.block_range(id).is_none());
            }
        }
    }

    fn check_html_slices(skip: usize, take: usize) {
        let rows: Vec<_> = fixture!("html-slices.tsv").split_terminator('\n').collect();
        assert_eq!(rows.len(), 12);
        for row in rows.into_iter().skip(skip).take(take) {
            let (input, expected) = row.split_once('\t').unwrap();
            let input = unhex(input);
            let tree = SourceTree::parse(&input);
            assert_eq!(
                slices(&tree, SourceBlockKind::HtmlBlock),
                vec![unhex(expected)]
            );
        }
    }

    #[test]
    fn escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans() {
        check_html_slices(0, 6);
    }

    #[test]
    fn escaped_html_comments_carry_source_ranges_across_line_endings_and_containers() {
        check_html_slices(6, 6);
    }

    #[test]
    fn literal_source_slices_keep_paragraph_endings_and_distinguish_fenced_from_indented_code_endings()
     {
        let tree = SourceTree::parse(fixture!("literal-slices.md"));
        assert_eq!(
            slices(&tree, SourceBlockKind::Paragraph),
            vec!["paragraph with a newline\n"]
        );
        let code = slices(&tree, SourceBlockKind::Code);
        assert_eq!(code.len(), 4);
        assert!(code.contains(&"```kotlin\nval fenced = true\n```"));
        assert!(code.contains(&"    top-level indented code\n"));
        assert!(code.contains(&">     blockquote indented code\n"));
        assert!(code.contains(&"      nested list indented code\n"));
    }

    #[test]
    fn callout_wrapper_range_retains_its_removed_marker_line() {
        let tree = SourceTree::parse(fixture!("callout-tip-crlf.md"));
        assert_eq!(
            slices(&tree, SourceBlockKind::Blockquote),
            vec![tree.source]
        );
    }

    #[test]
    fn callout_body_paragraph_range_retains_the_removed_note_marker_line() {
        let tree = SourceTree::parse(fixture!("callout-note-body.md"));
        let paragraphs = slices(&tree, SourceBlockKind::Paragraph);
        assert_eq!(paragraphs.len(), 1);
        assert!(paragraphs[0].contains("[!NOTE]"));
    }

    #[test]
    fn leading_indented_blockquote_code_starts_no_earlier_than_its_blockquote() {
        let tree = SourceTree::parse(fixture!("indented-quote-code.md"));
        assert!(
            slices(&tree, SourceBlockKind::Blockquote)[0]
                .contains(slices(&tree, SourceBlockKind::Code)[0])
        );
    }

    #[test]
    fn leading_indented_list_item_code_starts_no_earlier_than_its_list_item() {
        let tree = SourceTree::parse(fixture!("indented-item-code.md"));
        assert!(
            slices(&tree, SourceBlockKind::ListItem)[0]
                .contains(slices(&tree, SourceBlockKind::Code)[0])
        );
    }

    #[test]
    fn broken_link_occurrence_uses_strict_utf8_byte_boundaries() {
        let source = fixture!("native-broken-link.md");
        let (start, tree) = body(source);
        let ranges: Vec<_> = tree
            .preorder()
            .into_iter()
            .filter_map(|id| tree.link_range(id))
            .collect();
        assert_eq!(ranges.len(), 1);
        assert_eq!(
            &source[start + ranges[0].start..start + ranges[0].end],
            "[first][missing]"
        );
    }

    #[test]
    fn valid_multibyte_utf8_range_uses_byte_offsets() {
        let source = fixture!("native-multibyte.md");
        let tree = SourceTree::parse(source);
        let range = tree.block_range(tree.nodes[0].children[0]).unwrap();
        assert_eq!(range, 0..source.len());
        assert_eq!(&source[range], source);
    }

    #[test]
    fn heading_ends_exclude_eols_and_nonempty_trailing_blanks() {
        let tree = SourceTree::parse(fixture!("heading-ends.md"));
        let headings = slices(&tree, SourceBlockKind::Heading);
        assert_eq!(headings.len(), 3);
        assert_eq!(headings[0], "# title");
        assert_eq!(headings[1], "## ");
        assert_eq!(headings[2], "Setext\r===");
    }

    #[test]
    fn corrected_heading_text_does_not_copy_the_sequence_builder_defect() {
        let rows: Vec<_> = fixture!("corrected-headings.tsv")
            .split_terminator('\n')
            .collect();
        assert_eq!(rows.len(), 4);
        for row in rows {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(fields.len(), 3);
            assert_ne!(fields[1], fields[2]);
            let input = unhex(fields[0]);
            let tree = SourceTree::parse(&input);
            let heading = tree
                .preorder()
                .into_iter()
                .find(|&id| matches!(tree.nodes[id].kind, NodeKind::Heading(_)))
                .unwrap();
            assert_eq!(tree.collect_text(heading).unwrap(), unhex(fields[1]));
        }
    }

    #[test]
    fn sections_split_at_nested_headings_keep_empty_sections_and_trim_jvm_whitespace() {
        let tree = SourceTree::parse(fixture!("section-boundaries.md"));
        let sections = tree.sections();
        assert_eq!(sections.len(), 5);
        assert_eq!(sections[0].heading, None);
        assert_eq!(sections[0].text, "preamble");
        assert_eq!(sections[1].text, "body");
        assert_eq!(sections[2].text, "inner\u{0085}");
        assert_eq!(sections[3].text, "");
        assert_eq!(sections[4].text, "");
        assert!(sections[1..].iter().all(|s| s.heading.is_some()));
    }
}
