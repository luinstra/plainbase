//! Writes HTML from a resolved Markdown source tree.

use crate::{CalloutMetadata, CalloutNodeRenderer, NodeKind, SourceTree};
use indexmap::IndexMap;
use plainbase_domain::model::LinkOutcome;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Tag};
use std::{borrow::Cow, fmt::Write, ops::Range};

/// Values computed by the caller over this exact tree. Keys are stable arena node identities.
/// Empty heading/range maps render a fragment; an absent link outcome always renders inert.
#[derive(Debug, Default)]
pub struct HtmlResolution {
    pub heading_ids: IndexMap<usize, String>,
    pub links: IndexMap<usize, HtmlLink>,
    /// Absolute UTF-8 byte offsets in the original file, including any frontmatter prefix.
    pub source_ranges: IndexMap<usize, Range<usize>>,
}

/// A resolved link occurrence, retaining the authored target for broken-link diagnostics.
#[derive(Debug, Clone)]
pub struct HtmlLink {
    pub outcome: LinkOutcome,
    pub target: Option<String>,
    /// Absent for fragments or bodies that could not be decoded strictly as UTF-8.
    pub source_range: Option<Range<usize>>,
}

/// Renders the existing parse without reparsing generated Markdown or trusting authored HTML.
/// Heap-backed enter/leave frames keep deeply nested documents off the thread stack.
pub fn write_html(
    tree: &SourceTree<'_>,
    resolution: &HtmlResolution,
    callouts: &CalloutMetadata,
) -> String {
    Writer::new(tree, resolution, callouts).render()
}

struct Writer<'a, 's> {
    tree: &'a SourceTree<'s>,
    resolution: &'a HtmlResolution,
    callouts: &'a CalloutMetadata,
    html: String,
    loose: Vec<bool>,
    first_paragraph: Vec<bool>,
    tasks: Vec<Option<bool>>,
    columns: Vec<usize>,
    tables: Vec<usize>,
    /// Open table cells, whose code spans keep flexmark's source bytes.
    cells: usize,
    /// Open blockquotes and list items, outermost first.
    containers: Vec<Container>,
    /// Output length at which an output line's leading blank run is still open.
    run: usize,
}

enum Frame {
    Enter(usize),
    Leave(usize),
    CalloutEnd,
}

/// An open blockquote or list item, with the source columns its continuation lines consume.
struct Container {
    quote: bool,
    /// Start of the physical line where the container begins.
    line: usize,
    /// Byte position and column where its content begins on that line.
    content: (usize, usize),
    /// Columns of indentation a list item's continuation lines need.
    width: usize,
}

impl<'a, 's> Writer<'a, 's> {
    fn new(
        tree: &'a SourceTree<'s>,
        resolution: &'a HtmlResolution,
        callouts: &'a CalloutMetadata,
    ) -> Self {
        let n = tree.nodes.len();
        let mut writer = Self {
            tree,
            resolution,
            callouts,
            html: String::new(),
            loose: vec![false; n],
            first_paragraph: vec![false; n],
            tasks: vec![None; n],
            columns: vec![0; n],
            tables: vec![0; n],
            cells: 0,
            containers: Vec::new(),
            run: usize::MAX,
        };
        // Inspect each edge once. Rescanning sibling prefixes would make wide lists/tables quadratic.
        for (id, node) in tree.nodes.iter().enumerate() {
            if node.kind == NodeKind::Item {
                if let Some(&paragraph) = node
                    .children
                    .iter()
                    .find(|&&child| matches!(tree.nodes[child].kind, NodeKind::Paragraph { .. }))
                {
                    writer.first_paragraph[paragraph] = true;
                }
                writer.loose[node.parent] |= node.children.iter().any(|&child| {
                    matches!(
                        tree.nodes[child].kind,
                        NodeKind::Paragraph { synthetic: false }
                    )
                });
                let first = node.children.first().copied();
                let marker = first.and_then(|child| {
                    if matches!(tree.nodes[child].kind, NodeKind::Paragraph { .. }) {
                        tree.nodes[child].children.first().copied()
                    } else {
                        Some(child)
                    }
                });
                if let Some(Event::TaskListMarker(checked)) =
                    marker.and_then(|i| tree.nodes[i].event.as_ref())
                {
                    writer.tasks[id] = Some(*checked);
                }
            }
            if node.kind == NodeKind::Table {
                for &row in &node.children {
                    writer.tables[row] = id;
                    for (column, &cell) in tree.nodes[row].children.iter().enumerate() {
                        writer.columns[cell] = column;
                    }
                }
            }
        }
        writer
    }

    fn render(mut self) -> String {
        let mut stack = vec![Frame::Enter(0)];
        while let Some(frame) = stack.pop() {
            let id = match frame {
                Frame::Leave(id) => {
                    self.leave(id);
                    continue;
                }
                Frame::CalloutEnd => {
                    CalloutNodeRenderer::close(&mut self.html);
                    self.containers.pop();
                    continue;
                }
                Frame::Enter(id) => id,
            };
            // Closing a callout is a deferred frame, so nested callouts remain iterative and linear.
            if CalloutNodeRenderer::new(self.callouts).open(
                id,
                self.resolution.source_ranges.get(&id).cloned(),
                &mut self.html,
            ) {
                self.open_container(id);
                stack.push(Frame::CalloutEnd);
            } else if self.enter(id) {
                stack.push(Frame::Leave(id));
            } else {
                continue;
            }
            stack.extend(
                self.tree.nodes[id]
                    .children
                    .iter()
                    .rev()
                    .map(|&child| Frame::Enter(child)),
            );
        }
        self.line();
        self.html
    }

    fn line(&mut self) {
        if !self.html.is_empty() && !self.html.ends_with('\n') {
            self.html.push('\n');
        }
    }

