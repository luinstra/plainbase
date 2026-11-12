//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/SelectionResolver.kt`.

use super::{
    AnchorLimits, AnchorSelection, KmpMatcher, QuoteCapture, QuoteCaptureError, strict_utf8,
};
use crate::page::{FrontmatterBlock, Heading};
use crate::render::SourceBlock;

/// A SPA block selection or agent quote to resolve against page bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SelectionRequest {
    Spa(Spa),
    Agent(Agent),
}

impl SelectionRequest {
    pub fn selected_text(&self) -> &str {
        match self {
            SelectionRequest::Spa(spa) => &spa.selected_text,
            SelectionRequest::Agent(agent) => &agent.selected_text,
        }
    }
}

/// Kotlin `SelectionRequest.Spa`. The bounds are Kotlin `Long`s, so a request can carry any 64-bit value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Spa {
    pub block_start: i64,
    pub block_end: i64,
    pub selected_text: String,
}

/// Kotlin `SelectionRequest.Agent`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Agent {
    pub selected_text: String,
}

/// Stable reasons a selection request cannot be resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionRefusal {
    InvalidAnchor,
    AnchorTooLarge,
    AnchorNotFound,
    AnchorNotUnique,
}

impl SelectionRefusal {
    /// Kotlin `SelectionRefusal.code`, the wire string.
    pub fn code(self) -> &'static str {
        match self {
            SelectionRefusal::InvalidAnchor => "invalid_anchor",
            SelectionRefusal::AnchorTooLarge => "anchor_too_large",
            SelectionRefusal::AnchorNotFound => "anchor_not_found",
            SelectionRefusal::AnchorNotUnique => "anchor_not_unique",
        }
    }
}

/// A captured quote or a refusal to resolve the requested selection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SelectionResult {
    Resolved(QuoteCapture),
    Refused(SelectionRefusal),
}

pub struct SelectionResolver;

impl SelectionResolver {
    /// Resolves `request` against the page's raw UTF-8 `raw` bytes. `blocks` and `headings` must come from
    /// rendering these same bytes; each block starts at or after the detected body start and its bounds lie on
    /// UTF-8 character boundaries. Stale block ends past EOF are refused. Other renderer invariants are a caller
    /// precondition. When there are no blocks, a strict UTF-8 body can still resolve Agent quotes; SPA requests
    /// and non-strict bodies return `SelectionRefusal::InvalidAnchor`.
    ///
    /// An `Err` is the `QuoteCapture::at` failure that Kotlin throws from here; see the comments at its call sites.
    pub fn resolve(
        raw: &[u8],
        blocks: &[SourceBlock],
        headings: &[Heading],
        request: &SelectionRequest,
    ) -> Result<SelectionResult, QuoteCaptureError> {
        let body_start = FrontmatterBlock::detect(raw).body_start();
        if blocks.is_empty()
            && (matches!(request, SelectionRequest::Spa(_))
                || !body_is_strict_utf8(raw, body_start))
        {
            return refused(SelectionRefusal::InvalidAnchor);
        }

        if matches!(request, SelectionRequest::Agent(agent) if agent.selected_text.is_empty()) {
            return refused(SelectionRefusal::InvalidAnchor);
        }
        // hazard 11: Kotlin catches the encoder's CharacterCodingException here (SelectionResolver.kt:60) and refuses
        // INVALID_ANCHOR. `strict_utf8` cannot fail on a Rust string, so a lone surrogate is refused where the text
        // enters as UTF-16, not here.
        let selected = strict_utf8(request.selected_text());

        match request {
            SelectionRequest::Agent(_) => resolve_agent(raw, body_start, headings, selected),
            SelectionRequest::Spa(spa) => {
                resolve_spa(raw, body_start, blocks, headings, spa, selected)
            }
        }
    }
}

