//! Renders page HTML and metadata or extracts search sections directly from parse events.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

use crate::autolink;
use plainbase_domain::{
    compat,
    content::TreePath,
    model::{LinkOutcome, PageLink},
    page::{FrontmatterBlock, Heading, PageIndexView},
    render::{
        HeadingIdAllocator, MarkdownRenderer, RenderedPage, RenderedSection, SourceBlock,
        SourceBlockKind,
    },
    service::{LinkContext, LinkResolver},
};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd,
    TextMergeWithOffset,
};
use std::{borrow::Cow, collections::HashMap, ops::Range};
use unicase::UniCase;

/// Syntax enabled for pages. Fragments use the same syntax without footnotes.
pub const PAGE_OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_GFM)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_DEFINITION_LIST);

const CHECKED_TASK_MARKER: &str = "<input class=\"task-list-item-checkbox\" type=\"checkbox\" disabled=\"disabled\" checked=\"checked\" aria-label=\"Completed task\" />";
const UNCHECKED_TASK_MARKER: &str = "<input class=\"task-list-item-checkbox\" type=\"checkbox\" disabled=\"disabled\" aria-label=\"Incomplete task\" />";
const FOOTNOTE_REFERENCE_START: &str = "<sup class=\"footnote-reference\"><a href=\"#fn:";
const FOOTNOTE_DEFINITION_START: &str = "<div class=\"footnote-definition\" id=\"fn:";
const CALLOUT_START: &str = "<div class=\"pb-callout\" data-pb-callout=\"";

/// The root-scoped view is borrowed; all mutable state belongs to one render call.
pub struct PulldownRenderer<'v> {
    index: &'v dyn PageIndexView,
}

impl<'v> PulldownRenderer<'v> {
    pub fn new(index: &'v dyn PageIndexView) -> Self {
        Self { index }
    }
}

impl MarkdownRenderer for PulldownRenderer<'_> {
    fn supports_replay(&self) -> bool {
        true
    }

    fn render(&self, source_path: &TreePath, source: &[u8]) -> RenderedPage {
        let (text, offset) = page_body(source);
        render(self.index, source_path, &text, offset, true)
    }

    fn sections(&self, _source_path: &TreePath, source: &[u8]) -> Vec<RenderedSection> {
        let (body, _) = page_body(source);
        let text = normalize_line_endings(&body);
        let events =
            TextMergeWithOffset::new(Parser::new_ext(&text, PAGE_OPTIONS).into_offset_iter());
        let mut sections = SectionText::default();
        let mut image_depth = 0;
        for (event, range) in events {
            match event {
                Event::Start(_) if image_depth > 0 => image_depth += 1,
                Event::End(_) if image_depth > 0 => image_depth -= 1,
                Event::Start(tag) => {
                    sections.boundary(tag.to_end());
                    match tag {
                        Tag::Heading { .. } => sections.open_heading(),
                        Tag::Image { .. } => image_depth = 1,
                        _ => {}
                    }
                }
                Event::End(TagEnd::Heading(_)) => {
                    sections.close_heading();
                }
                Event::End(tag) => sections.boundary(tag),
                Event::Text(text) | Event::Code(text) => sections.collect(&text),
                Event::SoftBreak => sections.collect(text.get(range).unwrap_or("\n")),
                Event::HardBreak => sections.collect("\n"),
                Event::Rule if image_depth == 0 => sections.separate(),
                Event::Rule
                | Event::Html(_)
                | Event::InlineHtml(_)
                | Event::InlineMath(_)
                | Event::DisplayMath(_)
                | Event::TaskListMarker(_)
                | Event::FootnoteReference(_) => {}
            }
        }
        sections.finish()
    }

    fn render_fragment(&self, source_path: &TreePath, markdown: &str) -> String {
        render(self.index, source_path, markdown, None, false).html
    }
}

fn page_body(source: &[u8]) -> (Cow<'_, str>, Option<usize>) {
    let start = FrontmatterBlock::detect(source).body_start();
    let body = source.get(start..).unwrap_or_default();
    let valid = std::str::from_utf8(body);
    let ranges = valid.is_ok() && i32::try_from(source.len()).is_ok();
    let text = valid.map_or_else(
        |_| Cow::Owned(compat::decode_to_string(body)),
        Cow::Borrowed,
    );
    (text, ranges.then_some(start))
}

