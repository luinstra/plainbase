//! Port of `server/src/main/kotlin/com/plainbase/domain/page/FrontmatterBlock.kt`.

/// The single, authoritative frontmatter-block detector. The renderer and the surgical patcher both use
/// it: there is exactly one frontmatter grammar in the tree, and it is this one.
///
/// Grammar: after an optional UTF-8 BOM (`EF BB BF`), the first line is exactly `---` (then an EOL);
/// the block ends at the next line that is exactly `---` or `...` (then EOL or EOF). No closing
/// delimiter means the file has no frontmatter (the leading `---` is an ordinary thematic break, for
/// patcher and renderer alike).
///
/// Works on raw bytes, not a decoded string: the patcher's byte-fidelity guarantee needs exact offsets,
/// and the renderer slices the raw input at these offsets before any Markdown parser sees it. Offsets
/// are byte indices into the original input; [`Detection::body_start`] always points after the closing
/// delimiter line (or to the post-BOM offset when there is no block), so the input from `body_start`
/// onward is exactly the Markdown body.
///
/// Pure domain code: no framework or Markdown-library type.
#[derive(Debug)]
pub struct FrontmatterBlock;

/// The result of running the grammar: either a [`Present`] block (a valid opener and a closing delimiter
/// were both found) or an [`Absent`] one. The sentinel-free shape makes the invalid state, "absent yet
/// carrying an inner region", unrepresentable, so call sites never guard a flag before trusting the
/// offsets.
///
/// `bom_length` (3 when a UTF-8 BOM precedes the opener, else 0) and `body_start` (the offset where the
/// Markdown body begins) are common to both: the patcher reads `body_start` uniformly, which for
/// [`Absent`] is just the post-BOM offset. Kotlin `FrontmatterBlock.Detection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Detection {
    Present(Present),
    Absent(Absent),
}

impl Detection {
    /// 3 when a UTF-8 BOM precedes the content, else 0.
    pub fn bom_length(&self) -> usize {
        match self {
            Self::Present(present) => present.bom_length,
            Self::Absent(absent) => absent.bom_length,
        }
    }

    /// The byte offset where the Markdown body begins (the input from here on is exactly the body).
    pub fn body_start(&self) -> usize {
        match self {
            Self::Present(present) => present.body_start,
            Self::Absent(absent) => absent.body_start(),
        }
    }
}

/// A detected frontmatter block. The block region (delimiters included) spans the half-open byte range
/// `bom_length..body_start`; the inner value region (between the delimiter lines, exclusive) spans
/// `inner_start..inner_end`; `body_start` points just past the closing delimiter line. Kotlin
/// `FrontmatterBlock.Detection.Present`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Present {
    pub bom_length: usize,
    pub inner_start: usize,
    pub inner_end: usize,
    pub body_start: usize,
}

/// No frontmatter block. `body_start()` equals `bom_length`: the whole input after any BOM is body, so a
/// call site that only needs "where does the body start" treats both cases alike. Kotlin
/// `FrontmatterBlock.Detection.Absent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Absent {
    pub bom_length: usize,
}

impl Absent {
    /// The byte offset where the Markdown body begins: the post-BOM offset.
    pub fn body_start(&self) -> usize {
        self.bom_length
    }
}

impl FrontmatterBlock {
    // hazard 8: Kotlin builds these with `0xEF.toByte()` and `'\n'.code.toByte()`, signed bytes with the
    // same bit patterns as these u8 values. They are only compared for equality, never ordered.
    /// The UTF-8 byte-order mark, stripped (in offset accounting only) before delimiter detection.
    const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
    const LF: u8 = b'\n';
    // hazard 6: a bare CR ends a line, as it does in the Kotlin byte scanner. Nothing here uses
    // `str::lines`.
    const CR: u8 = b'\r';

