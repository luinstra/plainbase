//! Independent public renderer contracts, including raw HTML escaping and source attribution.
//!
//! Diagnostic labels:
//! - I1: source/block agreement.
//! - I2: valid byte ranges.
//! - I3: text attribution.
//! - I4: heading ids.
//! - I5: link occurrence ranges.
//! - I6: ranges-off behavior.
//! - I7: safe markup/escaping.

use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::ops::Range;

use plainbase_domain::content::TreePath;
use plainbase_domain::model::{BrokenReason, LinkOutcome};
use plainbase_domain::page::{EntryKind, FrontmatterBlock, Heading, PageIndexView};
use plainbase_domain::render::{MarkdownRenderer, RenderedPage, SourceBlock, SourceBlockKind};
use plainbase_markdown::{PAGE_OPTIONS, PulldownRenderer};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestRunner};
use pulldown_cmark::{Event, Options, Parser, TagEnd};

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/renderer-contracts/",
            $name
        ))
    };
}

const SEED: u64 = 0x5042_4d44_2026_1114;
const GENERATED_CASES: usize = 4096;

fn unescape(value: &str) -> String {
    let mut chars = value.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        out.push(if ch == '\\' {
            match chars.next().expect("fixture escape has a second character") {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '\\' => '\\',
                other => panic!("unknown fixture escape: {other}"),
            }
        } else {
            ch
        });
    }
    out
}

fn rows(data: &str, columns: usize) -> Vec<Vec<String>> {
    data.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<_> = line.split('\t').map(unescape).collect();
            assert_eq!(fields.len(), columns, "fixture row: {line:?}");
            fields
        })
        .collect()
}

fn decode_hex(value: &str) -> Vec<u8> {
    let bytes: Vec<_> = value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|hex| u8::from_str_radix(std::str::from_utf8(hex).unwrap(), 16).unwrap())
        .collect();
    assert_eq!(
        bytes.len() * 2,
        value.len(),
        "fixture hex has complete bytes"
    );
    bytes
}

struct Index(Vec<Vec<String>>);

impl Index {
    fn new() -> Self {
        let entries = rows(fixture!("index.tsv"), 3);
        assert_eq!(entries.len(), 4);
        Self(entries)
    }
}

impl PageIndexView for Index {
    fn kind_of(&self, path: &TreePath) -> Option<EntryKind> {
        self.0
            .iter()
            .find(|row| row[0] == path.value())
            .map(|row| match row[1].as_str() {
                "page" => EntryKind::Page,
                "asset" => EntryKind::Asset,
                other => panic!("unknown fixture entry kind: {other}"),
            })
    }

    fn page_url(&self, path: &TreePath) -> Option<String> {
        let path = path.value();
        self.0
            .iter()
            .find(|row| row[0] == path && row[1] == "page")
            .map(|row| row[2].clone())
    }

    fn asset_url(&self, path: &TreePath) -> String {
        let path = path.value();
        self.0
            .iter()
            .find(|row| row[0] == path && row[1] == "asset")
            .expect("renderer asks for a known asset")[2]
            .clone()
    }

    fn case_insensitive_matches(&self, path: &TreePath) -> Vec<TreePath> {
        self.0
            .iter()
            .filter(|row| row[0].eq_ignore_ascii_case(&path.value()))
            .map(|row| TreePath::require(&row[0]).unwrap())
            .collect()
    }
}

fn source_path() -> TreePath {
    TreePath::require("source.md").unwrap()
}

// Delimiters are read from original bytes, including CR-only lines and invalid metadata bytes.
fn body_start(source: &[u8]) -> usize {
    let bom = usize::from(source.starts_with(b"\xef\xbb\xbf")) * 3;
    let mut lines = Vec::new();
    let mut start = bom;
    let mut cursor = bom;
    while cursor < source.len() {
        if matches!(source[cursor], b'\r' | b'\n') {
            let end = cursor;
            cursor += 1;
            if source[end] == b'\r' && source.get(cursor) == Some(&b'\n') {
                cursor += 1;
            }
            lines.push((start..end, cursor));
            start = cursor;
        } else {
            cursor += 1;
        }
    }
    lines.push((start..source.len(), source.len()));
    if lines[0].1 == lines[0].0.end || &source[lines[0].0.clone()] != b"---" {
        return bom;
    }
    lines
        .iter()
        .skip(1)
        .find(|(line, _)| matches!(&source[line.clone()], b"---" | b"..."))
        .map_or(bom, |(_, end)| *end)
}

fn ranges_on(source: &[u8]) -> bool {
    source.len() <= i32::MAX as usize && std::str::from_utf8(&source[body_start(source)..]).is_ok()
}

fn parser_body(source: &[u8], start: usize) -> Option<String> {
    let mut bytes = std::str::from_utf8(&source[start..])
        .ok()?
        .as_bytes()
        .to_vec();
    for cursor in 0..bytes.len() {
        if bytes[cursor] == b'\r' && bytes.get(cursor + 1) != Some(&b'\n') {
            bytes[cursor] = b'\n';
        }
    }
    Some(String::from_utf8(bytes).unwrap())
}

#[derive(Debug)]
struct Violation {
    invariant: &'static str,
    detail: String,
}

fn violation(invariant: &'static str, detail: impl Into<String>) -> Violation {
    Violation {
        invariant,
        detail: detail.into(),
    }
}

// Decode only after checking raw spellings, so HTML parser repair cannot hide an escaping defect.
fn escaped(raw: &str) -> Result<String, Violation> {
    let mut decoded = String::new();
    let mut rest = raw;
    while !rest.is_empty() {
        let ch = rest.chars().next().unwrap();
        if ch == '&' {
            let (spelling, value) = [
                ("&amp;", '&'),
                ("&lt;", '<'),
                ("&gt;", '>'),
                ("&quot;", '"'),
            ]
            .into_iter()
            .find(|(spelling, _)| rest.starts_with(spelling))
            .ok_or_else(|| violation("I7", format!("unescaped ampersand in {raw:?}")))?;
            decoded.push(value);
            rest = &rest[spelling.len()..];
        } else {
            if matches!(ch, '<' | '>' | '"') {
                return Err(violation("I7", format!("unescaped {ch:?} in {raw:?}")));
            }
            decoded.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    Ok(decoded)
}

fn allowed_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "div"
            | "pre"
            | "code"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "thead"
            | "tbody"
            | "tr"
            | "th"
            | "td"
            | "hr"
            | "sup"
            | "sub"
            | "dl"
            | "dt"
            | "dd"
            | "em"
            | "strong"
            | "del"
            | "a"
            | "img"
            | "br"
            | "input"
    )
}

fn allowed_attribute(tag: &str, name: &str) -> bool {
    match name {
        "data-pb-src" => matches!(
            tag,
            "p" | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "blockquote"
                | "div"
                | "pre"
                | "ul"
                | "ol"
                | "li"
                | "table"
                | "hr"
                | "dl"
                | "dt"
                | "dd"
        ),
        "id" => matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "div"),
        "class" => matches!(tag, "div" | "p" | "code" | "li" | "input" | "sup"),
        "data-pb-callout" | "role" => tag == "div",
        "start" => tag == "ol",
        "align" => matches!(tag, "th" | "td"),
        "href" => tag == "a",
        "src" | "alt" => tag == "img",
        "title" | "data-pb-link-error" | "data-pb-link-target" | "data-pb-link-src" => {
            matches!(tag, "a" | "img")
        }
        "type" | "disabled" | "checked" | "aria-label" => tag == "input",
        _ => false,
    }
}

fn parse_range(value: &str) -> Result<Range<usize>, Violation> {
    let (start, end) = value
        .split_once('-')
        .ok_or_else(|| violation("I2", format!("bad source range: {value:?}")))?;
    let decimal = |part: &str| {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(violation("I2", format!("bad source offset: {part:?}")));
        }
        part.parse::<usize>()
            .map_err(|_| violation("I2", format!("source offset overflow: {part:?}")))
    };
    let range = decimal(start)?..decimal(end)?;
    if range.is_empty() {
        return Err(violation("I2", format!("empty source range: {value:?}")));
    }
    Ok(range)
}

#[derive(Debug)]
struct Element {
    tag: String,
    attrs: BTreeMap<String, String>,
    parent: Option<usize>,
    source: Option<Range<usize>>,
    link_source: Option<Range<usize>>,
}

#[derive(Debug, Default)]
struct Html {
    elements: Vec<Element>,
}

fn name_end(bytes: &[u8], start: usize) -> usize {
    start
        + bytes[start..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'-')
            .count()
}

fn skip_space(bytes: &[u8], cursor: &mut usize) {
    while bytes.get(*cursor).is_some_and(u8::is_ascii_whitespace) {
        *cursor += 1;
    }
}