fn normalize_line_endings(body: &str) -> Cow<'_, str> {
    // Replacing lone carriage returns preserves byte offsets while giving the parser real line endings.
    if body
        .as_bytes()
        .iter()
        .enumerate()
        .any(|(i, b)| *b == b'\r' && body.as_bytes().get(i + 1) != Some(&b'\n'))
    {
        Cow::Owned(
            body.char_indices()
                .map(|(i, c)| {
                    if c == '\r' && body.as_bytes().get(i + 1) != Some(&b'\n') {
                        '\n'
                    } else {
                        c
                    }
                })
                .collect::<String>(),
        )
    } else {
        Cow::Borrowed(body)
    }
}

fn render(
    index: &dyn PageIndexView,
    path: &TreePath,
    body: &str,
    offset: Option<usize>,
    page: bool,
) -> RenderedPage {
    let text = normalize_line_endings(body);
    let options = if page {
        PAGE_OPTIONS
    } else {
        PAGE_OPTIONS.difference(Options::ENABLE_FOOTNOTES)
    };
    let events: Vec<_> =
        TextMergeWithOffset::new(Parser::new_ext(&text, options).into_offset_iter()).collect();
    let mut writer = Writer {
        result: RenderedPage {
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
            blocks: Vec::new(),
        },
        resolver: LinkResolver::new(index),
        path,
        body: &text,
        offset,
        page,
        stack: Vec::new(),
        heading: None,
        image: None,
        links: Vec::new(),
        sections: SectionText::default(),
        code: false,
        footnotes: HashMap::new(),
        alignments: Vec::new(),
        cell: 0,
        table_head: false,
    };
    let mut literal_depth = 0usize;
    for (i, (event, range)) in events.iter().enumerate() {
        if literal_depth > 0 {
            match event {
                Event::Start(_) => literal_depth += 1,
                Event::End(_) => literal_depth -= 1,
                Event::Text(_)
                | Event::Code(_)
                | Event::Html(_)
                | Event::InlineHtml(_)
                | Event::FootnoteReference(_)
                | Event::SoftBreak
                | Event::HardBreak
                | Event::Rule
                | Event::TaskListMarker(_)
                | Event::InlineMath(_)
                | Event::DisplayMath(_) => {}
            }
            continue;
        }
        // Without footnotes the parser can resolve their labels as ordinary reference links.
        if !page
            && writer.image.is_none()
            && let Event::Start(Tag::Link { id, link_type, .. }) = event
            && id.starts_with('^')
            && matches!(
                link_type,
                LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut
            )
        {
            let literal = writer.body.get(range.clone()).unwrap_or_default();
            writer.sections.collect(literal);
            escape(&mut writer.result.html, literal);
            literal_depth = 1;
            continue;
        }
        if writer.image.is_some() {
            match event {
                Event::Start(_) => {
                    if let Some(image) = &mut writer.image {
                        image.depth += 1;
                    }
                }
                Event::End(_) => {
                    if let Some(image) = &mut writer.image {
                        image.depth -= 1;
                    }
                    if writer.image.as_ref().is_some_and(|image| image.depth == 0) {
                        writer.end_image();
                    }
                }
                Event::Text(text) | Event::Code(text) => writer.sections.collect(text),
                Event::SoftBreak => writer
                    .sections
                    .collect(writer.body.get(range.clone()).unwrap_or("\n")),
                Event::HardBreak => writer.sections.collect("\n"),
                Event::Html(_)
                | Event::InlineHtml(_)
                | Event::FootnoteReference(_)
                | Event::Rule
                | Event::TaskListMarker(_)
                | Event::InlineMath(_)
                | Event::DisplayMath(_) => {}
            }
            continue;
        }
        match event {
            Event::Start(tag) => {
                let task = events
                    .get(i + 1)
                    .is_some_and(|(e, _)| matches!(e, Event::TaskListMarker(_)))
                    || (events
                        .get(i + 1)
                        .is_some_and(|(e, _)| matches!(e, Event::Start(Tag::Paragraph)))
                        && events
                            .get(i + 2)
                            .is_some_and(|(e, _)| matches!(e, Event::TaskListMarker(_))));
                writer.start(tag, range, task);
            }
            Event::End(tag) => writer.end(*tag),
            Event::Text(text) => {
                writer.sections.collect(text);
                if writer.links.is_empty() && !writer.code {
                    writer.linkify(text);
                } else {
                    escape(&mut writer.result.html, text);
                }
            }
            Event::Code(text) => {
                writer.sections.collect(text);
                writer.result.html.push_str("<code>");
                escape(&mut writer.result.html, text);
                writer.result.html.push_str("</code>");
            }
            Event::Html(text)
            | Event::InlineHtml(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text) => escape(&mut writer.result.html, text),
            Event::SoftBreak => {
                writer
                    .sections
                    .collect(writer.body.get(range.clone()).unwrap_or("\n"));
                writer.result.html.push('\n');
            }
            Event::HardBreak => {
                writer.sections.collect("\n");
                writer.result.html.push_str("<br />\n");
            }
            Event::Rule => {
                writer.sections.separate();
                let attr = writer.block(SourceBlockKind::ThematicBreak, range);
                writer.result.html.push_str(&format!("<hr{attr} />\n"));
            }
            Event::TaskListMarker(checked) => writer.result.html.push_str(if *checked {
                CHECKED_TASK_MARKER
            } else {
                UNCHECKED_TASK_MARKER
            }),
            Event::FootnoteReference(label) => {
                let number = writer.footnote(label);
                writer.result.html.push_str(FOOTNOTE_REFERENCE_START);
                writer
                    .result
                    .html
                    .push_str(&format!("{number}\">{number}</a></sup>"));
            }
        }
    }
    writer.result.sections = writer.sections.finish();
    writer.result
}