    fn attr(&mut self, name: &str, value: &str) {
        self.html.push(' ');
        self.html.push_str(name);
        self.html.push_str("=\"");
        // Flexmark escapes double quotes in text as well as in attributes, but leaves apostrophes literal.
        // The JVM preserves syntactically valid entity spellings in attributes, even unknown names.
        let mut start = 0;
        for (amp, _) in value.match_indices('&') {
            if let Some(end) = entity_end(&value[amp..]) {
                self.text(&value[start..amp]);
                self.html.push_str(&value[amp..amp + end]);
                start = amp + end;
            }
        }
        self.text(&value[start..]);
        self.html.push('"');
    }

    fn range_attr(&mut self, name: &str, range: &Range<usize>) {
        // Formatting into a String cannot fail; offsets are UTF-8 bytes, not UTF-16 code units.
        let _ = write!(self.html, " {name}=\"{}-{}\"", range.start, range.end);
    }

    fn source_attr(&mut self, id: usize) {
        if let Some(range) = self.resolution.source_ranges.get(&id) {
            self.range_attr("data-pb-src", range);
        }
    }

    fn text(&mut self, value: &str) {
        // Flexmark's line writer drops the spaces that open an output line, keeping tabs in that run,
        // and never writes a second blank line in a row. A lone CR never starts a line for it, but a
        // CRLF ends one, so a line holding only the CR of a CRLF is blank and written as an LF.
        let mut open = self.run == self.html.len() || self.html.ends_with('\n');
        // The last three characters written, newest first.
        let mut tail: Vec<char> = self.html.chars().rev().take(3).collect();
        let mut kept = String::with_capacity(value.len());
        for ch in value.chars() {
            if ch == ' ' && open {
                continue;
            }
            if ch == '\n' {
                if tail.first() == Some(&'\r') && tail.get(1) == Some(&'\n') {
                    if kept.pop().is_none() {
                        self.html.pop();
                    }
                    tail.remove(0);
                }
                if tail.first() == Some(&'\n') && tail.get(1) == Some(&'\n') {
                    continue;
                }
            }
            open = match ch {
                '\n' => true,
                '\t' => open,
                _ => false,
            };
            kept.push(ch);
            tail.insert(0, ch);
            tail.truncate(3);
        }
        self.escape(&kept);
        if open {
            self.run = self.html.len();
        }
    }

    /// Escaped text without the line rule, for preformatted code.
    fn escape(&mut self, value: &str) {
        for (i, part) in value.split('\0').enumerate() {
            if i != 0 {
                self.html.push('\u{fffd}');
            }
            self.html.push_str(&htmlize::escape_attribute(part));
        }
    }

    fn open_container(&mut self, id: usize) {
        let source = self.tree.source.as_bytes();
        let node = &self.tree.nodes[id];
        // A nested container's range can start at the line ending before its marker line.
        let marker = source[node.range.start..]
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .map_or(node.range.start, |i| node.range.start + i);
        let line = self.tree.line_start(marker);
        let at = match self.containers.last() {
            Some(parent) if parent.line == line => parent.content,
            _ => self.continuation(line),
        };
        let quote = node.kind == NodeKind::Blockquote;
        let (content, width) = if quote {
            (quote_marker(source, at).unwrap_or(at), 0)
        } else {
            item_marker(source, at)
        };
        self.containers.push(Container {
            quote,
            line,
            content,
            width,
        });
    }

    /// The position and column after the open containers' prefixes on a continuation line.
    fn continuation(&self, line: usize) -> (usize, usize) {
        let source = self.tree.source.as_bytes();
        let mut at = (line, 0);
        for container in &self.containers {
            let next = if container.quote {
                quote_marker(source, at)
            } else {
                let target = at.1 + container.width;
                Some(advance(source, at, target)).filter(|&(_, column)| column == target)
            };
            // A lazy continuation line keeps the rest as paragraph text.
            let Some(next) = next else { break };
            at = next;
        }
        at
    }

    fn paragraph_suppressed(&self, id: usize) -> bool {
        let node = &self.tree.nodes[id];
        self.tree.nodes[node.parent].kind == NodeKind::Item
            && self.first_paragraph[id]
            && (!self.loose[self.tree.nodes[node.parent].parent]
                || self.tasks[node.parent].is_some())
    }