    /// Runs the grammar over `input`, returning the detected block (or an [`Absent`] result).
    pub fn detect(input: &[u8]) -> Detection {
        let bom_length = if input.starts_with(&Self::BOM) {
            Self::BOM.len()
        } else {
            0
        };
        let absent = Detection::Absent(Absent { bom_length });

        let Some(opener) = Self::opener_end(input, bom_length) else {
            return absent;
        };
        let mut line_start = opener;
        while line_start < input.len() {
            let line = Self::line_end(input, line_start);
            if Self::is_delimiter_line(input, line_start, line.content_end) {
                return Detection::Present(Present {
                    bom_length,
                    inner_start: opener,
                    inner_end: line_start,
                    body_start: line.next_line_start,
                });
            }
            line_start = line.next_line_start;
        }
        // Opener present but no closing delimiter: not frontmatter (the `---` is a thematic break).
        absent
    }

    /// The end-of-opener offset: the start of the second line iff the first line (after the BOM) is
    /// exactly `---` terminated by an EOL. `None` when the opener is not exactly `---{EOL}` (a trailing
    /// space, `--- `, is not a frontmatter opener). A `---` at EOF (no terminator) is no opener either:
    /// a block needs a body region.
    fn opener_end(input: &[u8], from: usize) -> Option<usize> {
        let line = Self::line_end(input, from);
        // hazard 8: Kotlin's DASH (`'-'.code.toByte()`) is a signed byte compared only for equality; this
        // slice compare is its length-3, all-dashes check.
        if &input[from..line.content_end] != b"---" {
            return None;
        }
        // The opener must be terminated by an EOL (a bare `---` at EOF is a thematic break, not an opener).
        if line.next_line_start == line.content_end {
            return None;
        }
        Some(line.next_line_start)
    }

    /// A closing delimiter line is exactly `---` or `...`: three identical dashes or dots.
    fn is_delimiter_line(input: &[u8], start: usize, content_end: usize) -> bool {
        // hazard 8: Kotlin's DASH and DOT are signed bytes compared only for equality; this slice match
        // replaces its DELIMITER_LENGTH check and its first-byte, all-equal check.
        matches!(&input[start..content_end], b"---" | b"...")
    }

    /// The extent of the line beginning at `start`: where its content ends (before any CR or LF) and
    /// where the next line begins.
    fn line_end(input: &[u8], start: usize) -> LineExtent {
        let content_end = input[start..]
            .iter()
            .position(|&b| b == Self::LF || b == Self::CR)
            .map_or(input.len(), |at| start + at);
        // Consume the terminator: \r\n, \r, or \n, in that order, so `\n\r` ends the line at the LF.
        // next_line_start == content_end at EOF (no terminator).
        let mut next_line_start = content_end;
        if input.get(next_line_start) == Some(&Self::CR) {
            next_line_start += 1;
        }
        if input.get(next_line_start) == Some(&Self::LF) {
            next_line_start += 1;
        }
        LineExtent {
            content_end,
            next_line_start,
        }
    }
}

/// `content_end` is the offset just past the line's content (before CR or LF); `next_line_start` is the
/// offset of the next line (or EOF).
struct LineExtent {
    content_end: usize,
    next_line_start: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(s: &str) -> Detection {
        FrontmatterBlock::detect(s.as_bytes())
    }

    /// Kotlin `shouldBeInstanceOf<FrontmatterBlock.Detection.Present>()`.
    fn present(d: Detection) -> Present {
        match d {
            Detection::Present(present) => present,
            Detection::Absent(_) => panic!("expected Present, got {d:?}"),
        }
    }

    /// Kotlin `shouldBeInstanceOf<FrontmatterBlock.Detection.Absent>()`.
    fn absent(d: Detection) -> Absent {
        match d {
            Detection::Absent(absent) => absent,
            Detection::Present(_) => panic!("expected Absent, got {d:?}"),
        }
    }

    /// A `Present` as `(bom_length, inner_start, inner_end, body_start)`, for the table tests.
    fn offsets(d: Detection) -> (usize, usize, usize, usize) {
        let p = present(d);
        (p.bom_length, p.inner_start, p.inner_end, p.body_start)
    }