fn scan(html: &str, ranges: bool) -> Result<Html, Violation> {
    let bytes = html.as_bytes();
    let mut cursor = 0;
    let mut stack: Vec<usize> = Vec::new();
    let mut result = Html::default();
    while cursor < bytes.len() {
        if bytes[cursor] != b'<' {
            let end = cursor
                + bytes[cursor..]
                    .iter()
                    .position(|byte| *byte == b'<')
                    .unwrap_or(bytes.len() - cursor);
            let text = escaped(&html[cursor..end])?;
            if ranges
                && !text.chars().all(char::is_whitespace)
                && !stack
                    .iter()
                    .any(|index| result.elements[*index].source.is_some())
            {
                return Err(violation("I3", format!("unattributed text: {text:?}")));
            }
            cursor = end;
            continue;
        }
        cursor += 1;
        let closing = bytes.get(cursor) == Some(&b'/');
        cursor += usize::from(closing);
        let end = name_end(bytes, cursor);
        let tag = &html[cursor..end];
        if !allowed_tag(tag) {
            return Err(violation("I7", format!("unknown tag: {tag:?}")));
        }
        cursor = end;
        if closing {
            skip_space(bytes, &mut cursor);
            if bytes.get(cursor) != Some(&b'>')
                || stack
                    .pop()
                    .is_none_or(|index| result.elements[index].tag != tag)
            {
                return Err(violation("I7", format!("unbalanced closing tag: {tag}")));
            }
            cursor += 1;
            continue;
        }
        let mut attrs = BTreeMap::new();
        loop {
            let before_space = cursor;
            skip_space(bytes, &mut cursor);
            if matches!(bytes.get(cursor), Some(b'/' | b'>')) {
                break;
            }
            if cursor == before_space {
                return Err(violation(
                    "I7",
                    format!("missing attribute separator in {tag}"),
                ));
            }
            let end = name_end(bytes, cursor);
            let name = &html[cursor..end];
            if !allowed_attribute(tag, name) {
                return Err(violation("I7", format!("unknown attribute {tag}[{name}]")));
            }
            cursor = end;
            skip_space(bytes, &mut cursor);
            let value = if bytes.get(cursor) == Some(&b'=') {
                cursor += 1;
                skip_space(bytes, &mut cursor);
                if bytes.get(cursor) != Some(&b'"') {
                    return Err(violation("I7", format!("unquoted attribute {name}")));
                }
                cursor += 1;
                let end = cursor
                    + bytes[cursor..]
                        .iter()
                        .position(|byte| *byte == b'"')
                        .ok_or_else(|| violation("I7", format!("unterminated attribute {name}")))?;
                let value = escaped(&html[cursor..end])?;
                cursor = end + 1;
                value
            } else if matches!(name, "checked" | "disabled") {
                cursor = end;
                String::new()
            } else {
                return Err(violation("I7", format!("missing attribute value {name}")));
            };
            if attrs.insert(name.to_owned(), value).is_some() {
                return Err(violation("I7", format!("duplicate attribute {name}")));
            }
        }
        let void = matches!(tag, "hr" | "br" | "img" | "input");
        if bytes.get(cursor) == Some(&b'/') {
            if !void {
                return Err(violation("I7", format!("self-closing non-void tag {tag}")));
            }
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'>') {
            return Err(violation("I7", format!("unterminated tag {tag}")));
        }
        cursor += 1;
        if attrs.contains_key("data-pb-link-error")
            && (attrs.contains_key("href") || attrs.contains_key("src"))
        {
            return Err(violation("I7", format!("broken {tag} has an active URL")));
        }
        let source = attrs
            .get("data-pb-src")
            .map(|value| parse_range(value))
            .transpose()?;
        let link_source = attrs
            .get("data-pb-link-src")
            .map(|value| parse_range(value))
            .transpose()?;
        if !ranges && (source.is_some() || link_source.is_some()) {
            return Err(violation("I6", "source attribute with ranges off"));
        }
        if let Some(link) = &link_source {
            let ancestor = stack
                .iter()
                .rev()
                .find_map(|index| result.elements[*index].source.as_ref());
            if ancestor.is_none_or(|range| range.start > link.start || link.end > range.end) {
                return Err(violation(
                    "I5",
                    format!("link range {link:?} outside nearest ancestor {ancestor:?}"),
                ));
            }
        }
        let index = result.elements.len();
        result.elements.push(Element {
            tag: tag.to_owned(),
            attrs,
            parent: stack.last().copied(),
            source,
            link_source,
        });
        if !void {
            stack.push(index);
        }
    }
    if !stack.is_empty() {
        return Err(violation("I7", "unclosed output tags"));
    }
    Ok(result)
}

fn check_range(source: &[u8], range: &Range<usize>) -> Result<(), Violation> {
    let boundary = |offset: usize| {
        offset == source.len() || source.get(offset).is_some_and(|byte| byte & 0xc0 != 0x80)
    };
    if range.start < body_start(source)
        || range.is_empty()
        || range.end > source.len()
        || range.end > i32::MAX as usize
        || !boundary(range.start)
        || !boundary(range.end)
    {
        return Err(violation(
            "I2",
            format!("range {range:?} is outside raw body boundaries"),
        ));
    }
    Ok(())
}

fn heading_level(tag: &str) -> Option<i32> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn check_page(source: &[u8], page: &RenderedPage) -> Result<Html, Violation> {
    let ranges = ranges_on(source);
    let html = scan(&page.html, ranges)?;
    if !ranges && !page.blocks.is_empty() {
        return Err(violation("I6", "blocks with ranges off"));
    }
    let attributed: Vec<_> = html
        .elements
        .iter()
        .filter_map(|element| element.source.clone())
        .collect();
    let blocks: Vec<_> =
        page.blocks
            .iter()
            .map(|block| {
                Ok(usize::try_from(block.start)
                    .map_err(|_| violation("I2", "negative block start"))?
                    ..usize::try_from(block.end)
                        .map_err(|_| violation("I2", "negative block end"))?)
            })
            .collect::<Result<_, Violation>>()?;
    if attributed != blocks {
        return Err(violation(
            "I1",
            format!("HTML ranges {attributed:?} != blocks {blocks:?}"),
        ));
    }
    for element in &html.elements {
        for range in element.source.iter().chain(element.link_source.iter()) {
            check_range(source, range)?;
        }
    }
    let headings: Vec<_> = html
        .elements
        .iter()
        .filter(|element| heading_level(&element.tag).is_some())
        .collect();
    if headings.len() != page.headings.len() {
        return Err(violation(
            "I4",
            "heading count differs between HTML and metadata",
        ));
    }
    let mut ids = BTreeSet::new();
    for (element, heading) in headings.iter().zip(&page.headings) {
        if heading_level(&element.tag) != Some(heading.level)
            || element.attrs.get("id") != Some(&heading.id)
            || !ids.insert(&heading.id)
        {
            return Err(violation(
                "I4",
                format!("heading id/level mismatch or duplicate: {heading:?}"),
            ));
        }
        if ranges {
            let Some((start, end)) = heading.byte_start.zip(heading.byte_end) else {
                return Err(violation("I1", "heading has no byte range"));
            };
            let range = start..end;
            check_range(source, &range)?;
            if element.source.as_ref() != Some(&range)
                || !page.blocks.iter().any(|block| {
                    block.kind == SourceBlockKind::Heading
                        && usize::try_from(block.start).ok() == Some(start)
                        && usize::try_from(block.end).ok() == Some(end)
                })
            {
                return Err(violation(
                    "I1",
                    "heading bytes differ from its attributed block",
                ));
            }
        } else if heading.byte_start.is_some() || heading.byte_end.is_some() {
            return Err(violation("I6", "heading byte range with ranges off"));
        }
    }
    check_links(&html, page, ranges)?;
    Ok(html)
}

fn is_footnote_anchor(html: &Html, element: &Element) -> bool {
    element.parent.is_some_and(|parent| {
        html.elements[parent].attrs.get("class").map(String::as_str) == Some("footnote-reference")
    })
}