    fn enter(&mut self, id: usize) -> bool {
        let node = &self.tree.nodes[id];
        match &node.kind {
            NodeKind::Document => {}
            NodeKind::Text(text) => {
                if text == "\u{fffd}" && is_surrogate_ref(&self.tree.source[node.range.clone()]) {
                    self.text("?");
                } else {
                    // Outside code, a CR or LF here is a decoded entity, which flexmark keeps as is.
                    self.text(text);
                }
                return false;
            }
            NodeKind::Paragraph { .. } => {
                if !self.paragraph_suppressed(id) {
                    self.line();
                    self.html.push_str("<p");
                    self.source_attr(id);
                    self.html.push('>');
                }
            }
            NodeKind::Heading(level) => {
                self.line();
                let _ = write!(self.html, "<h{level}");
                if let Some(value) = self.resolution.heading_ids.get(&id) {
                    self.attr("id", value);
                }
                self.source_attr(id);
                self.html.push('>');
            }
            NodeKind::Blockquote => {
                self.open_container(id);
                self.line();
                self.html.push_str("<blockquote");
                self.source_attr(id);
                self.html.push_str(">\n");
            }
            NodeKind::List => {
                self.line();
                if let Some(Event::Start(Tag::List(Some(start)))) = &node.event {
                    self.html.push_str("<ol");
                    if *start != 1 {
                        let _ = write!(self.html, " start=\"{start}\"");
                    }
                } else {
                    self.html.push_str("<ul");
                }
                self.source_attr(id);
                self.html.push_str(">\n");
            }
            NodeKind::Item => {
                self.open_container(id);
                self.line();
                self.html.push_str("<li");
                if self.tasks[id].is_some() {
                    self.attr("class", "task-list-item");
                }
                self.source_attr(id);
                self.html.push('>');
                if self.loose[node.parent] && self.tasks[id].is_some() {
                    self.line();
                    // The JVM task extension wraps all loose-item children in this extra paragraph.
                    self.html.push_str("<p>");
                }
            }
            NodeKind::Task => {
                let checked = matches!(node.event, Some(Event::TaskListMarker(true)));
                self.html
                    .push_str("<input type=\"checkbox\" class=\"task-list-item-checkbox\"");
                if checked {
                    self.html.push_str(" checked=\"checked\"");
                }
                self.html.push_str(" disabled=\"disabled\" aria-label=\"");
                self.html.push_str(if checked {
                    "Completed task"
                } else {
                    "Incomplete task"
                });
                self.html.push_str("\" />");
                return false;
            }
            NodeKind::Code { fenced } => {
                self.line();
                self.html.push_str("<pre");
                self.source_attr(id);
                self.html.push_str("><code");
                if let Some(Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))) = &node.event
                {
                    let language = info.split([' ', '\t', '\r', '\n']).next().unwrap_or("");
                    if !language.is_empty() {
                        self.attr("class", &format!("language-{language}"));
                    }
                }
                self.html.push('>');
                let mut code = String::new();
                for &child in &node.children {
                    if let NodeKind::Text(text) = &self.tree.nodes[child].kind {
                        code.push_str(text);
                    }
                }
                // Code keeps its indentation and normalizes EOLs as on the JVM, whose fence reader
                // drops a final bare CR run but retains an LF or CRLF ending.
                let code = if *fenced {
                    code.trim_end_matches('\r')
                } else {
                    &code
                };
                self.escape(&normalize_eol(code));
                self.html.push_str("</code></pre>\n");
                return false;
            }
            NodeKind::CodeSpan => {
                self.html.push_str("<code>");
                // Flexmark's table code keeps escaped pipes that pulldown-cmark removes. A cell is one
                // source line, so the bytes between the backtick runs are the code text.
                let value = if self.cells > 0 {
                    let raw = &self.tree.source[node.range.clone()];
                    let ticks = raw.len() - raw.trim_start_matches('`').len();
                    raw.get(ticks..raw.len().saturating_sub(ticks))
                } else if let Some(Event::Code(value)) = &node.event {
                    Some(value.as_ref())
                } else {
                    None
                };
                for (i, word) in value
                    .unwrap_or_default()
                    .split([' ', '\t', '\r', '\n'])
                    .filter(|s| !s.is_empty())
                    .enumerate()
                {
                    if i != 0 {
                        self.html.push(' ');
                    }
                    self.text(word);
                }
                self.html.push_str("</code>");
                return false;
            }
            NodeKind::HtmlBlock => {
                // An authored HTML block becomes an attributable paragraph that shows its escaped
                // source text.
                let source = self.tree.source;
                let mut body = String::new();
                let mut first = None;
                let mut partial_tab = false;
                for &child in &node.children {
                    let child = &self.tree.nodes[child];
                    if let Some(Event::Html(value) | Event::InlineHtml(value)) = &child.event {
                        // A zero-width spaces child marks a tab that the container consumed only
                        // partly; flexmark keeps that whole tab in the line.
                        let tab = partial_tab
                            && child.range.start > 0
                            && source.as_bytes()[child.range.start - 1] == b'\t';
                        let start = child.range.start - usize::from(tab);
                        first.get_or_insert((start, value.starts_with("<!--")));
                        body.push_str(&source[start..child.range.end]);
                        partial_tab = false;
                    } else {
                        partial_tab = child.range.is_empty();
                    }
                }
                let (first, comment) = first.unwrap_or((node.range.start, false));
                let start = self
                    .tree
                    .block_range(id)
                    .map_or(first, |range| range.start.min(first));
                // Comment chars retain container markers on continuation lines; other blocks keep
                // only their content lines.
                let content = if comment {
                    source[start..node.range.end].to_owned()
                } else {
                    source[start..first].to_owned() + &body
                };
                if !comment {
                    self.line();
                }
                self.html.push_str("<p");
                self.source_attr(id);
                self.html.push('>');
                // The JVM writes an LF for a CR run only when more text follows it.
                let content = normalize_eol(content.trim_end_matches('\r'));
                self.text(content.strip_suffix('\n').unwrap_or(&content));
                self.html.push_str("</p>");
                if !comment {
                    self.line();
                }
                return false;
            }
            NodeKind::Html => {
                // Raw HTML stays visible as escaped text; every emitted tag comes from the tree.
                // pulldown-cmark keeps container markers in some multi-line values, so read the
                // paragraph lines from source. Their indentation becomes spaces the line rule drops.
                let html = self.paragraph_text(node.range.clone(), str::to_owned);
                self.text(&normalize_eol(&html));
                return false;
            }
            NodeKind::ThematicBreak => {
                self.line();
                self.html.push_str("<hr");
                self.source_attr(id);
                self.html.push_str(" />\n");
                return false;
            }
            NodeKind::SoftBreak => {
                self.text("\n");
                return false;
            }
            NodeKind::HardBreak => {
                self.html.push_str("<br />\n");
                return false;
            }
            NodeKind::Link { image, .. } => {
                if self.tree.is_undefined_ref(id) {
                    return true;
                }
                self.link(id, *image);
                if *image {
                    return false;
                }
            }
            NodeKind::Subscript => self.html.push('~'),
            NodeKind::Inline => {
                if let Some(Event::Start(tag)) = &node.event {
                    self.html.push_str(match tag {
                        Tag::Emphasis => "<em>",
                        Tag::Strong => "<strong>",
                        Tag::Strikethrough => "<del>",
                        _ => "",
                    });
                }
            }
            NodeKind::Table => {
                self.line();
                self.html.push_str("<table");
                self.source_attr(id);
                self.html.push_str(">\n<thead>\n");
            }
            NodeKind::TableRow => self.html.push_str("<tr>"),
            NodeKind::TableCell => {
                let row = node.parent;
                let table = self.tables[row];
                let header = matches!(
                    self.tree.nodes[row].event,
                    Some(Event::Start(Tag::TableHead))
                );
                self.html.push_str(if header { "<th" } else { "<td" });
                if let Some(Event::Start(Tag::Table(alignments))) = &self.tree.nodes[table].event {
                    match alignments.get(self.columns[id]) {
                        Some(Alignment::Left) => self.attr("align", "left"),
                        Some(Alignment::Center) => self.attr("align", "center"),
                        Some(Alignment::Right) => self.attr("align", "right"),
                        _ => {}
                    }
                }
                self.html.push('>');
                self.cells += 1;
                if node.children.is_empty() {
                    // Flexmark keeps a blank cell's first source character; a padded cell has none.
                    let blank = self.tree.source[node.range.clone()]
                        .chars()
                        .next()
                        .unwrap_or(' ');
                    self.text(blank.encode_utf8(&mut [0; 4]));
                }
            }
        }
        true
    }

    fn leave(&mut self, id: usize) {
        let node = &self.tree.nodes[id];
        match &node.kind {
            NodeKind::Paragraph { .. } => {
                if !self.paragraph_suppressed(id) {
                    self.html.push_str("</p>\n");
                }
            }
            NodeKind::Heading(level) => {
                let _ = writeln!(self.html, "</h{level}>");
            }
            NodeKind::Blockquote => {
                self.containers.pop();
                self.line();
                self.html.push_str("</blockquote>\n");
            }
            NodeKind::List => {
                self.line();
                self.html.push_str(
                    if matches!(node.event, Some(Event::Start(Tag::List(Some(_))))) {
                        "</ol>\n"
                    } else {
                        "</ul>\n"
                    },
                );
            }
            NodeKind::Item => {
                self.containers.pop();
                if self.loose[node.parent] && self.tasks[id].is_some() {
                    self.html.push_str("</p>\n");
                }
                self.html.push_str("</li>\n");
            }
            NodeKind::Link { image: false, .. } if !self.tree.is_undefined_ref(id) => {
                self.html.push_str("</a>")
            }
            NodeKind::Subscript => self.html.push('~'),
            NodeKind::Inline => {
                if let Some(Event::Start(tag)) = &node.event {
                    self.html.push_str(match tag {
                        Tag::Emphasis => "</em>",
                        Tag::Strong => "</strong>",
                        Tag::Strikethrough => "</del>",
                        _ => "",
                    });
                }
            }
            NodeKind::Table => {
                if node.children.len() > 1 {
                    self.html.push_str("</tbody>\n");
                } else {
                    self.html.push_str("<tbody></tbody>\n");
                }
                self.html.push_str("</table>\n");
            }
            NodeKind::TableRow => {
                self.html.push_str("</tr>\n");
                if matches!(node.event, Some(Event::Start(Tag::TableHead))) {
                    self.html.push_str("</thead>\n");
                    if self.tree.nodes[self.tables[id]].children.len() > 1 {
                        self.html.push_str("<tbody>\n");
                    }
                }
            }
            NodeKind::TableCell => {
                self.cells -= 1;
                self.html.push_str(
                    if matches!(
                        self.tree.nodes[node.parent].event,
                        Some(Event::Start(Tag::TableHead))
                    ) {
                        "</th>"
                    } else {
                        "</td>"
                    },
                );
            }
            _ => {}
        }
    }

    fn link(&mut self, id: usize, image: bool) {
        let node = &self.tree.nodes[id];
        self.html.push_str(if image { "<img" } else { "<a" });
        let link = self.resolution.links.get(&id);
        if let Some(url) = link.and_then(|link| link.outcome.resolved_url()) {
            self.attr(if image { "src" } else { "href" }, url);
        }
        if image {
            // Image children become plain alt text and are never independently rendered or resolved here.
            let mut alt = String::new();
            // Flexmark parses an undefined reference inside inline image text as a bracketless
            // reference node, but keeps an image reference's text as one literal text node.
            let omits = matches!(
                node.kind,
                NodeKind::Link {
                    ty: LinkType::Inline,
                    ..
                }
            );
            let mut stack: Vec<_> = node.children.iter().rev().map(|&id| (id, false)).collect();
            while let Some((child, leaving)) = stack.pop() {
                let child = &self.tree.nodes[child];
                if leaving {
                    alt.push('~');
                    continue;
                }
                match &child.kind {
                    NodeKind::Text(text) => {
                        let raw = &self.tree.source[child.range.clone()];
                        if raw == text {
                            alt.extend(
                                text.char_indices()
                                    .filter(|&(i, _)| {
                                        !omits || !self.tree.omits(child.range.start + i)
                                    })
                                    .map(|(_, ch)| ch),
                            );
                        } else if raw.starts_with("&#") {
                            // Flexmark brackets each numeric character reference in alt text.
                            alt.push('[');
                            alt.push_str(if is_surrogate_ref(raw) { "?" } else { text });
                            alt.push(']');
                        } else {
                            alt.push_str(text);
                        }
                    }
                    NodeKind::CodeSpan => {
                        // Alt text keeps the code bytes between the backtick runs, unpadded and with
                        // their line endings and escaped table pipes.
                        let raw = &self.tree.source[child.range.clone()];
                        let ticks = raw.len() - raw.trim_start_matches('`').len();
                        let span = child.range.start + ticks..child.range.end.saturating_sub(ticks);
                        if span.start < span.end {
                            alt.push_str(&self.paragraph_text(span, str::to_owned));
                        }
                    }
                    NodeKind::SoftBreak => {
                        // A soft break writes its own line ending.
                        let raw = &self.tree.source[child.range.clone()];
                        let eol = raw
                            .trim_start_matches(|ch| ch != '\r' && ch != '\n')
                            .trim_end_matches(|ch| ch != '\r' && ch != '\n');
                        alt.push_str(if eol.is_empty() { "\n" } else { eol });
                    }
                    NodeKind::HardBreak => {
                        // Flexmark collects a hard break's last character when the next line's paragraph
                        // text starts right after it. Behind a container prefix or indentation, it keeps
                        // the whole break, spaces or backslash included.
                        let raw = &self.tree.source[child.range.clone()];
                        let next = advance(
                            self.tree.source.as_bytes(),
                            self.continuation(child.range.end),
                            usize::MAX,
                        );
                        if next.0 == child.range.end {
                            alt.extend(raw.chars().next_back());
                        } else {
                            alt.push_str(raw);
                        }
                    }
                    _ => {
                        if child.kind == NodeKind::Subscript {
                            alt.push('~');
                            stack.push((0, true));
                        }
                        stack.extend(child.children.iter().rev().map(|&id| (id, false)));
                    }
                }
            }
            self.attr("alt", &alt);
        }
        if let Some(Event::Start(Tag::Link { title, .. } | Tag::Image { title, .. })) = &node.event
            && !title.is_empty()
        {
            let title = self.title(id, title);
            self.attr("title", &title);
        }
        match link {
            Some(HtmlLink {
                outcome: LinkOutcome::Broken { reason },
                target,
                source_range,
            }) => {
                // A broken or blocked target loses its navigable attribute. The wrapper markup is not
                // frozen; only the error class value is.
                self.attr("data-pb-link-error", reason.wire_value());
                if let Some(target) = target {
                    self.attr("data-pb-link-target", target);
                }
                if let Some(range) = source_range {
                    self.range_attr("data-pb-link-src", range);
                }
            }
            None => {
                // A new or unrouted link node must never retain the parser's unvetted destination.
                self.attr("data-pb-link-error", "unresolved");
            }
            _ => {}
        }
        self.html.push_str(if image { " />" } else { ">" });
    }

    /// Flexmark's title, recovered from source where pulldown-cmark normalizes line endings,
    /// continuation indentation, reference container markers or surrogate references. Recovery
    /// reads the existing source spans and never parses Markdown again.
    fn title<'t>(&self, id: usize, title: &'t str) -> Cow<'t, str> {
        let node = &self.tree.nodes[id];
        let source = self.tree.source;
        let surrogate = title.contains('\u{fffd}');
        if !surrogate && !title.contains('\n') {
            return title.into();
        }
        let NodeKind::Link { ty, label, .. } = &node.kind else {
            return title.into();
        };
        if *ty == LinkType::Inline {
            let raw = &source[node.range.clone()];
            // Without a CR, the line rule makes flexmark's indentation after an LF match pulldown-cmark's.
            if !surrogate && !raw.contains('\r') {
                return title.into();
            }
            // An inline title ends just before the link's closing parenthesis, modulo whitespace.
            if let Some(span) = raw.strip_suffix(')').and_then(title_span) {
                let span = node.range.start + span.start..node.range.start + span.end;
                // The copy decoded as pulldown-cmark decodes must agree with its title before recovery.
                let decoded = |surrogate| {
                    self.paragraph_text(span.clone(), |raw| decode_title(raw, surrogate))
                };
                if same_title(&decoded('\u{fffd}'), title, &[' ', '\t']) {
                    return decoded('?').into();
                }
            }
        } else if let Some(definition) = self.tree.definition_span(label)
            && let Some(span) = title_span(&source[definition.clone()])
        {
            // Flexmark keeps a reference title's source lines, container markers included.
            let raw = &source[definition.start + span.start..definition.start + span.end];
            if same_title(&decode_title(raw, '\u{fffd}'), title, &[' ', '\t', '>']) {
                return decode_title(raw, '?').into();
            }
        }
        title.into()
    }

    /// Source text as flexmark's paragraph content holds it: each continuation line loses its
    /// container prefixes and keeps its remaining indentation, with tabs expanded to spaces.
    /// `line` maps each line's content; line endings stay as authored.
    fn paragraph_text(&self, span: Range<usize>, line: impl Fn(&str) -> String) -> String {
        let source = self.tree.source;
        let mut value = String::new();
        let mut start = span.start;
        loop {
            let end = source[start..span.end]
                .find(['\r', '\n'])
                .map_or(span.end, |i| start + i);
            value.push_str(&line(&source[start..end]));
            if end == span.end {
                return value;
            }
            let next = span.end.min(
                end + if source[end..].starts_with("\r\n") {
                    2
                } else {
                    1
                },
            );
            value.push_str(&source[end..next]);
            let at = self.continuation(next);
            let content = advance(source.as_bytes(), at, usize::MAX);
            value.extend(std::iter::repeat_n(' ', content.1 - at.1));
            start = content.0.min(span.end);
        }
    }
}