struct HeadingCapture {
    level: i32,
    html: usize,
    attr: String,
    range: Option<Range<usize>>,
}
struct ImageCapture {
    depth: usize,
    slot: usize,
    text: usize,
    title: String,
    range: Range<usize>,
}
struct Writer<'a> {
    result: RenderedPage,
    resolver: LinkResolver<'a>,
    path: &'a TreePath,
    body: &'a str,
    offset: Option<usize>,
    page: bool,
    stack: Vec<TagEnd>,
    heading: Option<HeadingCapture>,
    image: Option<ImageCapture>,
    links: Vec<(usize, usize)>,
    sections: SectionText,
    code: bool,
    footnotes: HashMap<UniCase<String>, usize>,
    alignments: Vec<Alignment>,
    cell: usize,
    table_head: bool,
}

#[derive(Default)]
struct SectionText {
    collected: String,
    heading_start: Option<usize>,
    section: String,
    section_id: Option<String>,
    allocator: HeadingIdAllocator,
    sections: Vec<RenderedSection>,
}

impl SectionText {
    fn collect(&mut self, text: &str) {
        self.collected.push_str(text);
        if self.heading_start.is_none() {
            self.section.push_str(text);
        }
    }

    fn separate(&mut self) {
        if !self.section.is_empty() && !self.section.ends_with('\n') {
            self.section.push('\n');
        }
    }

    fn boundary(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph
            | TagEnd::CodeBlock
            | TagEnd::HtmlBlock
            | TagEnd::BlockQuote(_)
            | TagEnd::List(_)
            | TagEnd::Item
            | TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow
            | TagEnd::TableCell => self.separate(),
            TagEnd::Heading(_)
            | TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::Link
            | TagEnd::Image
            | TagEnd::MetadataBlock(_) => {}
        }
    }

    fn open_heading(&mut self) {
        self.close_section();
        self.heading_start = Some(self.collected.len());
    }

    fn close_heading(&mut self) -> (String, String) {
        let text = self
            .heading_start
            .take()
            .and_then(|start| self.collected.get(start..))
            .unwrap_or_default()
            .trim_end_matches([' ', '\t'])
            .to_owned();
        let id = self.allocator.allocate(&text);
        self.section_id = Some(id.clone());
        (id, text)
    }

    fn close_section(&mut self) {
        let text = self.section.trim_end().to_owned();
        self.section.clear();
        if self.section_id.is_some() || !text.is_empty() {
            self.sections.push(RenderedSection {
                heading_id: self.section_id.take(),
                text,
            });
        }
    }

    fn finish(mut self) -> Vec<RenderedSection> {
        self.close_section();
        self.sections
    }
}