fn check_links(html: &Html, page: &RenderedPage, ranges: bool) -> Result<(), Violation> {
    let elements: Vec<_> = html
        .elements
        .iter()
        .filter(|element| {
            matches!(element.tag.as_str(), "a" | "img") && !is_footnote_anchor(html, element)
        })
        .collect();
    if elements.len() != page.links.len() {
        return Err(violation(
            "I7",
            format!(
                "{} HTML links/images != {} reports",
                elements.len(),
                page.links.len()
            ),
        ));
    }
    for (element, link) in elements.iter().zip(&page.links) {
        let url_attribute = if element.tag == "a" { "href" } else { "src" };
        match &link.outcome {
            LinkOutcome::Broken { reason } => {
                if element.attrs.contains_key("href")
                    || element.attrs.contains_key("src")
                    || element.attrs.get("data-pb-link-error").map(String::as_str)
                        != Some(reason.wire_value())
                    || element.attrs.get("data-pb-link-target") != Some(&link.target)
                {
                    return Err(violation(
                        "I7",
                        format!("broken link/image not inert or target changed: {link:?}"),
                    ));
                }
                if ranges && element.link_source.is_none() {
                    return Err(violation(
                        "I5",
                        "broken link/image missing occurrence range",
                    ));
                }
            }
            outcome => {
                if element.attrs.get(url_attribute).map(String::as_str) != outcome.resolved_url()
                    || element.attrs.contains_key("data-pb-link-error")
                {
                    return Err(violation(
                        "I7",
                        format!("resolved {url_attribute} differs from outcome: {link:?}"),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn check_fragment(html: &str) -> Result<(), Violation> {
    let html = scan(html, false)?;
    if html
        .elements
        .iter()
        .any(|element| heading_level(&element.tag).is_some() && element.attrs.contains_key("id"))
    {
        return Err(violation("I6", "fragment heading carries a page id"));
    }
    Ok(())
}

fn check_hooks(html: &str, ranges: bool) {
    let html = scan(html, ranges).unwrap();
    for element in &html.elements {
        let class = element
            .attrs
            .get("class")
            .map(String::as_str)
            .unwrap_or_default();
        if element.tag == "code" && class.starts_with("language-") {
            let parent = &html.elements[element.parent.expect("fenced code has a parent")];
            assert_eq!(parent.tag, "pre");
            assert_eq!(parent.source.is_some(), ranges);
        }
        if element.tag == "li" && class == "task-list-item" {
            let parent = &html.elements[element.parent.expect("task item has a list parent")];
            assert!(matches!(parent.tag.as_str(), "ul" | "ol"));
        }
        if element.tag == "input" {
            assert_eq!(class, "task-list-item-checkbox");
            assert_eq!(
                element.attrs.get("type").map(String::as_str),
                Some("checkbox")
            );
            assert!(element.attrs.contains_key("disabled"));
            let label = if element.attrs.contains_key("checked") {
                "Completed task"
            } else {
                "Incomplete task"
            };
            assert_eq!(
                element.attrs.get("aria-label").map(String::as_str),
                Some(label)
            );
            let mut parent = element.parent;
            while parent.is_some_and(|index| html.elements[index].tag != "li") {
                parent = html.elements[parent.unwrap()].parent;
            }
            assert_eq!(
                html.elements[parent.expect("checkbox belongs to a task item")]
                    .attrs
                    .get("class")
                    .map(String::as_str),
                Some("task-list-item")
            );
        }
        if class == "pb-callout" {
            assert_eq!(element.attrs.get("role").map(String::as_str), Some("note"));
            assert!(element.attrs.contains_key("data-pb-callout"));
            assert_eq!(element.source.is_some(), ranges);
        }
        if element.tag == "table" {
            assert_eq!(element.source.is_some(), ranges);
        }
    }
}

fn page_options() -> Options {
    let expected = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_DEFINITION_LIST;
    assert_eq!(PAGE_OPTIONS, expected, "public page options changed");
    PAGE_OPTIONS
}

#[derive(Default)]
struct Floor(BTreeSet<String>);

impl Floor {
    fn tag(&mut self, edge: &str, tag: TagEnd) {
        let name = match tag {
            TagEnd::Paragraph => "Paragraph",
            TagEnd::Heading(_) => "Heading",
            TagEnd::BlockQuote(kind) => {
                let kind = if kind.is_some() {
                    "BlockQuote(Some)"
                } else {
                    "BlockQuote(None)"
                };
                self.0.insert(format!("{edge}({kind})"));
                "BlockQuote"
            }
            TagEnd::CodeBlock => "CodeBlock",
            TagEnd::HtmlBlock => "HtmlBlock",
            TagEnd::List(_) => "List",
            TagEnd::Item => "Item",
            TagEnd::FootnoteDefinition => "FootnoteDefinition",
            TagEnd::DefinitionList => "DefinitionList",
            TagEnd::DefinitionListTitle => "DefinitionListTitle",
            TagEnd::DefinitionListDefinition => "DefinitionListDefinition",
            TagEnd::Table => "Table",
            TagEnd::TableHead => "TableHead",
            TagEnd::TableRow => "TableRow",
            TagEnd::TableCell => "TableCell",
            TagEnd::Emphasis => "Emphasis",
            TagEnd::Strong => "Strong",
            TagEnd::Strikethrough => "Strikethrough",
            TagEnd::Link => "Link",
            TagEnd::Image => "Image",
            TagEnd::Superscript | TagEnd::Subscript | TagEnd::MetadataBlock(_) => {
                panic!("disabled parser tag reached the floor: {tag:?}")
            }
        };
        self.0.insert(format!("{edge}({name})"));
    }

    fn parser(&mut self, source: &[u8]) {
        let start = FrontmatterBlock::detect(source).body_start();
        if source.len() > i32::MAX as usize || std::str::from_utf8(&source[start..]).is_err() {
            return;
        }
        if start > 0 {
            self.0.insert("body_start > 0".to_owned());
        }
        let body = parser_body(source, start).unwrap();
        for event in Parser::new_ext(&body, page_options()) {
            let name = match event {
                Event::Start(tag) => {
                    self.tag("Start", tag.to_end());
                    continue;
                }
                Event::End(tag) => {
                    self.tag("End", tag);
                    continue;
                }
                Event::Text(_) => "Text",
                Event::Html(_) => "Html",
                Event::Rule => "Rule",
                Event::Code(_) => "Code",
                Event::InlineHtml(_) => "InlineHtml",
                Event::SoftBreak => "SoftBreak",
                Event::HardBreak => "HardBreak",
                Event::TaskListMarker(_) => "TaskListMarker",
                Event::FootnoteReference(_) => "FootnoteReference",
                Event::InlineMath(_) | Event::DisplayMath(_) => {
                    panic!("disabled math reached the floor")
                }
            };
            self.0.insert(name.to_owned());
        }
    }

    fn outcomes(&mut self, source: &[u8], html: &Html, page: &RenderedPage) {
        if !ranges_on(source) {
            return;
        }
        // Validate link occurrence pairing before counting any outcome.
        check_links(html, page, true).unwrap();
        let elements = html.elements.iter().filter(|element| {
            matches!(element.tag.as_str(), "a" | "img") && !is_footnote_anchor(html, element)
        });
        for (element, link) in elements.zip(&page.links) {
            let name = match (element.tag.as_str(), link.target.as_str(), &link.outcome) {
                (
                    "a",
                    "missing.md",
                    LinkOutcome::Broken {
                        reason: BrokenReason::Missing,
                    },
                ) => "broken link",
                (
                    "img",
                    "missing.png",
                    LinkOutcome::Broken {
                        reason: BrokenReason::Missing,
                    },
                ) => "broken image",
                ("a", "resolved.md", LinkOutcome::Page { page, .. }) => {
                    assert_eq!(page.value(), link.target);
                    "resolved href"
                }
                ("img", "resolved.png", LinkOutcome::Asset { asset, .. }) => {
                    assert_eq!(asset.value(), link.target);
                    "resolved src"
                }
                _ => continue,
            };
            self.0.insert(name.to_owned());
        }
    }

    fn missing(&self) -> Vec<&'static str> {
        fixture!("floor.txt")
            .lines()
            .filter(|name| !self.0.contains(*name))
            .collect()
    }

    fn require(&self, context: &str) {
        let missing = self.missing();
        assert!(
            missing.is_empty(),
            "{context}: missing constructs: {}",
            missing.join(", ")
        );
    }
}

fn check_render(renderer: &dyn MarkdownRenderer, source: &[u8], context: &str, floor: &mut Floor) {
    let path = source_path();
    let page = renderer.render(&path, source);
    assert_eq!(
        renderer.sections(&path, source),
        page.sections,
        "{context}: search sections; source={source:?}"
    );
    let html = check_page(source, &page).unwrap_or_else(|error| {
        panic!(
            "{context}: {}: {}; source={source:?}; HTML={:?}",
            error.invariant, error.detail, page.html
        )
    });
    floor.parser(source);
    floor.outcomes(source, &html, &page);
    let fragment = renderer.render_fragment(&path, &String::from_utf8_lossy(source));
    check_fragment(&fragment).unwrap_or_else(|error| panic!("{context}: fragment: {error:?}"));
}

fn deterministic_cases() -> Vec<Vec<String>> {
    let mut cases = rows(fixture!("corpus.tsv"), 2);
    cases.extend(rows(fixture!("alphabet.tsv"), 2));
    cases
}

fn generated_contracts(renderer: &dyn MarkdownRenderer, seed: u64) {
    eprintln!(
        "renderer contracts seed={seed:#018x}; {GENERATED_CASES} token cases + {GENERATED_CASES} arbitrary-byte cases"
    );
    let alphabet = rows(fixture!("alphabet.tsv"), 2);
    assert_eq!(alphabet.len(), 75);
    let tokens: Vec<_> = alphabet.into_iter().map(|mut row| row.remove(1)).collect();
    let markdown = (
        any::<bool>(),
        proptest::collection::vec(proptest::sample::select(tokens), 0..129),
    )
        .prop_map(|(frontmatter, tokens)| {
            let prefix = if frontmatter {
                "---\ntitle: floor\n---\n"
            } else {
                ""
            };
            format!("{prefix}{}", tokens.concat())
        });
    let bytes = proptest::collection::vec(any::<u8>(), 0..513);
    let mut runner = TestRunner::new(Config {
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: None,
        ..Config::default()
    });
    let mut token_count = 0;
    let mut byte_count = 0;
    // Neither deterministic controls nor arbitrary bytes may satisfy the Markdown floor.
    let mut floor = Floor::default();
    let mut byte_floor = Floor::default();
    for case in 0..GENERATED_CASES {
        let source = markdown.new_tree(&mut runner).unwrap().current();
        check_render(
            renderer,
            source.as_bytes(),
            &format!("seed={seed:#x} tokens[{case}]"),
            &mut floor,
        );
        token_count += 1;
        let source = bytes.new_tree(&mut runner).unwrap().current();
        check_render(
            renderer,
            &source,
            &format!("seed={seed:#x} bytes[{case}]"),
            &mut byte_floor,
        );
        byte_count += 1;
    }
    assert_eq!(
        (token_count, byte_count),
        (GENERATED_CASES, GENERATED_CASES)
    );
    floor.require(&format!("generated Markdown seed={seed:#018x}"));
    eprintln!(
        "renderer contracts complete seed={seed:#018x}; {token_count} token cases + {byte_count} arbitrary-byte cases; floor={}/{}",
        floor.0.len(),
        fixture!("floor.txt").lines().count()
    );
}

#[test]
fn scanner_rejects_unattributed_text_unsafe_markup_and_unescaped_values() {
    let cases = rows(fixture!("scanner.tsv"), 4);
    assert_eq!(cases.len(), 22);
    for row in cases {
        let result = scan(&row[3], row[1].parse().unwrap());
        if row[2] == "ok" {
            assert!(result.is_ok(), "{}: {result:?}", row[0]);
        } else {
            assert_eq!(result.unwrap_err().invariant, row[2], "{}", row[0]);
        }
    }
}

#[test]
fn independent_frontmatter_offsets_follow_raw_line_boundaries() {
    let cases = rows(fixture!("frontmatter.tsv"), 4);
    assert_eq!(cases.len(), 10);
    for row in cases {
        assert_eq!(
            body_start(row[1].as_bytes()),
            row[2].parse::<usize>().unwrap(),
            "{}",
            row[0]
        );
        assert_eq!(
            parser_body(row[1].as_bytes(), body_start(row[1].as_bytes())).as_deref(),
            Some(row[3].as_str()),
            "{}",
            row[0]
        );
    }
}

#[test]
fn range_and_heading_oracles_reject_inconsistent_metadata() {
    let cases = rows(fixture!("range-oracles.tsv"), 6);
    assert_eq!(cases.len(), 16);
    for row in cases {
        let headings = row[3]
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(|line| {
                let fields: Vec<_> = line.split('|').collect();
                assert_eq!(fields.len(), 5);
                Heading {
                    level: fields[0].parse().unwrap(),
                    text: fields[1].to_owned(),
                    id: fields[2].to_owned(),
                    byte_start: (!fields[3].is_empty()).then(|| fields[3].parse().unwrap()),
                    byte_end: (!fields[4].is_empty()).then(|| fields[4].parse().unwrap()),
                }
            })
            .collect();
        let blocks = row[4]
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (kind, range) = line.split_once(':').unwrap();
                let (start, end) = range.split_once('-').unwrap();
                SourceBlock {
                    start: start.parse().unwrap(),
                    end: end.parse().unwrap(),
                    kind: match kind {
                        "Paragraph" => SourceBlockKind::Paragraph,
                        "Heading" => SourceBlockKind::Heading,
                        other => panic!("unknown fixture block kind: {other}"),
                    },
                }
            })
            .collect();
        let page = RenderedPage {
            html: row[2].clone(),
            headings,
            blocks,
            links: Vec::new(),
            sections: Vec::new(),
        };
        let result = check_page(&decode_hex(&row[1]), &page);
        if row[5] == "ok" {
            assert!(result.is_ok(), "{}: {result:?}", row[0]);
        } else {
            assert_eq!(result.unwrap_err().invariant, row[5], "{}", row[0]);
        }
    }
}

#[test]
fn renderer_contracts_hold_for_controls_fixed_seed_and_arbitrary_bytes() {
    assert_eq!(fixture!("floor.txt").lines().count(), 58);
    let index = Index::new();
    let renderer = PulldownRenderer::new(&index);
    let mut floor = Floor::default();
    let controls = deterministic_cases();
    assert!(
        controls
            .iter()
            .any(|row| body_start(row[1].as_bytes()) > 0 && ranges_on(row[1].as_bytes())),
        "ranges-on frontmatter control is required"
    );
    for row in &controls {
        check_render(&renderer, row[1].as_bytes(), &row[0], &mut floor);
        if row[0] == "headings" {
            let page = renderer.render(&source_path(), row[1].as_bytes());
            let html = scan(&page.html, true).unwrap();
            assert_eq!(html.elements[0].tag, "h1");
            assert!(html.elements[0].parent.is_none());
        }
    }
    // Random generation can widen coverage but cannot rescue missing deterministic controls.
    floor.require("deterministic controls");
    assert_eq!(controls.len(), 95);
    eprintln!(
        "renderer contracts deterministic controls={}; floor=58/58",
        controls.len()
    );
    generated_contracts(&renderer, SEED);
    if let Some(seed) = std::env::var_os("PLAINBASE_RENDERER_CONTRACT_SEED") {
        let seed = seed.to_str().expect("seed is UTF-8");
        let seed = seed
            .strip_prefix("0x")
            .map_or_else(|| seed.parse(), |hex| u64::from_str_radix(hex, 16))
            .expect("PLAINBASE_RENDERER_CONTRACT_SEED is a decimal or 0x-prefixed u64");
        if seed != SEED {
            generated_contracts(&renderer, seed);
        }
    }
}

#[test]
fn reachability_floor_names_removed_definition_list_constructs() {
    let controls = deterministic_cases();
    let mut complete = Floor::default();
    let mut removed = Floor::default();
    for row in &controls {
        complete.parser(row[1].as_bytes());
        if row[0] != "definition-list" {
            removed.parser(row[1].as_bytes());
        }
    }
    for name in [
        "Start(DefinitionList)",
        "End(DefinitionList)",
        "Start(DefinitionListTitle)",
        "End(DefinitionListTitle)",
        "Start(DefinitionListDefinition)",
        "End(DefinitionListDefinition)",
    ] {
        assert!(
            !complete.missing().contains(&name),
            "missing construct: {name}"
        );
        assert!(
            removed.missing().contains(&name),
            "missing-construct control did not detect {name}"
        );
    }
}

#[test]
fn invalid_body_bytes_disable_ranges_but_invalid_metadata_does_not() {
    let cases = rows(fixture!("invalid.tsv"), 4);
    assert_eq!(cases.len(), 4);
    let index = Index::new();
    let renderer = PulldownRenderer::new(&index);
    let mut floor = Floor::default();
    for row in cases {
        let bytes = decode_hex(&row[1]);
        assert_eq!(
            body_start(&bytes),
            row[2].parse::<usize>().unwrap(),
            "{}",
            row[0]
        );
        assert_eq!(
            ranges_on(&bytes),
            row[3].parse::<bool>().unwrap(),
            "{}",
            row[0]
        );
        check_render(&renderer, &bytes, &row[0], &mut floor);
    }
}

#[test]
fn enabled_features_and_fragment_exclusions_keep_public_hooks() {
    let cases = rows(fixture!("features.tsv"), 5);
    assert_eq!(cases.len(), 19);
    let index = Index::new();
    let renderer = PulldownRenderer::new(&index);
    for row in cases {
        let html = match row[1].as_str() {
            "page" => {
                let page = renderer.render(&source_path(), row[2].as_bytes());
                check_page(row[2].as_bytes(), &page).unwrap();
                page.html
            }
            "fragment" => {
                let html = renderer.render_fragment(&source_path(), &row[2]);
                check_fragment(&html).unwrap();
                html
            }
            mode => panic!("unknown fixture mode {mode}"),
        };
        check_hooks(&html, row[1] == "page");
        for required in row[3].split('\n').filter(|part| !part.is_empty()) {
            assert!(
                html.contains(required),
                "{}: missing {required:?}: {html}",
                row[0]
            );
        }
        for forbidden in row[4].split('\n').filter(|part| !part.is_empty()) {
            assert!(
                !html.contains(forbidden),
                "{}: forbidden {forbidden:?}: {html}",
                row[0]
            );
        }
    }
}

#[test]
fn historical_adr_heading_keeps_literal_brackets_and_stable_id() {
    let cases = rows(fixture!("headings.tsv"), 5);
    assert_eq!(cases.len(), 1);
    let index = Index::new();
    let renderer = PulldownRenderer::new(&index);
    for row in cases {
        let page = renderer.render(&source_path(), row[1].as_bytes());
        check_page(row[1].as_bytes(), &page).unwrap();
        let headings: Vec<_> = page
            .headings
            .iter()
            .map(|heading| (heading.level, heading.text.as_str(), heading.id.as_str()))
            .collect();
        assert_eq!(
            headings,
            [(row[2].parse().unwrap(), row[3].as_str(), row[4].as_str())],
            "{}",
            row[0]
        );
    }
}

#[test]
fn autolink_literals_follow_gfm_boundaries_trimming_and_exclusions() {
    let cases = rows(fixture!("autolinks.tsv"), 5);
    assert_eq!(cases.len(), 37);
    let index = Index::new();
    let renderer = PulldownRenderer::new(&index);
    for row in cases {
        let page = renderer.render(&source_path(), row[1].as_bytes());
        check_page(row[1].as_bytes(), &page).unwrap();
        let targets: Vec<_> = page.links.iter().map(|link| link.target.as_str()).collect();
        let expected: Vec<_> = row[2]
            .split('\n')
            .filter(|target| !target.is_empty())
            .collect();
        assert_eq!(targets, expected, "{}: {}", row[0], page.html);
        for link in &page.links {
            if link.target.starts_with("http")
                || link.target.starts_with("HTTPS")
                || link.target.starts_with("mailto:")
            {
                assert_eq!(
                    link.outcome,
                    LinkOutcome::External {
                        url: link.target.clone()
                    },
                    "{}",
                    row[0]
                );
            }
        }
        if !row[3].is_empty() {
            assert_eq!(page.headings.len(), 1);
            assert_eq!(
                (&*page.headings[0].text, &*page.headings[0].id),
                (row[3].as_str(), row[4].as_str())
            );
        }
    }
}

#[test]
fn deeply_nested_markdown_renders_on_a_bounded_stack() {
    let cases = rows(fixture!("depth.tsv"), 5);
    assert_eq!(cases.len(), 7);
    for row in cases {
        let n = row[2].parse::<usize>().unwrap();
        let source = format!("{}{}{}", row[1].repeat(n), row[3], row[4].repeat(n)).into_bytes();
        eprintln!(
            "bounded-stack case={}, bytes={}, stack=262144",
            row[0],
            source.len()
        );
        std::thread::Builder::new()
            .name(row[0].clone())
            .stack_size(256 * 1024)
            .spawn(move || {
                let index = Index::new();
                let renderer = PulldownRenderer::new(&index);
                black_box(renderer.render(&source_path(), &source));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

fn linearity_input(row: &[String], n: usize) -> Vec<u8> {
    match row[1].as_str() {
        "repeat" => format!("{}{}", row[2].repeat(n), row[3]).into_bytes(),
        "table" => format!(
            "|{}\n|{}\n|{}\n",
            " a |".repeat(n),
            " --- |".repeat(n),
            " b |".repeat(n)
        )
        .into_bytes(),
        "url" => format!("https://x.io/{}", row[2].repeat(n)).into_bytes(),
        mode => panic!("unknown linearity generator {mode}"),
    }
}

mod section_boundaries {
    use super::*;
    use pulldown_cmark::{Alignment, BlockQuoteKind, CodeBlockKind, HeadingLevel, LinkType, Tag};

    fn cases() -> Vec<Vec<String>> {
        let mut cases = rows(fixture!("section-block-entry.tsv"), 6);
        cases.extend(rows(fixture!("section-inline.tsv"), 6));
        cases.extend(rows(fixture!("section-attribution.tsv"), 6));
        assert_eq!(cases.len(), 26);
        cases
    }

    #[test]
    fn parser_reach_checks_every_fixture_before_section_assertions() {
        let cases = cases();
        let parsed: Vec<Vec<_>> = cases
            .iter()
            .map(|row| {
                let events: Vec<_> = Parser::new_ext(&row[1], page_options()).collect();
                eprintln!("parser reach {}: {events:?}", row[0]);
                events
            })
            .collect();
        for (row, events) in cases.iter().zip(&parsed) {
            let require = |expected: &[Event<'_>]| {
                assert!(
                    events.windows(expected.len()).any(|part| part == expected),
                    "{}: missing contiguous parser events {expected:?}; actual={events:?}",
                    row[0]
                );
            };
            use Event::{Code, End, HardBreak, InlineHtml, Rule, SoftBreak, Start, Text};
            let table = Tag::Table(vec![Alignment::None; 2]);
            let link = Tag::Link {
                link_type: LinkType::Inline,
                dest_url: "resolved.md".into(),
                title: "".into(),
                id: "".into(),
            };
            let image = Tag::Image {
                link_type: LinkType::Inline,
                dest_url: "resolved.png".into(),
                title: "".into(),
                id: "".into(),
            };
            match row[0].as_str() {
                "nested-list" | "section-attribution" => require(&[
                    Text("outer open".into()),
                    Start(Tag::List(None)),
                    Start(Tag::Item),
                    Text("nested done".into()),
                    End(TagEnd::Item),
                ]),
                "rule" => require(&[Text("a".into()), Rule, Text("b".into())]),
                "nested-ordered" => require(&[
                    Text("unordered before".into()),
                    Start(Tag::List(Some(1))),
                    Start(Tag::Item),
                    Text("ordered after".into()),
                    End(TagEnd::Item),
                    End(TagEnd::List(true)),
                ]),
                "fenced-code" => require(&[
                    Text("fence before".into()),
                    Start(Tag::CodeBlock(CodeBlockKind::Fenced("text".into()))),
                    Text("code after\n".into()),
                    End(TagEnd::CodeBlock),
                ]),
                "quote" => require(&[
                    Text("quote before".into()),
                    Start(Tag::BlockQuote(None)),
                    Start(Tag::Paragraph),
                    Text("quoted after".into()),
                    End(TagEnd::Paragraph),
                    End(TagEnd::BlockQuote(None)),
                ]),
                "callout" => require(&[
                    Text("alert before".into()),
                    Start(Tag::BlockQuote(Some(BlockQuoteKind::Note))),
                    Start(Tag::Paragraph),
                    Text("alert after".into()),
                    End(TagEnd::Paragraph),
                    End(TagEnd::BlockQuote(Some(BlockQuoteKind::Note))),
                ]),
                "html-block" => {
                    require(&[Text("html before".into()), Start(Tag::HtmlBlock)]);
                    require(&[End(TagEnd::HtmlBlock), Text("html after".into())]);
                    assert!(events.iter().any(|event| matches!(event, Event::Html(_))));
                }
                "tight-table" => require(&[
                    Text("table before".into()),
                    Start(table),
                    Start(Tag::TableHead),
                    Start(Tag::TableCell),
                    Text("head left".into()),
                    End(TagEnd::TableCell),
                    Start(Tag::TableCell),
                    Text("head right".into()),
                    End(TagEnd::TableCell),
                    End(TagEnd::TableHead),
                    Start(Tag::TableRow),
                    Start(Tag::TableCell),
                    Text("cell left".into()),
                    End(TagEnd::TableCell),
                    Start(Tag::TableCell),
                    Text("cell right".into()),
                    End(TagEnd::TableCell),
                    End(TagEnd::TableRow),
                    End(TagEnd::Table),
                ]),
                "loose-table-control" => {
                    require(&[
                        Start(Tag::Paragraph),
                        Text("table before".into()),
                        End(TagEnd::Paragraph),
                        Start(table),
                        Start(Tag::TableHead),
                    ]);
                    require(&[
                        End(TagEnd::Table),
                        Start(Tag::Paragraph),
                        Text("table after".into()),
                        End(TagEnd::Paragraph),
                    ]);
                }
                "light-table-noninterrupt-control" => {
                    require(&[
                        Text("table before".into()),
                        SoftBreak,
                        Text("head left | head right".into()),
                        SoftBreak,
                        Text("--- | ---".into()),
                        SoftBreak,
                        Text("cell left | cell right".into()),
                    ]);
                    assert!(
                        !events
                            .iter()
                            .any(|event| matches!(event, Start(Tag::Table(_))))
                    );
                }
                "indented-code-control" => {
                    require(&[
                        Start(Tag::Paragraph),
                        Text("indent before".into()),
                        End(TagEnd::Paragraph),
                        Start(Tag::CodeBlock(CodeBlockKind::Indented)),
                        Text("code after\n".into()),
                        End(TagEnd::CodeBlock),
                        Start(Tag::Paragraph),
                        Text("indent tail".into()),
                        End(TagEnd::Paragraph),
                    ]);
                }
                "indented-noninterrupt-control" => {
                    require(&[
                        Text("indent before".into()),
                        SoftBreak,
                        Text("code continuation".into()),
                    ]);
                    assert!(
                        !events
                            .iter()
                            .any(|event| matches!(event, Start(Tag::CodeBlock(_))))
                    );
                }
                "definition-list" => require(&[
                    Start(Tag::DefinitionList),
                    Start(Tag::DefinitionListTitle),
                    Text("term".into()),
                    End(TagEnd::DefinitionListTitle),
                    Start(Tag::DefinitionListDefinition),
                    Text("definition first".into()),
                    End(TagEnd::DefinitionListDefinition),
                    Start(Tag::DefinitionListDefinition),
                    Text("definition second".into()),
                    End(TagEnd::DefinitionListDefinition),
                    End(TagEnd::DefinitionList),
                ]),
                "footnote" => require(&[
                    Text("note before".into()),
                    Start(Tag::FootnoteDefinition("r1".into())),
                    Start(Tag::Paragraph),
                    Text("note after".into()),
                    End(TagEnd::Paragraph),
                    End(TagEnd::FootnoteDefinition),
                ]),
                "task-items" => require(&[
                    Start(Tag::Item),
                    Event::TaskListMarker(false),
                    Text("task first".into()),
                    End(TagEnd::Item),
                    Start(Tag::Item),
                    Event::TaskListMarker(true),
                    Text("task second".into()),
                    End(TagEnd::Item),
                ]),
                "paragraphs" => require(&[
                    Start(Tag::Paragraph),
                    Text("paragraph first".into()),
                    End(TagEnd::Paragraph),
                    Start(Tag::Paragraph),
                    Text("paragraph second".into()),
                    End(TagEnd::Paragraph),
                ]),
                "inline-emphasis" | "inline-strong" | "inline-strike" | "inline-link"
                | "inline-image" => {
                    let tag = match row[0].as_str() {
                        "inline-emphasis" => Tag::Emphasis,
                        "inline-strong" => Tag::Strong,
                        "inline-strike" => Tag::Strikethrough,
                        "inline-link" => link,
                        "inline-image" => image,
                        _ => unreachable!(),
                    };
                    let end = tag.to_end();
                    require(&[
                        Text("pre".into()),
                        Start(tag),
                        Text("mid".into()),
                        End(end),
                        Text("post".into()),
                    ]);
                }
                "inline-code" => {
                    require(&[Text("pre".into()), Code("mid".into()), Text("post".into())])
                }
                "image-children" => require(&[
                    Text("pre".into()),
                    Start(image.clone()),
                    Start(Tag::Emphasis),
                    Text("a".into()),
                    End(TagEnd::Emphasis),
                    Text(" ".into()),
                    Start(Tag::Strong),
                    Text("b".into()),
                    End(TagEnd::Strong),
                    Text(" ".into()),
                    Start(Tag::Strikethrough),
                    Text("c".into()),
                    End(TagEnd::Strikethrough),
                    Text(" ".into()),
                    Start(link),
                    Text("d".into()),
                    End(TagEnd::Link),
                    Text(" ".into()),
                    Code("e".into()),
                    Text(" ".into()),
                    Start(image),
                    Text("f".into()),
                    End(TagEnd::Image),
                    Text(" g".into()),
                    InlineHtml("<span>".into()),
                    Text("h".into()),
                    InlineHtml("</span>".into()),
                    Text("i".into()),
                    End(TagEnd::Image),
                    Text("post".into()),
                ]),
                "inline-html" => require(&[
                    Text("pre".into()),
                    InlineHtml("<span>".into()),
                    Text("mid".into()),
                    InlineHtml("</span>".into()),
                    Text("post".into()),
                ]),
                "breaks" => require(&[
                    Text("soft first".into()),
                    SoftBreak,
                    Text("soft second".into()),
                    HardBreak,
                    Text("hard third".into()),
                ]),
                other => panic!("missing parser reach assertion for {other}"),
            }
            if row[0] == "section-attribution" {
                let levels: Vec<_> = events
                    .iter()
                    .filter_map(|event| match event {
                        End(TagEnd::Heading(level)) => Some(*level),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    levels,
                    [
                        HeadingLevel::H2,
                        HeadingLevel::H3,
                        HeadingLevel::H2,
                        HeadingLevel::H2
                    ]
                );
            }
            eprintln!("parser reach verified {}", row[0]);
        }
    }

    fn assert_sections(row: &[String]) {
        let index = Index::new();
        let renderer = PulldownRenderer::new(&index);
        let path = source_path();
        let source = row[1].as_bytes();
        let page = renderer.render(&path, source);
        assert_eq!(
            renderer.sections(&path, source),
            page.sections,
            "{}: search sections",
            row[0]
        );
        let headings: Vec<_> = page
            .headings
            .iter()
            .map(|heading| format!("{}|{}|{}", heading.level, heading.text, heading.id))
            .collect();
        assert_eq!(
            headings,
            row[5].lines().collect::<Vec<_>>(),
            "{}: heading identity",
            row[0]
        );
        let ids: Vec<_> = page
            .sections
            .iter()
            .map(|section| section.heading_id.as_deref())
            .collect();
        let expected_ids: Vec<_> = row[2]
            .split('\n')
            .map(|id| (id != "-").then_some(id))
            .collect();
        assert_eq!(ids, expected_ids, "{}: section identity", row[0]);
        let text: Vec<_> = page
            .sections
            .iter()
            .map(|section| section.text.as_str())
            .collect();
        assert_eq!(
            text,
            row[3].split('\t').collect::<Vec<_>>(),
            "{}: exact section text",
            row[0]
        );
        let words: Vec<Vec<_>> = text
            .iter()
            .map(|text| text.split_whitespace().collect())
            .collect();
        let expected_words: Vec<Vec<_>> = row[4]
            .split('\t')
            .map(|text| text.split_whitespace().collect())
            .collect();
        assert_eq!(words, expected_words, "{}: exact per-section words", row[0]);
        if row[0] == "image-children" {
            assert_eq!(
                page.links.len(),
                1,
                "image children produce no separate reports"
            );
            assert_eq!(page.links[0].target, "resolved.png");
            assert_eq!(page.links[0].text, "a b c d e f ghi");
            let html = scan(&page.html, true).unwrap();
            let images: Vec<_> = html
                .elements
                .iter()
                .filter(|element| element.tag == "img")
                .collect();
            assert_eq!(images.len(), 1);
            assert_eq!(
                images[0].attrs.get("alt").map(String::as_str),
                Some("a b c d e f ghi")
            );
        }
        eprintln!("sections verified {}: {text:?}", row[0]);
    }

    #[test]
    fn inline_controls_keep_words_joined() {
        for row in rows(fixture!("section-inline.tsv"), 6) {
            assert_sections(&row);
        }
    }

    macro_rules! section_test {
        ($test:ident, $name:literal) => {
            #[test]
            fn $test() {
                let cases = cases();
                assert_sections(cases.iter().find(|row| row[0] == $name).unwrap());
            }
        };
    }

    section_test!(sections_nested_list_preserves_words, "nested-list");
    section_test!(sections_rule_preserves_words, "rule");
    section_test!(sections_nested_ordered_preserves_words, "nested-ordered");
    section_test!(sections_fenced_code_preserves_words, "fenced-code");
    section_test!(sections_quote_preserves_words, "quote");
    section_test!(sections_callout_preserves_words, "callout");
    section_test!(sections_html_block_preserves_words, "html-block");
    section_test!(sections_tight_table_preserves_words, "tight-table");
    section_test!(sections_loose_table_control, "loose-table-control");
    section_test!(
        sections_light_table_noninterrupt_control,
        "light-table-noninterrupt-control"
    );
    section_test!(sections_indented_code_control, "indented-code-control");
    section_test!(
        sections_indented_noninterrupt_control,
        "indented-noninterrupt-control"
    );
    section_test!(sections_definition_list_preserves_words, "definition-list");
    section_test!(sections_footnote_preserves_words, "footnote");
    section_test!(sections_task_items_control, "task-items");
    section_test!(sections_paragraphs_control, "paragraphs");
    section_test!(
        sections_heading_attribution_excludes_heading_words,
        "section-attribution"
    );
}

mod autolink_cache {
    use super::*;

    fn cases() -> Vec<Vec<String>> {
        let cases = rows(fixture!("autolink-cache.tsv"), 8);
        assert_eq!(cases.len(), 12);
        cases
    }

    fn require_parser_reach(cases: &[Vec<String>]) {
        let parsed: Vec<_> = cases
            .iter()
            .map(|row| {
                let events: Vec<_> = pulldown_cmark::TextMergeWithOffset::new(
                    Parser::new_ext(&row[2], page_options()).into_offset_iter(),
                )
                .collect();
                eprintln!("autolink parser reach {} ({}): {events:?}", row[0], row[1]);
                events
            })
            .collect();
        for (row, events) in cases.iter().zip(parsed) {
            assert_eq!(
                events,
                [
                    (
                        Event::Start(pulldown_cmark::Tag::Paragraph),
                        0..row[2].len()
                    ),
                    (Event::Text(row[2].as_str().into()), 0..row[2].len()),
                    (Event::End(TagEnd::Paragraph), 0..row[2].len()),
                ],
                "{}: plain paragraph Text must reach linkify",
                row[0]
            );
        }
    }

    #[test]
    fn parser_reach_checks_every_fixture_before_renderer_assertions() {
        require_parser_reach(&cases());
    }

    #[test]
    fn adversarial_family_keeps_literal_bytes_and_parser_reach() {
        let families = rows(fixture!("linearity.tsv"), 4);
        assert_eq!(families.len(), 15);
        let family = families
            .iter()
            .find(|row| row[0] == "backward-email-lookahead")
            .unwrap();
        assert_eq!(&family[1..], ["repeat", "a_www..", "_www.example.com@x"]);
        let mut cases = Vec::new();
        for (n, expected) in [
            (0, "_www.example.com@x"),
            (1, "a_www.._www.example.com@x"),
            (2, "a_www..a_www.._www.example.com@x"),
        ] {
            let input = linearity_input(family, n);
            assert_eq!(input, expected.as_bytes(), "family n={n}");
            cases.push(vec![
                format!("adversarial-family-n{n}"),
                "backward-email-lookahead".to_owned(),
                expected.to_owned(),
            ]);
        }
        require_parser_reach(&cases);
    }

    fn assert_case(name: &str) {
        let cases = cases();
        require_parser_reach(&cases);
        let row = cases.iter().find(|row| row[0] == name).unwrap();
        let targets: Vec<_> = row[3].lines().collect();
        let texts: Vec<_> = row[4].lines().collect();
        assert_eq!(targets.len(), texts.len(), "{name}: fixture link count");
        assert_eq!(
            row[5].lines().collect::<Vec<_>>(),
            vec!["External"; targets.len()],
            "{name}: literal fixture outcomes"
        );
        let index = Index::new();
        let renderer = PulldownRenderer::new(&index);
        let page = renderer.render(&source_path(), row[2].as_bytes());
        check_page(row[2].as_bytes(), &page).unwrap();
        assert_eq!(
            page.sections
                .iter()
                .map(|section| section.text.as_str())
                .collect::<Vec<_>>(),
            [row[6].as_str()],
            "{name}: exact source visible text"
        );
        assert_eq!(
            page.links
                .iter()
                .map(|link| link.target.as_str())
                .collect::<Vec<_>>(),
            targets,
            "{name}: exact targets in source order"
        );
        assert_eq!(
            page.links
                .iter()
                .map(|link| link.text.as_str())
                .collect::<Vec<_>>(),
            texts,
            "{name}: exact visible link text in source order"
        );
        for (link, target) in page.links.iter().zip(targets) {
            assert_eq!(
                link.outcome,
                LinkOutcome::External {
                    url: target.to_owned()
                },
                "{name}: literal External outcome"
            );
        }
        assert_eq!(
            page.html,
            format!("<p data-pb-src=\"0-{}\">{}</p>\n", row[2].len(), row[7]),
            "{name}: literal visible HTML and anchor ordering"
        );
    }

    macro_rules! regressions {
        ($($name:ident),+ $(,)?) => {$(
            #[test]
            fn $name() {
                assert_case(stringify!($name));
            }
        )+};
    }

    regressions!(
        backward_email_lookahead,
        invalid_email_suffix,
        failed_url_email_lookahead,
        multiple_www_prefixes,
        multiple_failed_www_prefixes,
        forward_cached_start,
        after_run_end,
        successful_email_precedence,
        underscore_final_control,
        underscore_penultimate_control,
        invalid_email_end_url_fallback,
        link_order_control,
    );
}

mod image_capture {
    use super::*;

    fn cases() -> Vec<Vec<String>> {
        let cases = rows(fixture!("image-capture-inputs.tsv"), 4);
        assert_eq!(cases.len(), 27);
        for mode in ["page", "fragment"] {
            for definition in ["defined", "undefined"] {
                for kind in ["ordinary", "emphasis", "links", "nested-image"] {
                    let name = format!("{mode}-{definition}-{kind}");
                    assert_eq!(cases.iter().filter(|row| row[0] == name).count(), 1);
                }
            }
        }
        cases
    }

    fn parser_events(row: &[String]) -> String {
        let page = row[1] == "page";
        assert!(page || row[1] == "fragment");
        let start = if page {
            body_start(row[3].as_bytes())
        } else {
            0
        };
        if page {
            assert_eq!(
                start,
                FrontmatterBlock::detect(row[3].as_bytes()).body_start()
            );
        }
        let body = parser_body(row[3].as_bytes(), start).unwrap();
        let options = if page {
            page_options()
        } else {
            page_options().difference(Options::ENABLE_FOOTNOTES)
        };
        let events: Vec<_> = pulldown_cmark::TextMergeWithOffset::new(
            Parser::new_ext(&body, options).into_offset_iter(),
        )
        .collect();
        format!("{events:?}")
    }

    #[test]
    fn configured_parser_reaches_every_matrix_row() {
        let cases = cases();
        let reach = rows(fixture!("image-capture-reach.tsv"), 3);
        let expected = rows(fixture!("image-capture-expected.tsv"), 5);
        let names = |rows: &[Vec<String>]| {
            rows.iter()
                .map(|row| row[0].clone())
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(names(&cases).len(), 27);
        assert_eq!(reach.len(), cases.len());
        assert_eq!(expected.len(), cases.len());
        assert_eq!(names(&reach), names(&cases));
        assert_eq!(names(&expected), names(&cases));
        for row in &cases {
            require_parser_reach(row);
        }
    }

    fn require_parser_reach(row: &[String]) {
        let reach = rows(fixture!("image-capture-reach.tsv"), 3);
        let expected = reach.iter().find(|entry| entry[0] == row[0]).unwrap();
        let actual = parser_events(row);
        assert_eq!(
            actual, expected[2],
            "{}: exact configured-parser reach",
            row[0]
        );
        eprintln!("image capture reach {} ({}): {actual}", row[0], expected[1]);
    }

    fn assert_case(name: &str) {
        let cases = cases();
        let row = cases.iter().find(|row| row[0] == name).unwrap();
        require_parser_reach(row);
        let expected = rows(fixture!("image-capture-expected.tsv"), 5);
        let expected = expected.iter().find(|row| row[0] == name).unwrap();
        let index = Index::new();
        let renderer = PulldownRenderer::new(&index);
        let page = (row[1] == "page").then(|| renderer.render(&source_path(), row[3].as_bytes()));
        let fragment;
        let html = if let Some(page) = &page {
            check_page(row[3].as_bytes(), page).unwrap();
            &page.html
        } else {
            fragment = renderer.render_fragment(&source_path(), &row[3]);
            check_fragment(&fragment).unwrap();
            &fragment
        };
        let scanned = scan(html, page.is_some()).unwrap();
        let alts: Vec<_> = scanned
            .elements
            .iter()
            .filter(|element| element.tag == "img")
            .map(|element| element.attrs.get("alt").unwrap().as_str())
            .collect();
        assert_eq!(
            alts,
            expected[2].lines().collect::<Vec<_>>(),
            "{name}: exact captured alt"
        );
        assert_eq!(
            *html, expected[1],
            "{name}: exact HTML, visible literals and anchor order"
        );
        if let Some(page) = &page {
            let reports: Vec<_> = page
                .links
                .iter()
                .map(|link| {
                    let outcome = match &link.outcome {
                        LinkOutcome::Page { page, url } => format!("Page|{}|{url}", page.value()),
                        LinkOutcome::Asset { asset, url } => {
                            format!("Asset|{}|{url}", asset.value())
                        }
                        other => panic!("{name}: unexpected public page outcome {other:?}"),
                    };
                    format!("{}|{}|{outcome}", link.target, link.text)
                })
                .collect();
            assert_eq!(
                reports,
                expected[3].lines().collect::<Vec<_>>(),
                "{name}: exact ordered public page reports"
            );
            assert_eq!(
                page.sections
                    .iter()
                    .map(|section| section.text.as_str())
                    .collect::<Vec<_>>(),
                [expected[4].as_str()],
                "{name}: exact public page section text"
            );
        } else {
            assert_eq!(&expected[3..], ["HTML-only", "HTML-only"]);
        }
        eprintln!("image capture contract verified {name}");
    }

    #[test]
    fn fragment_exact_witness_keeps_reference_inside_alt() {
        let cases = cases();
        let row = cases
            .iter()
            .find(|row| row[0] == "fragment-exact-witness")
            .unwrap();
        assert_eq!(row[3], "![a [^1] b](x.png)\n\n[^1]: n");
        assert_case("fragment-exact-witness");
    }

    macro_rules! regressions {
        ($($test:ident => $name:literal),+ $(,)?) => {$(
            #[test]
            fn $test() {
                assert_case($name);
            }
        )+};
    }

    regressions!(
        page_defined_ordinary => "page-defined-ordinary",
        page_defined_emphasis => "page-defined-emphasis",
        page_defined_links => "page-defined-links",
        page_defined_nested_image => "page-defined-nested-image",
        page_undefined_ordinary => "page-undefined-ordinary",
        page_undefined_emphasis => "page-undefined-emphasis",
        page_undefined_links => "page-undefined-links",
        page_undefined_nested_image => "page-undefined-nested-image",
        fragment_defined_ordinary => "fragment-defined-ordinary",
        fragment_defined_emphasis => "fragment-defined-emphasis",
        fragment_defined_links => "fragment-defined-links",
        fragment_defined_nested_image => "fragment-defined-nested-image",
        fragment_undefined_ordinary => "fragment-undefined-ordinary",
        fragment_undefined_emphasis => "fragment-undefined-emphasis",
        fragment_undefined_links => "fragment-undefined-links",
        fragment_undefined_nested_image => "fragment-undefined-nested-image",
        fragment_outer_link => "fragment-outer-link",
        page_outer_link => "page-outer-link",
        fragment_neighbors => "fragment-neighbors",
        fragment_escaping => "fragment-escaping",
        page_escaping => "page-escaping",
        page_balance => "page-balance",
        fragment_balance => "fragment-balance",
        fragment_outside_defined => "fragment-outside-defined",
        fragment_outside_undefined => "fragment-outside-undefined",
        fragment_outer_link_undefined => "fragment-outer-link-undefined",
    );
}

mod static_hooks {
    use super::*;

    #[test]
    fn all_five_callouts_keep_exact_wrapper_and_title_hooks() {
        let cases = rows(fixture!("static-hooks.tsv"), 6);
        assert_eq!(cases.len(), 9);
        let callouts: Vec<_> = cases.iter().filter(|row| row[0] == "callout").collect();
        assert_eq!(callouts.len(), 5);
        let index = Index::new();
        let renderer = PulldownRenderer::new(&index);
        for row in callouts {
            eprintln!(
                "configured-parser {}: {:?}",
                row[1],
                Parser::new_ext(&row[2], page_options()).collect::<Vec<_>>()
            );
            let page = renderer.render(&source_path(), row[2].as_bytes());
            let html = check_page(row[2].as_bytes(), &page).unwrap();
            let wrappers: Vec<_> = html
                .elements
                .iter()
                .enumerate()
                .filter(|(_, element)| element.tag == "div")
                .collect();
            assert_eq!(wrappers.len(), 1, "{}: callout wrapper", row[1]);
            let (wrapper_index, wrapper) = wrappers[0];
            for (attribute, expected) in [
                ("class", "pb-callout"),
                ("data-pb-callout", row[3].as_str()),
                ("role", "note"),
            ] {
                assert_eq!(
                    wrapper.attrs.get(attribute).map(String::as_str),
                    Some(expected),
                    "{}: {attribute}",
                    row[1]
                );
            }
            let titles: Vec<_> = html
                .elements
                .iter()
                .filter(|element| {
                    element.attrs.get("class").map(String::as_str) == Some("pb-callout-title")
                })
                .collect();
            assert_eq!(titles.len(), 1, "{}: visible title", row[1]);
            assert_eq!(titles[0].tag, "p", "{}", row[1]);
            assert_eq!(titles[0].parent, Some(wrapper_index), "{}", row[1]);
            assert!(
                page.html
                    .contains(&format!("<p class=\"pb-callout-title\">{}</p>", row[4])),
                "{}: exact visible title: {}",
                row[1],
                page.html
            );
        }
    }

    #[test]
    fn task_checkboxes_keep_source_checked_state_in_both_list_kinds() {
        let cases = rows(fixture!("static-hooks.tsv"), 6);
        assert_eq!(cases.len(), 9);
        let tasks: Vec<_> = cases.iter().filter(|row| row[0] == "task").collect();
        assert_eq!(tasks.len(), 4);
        let index = Index::new();
        let renderer = PulldownRenderer::new(&index);
        for row in tasks {
            let checked = row[5].parse::<bool>().unwrap();
            eprintln!(
                "configured-parser {}: {:?}",
                row[1],
                Parser::new_ext(&row[2], page_options()).collect::<Vec<_>>()
            );
            let page = renderer.render(&source_path(), row[2].as_bytes());
            let html = check_page(row[2].as_bytes(), &page).unwrap();
            let lists: Vec<_> = html
                .elements
                .iter()
                .enumerate()
                .filter(|(_, element)| matches!(element.tag.as_str(), "ul" | "ol"))
                .collect();
            assert_eq!(lists.len(), 1, "{}: source list", row[1]);
            let (list_index, list) = lists[0];
            assert_eq!(list.tag, row[3], "{}", row[1]);
            let items: Vec<_> = html
                .elements
                .iter()
                .enumerate()
                .filter(|(_, element)| element.tag == "li")
                .collect();
            assert_eq!(items.len(), 1, "{}: source item", row[1]);
            let (item_index, item) = items[0];
            assert_eq!(item.parent, Some(list_index), "{}", row[1]);
            assert_eq!(item.source, Some(0..row[2].len()), "{}", row[1]);
            assert_eq!(
                item.attrs.get("class").map(String::as_str),
                Some("task-list-item"),
                "{}",
                row[1]
            );
            let inputs: Vec<_> = html
                .elements
                .iter()
                .filter(|element| element.tag == "input")
                .collect();
            assert_eq!(
                inputs.len(),
                1,
                "{}: one checkbox for the source item",
                row[1]
            );
            let input = inputs[0];
            let mut parent = input.parent;
            while parent.is_some_and(|index| html.elements[index].tag != "li") {
                parent = html.elements[parent.unwrap()].parent;
            }
            assert_eq!(parent, Some(item_index), "{}: checkbox source item", row[1]);
            for (attribute, expected) in [
                ("class", "task-list-item-checkbox"),
                ("type", "checkbox"),
                ("aria-label", row[4].as_str()),
            ] {
                assert_eq!(
                    input.attrs.get(attribute).map(String::as_str),
                    Some(expected),
                    "{}: {attribute}",
                    row[1]
                );
            }
            assert!(input.attrs.contains_key("disabled"), "{}", row[1]);
            assert_eq!(
                input.attrs.contains_key("checked"),
                checked,
                "{}: source-specified checked state",
                row[1]
            );
        }
    }

    #[test]
    fn existing_footnote_definition_returns_blockquote_kind() {
        let cases = rows(fixture!("image-capture-inputs.tsv"), 4);
        let row = cases
            .iter()
            .find(|row| row[0] == "page-defined-ordinary")
            .unwrap();
        assert_eq!(&row[3].as_bytes()[27..34], b"[^1]: n");
        eprintln!(
            "configured-parser {}: {:?}",
            row[0],
            Parser::new_ext(&row[3], page_options()).collect::<Vec<_>>()
        );
        let index = Index::new();
        let renderer = PulldownRenderer::new(&index);
        let page = renderer.render(&source_path(), row[3].as_bytes());
        check_page(row[3].as_bytes(), &page).unwrap();
        let definitions: Vec<_> = page
            .blocks
            .iter()
            .filter(|block| block.start == 27 && block.end == 34)
            .collect();
        assert_eq!(
            definitions,
            [&SourceBlock {
                start: 27,
                end: 34,
                kind: SourceBlockKind::Blockquote,
            }]
        );
    }
}