/// Consumes blank columns up to `target`, leaving a partly consumed tab in place.
fn advance(source: &[u8], (mut pos, mut column): (usize, usize), target: usize) -> (usize, usize) {
    while column < target {
        match source.get(pos) {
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
fn quote_marker(source: &[u8], at: (usize, usize)) -> Option<(usize, usize)> {
    let (pos, column) = advance(source, at, at.1 + 3);
    (source.get(pos) == Some(&b'>')).then(|| advance(source, (pos + 1, column + 1), column + 2))
}

/// A list item's content start and the indentation its continuation lines need.
fn item_marker(source: &[u8], at: (usize, usize)) -> ((usize, usize), usize) {
    let (pos, column) = advance(source, at, usize::MAX);
    let digits = source
        .get(pos..)
        .unwrap_or_default()
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let marker = ((pos + digits + 1).min(source.len()), column + digits + 1);
    let content = advance(source, marker, usize::MAX);
    // A blank first line or indented code leaves the content one column after the marker.
    if matches!(source.get(content.0), None | Some(b'\r' | b'\n')) || content.1 - marker.1 > 4 {
        (advance(source, marker, marker.1 + 1), marker.1 + 1 - at.1)
    } else {
        (content, content.1 - at.1)
    }
}

/// The title between its delimiters, in text that ends with the closing delimiter and whitespace.
fn title_span(text: &str) -> Option<Range<usize>> {
    let tail = text.trim_end_matches([' ', '\t', '\r', '\n']);
    let close = tail.chars().next_back()?;
    let open = match close {
        '"' | '\'' => close,
        ')' => '(',
        _ => return None,
    };
    let body = &tail[..tail.len() - 1];
    body.char_indices().rev().find_map(|(i, ch)| {
        (ch == open && body[..i].bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 0)
            .then_some(i + 1..body.len())
    })
}

/// Decodes backslash escapes and entities, writing `surrogate` for a surrogate reference.
fn decode_title(raw: &str, surrogate: char) -> String {
    let mut decoded = String::new();
    let mut start = 0;
    let mut i = 0;
    while i < raw.len() {
        let rest = &raw[i..];
        let (len, replacement) = if rest.starts_with('\\')
            && let Some(escaped) = rest[1..].chars().next().filter(char::is_ascii_punctuation)
        {
            (2, escaped)
        } else if let Some(end) = rest
            .starts_with("&#")
            .then(|| rest.bytes().take(12).position(|b| b == b';'))
            .flatten()
            .filter(|&end| is_surrogate_ref(&rest[..=end]))
        {
            (end + 1, surrogate)
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        decoded.push_str(&htmlize::unescape(&raw[start..i]));
        decoded.push(replacement);
        i += len;
        start = i;
    }
    decoded.push_str(&htmlize::unescape(&raw[start..]));
    decoded
}

/// Whether two titles agree once EOLs are normalized and continuation lines lose leading `indent`.
fn same_title(recovered: &str, parsed: &str, indent: &[char]) -> bool {
    let normalized = |value: &str| {
        normalize_eol(value)
            .split('\n')
            .enumerate()
            .map(|(i, line)| {
                if i == 0 {
                    line
                } else {
                    line.trim_start_matches(indent)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    normalized(recovered) == normalized(parsed)
}

/// A numeric reference to a UTF-16 surrogate: flexmark keeps the surrogate, which the JVM's UTF-8
/// encoder writes as `?`, where pulldown-cmark decodes U+FFFD.
fn is_surrogate_ref(raw: &str) -> bool {
    let Some(body) = raw.strip_prefix("&#").and_then(|r| r.strip_suffix(';')) else {
        return false;
    };
    let value = match body.strip_prefix(['x', 'X']) {
        Some(hex) if (1..=6).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            u32::from_str_radix(hex, 16).ok()
        }
        None if (1..=7).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_digit()) => {
            body.parse().ok()
        }
        _ => None,
    };
    matches!(value, Some(0xD800..=0xDFFF))
}

fn normalize_eol(value: &str) -> Cow<'_, str> {
    // The JVM's normalizeEOL reads a run of CRs, with an LF after it, as one line ending.
    if !value.contains('\r') {
        return value.into();
    }
    let mut normalized = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            while chars.next_if_eq(&'\r').is_some() {}
            chars.next_if_eq(&'\n');
            normalized.push('\n');
        } else {
            normalized.push(ch);
        }
    }
    normalized.into()
}

#[must_use]
fn entity_end(value: &str) -> Option<usize> {
    // The bounded scan preserves flexmark's entity grammar without quadratic searches for semicolons.
    let end = value.as_bytes().iter().take(34).position(|&b| b == b';')?;
    let body = &value.as_bytes()[1..end];
    let valid = if let Some(digits) = body
        .strip_prefix(b"#x")
        .or_else(|| body.strip_prefix(b"#X"))
    {
        (1..=8).contains(&digits.len()) && digits.iter().all(u8::is_ascii_hexdigit)
    } else if let Some(digits) = body.strip_prefix(b"#") {
        (1..=8).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit)
    } else {
        (2..=32).contains(&body.len())
            && body[0].is_ascii_alphabetic()
            && body.iter().all(u8::is_ascii_alphanumeric)
    };
    valid.then_some(end + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CalloutAdapter;
    use plainbase_domain::{model::BrokenReason, page::FrontmatterBlock};
    use std::time::{Duration, Instant};

    const CORPUS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/html-writer/oracle.tsv"
    ));
    const PARSE_DIFFERENCES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/html-writer/parse-differences.tsv"
    ));

    fn unhex(value: &str) -> String {
        String::from_utf8(
            (0..value.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
                .collect(),
        )
        .unwrap()
    }

    fn resolution(tree: &SourceTree<'_>, fields: &[&str], page: bool) -> HtmlResolution {
        let mut resolution = HtmlResolution::default();
        let mut headings = fields[4].split(',').filter(|s| !s.is_empty());
        let mut links = fields[5].split(',').filter(|s| !s.is_empty());
        let mut targets = fields[6].split(',');
        for id in tree.preorder() {
            if page && let Some(range) = tree.block_range(id) {
                resolution.source_ranges.insert(id, range);
            }
            if page && matches!(tree.nodes[id].kind, NodeKind::Heading(_)) {
                let value = unhex(headings.next().unwrap());
                resolution.heading_ids.insert(id, value);
            }
            if matches!(tree.nodes[id].kind, NodeKind::Link { .. }) && tree.link_range(id).is_some()
            {
                let value = links.next().unwrap();
                if value == "u" {
                    continue;
                }
                let outcome = if let Some(url) = value.strip_prefix("r:") {
                    LinkOutcome::External { url: unhex(url) }
                } else {
                    LinkOutcome::Broken {
                        reason: BrokenReason::ENTRIES
                            .into_iter()
                            .find(|r| Some(r.wire_value()) == value.strip_prefix("b:"))
                            .unwrap(),
                    }
                };
                resolution.links.insert(
                    id,
                    HtmlLink {
                        outcome,
                        target: Some(unhex(targets.next().unwrap())),
                        source_range: page.then(|| tree.link_range(id)).flatten(),
                    },
                );
            }
        }
        if page {
            assert!(headings.next().is_none());
        }
        assert!(links.next().is_none());
        resolution
    }

    fn check_case(name: &str) -> String {
        let row = CORPUS
            .lines()
            .find(|row| row.split('\t').next() == Some(name))
            .unwrap();
        let fields: Vec<_> = row.split('\t').collect();
        let (actual, fragment) = render_case(&fields);
        assert_eq!(actual, unhex(fields[2]), "{name} page");
        assert_eq!(fragment, unhex(fields[3]), "{name} fragment");
        actual
    }

    fn render_case(fields: &[&str]) -> (String, String) {
        let source = unhex(fields[1]);
        let body_start = FrontmatterBlock::detect(source.as_bytes()).body_start();
        let mut tree = SourceTree::parse(&source[body_start..]);
        let callouts = CalloutAdapter::apply(&mut tree);
        let mut values = resolution(&tree, fields, true);
        for range in values.source_ranges.values_mut().chain(
            values
                .links
                .values_mut()
                .filter_map(|link| link.source_range.as_mut()),
        ) {
            range.start += body_start;
            range.end += body_start;
        }
        let actual = write_html(&tree, &values, &callouts);
        let mut tree = SourceTree::parse(&source);
        let callouts = CalloutAdapter::apply(&mut tree);
        let fragment = write_html(&tree, &resolution(&tree, fields, false), &callouts);
        (actual, fragment)
    }

    fn check_sections(name: &str) {
        let row = CORPUS
            .lines()
            .find(|row| row.split('\t').next() == Some(name))
            .unwrap();
        let fields: Vec<_> = row.split('\t').collect();
        let source = unhex(fields[1]);
        let mut tree = SourceTree::parse(&source);
        CalloutAdapter::apply(&mut tree);
        let expected: Vec<_> = fields[7]
            .split(',')
            .filter_map(|s| s.strip_prefix("s:"))
            .map(unhex)
            .collect();
        assert_eq!(
            tree.sections()
                .into_iter()
                .map(|section| section.text)
                .collect::<Vec<_>>(),
            expected,
            "{name} sections"
        );
    }

    #[test]
    fn html_bytes_match_real_jvm_page_and_fragment_rendering() {
        let mut count = 0;
        let inputs = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/html-writer/inputs.tsv"
        ));
        let mut expected_inputs = inputs.lines().filter(|row| !row.starts_with('#'));
        let mut sources = std::collections::HashSet::new();
        let differences: std::collections::HashSet<_> = PARSE_DIFFERENCES
            .lines()
            .filter(|row| !row.starts_with('#'))
            .map(|row| row.split('\t').next().unwrap())
            .collect();
        for row in CORPUS.lines().filter(|row| !row.starts_with('#')) {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(
                expected_inputs.next(),
                Some(&row[..fields[0].len() + fields[1].len() + 1])
            );
            assert!(sources.insert(fields[1]), "duplicate input: {}", fields[0]);
            if !differences.contains(fields[0]) {
                check_case(fields[0]);
                count += 1;
            }
        }
        assert!(expected_inputs.next().is_none());
        assert_eq!(sources.len(), 1126);
        assert_eq!(count, 1086);
        assert_eq!(differences.len(), 40);
        for fixture in [inputs, CORPUS, PARSE_DIFFERENCES] {
            assert!(fixture.len() < 1_000_000);
        }
    }

    #[test]
    fn parse_differences_pin_both_outputs_and_their_causes() {
        let mut names = std::collections::HashSet::new();
        for row in PARSE_DIFFERENCES
            .lines()
            .filter(|row| !row.starts_with('#'))
        {
            let difference: Vec<_> = row.split('\t').collect();
            let name = difference[0];
            assert!(names.insert(name), "duplicate parse difference: {name}");
            assert!(!difference[1].is_empty(), "missing cause: {name}");
            let oracle = CORPUS
                .lines()
                .find(|row| row.split('\t').next() == Some(name))
                .unwrap();
            let mut fields: Vec<_> = oracle.split('\t').collect();
            assert_eq!(fields[2], difference[2], "{name} JVM page");
            assert_eq!(fields[3], difference[4], "{name} JVM fragment");
            assert!(
                difference[2] != difference[3] || difference[4] != difference[5],
                "{name} no longer differs"
            );
            // A Rust tree with other links or headings than the JVM's takes explicit values.
            for (field, value) in [(5, difference[6]), (4, difference[7])] {
                match value {
                    "" => {}
                    "-" => fields[field] = "",
                    value => fields[field] = value,
                }
            }
            let (page, fragment) = render_case(&fields);
            assert_eq!(page, unhex(difference[3]), "{name} Rust page");
            assert_eq!(fragment, unhex(difference[5]), "{name} Rust fragment");
        }
        assert_eq!(names.len(), 40);
    }

    #[test]
    fn escaped_html_comments_carry_source_ranges_across_line_endings_and_containers() {
        for name in [
            "sr-comment-1",
            "sr-comment-2",
            "sr-comment-3",
            "sr-comment-4",
            "sr-comment-5",
            "sr-comment-6",
        ] {
            check_case(name);
        }
    }

    #[test]
    fn raw_script_in_markdown_is_escaped_to_visible_text_not_live_markup() {
        let html = check_case("raw-script");
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn raw_img_onerror_in_markdown_is_escaped_to_visible_text() {
        let html = check_case("raw-img");
        assert!(html.contains("&lt;img"));
        assert!(!html.contains("<img src=x"));
        assert!(!html.contains("onerror=\"alert"));
    }

    #[test]
    fn allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out() {
        let html = check_case("quote-href");
        assert!(html.contains("href="));
        assert!(!html.contains("\"onmouseover=y"));
        assert!(html.contains("&quot;onmouseover=y"));
    }

    #[test]
    fn renders_every_supported_callout_with_a_fixed_accessible_title() {
        check_sections("supported-callouts");
        let html = check_case("supported-callouts");
        for kind in [
            crate::CalloutType::Note,
            crate::CalloutType::Tip,
            crate::CalloutType::Important,
            crate::CalloutType::Warning,
            crate::CalloutType::Caution,
        ] {
            assert!(html.contains(&format!("data-pb-callout=\"{}\"", kind.wire_value())));
        }
        assert!(html.contains("<p class=\"pb-callout-title\">NOTE</p>"));
        assert!(html.contains("<p class=\"pb-callout-title\">CAUTION</p>"));
        assert!(!html.contains("[!NOTE]"));
    }

    #[test]
    fn recognizes_marker_only_crlf_and_lazy_continuation_callouts() {
        check_sections("marker-only");
        check_sections("lazy-callout");
        let html = check_case("marker-only");
        assert!(html.contains("data-pb-callout=\"note\""));
        assert!(html.contains("<p class=\"pb-callout-title\">NOTE</p>"));
        let html = check_case("lazy-callout");
        assert!(html.contains("data-pb-callout=\"tip\""));
        assert!(html.contains("continued after a lazy continuation"));
    }

    #[test]
    fn renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once() {
        check_sections("tasks");
        let html = check_case("tasks");
        assert!(html.contains("class=\"task-list-item-checkbox\""));
        assert!(html.contains("aria-label=\"Completed task\""));
        assert!(html.contains("aria-label=\"Incomplete task\""));
        assert!(html.contains("checked=\"checked\""));
        assert!(html.contains("disabled=\"disabled\""));
        assert!(html.contains("outer open"));
        assert!(html.contains("nested done"));
        assert!(html.contains("nested uppercase"));
        assert!(html.contains("inline [x] prose"));
        assert!(html.contains("- [ ] code"));
    }

    #[test]
    fn renders_the_same_callout_deterministically_on_repeated_renders() {
        check_sections("stable-callout");
        assert_eq!(check_case("stable-callout"), check_case("stable-callout"));
    }

    #[test]
    fn missing_resolution_strips_every_navigable_attribute() {
        let row = CORPUS
            .lines()
            .find(|row| row.starts_with("nested-images\t"))
            .unwrap();
        let source = unhex(row.split('\t').nth(1).unwrap());
        let mut tree = SourceTree::parse(&source);
        let callouts = CalloutAdapter::apply(&mut tree);
        let html = write_html(&tree, &HtmlResolution::default(), &callouts);
        assert_eq!(html.matches("data-pb-link-error=\"unresolved\"").count(), 2);
        assert!(!html.contains("href="));
        assert!(!html.contains("src="));
    }

    #[test]
    fn supplied_absolute_byte_ranges_are_emitted_without_recounting_unicode() {
        let row = CORPUS
            .lines()
            .find(|row| row.starts_with("plain\t"))
            .unwrap();
        let fields: Vec<_> = row.split('\t').collect();
        let source = unhex(fields[1]);
        let mut tree = SourceTree::parse(&source);
        let callouts = CalloutAdapter::apply(&mut tree);
        let mut values = resolution(&tree, &fields, true);
        for range in values.source_ranges.values_mut() {
            range.start += 17;
            range.end += 17;
        }
        let html = write_html(&tree, &values, &callouts);
        assert!(html.contains("data-pb-src=\"17-24\""));
        assert!(html.contains("data-pb-src=\"26-68\""));
    }

    #[test]
    fn fifty_thousand_nested_quotes_render_on_a_two_mib_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let source = format!("{}[!NOTE]\n> body\n", "> ".repeat(50_000));
                let mut tree = SourceTree::parse(&source);
                let callouts = CalloutAdapter::apply(&mut tree);
                let html = write_html(&tree, &HtmlResolution::default(), &callouts);
                assert_eq!(html.matches("<blockquote>").count(), 49_999);
                assert_eq!(html.matches("data-pb-callout=").count(), 1);
                assert!(html.ends_with("</blockquote>\n"));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn wide_documents_have_linear_rendering_work() {
        fn measure(size: usize) -> (Duration, usize) {
            let source = "paragraph & \"quoted\"\n\n> [!NOTE]\n> body\n\n".repeat(size);
            let mut tree = SourceTree::parse(&source);
            let callouts = CalloutAdapter::apply(&mut tree);
            let values = HtmlResolution::default();
            let mut best = Duration::MAX;
            let mut bytes = 0;
            for _ in 0..3 {
                let start = Instant::now();
                let html = write_html(&tree, &values, &callouts);
                best = best.min(start.elapsed());
                bytes = html.len();
                assert_eq!(html.matches("data-pb-callout=").count(), size);
            }
            (best, bytes)
        }
        let (small, small_bytes) = measure(2_000);
        let (large, large_bytes) = measure(8_000);
        assert!(large_bytes >= small_bytes * 4 - 4);
        assert!(
            large < small * 10 + Duration::from_millis(30),
            "small={small:?}, large={large:?}"
        );
    }
}