    #[test]
    fn valid_block_opener_body_region_and_closer_are_located_by_byte_offset() {
        let source = "---\ntitle: x\n---\nbody\n";
        let d = present(detect(source));
        assert_eq!(d.bom_length, 0);
        // inner region is exactly `title: x\n`
        assert_eq!(&source[d.inner_start..d.inner_end], "title: x\n");
        // body begins right after the closing `---\n`
        assert_eq!(&source[d.body_start..], "body\n");
    }

    #[test]
    fn closer_is_accepted_a3() {
        let source = "---\ntitle: x\n...\nbody\n";
        let d = present(detect(source));
        assert_eq!(&source[d.body_start..], "body\n");
    }

    #[test]
    fn trailing_space_opener_is_not_a_frontmatter_opener() {
        let d = absent(detect("--- \ntitle: x\n---\nbody\n"));
        // The whole input (after a zero-length BOM) is body.
        assert_eq!(d.body_start(), 0);
    }

    #[test]
    fn no_closing_delimiter_no_frontmatter_the_is_a_thematic_break() {
        let d = absent(detect("---\ntitle: x\nbody with no close\n"));
        assert_eq!(d.body_start(), 0);
    }

    #[test]
    fn bom_prefixed_opener_is_detected_after_byte_3() {
        let bytes = [&[0xEF, 0xBB, 0xBF][..], b"---\ntitle: x\n---\nbody\n"].concat();
        let d = present(FrontmatterBlock::detect(&bytes));
        assert_eq!(d.bom_length, 3);
        // body offset accounts for the BOM + block.
        assert_eq!(
            &bytes[d.body_start..d.body_start + "body\n".len()],
            b"body\n"
        );
    }

    #[test]
    fn bare_at_eof_no_terminator_is_not_an_opener() {
        absent(detect("---"));
    }

    #[test]
    fn empty_block_immediately_followed_by_is_a_present_empty_block() {
        let source = "---\n---\nbody\n";
        let d = present(detect(source));
        assert_eq!(d.inner_start, d.inner_end); // empty inner region
        assert_eq!(&source[d.body_start..], "body\n");
    }

    #[test]
    fn crlf_terminators_are_handled_opener_and_closer_recognized() {
        let source = "---\r\ntitle: x\r\n---\r\nbody\r\n";
        let d = present(detect(source));
        assert_eq!(&source[d.body_start..], "body\r\n");
    }

    #[test]
    fn empty_file_0_bytes_is_absent_with_body_start_0() {
        let d = absent(FrontmatterBlock::detect(&[]));
        assert_eq!(d.bom_length, 0);
        assert_eq!(d.body_start(), 0);
    }

    #[test]
    fn only_frontmatter_closer_at_eof_with_no_trailing_newline_present_body_start_size() {
        // `---\na: b\n---`: the closer is the final line and there is no terminator after it, so the
        // body is empty and body_start sits exactly at the end of input (the patcher relies on this).
        let source = "---\na: b\n---";
        let bytes = source.as_bytes();
        let d = present(FrontmatterBlock::detect(bytes));
        assert_eq!(&source[d.inner_start..d.inner_end], "a: b\n");
        assert_eq!(d.body_start, bytes.len());
        assert_eq!(&source[d.body_start..], "");
    }

    #[test]
    fn lone_cr_line_endings_opener_and_closer_recognized_body_after_the_cr_closer() {
        let source = "---\ra: b\r---\rbody\r";
        let d = present(detect(source));
        assert_eq!(&source[d.inner_start..d.inner_end], "a: b\r");
        assert_eq!(&source[d.body_start..], "body\r");
    }

    // The cases below are not in the Kotlin suite. Their expected values were produced by running the
    // compiled Kotlin `FrontmatterBlock.detect` on the same bytes.

    #[test]
    fn offsets_count_bytes_not_utf16_units() {
        // `é` is 2 UTF-8 bytes and 1 UTF-16 unit; `😀` is 4 bytes and 2 units.
        let source = "---\nt: é😀\n---\nb\n";
        assert_eq!(offsets(detect(source)), (0, 4, 14, 18));
        assert_eq!(&source[18..], "b\n");
    }