fn resolve_agent(
    raw: &[u8],
    body_start: usize,
    headings: &[Heading],
    selected: &[u8],
) -> Result<SelectionResult, QuoteCaptureError> {
    if selected.len() > AnchorLimits::MAX_QUOTE_BYTES {
        return refused(SelectionRefusal::AnchorTooLarge);
    }
    let occurrences = KmpMatcher::scan(
        raw,
        body_start,
        raw.len(),
        selected,
        AnchorLimits::MAX_CANDIDATES,
    );
    if occurrences.count == 0 {
        return refused(SelectionRefusal::AnchorNotFound);
    }
    if occurrences.count > 1 {
        return refused(SelectionRefusal::AnchorNotUnique);
    }
    let start = single(&occurrences.first);
    let end = start + selected.len();
    // hazard 11: Kotlin throws from `QuoteCapture.at` here (SelectionResolver.kt:82). GuardedDiscussionFacade.kt:359
    // has no catch around it, so KtorServer.kt:605-614 answers it as a 500 `internal_error` (REST), and
    // PlainbaseMcpServer.kt:219-226 as an internal tool error (MCP). Returning it keeps a caller from `expect`ing it.
    let capture = QuoteCapture::at(raw, start, end, headings, AnchorSelection::Narrowed)?;
    Ok(SelectionResult::Resolved(capture))
}

fn resolve_spa(
    raw: &[u8],
    body_start: usize,
    blocks: &[SourceBlock],
    headings: &[Heading],
    request: &Spa,
    selected: &[u8],
) -> Result<SelectionResult, QuoteCaptureError> {
    // hazard 8: Kotlin widens each `Int` bound to `Long` and compares exactly (SelectionResolver.kt:93-94). A requested
    // value that equals no block bound, including a negative or out-of-range one, finds no block.
    let start_block = blocks
        .iter()
        .find(|block| i64::from(block.start) == request.block_start);
    let end_block = blocks
        .iter()
        .find(|block| i64::from(block.end) == request.block_end);
    let (Some(start_block), Some(end_block)) = (start_block, end_block) else {
        return refused(SelectionRefusal::InvalidAnchor);
    };
    // Kotlin refuses every negative bound: a negative start is before the body, and a negative end is not after the
    // start. A bound that does not fit `usize` is therefore refused the same way.
    let (Ok(start), Ok(end)) = (
        usize::try_from(start_block.start),
        usize::try_from(end_block.end),
    ) else {
        return refused(SelectionRefusal::InvalidAnchor);
    };
    if start >= end || end > raw.len() || start < body_start {
        return refused(SelectionRefusal::InvalidAnchor);
    }

    let (start, end, selection) = if selected.is_empty() {
        (start, end, AnchorSelection::Snapped)
    } else {
        let occurrences = KmpMatcher::scan(raw, start, end, selected, AnchorLimits::MAX_CANDIDATES);
        if occurrences.count == 1 {
            let found = single(&occurrences.first);
            (found, found + selected.len(), AnchorSelection::Narrowed)
        } else {
            (start, end, AnchorSelection::Snapped)
        }
    };
    if end - start > AnchorLimits::MAX_QUOTE_BYTES {
        return refused(SelectionRefusal::AnchorTooLarge);
    }
    // hazard 11: Kotlin throws from `QuoteCapture.at` here (SelectionResolver.kt:122). It reaches the callers as the
    // same throw as at SelectionResolver.kt:82: KtorServer.kt:605-614 (REST) and PlainbaseMcpServer.kt:219-226 (MCP).
    let capture = QuoteCapture::at(raw, start, end, headings, selection)?;
    Ok(SelectionResult::Resolved(capture))
}

// hazard 9: Kotlin decodes with the JDK UTF-8 decoder in REPORT mode (SelectionResolver.kt:126-128). It accepts exactly
// what `std::str::from_utf8` accepts (checked for `kt::decode_to_string_strict`).
// hazard 11: Kotlin catches the decoder's CharacterCodingException (SelectionResolver.kt:145) and returns false.
// `from_utf8` reports the failure as a value, so there is no exception to contain.
fn body_is_strict_utf8(raw: &[u8], body_start: usize) -> bool {
    std::str::from_utf8(&raw[body_start..]).is_ok()
}