impl Writer<'_> {
    fn range(&self, range: &Range<usize>) -> Option<Range<usize>> {
        if range.start >= range.end || self.body.get(range.clone()).is_none() {
            return None;
        }
        let offset = self.offset?;
        let start = offset.checked_add(range.start)?;
        let end = offset.checked_add(range.end)?;
        i32::try_from(start).ok()?;
        i32::try_from(end).ok()?;
        Some(start..end)
    }

    fn block(&mut self, kind: SourceBlockKind, range: &Range<usize>) -> String {
        let Some(range) = self.range(range) else {
            return String::new();
        };
        if let (Ok(start), Ok(end)) = (i32::try_from(range.start), i32::try_from(range.end)) {
            self.result.blocks.push(SourceBlock { start, end, kind });
            return format!(" data-pb-src=\"{start}-{end}\"");
        }
        String::new()
    }

    fn footnote(&mut self, label: &str) -> usize {
        let next = self.footnotes.len() + 1;
        *self
            .footnotes
            .entry(UniCase::new(label.to_owned()))
            .or_insert(next)
    }

    fn link(&mut self, target: String, image: bool) -> usize {
        let outcome = self.resolver.resolve(
            self.path,
            &target,
            if image {
                LinkContext::Image
            } else {
                LinkContext::Ordinary
            },
        );
        let slot = self.result.links.len();
        self.result.links.push(PageLink {
            target,
            text: String::new(),
            outcome,
        });
        slot
    }

    fn link_attrs(&self, slot: usize, image: bool, range: &Range<usize>, title: &str) -> String {
        let mut attrs = String::new();
        if let Some(link) = self.result.links.get(slot) {
            if let Some(url) = link.outcome.resolved_url() {
                attribute(&mut attrs, if image { "src" } else { "href" }, url);
            } else if let LinkOutcome::Broken { reason } = link.outcome {
                attribute(&mut attrs, "data-pb-link-error", reason.wire_value());
                attribute(&mut attrs, "data-pb-link-target", &link.target);
                if let Some(range) = self.range(range) {
                    attribute(
                        &mut attrs,
                        "data-pb-link-src",
                        &format!("{}-{}", range.start, range.end),
                    );
                }
            }
        }
        if !title.is_empty() {
            attribute(&mut attrs, "title", title);
        }
        attrs
    }

    fn linkify(&mut self, text: &str) {
        let mut end = 0;
        for link in autolink::find(text) {
            escape(
                &mut self.result.html,
                text.get(end..link.range.start).unwrap_or_default(),
            );
            let visible = text.get(link.range.clone()).unwrap_or_default();
            let slot = self.link(format!("{}{visible}", link.prefix), false);
            if let Some(link) = self.result.links.get_mut(slot) {
                link.text = visible.to_owned();
            }
            let attrs = self.link_attrs(slot, false, &(0..0), "");
            self.result.html.push_str(&format!("<a{attrs}>"));
            escape(&mut self.result.html, visible);
            self.result.html.push_str("</a>");
            end = link.range.end;
        }
        escape(&mut self.result.html, text.get(end..).unwrap_or_default());
    }

    fn start(&mut self, tag: &Tag<'_>, range: &Range<usize>, task: bool) {
        self.sections.boundary(tag.to_end());
        let (name, kind) = match tag {
            Tag::Paragraph => (
                "p",
                (self.stack.last() != Some(&TagEnd::Item)).then_some(SourceBlockKind::Paragraph),
            ),
            Tag::Heading { level, .. } => {
                self.sections.open_heading();
                let attr = self.block(SourceBlockKind::Heading, range);
                self.heading = Some(HeadingCapture {
                    level: *level as i32,
                    html: self.result.html.len(),
                    attr,
                    range: self.range(range),
                });
                self.stack.push(tag.to_end());
                return;
            }
            Tag::BlockQuote(kind) => {
                let attr = self.block(SourceBlockKind::Blockquote, range);
                if let Some(kind) = kind {
                    let (value, title) = match kind {
                        BlockQuoteKind::Note => ("note", "NOTE"),
                        BlockQuoteKind::Tip => ("tip", "TIP"),
                        BlockQuoteKind::Important => ("important", "IMPORTANT"),
                        BlockQuoteKind::Warning => ("warning", "WARNING"),
                        BlockQuoteKind::Caution => ("caution", "CAUTION"),
                    };
                    self.result.html.push_str(CALLOUT_START);
                    self.result
                        .html
                        .push_str(&format!("{value}\" role=\"note\"{attr}>"));
                    self.result
                        .html
                        .push_str(&format!("<p class=\"pb-callout-title\">{title}</p>\n"));
                } else {
                    self.result.html.push_str(&format!("<blockquote{attr}>\n"));
                }
                self.stack.push(tag.to_end());
                return;
            }
            Tag::CodeBlock(kind) => {
                self.code = true;
                let attr = self.block(SourceBlockKind::Code, range);
                self.result.html.push_str(&format!("<pre{attr}><code"));
                if let CodeBlockKind::Fenced(info) = kind
                    && let Some(language) = info.split_whitespace().next()
                {
                    attribute(
                        &mut self.result.html,
                        "class",
                        &format!("language-{language}"),
                    );
                }
                self.result.html.push('>');
                self.stack.push(tag.to_end());
                return;
            }
            Tag::HtmlBlock => ("p", Some(SourceBlockKind::HtmlBlock)),
            Tag::List(start) => {
                let attr = self.block(SourceBlockKind::List, range);
                self.result
                    .html
                    .push_str(if start.is_some() { "<ol" } else { "<ul" });
                if let Some(start) = start
                    && *start != 1
                {
                    attribute(&mut self.result.html, "start", &start.to_string());
                }
                self.result.html.push_str(&format!("{attr}>\n"));
                self.stack.push(tag.to_end());
                return;
            }
            Tag::Item => {
                let attr = self.block(SourceBlockKind::ListItem, range);
                self.result.html.push_str(if task {
                    "<li class=\"task-list-item\""
                } else {
                    "<li"
                });
                self.result.html.push_str(&format!("{attr}>"));
                self.stack.push(tag.to_end());
                return;
            }
            Tag::FootnoteDefinition(label) => {
                let number = self.footnote(label);
                let attr = self.block(SourceBlockKind::Blockquote, range);
                self.result.html.push_str(FOOTNOTE_DEFINITION_START);
                self.result.html.push_str(&format!("{number}\"{attr}>"));
                self.result.html.push_str(&format!(
                    "<sup class=\"footnote-definition-label\">{number}</sup>"
                ));
                self.stack.push(tag.to_end());
                return;
            }
            Tag::DefinitionList => ("dl", Some(SourceBlockKind::List)),
            Tag::DefinitionListTitle => ("dt", Some(SourceBlockKind::Paragraph)),
            Tag::DefinitionListDefinition => ("dd", Some(SourceBlockKind::ListItem)),
            Tag::Table(alignments) => {
                self.alignments.clone_from(alignments);
                ("table", Some(SourceBlockKind::Table))
            }
            Tag::TableHead => {
                self.table_head = true;
                self.cell = 0;
                self.result.html.push_str("<thead><tr>");
                self.stack.push(tag.to_end());
                return;
            }
            Tag::TableRow => {
                self.cell = 0;
                ("tr", None)
            }
            Tag::TableCell => {
                self.result
                    .html
                    .push_str(if self.table_head { "<th" } else { "<td" });
                let alignment = match self.alignments.get(self.cell) {
                    Some(Alignment::Left) => Some("left"),
                    Some(Alignment::Center) => Some("center"),
                    Some(Alignment::Right) => Some("right"),
                    Some(Alignment::None) | None => None,
                };
                if let Some(alignment) = alignment {
                    attribute(&mut self.result.html, "align", alignment);
                }
                self.result.html.push('>');
                self.cell += 1;
                self.stack.push(tag.to_end());
                return;
            }
            Tag::Emphasis => ("em", None),
            Tag::Strong => ("strong", None),
            Tag::Strikethrough => ("del", None),
            Tag::Superscript => ("sup", None),
            Tag::Subscript => ("sub", None),
            Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            } => {
                let target = if *link_type == LinkType::Email {
                    format!("mailto:{dest_url}")
                } else {
                    dest_url.to_string()
                };
                let slot = self.link(target, false);
                let attrs = self.link_attrs(slot, false, range, title);
                self.result.html.push_str(&format!("<a{attrs}>"));
                self.links.push((slot, self.sections.collected.len()));
                self.stack.push(tag.to_end());
                return;
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                let slot = self.link(dest_url.to_string(), true);
                self.image = Some(ImageCapture {
                    depth: 1,
                    slot,
                    text: self.sections.collected.len(),
                    title: title.to_string(),
                    range: range.clone(),
                });
                return;
            }
            Tag::MetadataBlock(_) => {
                self.stack.push(tag.to_end());
                return;
            }
        };
        let attr = kind.map(|kind| self.block(kind, range)).unwrap_or_default();
        self.result.html.push_str(&format!("<{name}{attr}>"));
        self.stack.push(tag.to_end());
    }

    fn end_image(&mut self) {
        if let Some(image) = self.image.take() {
            let alt = self
                .sections
                .collected
                .get(image.text..)
                .unwrap_or_default();
            if let Some(link) = self.result.links.get_mut(image.slot) {
                link.text = alt.to_owned();
            }
            let attrs = self.link_attrs(image.slot, true, &image.range, &image.title);
            self.result.html.push_str(&format!("<img{attrs}"));
            attribute(&mut self.result.html, "alt", alt);
            self.result.html.push_str(" />");
        }
    }

    fn end(&mut self, tag: TagEnd) {
        self.stack.pop();
        let close = match tag {
            TagEnd::Heading(_) => {
                if let Some(heading) = self.heading.take() {
                    let (id, text) = self.sections.close_heading();
                    let inner = self.result.html.split_off(heading.html);
                    self.result.html.push_str(&format!("<h{}", heading.level));
                    if self.page {
                        attribute(&mut self.result.html, "id", &id);
                    }
                    self.result.html.push_str(&format!(
                        "{}>{}</h{}>\n",
                        heading.attr,
                        inner.trim_end_matches([' ', '\t']),
                        heading.level
                    ));
                    self.result.headings.push(Heading {
                        id,
                        level: heading.level,
                        text,
                        byte_start: heading.range.as_ref().map(|r| r.start),
                        byte_end: heading.range.map(|r| r.end),
                    });
                }
                return;
            }
            TagEnd::Paragraph => "</p>\n",
            TagEnd::CodeBlock => {
                self.code = false;
                "</code></pre>\n"
            }
            TagEnd::HtmlBlock => "</p>\n",
            TagEnd::BlockQuote(kind) => {
                if kind.is_some() {
                    "</div>\n"
                } else {
                    "</blockquote>\n"
                }
            }
            TagEnd::List(ordered) => {
                if ordered {
                    "</ol>\n"
                } else {
                    "</ul>\n"
                }
            }
            TagEnd::Item => "</li>\n",
            TagEnd::FootnoteDefinition => "</div>\n",
            TagEnd::DefinitionList => "</dl>\n",
            TagEnd::DefinitionListTitle => "</dt>\n",
            TagEnd::DefinitionListDefinition => "</dd>\n",
            TagEnd::Table => "</tbody></table>\n",
            TagEnd::TableHead => {
                self.table_head = false;
                "</tr></thead><tbody>\n"
            }
            TagEnd::TableRow => "</tr>\n",
            TagEnd::TableCell => {
                if self.table_head {
                    "</th>"
                } else {
                    "</td>"
                }
            }
            TagEnd::Emphasis => "</em>",
            TagEnd::Strong => "</strong>",
            TagEnd::Strikethrough => "</del>",
            TagEnd::Superscript => "</sup>",
            TagEnd::Subscript => "</sub>",
            TagEnd::Link => {
                if let Some((slot, start)) = self.links.pop()
                    && let Some(link) = self.result.links.get_mut(slot)
                {
                    link.text = self
                        .sections
                        .collected
                        .get(start..)
                        .unwrap_or_default()
                        .to_owned();
                }
                "</a>"
            }
            TagEnd::Image | TagEnd::MetadataBlock(_) => "",
        };
        self.result.html.push_str(close);
        self.sections.boundary(tag);
    }
}

fn attribute(output: &mut String, name: &str, value: &str) {
    output.push(' ');
    output.push_str(name);
    output.push_str("=\"");
    escape(output, value);
    output.push('"');
}

pub(crate) fn escape(output: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            _ => output.push(c),
        }
    }
}