    /// The detector half of the three FrontmatterBridgeTest tests, with their inputs. The Kotlin tests
    /// assert through the frontmatter reader and the renderer, which are not ported yet.
    #[test]
    fn the_bridge_inputs_split_where_the_reader_and_renderer_expect() {
        // trailing-space opener: no block, the whole input is body.
        let d = absent(detect("--- \n\ntitle: Not Frontmatter\n\n# Body\n"));
        assert_eq!((d.bom_length, d.body_start()), (0, 0));
        // `...` closer: the values are the inner region and the closer is not body.
        let source = "---\ntitle: Dotted Close\nslug: dotted\n...\n\n# Body\n";
        assert_eq!(offsets(detect(source)), (0, 4, 37, 41));
        assert_eq!(&source[4..37], "title: Dotted Close\nslug: dotted\n");
        assert_eq!(&source[41..], "\n# Body\n");
        // BOM-prefixed opener: detected after byte 3, BOM and block stripped from the body.
        let bytes = [
            &[0xEF, 0xBB, 0xBF][..],
            b"---\ntitle: With BOM\n---\n\n# Body\n",
        ]
        .concat();
        assert_eq!(offsets(FrontmatterBlock::detect(&bytes)), (3, 7, 23, 27));
        assert_eq!(&bytes[27..], b"\n# Body\n");
    }

    #[test]
    fn detection_accessors_read_either_variant() {
        let d = detect("---\na\n---\nb");
        assert_eq!((d.bom_length(), d.body_start()), (0, 10));
        let d = FrontmatterBlock::detect(b"\xEF\xBB\xBFtext");
        assert_eq!((d.bom_length(), d.body_start()), (3, 3));
    }

    #[test]
    fn bom_edges() {
        let bom = [0xEF, 0xBB, 0xBF];
        assert_eq!(absent(FrontmatterBlock::detect(&bom)).bom_length, 3);
        assert_eq!(FrontmatterBlock::detect(&bom).body_start(), 3);
        let bom_dashes = [&bom[..], b"---"].concat();
        assert_eq!(absent(FrontmatterBlock::detect(&bom_dashes)).bom_length, 3);
        // A partial BOM is ordinary content, so the opener is not on the first line.
        assert_eq!(
            absent(FrontmatterBlock::detect(b"\xEF\xBB---\n---\n")).bom_length,
            0
        );
        // A BOM after the start is not stripped.
        let late_bom = [b"\n", &bom[..], b"---\n---\n"].concat();
        assert_eq!(absent(FrontmatterBlock::detect(&late_bom)).bom_length, 0);
    }

    #[test]
    fn delimiter_line_edges() {
        // A lone opener with an EOL and nothing after it has no closer.
        assert_eq!(absent(detect("---\n")).bom_length, 0);
        // A closer with a trailing space, four dashes or mixed characters is not a closer.
        for source in [
            "---\na\n--- \n",
            "---\na\n----\n",
            "---\na\n-.-\n",
            "---\na\n..\n",
        ] {
            assert_eq!(absent(detect(source)).bom_length, 0, "{source:?}");
        }
        // A `...` opener is not an opener, though `...` closes.
        assert_eq!(absent(detect("...\na\n---\n")).bom_length, 0);
        // The first closer wins.
        assert_eq!(offsets(detect("---\na\n...\nb\n---\n")), (0, 4, 6, 10));
        // A closer at EOF after a CR-only line.
        assert_eq!(offsets(detect("---\r...")), (0, 4, 4, 7));
    }

    #[test]
    fn lf_cr_is_two_line_ends_not_one() {
        // `\n\r` ends the opener at the LF; the CR then ends an empty line of its own.
        assert_eq!(offsets(detect("---\n\r---\nb")), (0, 4, 5, 9));
        assert_eq!(offsets(detect("---\r\n\r\n...\r\n")), (0, 5, 7, 12));
    }
}