fn refused(refusal: SelectionRefusal) -> Result<SelectionResult, QuoteCaptureError> {
    Ok(SelectionResult::Refused(refusal))
}

/// Kotlin `List.single()`: the only element, or a panic with the message Kotlin's exception carries. Both callers
/// have just seen a count of exactly one, and the scan keeps that occurrence, so neither panic is reachable.
fn single(list: &[usize]) -> usize {
    match list {
        [only] => *only,
        [] => panic!("List is empty."),
        _ => panic!("List has more than one element."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::SourceBlockKind;

    fn block(start: i32, end: i32, kind: SourceBlockKind) -> SourceBlock {
        SourceBlock { start, end, kind }
    }

    fn int(len: usize) -> i32 {
        i32::try_from(len).expect("a test page fits an Int")
    }

    fn spa(block_start: i64, block_end: i64, selected: &str) -> SelectionRequest {
        SelectionRequest::Spa(Spa {
            block_start,
            block_end,
            selected_text: selected.to_owned(),
        })
    }

    fn agent(selected: &str) -> SelectionRequest {
        SelectionRequest::Agent(Agent {
            selected_text: selected.to_owned(),
        })
    }

    fn resolved(result: Result<SelectionResult, QuoteCaptureError>) -> QuoteCapture {
        match result {
            Ok(SelectionResult::Resolved(capture)) => capture,
            Ok(SelectionResult::Refused(refusal)) => {
                panic!("expected a resolved quote, got {}", refusal.code())
            }
            Err(error) => panic!("expected a resolved quote, got {error:?}"),
        }
    }

    fn refuses(result: Result<SelectionResult, QuoteCaptureError>, expected: SelectionRefusal) {
        assert_eq!(result, Ok(SelectionResult::Refused(expected)));
    }

    #[test]
    fn spa_unique_selection_narrows() {
        let raw = b"bar\n\nfoo bar\n";
        let blocks = [
            block(0, 4, SourceBlockKind::Paragraph),
            block(5, 13, SourceBlockKind::Paragraph),
        ];
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &spa(5, 13, "bar"),
        ));
        assert_eq!(capture.fields().selection, AnchorSelection::Narrowed);
        assert_eq!(capture.fields().byte_start, 9);
        assert_eq!(capture.fields().byte_end, 12);
    }

    #[test]
    fn spa_overlapping_duplicate_snaps() {
        let raw = b"banana\n";
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &spa(0, i64::from(int(raw.len())), "ana"),
        ));
        assert_eq!(capture.fields().selection, AnchorSelection::Snapped);
        assert_eq!(capture.fields().quote, "banana\n");
    }

    #[test]
    fn spa_markup_selection_snaps() {
        let raw = b"**bold** text\n";
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &spa(0, i64::from(int(raw.len())), "bold text"),
        ));
        assert_eq!(capture.fields().selection, AnchorSelection::Snapped);
        assert_eq!(capture.fields().quote, "**bold** text\n");
    }

    #[test]
    fn spa_verbatim_cross_block_selection_narrows() {
        let raw = b"P1\n\nP2\n";
        let blocks = [
            block(0, 3, SourceBlockKind::Paragraph),
            block(4, 7, SourceBlockKind::Paragraph),
        ];
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &spa(0, 7, "P1\n\nP2"),
        ));
        assert_eq!(capture.fields().selection, AnchorSelection::Narrowed);
        assert_eq!(capture.fields().byte_start, 0);
        assert_eq!(capture.fields().byte_end, 6);
    }

    #[test]
    fn spa_cross_block_selection_with_another_separator_snaps() {
        let raw = b"P1\n\nP2\n";
        let blocks = [
            block(0, 3, SourceBlockKind::Paragraph),
            block(4, 7, SourceBlockKind::Paragraph),
        ];
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &spa(0, 7, "P1\nP2"),
        ));
        assert_eq!(capture.fields().selection, AnchorSelection::Snapped);
        assert_eq!(capture.fields().byte_start, 0);
        assert_eq!(capture.fields().byte_end, 7);
    }

    #[test]
    fn spa_non_boundary_offsets_are_invalid() {
        let raw = b"bar\n\nfoo bar\n";
        let blocks = [
            block(0, 4, SourceBlockKind::Paragraph),
            block(5, 13, SourceBlockKind::Paragraph),
        ];
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &spa(1, 13, "foo")),
            SelectionRefusal::InvalidAnchor,
        );
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &spa(5, 4, "foo")),
            SelectionRefusal::InvalidAnchor,
        );
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &spa(99_999_999_999, 13, "foo")),
            SelectionRefusal::InvalidAnchor,
        );
    }

    #[test]
    fn spa_stale_block_past_eof_is_invalid() {
        let raw = b"page\n";
        let blocks = [block(5, 6, SourceBlockKind::Paragraph)];
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &spa(5, 6, "x")),
            SelectionRefusal::InvalidAnchor,
        );
    }

    #[test]
    fn spa_stale_block_inside_frontmatter_is_invalid() {
        let raw = b"---\ntitle: New\n---\nbody\n";
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        refuses(
            SelectionResolver::resolve(
                raw,
                &blocks,
                &[],
                &spa(0, i64::from(int(raw.len())), "not present"),
            ),
            SelectionRefusal::InvalidAnchor,
        );
    }

    #[test]
    fn spa_shared_container_range_is_accepted() {
        let raw = b"  code\n";
        let blocks = [
            block(0, int(raw.len()), SourceBlockKind::ListItem),
            block(0, int(raw.len()), SourceBlockKind::Code),
        ];
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &spa(0, i64::from(int(raw.len())), "code"),
        ));
        assert_eq!(capture.fields().selection, AnchorSelection::Narrowed);
        assert_eq!(capture.fields().quote, "code");
    }

    #[test]
    fn spa_oversized_snap_is_refused() {
        let raw = vec![b'x'; 16_385];
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        refuses(
            SelectionResolver::resolve(
                &raw,
                &blocks,
                &[],
                &spa(0, i64::from(int(raw.len())), "missing"),
            ),
            SelectionRefusal::AnchorTooLarge,
        );
    }

    #[test]
    fn spa_narrowed_selection_at_the_limit_narrows() {
        let selected = format!("x{}y", "a".repeat(16_382));
        let raw = format!("{}{selected}{}", "z".repeat(100), "z".repeat(100)).into_bytes();
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        let capture = resolved(SelectionResolver::resolve(
            &raw,
            &blocks,
            &[],
            &spa(0, i64::from(int(raw.len())), &selected),
        ));
        assert_eq!(capture.fields().quote, selected);
        assert_eq!(capture.fields().selection, AnchorSelection::Narrowed);
    }

    #[test]
    fn spa_empty_selection_snaps() {
        let raw = b"Intro.\n\n---\n";
        let blocks = [block(8, 11, SourceBlockKind::ThematicBreak)];
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &spa(8, 11, ""),
        ));
        assert_eq!(capture.fields().selection, AnchorSelection::Snapped);
        assert_eq!(capture.fields().quote, "---");
    }

    #[test]
    fn agent_empty_selection_is_invalid() {
        let raw = b"body";
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &agent("")),
            SelectionRefusal::InvalidAnchor,
        );
    }

    #[test]
    fn agent_quote_counts() {
        let raw = b"banana";
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &agent("missing")),
            SelectionRefusal::AnchorNotFound,
        );
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &agent("a")),
            SelectionRefusal::AnchorNotUnique,
        );
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &agent("ana")),
            SelectionRefusal::AnchorNotUnique,
        );
        let unique = resolved(SelectionResolver::resolve(raw, &blocks, &[], &agent("ban")));
        assert_eq!(unique.fields().selection, AnchorSelection::Narrowed);
        assert_eq!(unique.fields().quote, "ban");
    }

    #[test]
    fn agent_oversized_selection_is_refused() {
        let selected = "q".repeat(16_385);
        let raw = selected.as_bytes();
        let blocks = [block(0, int(raw.len()), SourceBlockKind::Paragraph)];
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &agent(&selected)),
            SelectionRefusal::AnchorTooLarge,
        );
    }

    #[test]
    fn agent_never_searches_frontmatter() {
        let raw = b"---\nref: target\n---\ntarget\n";
        let body_start = FrontmatterBlock::detect(raw).body_start();
        let blocks = [block(
            int(body_start),
            int(raw.len()),
            SourceBlockKind::Paragraph,
        )];
        refuses(
            SelectionResolver::resolve(raw, &blocks, &[], &agent("ref: target")),
            SelectionRefusal::AnchorNotFound,
        );
        let capture = resolved(SelectionResolver::resolve(
            raw,
            &blocks,
            &[],
            &agent("target"),
        ));
        // hazard 1: Kotlin's `lastIndexOf` counts UTF-16 units; this page is ASCII, so the unit is the byte.
        let expected = std::str::from_utf8(raw)
            .expect("the page is ASCII")
            .rfind("target")
            .expect("the body holds the quote");
        assert_eq!(
            capture.fields().byte_start,
            i64::try_from(expected).expect("a test offset fits i64")
        );
    }

    #[test]
    fn no_blocks_refuses_both_forms_on_a_non_strict_body() {
        let raw = [0xFF_u8];
        refuses(
            SelectionResolver::resolve(&raw, &[], &[], &agent("x")),
            SelectionRefusal::InvalidAnchor,
        );
        refuses(
            SelectionResolver::resolve(&raw, &[], &[], &spa(0, 1, "x")),
            SelectionRefusal::InvalidAnchor,
        );
    }

    #[test]
    fn blockless_non_strict_body_is_invalid_anchor_for_both_forms() {
        let raw = [0xFF_u8];
        refuses(
            SelectionResolver::resolve(&raw, &[], &[], &agent("x")),
            SelectionRefusal::InvalidAnchor,
        );
        refuses(
            SelectionResolver::resolve(&raw, &[], &[], &spa(0, 1, "x")),
            SelectionRefusal::InvalidAnchor,
        );
    }

    #[test]
    fn a_strict_blockless_page_accepts_an_agent_quote() {
        let raw = b"[id]: /target\n";
        let capture = resolved(SelectionResolver::resolve(raw, &[], &[], &agent("target")));
        assert_eq!(capture.fields().quote, "target");
        assert_eq!(capture.fields().selection, AnchorSelection::Narrowed);
    }

    #[test]
    fn a_strict_blockless_page_still_refuses_a_spa_quote() {
        let raw = b"[id]: /target\n";
        refuses(
            SelectionResolver::resolve(raw, &[], &[], &spa(0, 1, "id")),
            SelectionRefusal::InvalidAnchor,
        );
    }

    // Not in the Kotlin suite. The messages are what kotlin-stdlib 2.4.20's `List.single()` throws for an empty and
    // for a two-element list.
    #[test]
    fn single_panics_with_the_kotlin_list_single_messages() {
        let message = |list: Vec<usize>| {
            let payload = std::panic::catch_unwind(|| single(&list)).expect_err("single panics");
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .expect("a text payload")
        };
        assert_eq!(single(&[7]), 7);
        assert_eq!(message(Vec::new()), "List is empty.");
        assert_eq!(message(vec![7, 9]), "List has more than one element.");
    }
}
