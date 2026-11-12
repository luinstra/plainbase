//! Port of `server/src/main/kotlin/com/plainbase/domain/service/UnifiedDiff.kt`.

/// The PB-DIFF-1 review diff of `proposed` against `base`.
///
/// No diff library: the Gradle dependency allowlist bans one, so this is a bounded Myers line diff written here.
///
/// Frozen format, where a change is a contract break, not a fix: three context lines per hunk, hunks separated by
/// no more than six unchanged lines coalesce, `@@ -a,b +c,d @@` headers with no section heading, one prefix
/// character per line, git's `\ No newline at end of file` marker, no file headers, and an empty string for
/// identical bytes. Each header count is written as `,<n>` even when it is 1, for determinism. Lines split on `\n`
/// only, so a `\r` is content. The stored proposed bytes stay the authority; this string is presentation.
pub fn unified_diff(base: &[u8], proposed: &[u8]) -> String {
    if base == proposed {
        return String::new();
    }
    // hazard 9: Kotlin `decodeToString` is the JDK UTF-8 decoder: malformed input becomes U+FFFD with the JDK's
    // replacement count, and a BOM stays as content. `kt::decode_to_string` matches it on every 1, 2 and 3 byte
    // sequence, including ED A0..BF (a surrogate written as UTF-8), which `from_utf8_lossy` splits per byte.
    let base_text = crate::kt::decode_to_string(base);
    let proposed_text = crate::kt::decode_to_string(proposed);
    let base_lines = split_lines(&base_text);
    let proposed_lines = split_lines(&proposed_text);

    let script = if base_lines.text == proposed_lines.text {
        // Equal lines with different bytes: a final-newline change. git shows it as the last line deleted and
        // re-inserted so the no-newline marker attaches to the right side.
        final_newline_only_script(&base_lines.text)
    } else {
        let myers = myers(&base_lines.text, &proposed_lines.text)
            // Over the trace cap: one inspectable replace-everything hunk, never a sentinel or an OOM.
            .unwrap_or_else(|| replace_everything_script(&base_lines.text, &proposed_lines.text));
        split_trailing_newline_disagreement(myers, &base_lines, &proposed_lines)
    };
    if script.is_empty() {
        return String::new();
    }
    render(&script, &base_lines, &proposed_lines)
}

/// One step of the edit script. `Keep` carries (base index, proposed index); `Delete` a base index; `Insert` a
/// proposed index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Edit {
    Keep(usize, usize),
    Delete(usize),
    Insert(usize),
}

/// Delete every base line, then insert every proposed line: one inspectable replace hunk.
fn replace_everything_script(a: &[&str], b: &[&str]) -> Vec<Edit> {
    (0..a.len())
        .map(Edit::Delete)
        .chain((0..b.len()).map(Edit::Insert))
        .collect()
}

/// Keep all but the last line, then delete and insert the last. Both sides have at least one line here: an
/// empty side is never equal to a non-empty one, and two empty sides are byte-identical.
fn final_newline_only_script(lines: &[&str]) -> Vec<Edit> {
    let last = lines.len() - 1;
    (0..last)
        .map(|i| Edit::Keep(i, i))
        .chain([Edit::Delete(last), Edit::Insert(last)])
        .collect()
}

/// When the sides disagree on the final newline and the script ends on a Keep of both final lines, splits that
/// Keep into Delete and Insert so the no-newline marker attaches to the correct side.
fn split_trailing_newline_disagreement(
    mut script: Vec<Edit>,
    base: &Lines,
    proposed: &Lines,
) -> Vec<Edit> {
    if base.ends_with_newline == proposed.ends_with_newline {
        return script;
    }
    let Some(Edit::Keep(bi, pi)) = script.last().copied() else {
        return script;
    };
    // `index + 1 == len` instead of `index == len - 1`: an empty side has no last line and must not underflow.
    if bi + 1 != base.text.len() || pi + 1 != proposed.text.len() {
        return script;
    }
    script.pop();
    script.push(Edit::Delete(bi));
    script.push(Edit::Insert(pi));
    script
}

/// Cap on the Myers trace in `i32` cells (about 128 MB). Past it the walk gives up and the caller falls back to
/// the replace-everything hunk, so two large, maximally different documents never exhaust memory.
const MAX_TRACE_INTS: u64 = 32_000_000;

/// Myers' greedy O(ND) walk. Records each forward frontier, then back-traces the shortest script. Returns `None`
/// when the edit distance needs more D-steps than the trace cap allows.
fn myers(a: &[&str], b: &[&str]) -> Option<Vec<Edit>> {
    let (n, m) = (a.len(), b.len());
    if n == 0 && m == 0 {
        return Some(Vec::new());
    }
    let max = n + m;
    let offset = max as isize;
    // hazard 14: Kotlin computes `2 * max + 1` in `Int`, so from 2^30 lines it overflows and the array allocation
    // throws. `usize` does not overflow: `cap` is 0 there and `v` plus its one trace clone take about 16 GiB, so this
    // aborts if that allocation fails and otherwise returns the replace-everything hunk. Reaching this needs about 2^30
    // lines across both sides, so at least about 1 GiB of text.
    let cap = (MAX_TRACE_INTS / (2 * max as u64 + 1)).min(max as u64) as usize;
    let idx = |k: isize| (offset + k) as usize;
    let (ni, mi) = (n as isize, m as isize);
    // v[offset + k] is the furthest-reaching x on diagonal k after the current D-step.
    let mut v = vec![0_i32; 2 * max + 1];
    let mut trace: Vec<Vec<i32>> = Vec::with_capacity(cap + 1);
    let mut edit_distance = None;
    'walk: for d in 0..=cap {
        trace.push(v.clone());
        let di = d as isize;
        let mut k = -di;
        while k <= di {
            let x = if k == -di || (k != di && v[idx(k - 1)] < v[idx(k + 1)]) {
                v[idx(k + 1)] as isize // down: an insertion
            } else {
                v[idx(k - 1)] as isize + 1 // right: a deletion
            };
            let (mut px, mut py) = (x, x - k);
            while px < ni && py < mi && a[px as usize] == b[py as usize] {
                px += 1;
                py += 1;
            }
            v[idx(k)] = px as i32;
            if px >= ni && py >= mi {
                edit_distance = Some(d);
                break 'walk;
            }
            k += 2;
        }
    }
    Some(backtrack(n, m, &trace, edit_distance?, offset))
}

/// Walks the recorded frontiers back to the origin and returns the script in forward order.
fn backtrack(
    n: usize,
    m: usize,
    trace: &[Vec<i32>],
    edit_distance: usize,
    offset: isize,
) -> Vec<Edit> {
    let idx = |k: isize| (offset + k) as usize;
    let mut edits = Vec::new();
    let (mut x, mut y) = (n as isize, m as isize);
    for d in (1..=edit_distance).rev() {
        let v = &trace[d];
        let di = d as isize;
        let k = x - y;
        let prev_k = if k == -di || (k != di && v[idx(k - 1)] < v[idx(k + 1)]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v[idx(prev_k)] as isize;
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            edits.push(Edit::Keep((x - 1) as usize, (y - 1) as usize));
            x -= 1;
            y -= 1;
        }
        if x > prev_x {
            edits.push(Edit::Delete((x - 1) as usize));
            x -= 1;
        } else {
            edits.push(Edit::Insert((y - 1) as usize));
            y -= 1;
        }
    }
    while x > 0 && y > 0 {
        edits.push(Edit::Keep((x - 1) as usize, (y - 1) as usize));
        x -= 1;
        y -= 1;
    }
    edits.reverse();
    edits
}

const CONTEXT: usize = 3;

const NO_NEWLINE_MARKER: &str = "\\ No newline at end of file\n";

/// Groups the script into coalesced hunks and renders each with its `@@` header.
fn render(script: &[Edit], base: &Lines, proposed: &Lines) -> String {
    let mut out = String::new();
    for hunk in coalesce(script) {
        append_hunk(&mut out, hunk, script, base, proposed);
    }
    // hazard 5: `trimEnd('\n')` names one character, so it is not Kotlin's whitespace set. Trim only LF here.
    let body = out.trim_end_matches('\n');
    if body.is_empty() {
        String::new()
    } else {
        format!("{body}\n")
    }
}

/// A contiguous span of the script, inclusive on both ends, that renders as one `@@` hunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Hunk {
    from: usize,
    to: usize,
}

/// Joins changes with up to `CONTEXT` unchanged lines on each side. Two runs separated by at most `2 * CONTEXT`
/// unchanged lines merge into one hunk.
fn coalesce(script: &[Edit]) -> Vec<Hunk> {
    let changed: Vec<usize> = script
        .iter()
        .enumerate()
        .filter(|(_, edit)| !matches!(edit, Edit::Keep(..)))
        .map(|(index, _)| index)
        .collect();
    let Some((&first, rest)) = changed.split_first() else {
        return Vec::new();
    };
    // Script indices, not text offsets: Kotlin's `lastIndex` is a list position here.
    let last = script.len() - 1;
    let mut hunks = Vec::new();
    let mut start = first.saturating_sub(CONTEXT);
    let mut end = (first + CONTEXT).min(last);
    for &index in rest {
        // Kotlin `index - CONTEXT <= end + 1`, rearranged so that `usize` cannot underflow.
        if index <= end + 1 + CONTEXT {
            end = (index + CONTEXT).min(last);
        } else {
            hunks.push(Hunk {
                from: start,
                to: end,
            });
            start = index.saturating_sub(CONTEXT);
            end = (index + CONTEXT).min(last);
        }
    }
    hunks.push(Hunk {
        from: start,
        to: end,
    });
    hunks
}

fn append_hunk(out: &mut String, hunk: Hunk, script: &[Edit], base: &Lines, proposed: &Lines) {
    let slice = &script[hunk.from..=hunk.to];
    let base_count = slice
        .iter()
        .filter(|edit| matches!(edit, Edit::Keep(..) | Edit::Delete(_)))
        .count();
    let proposed_count = slice
        .iter()
        .filter(|edit| matches!(edit, Edit::Keep(..) | Edit::Insert(_)))
        .count();
    let base_start = header_start(first_base_line(slice), base_count);
    let proposed_start = header_start(first_proposed_line(slice), proposed_count);
    out.push_str(&format!(
        "@@ -{base_start},{base_count} +{proposed_start},{proposed_count} @@\n"
    ));

    for edit in slice {
        match *edit {
            Edit::Keep(bi, pi) => {
                out.push(' ');
                out.push_str(base.text[bi]);
                out.push('\n');
                // A context line is shared content, but either side's final line can lack a newline.
                let no_newline = (bi + 1 == base.text.len() && !base.ends_with_newline)
                    || (pi + 1 == proposed.text.len() && !proposed.ends_with_newline);
                if no_newline {
                    out.push_str(NO_NEWLINE_MARKER);
                }
            }
            Edit::Delete(bi) => append_body_line(out, '-', base, bi),
            Edit::Insert(pi) => append_body_line(out, '+', proposed, pi),
        }
    }
}

/// A side with no lines in the hunk reports start 0, the unified-diff convention. Otherwise it is 1-based.
fn header_start(zero_based_first: usize, count: usize) -> usize {
    if count == 0 { 0 } else { zero_based_first + 1 }
}

fn first_base_line(slice: &[Edit]) -> usize {
    slice
        .iter()
        .find_map(|edit| match *edit {
            Edit::Keep(bi, _) | Edit::Delete(bi) => Some(bi),
            Edit::Insert(_) => None,
        })
        .unwrap_or(0)
}

fn first_proposed_line(slice: &[Edit]) -> usize {
    slice
        .iter()
        .find_map(|edit| match *edit {
            Edit::Keep(_, pi) | Edit::Insert(pi) => Some(pi),
            Edit::Delete(_) => None,
        })
        .unwrap_or(0)
}

/// Emits `<prefix><line>\n`, plus the no-newline marker when this is the final line of a side that lacks one.
fn append_body_line(out: &mut String, prefix: char, lines: &Lines, index: usize) {
    out.push(prefix);
    out.push_str(lines.text[index]);
    out.push('\n');
    if index + 1 == lines.text.len() && !lines.ends_with_newline {
        out.push_str(NO_NEWLINE_MARKER);
    }
}

/// A decoded side: its lines (split on `\n`, a trailing `\r` kept as content) and whether it ended in `\n`.
struct Lines<'a> {
    text: Vec<&'a str>,
    ends_with_newline: bool,
}

/// Splits on `\n` only. A trailing `\n` sets `ends_with_newline` instead of adding an empty last line. Empty text
/// is zero lines.
fn split_lines(text: &str) -> Lines<'_> {
    if text.is_empty() {
        return Lines {
            text: Vec::new(),
            ends_with_newline: false,
        };
    }
    // hazard 1: Kotlin cuts `length - 1` UTF-16 units. The cut is the final `\n`, one unit and one byte, so
    // stripping the suffix removes exactly what Kotlin removes.
    // hazard 6: Kotlin uses `split('\n')`, not `lineSequence()`, so a bare CR stays inside its line. `kt::lines`
    // would split there and must not be used here.
    let (body, ends_with_newline) = match text.strip_suffix('\n') {
        Some(body) => (body, true),
        None => (text, false),
    };
    Lines {
        text: body.split('\n').collect(),
        ends_with_newline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::test_runner::RngSeed;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn the_three_invariants_hold_for_the_canonical_adversarial_tail_cases() {
        let cases = [
            // CRLF line endings ride as literal content (a trailing \r on each line).
            ("a\r\nb\r\nc\r\n", "a\r\nB\r\nc\r\n"),
            // No final newline on either side.
            ("a\nb\nc", "a\nB\nc"),
            // No final newline on one side only.
            ("a\nb\nc\n", "a\nb\nc"),
            // A leading BOM as content.
            ("\u{FEFF}title\nbody\n", "\u{FEFF}title\nBODY\n"),
            // BOM + CRLF + no final newline.
            ("\u{FEFF}a\r\nb\r\nc", "\u{FEFF}a\r\nB\r\nc"),
            // Empty -> content and content -> empty.
            ("", "x\ny\n"),
            ("x\ny\n", ""),
            // A blank-line-only change.
            ("a\n\nb\n", "a\nb\n"),
        ];
        for (base, proposed) in cases {
            assert_invariants(base.as_bytes(), proposed.as_bytes());
        }
    }

    #[test]
    fn a_non_utf8_tail_decodes_leniently_and_still_satisfies_the_invariants() {
        let mut base = b"header\n".to_vec();
        base.extend([0xFF, 0xFE]);
        base.extend(b"\nbody\n");
        let mut proposed = b"header\n".to_vec();
        proposed.extend([0xFF, 0xFE]);
        proposed.extend(b"\nBODY\n");
        // The diff operates on the lenient UTF-8 decode, so the oracle compares the decoded sides.
        assert_invariants(&base, &proposed);
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 300,
            // A fixed seed makes every run draw the same inputs. Kotlin's seed (20260623) does not carry over:
            // proptest's RNG is not Kotlin's, so the concrete inputs differ from the Kotlin run.
            rng_seed: RngSeed::Fixed(20_260_623),
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn randomized_line_sets_satisfy_the_invariants(
            pairs in vec((0u8..6, 0u8..4), 0..12),
            drop_base_final in any::<bool>(),
            ops in vec((0u8..3, any::<usize>(), 0u8..100), 0..5),
            proposed_final in any::<bool>(),
        ) {
            let base = random_text(&pairs, drop_base_final);
            let base_lines: Vec<String> = pairs
                .iter()
                .map(|(letter, digit)| format!("{}{}", char::from(b'a' + letter), digit))
                .collect();
            let proposed = mutate(&base_lines, &ops, proposed_final);
            assert_invariants(base.as_bytes(), proposed.as_bytes());
        }
    }

    /// Lines of one letter and one digit, each ended by `\n`; optionally the final newline is dropped.
    fn random_text(pairs: &[(u8, u8)], drop_final: bool) -> String {
        let mut text: String = pairs
            .iter()
            .map(|(letter, digit)| format!("{}{}\n", char::from(b'a' + letter), digit))
            .collect();
        if drop_final {
            text.pop();
        }
        text
    }

    /// Inserts, removes or changes lines. The positions are taken modulo the current length.
    fn mutate(base: &[String], ops: &[(u8, usize, u8)], proposed_final: bool) -> String {
        let mut lines = base.to_vec();
        for &(kind, pos, n) in ops {
            if kind == 0 {
                lines.insert(pos % (lines.len() + 1), format!("ins{n}"));
            } else if lines.is_empty() {
                continue;
            } else if kind == 1 {
                lines.remove(pos % lines.len());
            } else {
                let at = pos % lines.len();
                lines[at] = format!("chg{n}");
            }
        }
        if lines.is_empty() {
            return String::new();
        }
        let mut text = lines.join("\n");
        if proposed_final {
            text.push('\n');
        }
        text
    }

    #[test]
    fn two_large_maximally_different_documents_diff_within_a_bounded_envelope_no_oom_no_stall() {
        // ~40k lines per side, every line different: a large edit distance. Termination is the claim here, not speed.
        let base: Vec<u8> = (0..40_000)
            .map(|i| format!("base-line-{i}\n"))
            .collect::<String>()
            .into_bytes();
        let proposed: Vec<u8> = (0..40_000)
            .map(|i| format!("proposed-line-{i}\n"))
            .collect::<String>()
            .into_bytes();

        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(unified_diff(&base, &proposed));
        });
        let result = receiver
            .recv_timeout(Duration::from_secs(60))
            .expect("unified_diff did not complete within 60s (possible stall/quadratic blowup)");

        // A real, inspectable diff (every base line deleted, every proposed line inserted), never a sentinel.
        assert!(result.contains("@@ "));
        assert!(result.contains("-base-line-0"));
        assert!(result.contains("+proposed-line-0"));
    }

    #[test]
    fn unified_diff_completes_on_a_large_input_under_the_image_no_oom_no_stall() {
        let base = (0..20_000)
            .map(|i| format!("base-{i}\n"))
            .collect::<String>();
        let proposed = (0..20_000)
            .map(|i| format!("prop-{i}\n"))
            .collect::<String>();
        let diff = unified_diff(base.as_bytes(), proposed.as_bytes());
        assert!(diff.contains("@@ "));
    }

    // The next six tests each repeat a Kotlin route test's diff assertion on the base and proposed bytes that test
    // sends through `ProposalService`, except where a comment says otherwise.

    #[test]
    fn the_proposal_route_round_trip_edit_diff_shows_the_new_line() {
        let base = "---\ntitle: Deploy\n---\n\n# Deploy\n\nOld.\n";
        let proposed = "---\ntitle: Deploy\n---\n\n# Deploy\n\nNew.\n";
        assert!(unified_diff(base.as_bytes(), proposed.as_bytes()).contains("+New."));
    }

    #[test]
    fn the_proposal_route_create_diff_over_an_empty_base_shows_the_new_heading() {
        // The route diffs this body after the server inserts its minted `id:` frontmatter block in front of it.
        assert!(unified_diff(b"", b"# New\n\nx\n").contains("+# New"));
    }

    #[test]
    fn the_proposal_route_freeze_proof_edit_diff_shows_the_converged_line() {
        let base = "---\ntitle: Doc\n---\n\n# Doc\n\nOld.\n";
        let proposed = "---\ntitle: Doc\n---\n\n# Doc\n\nConverged.\n";
        assert!(unified_diff(base.as_bytes(), proposed.as_bytes()).contains("+Converged."));
    }

    #[test]
    fn the_proposal_route_stale_base_edit_diff_shows_the_edited_line() {
        let base = "---\ntitle: Doc\n---\n\n# Doc\n\nBody.\n";
        let proposed = "---\ntitle: Doc\n---\n\n# Doc\n\nEdited.\n";
        assert!(unified_diff(base.as_bytes(), proposed.as_bytes()).contains("+Edited."));
    }

    #[test]
    fn the_proposal_route_bom_crlf_create_diff_has_an_empty_base_header() {
        // The route diffs this body after the server inserts its minted `id:` frontmatter block after the BOM.
        assert!(unified_diff(b"", "\u{FEFF}# Title\r\nbody\r\n".as_bytes()).contains("@@ -0,0"));
    }

    #[test]
    fn the_out_of_glob_degrade_edit_diff_is_not_empty() {
        let base = "---\ntitle: Out\n---\n\n# Out\n\nbody.\n";
        let proposed = "---\ntitle: Edit\n---\n\n# Edit\n\nedited body.\n";
        assert!(!unified_diff(base.as_bytes(), proposed.as_bytes()).is_empty());
    }

    #[test]
    fn a_surrogate_sequence_decodes_to_one_replacement_so_the_lines_match() {
        // The JDK decodes ED A0 80 to one U+FFFD, so both decoded line arrays are equal and the diff takes the
        // final-newline-only path.
        let base = b"a\n\xED\xA0\x80\nb\n";
        let proposed = "a\n\u{FFFD}\nb\n".as_bytes();
        assert_eq!(
            unified_diff(base, proposed),
            "@@ -1,3 +1,3 @@\n a\n \u{FFFD}\n-b\n+b\n"
        );
    }

    #[test]
    fn a_truncated_surrogate_prefix_is_one_replacement_and_no_final_newline() {
        let base = b"t\n\xED\xA0";
        let proposed = b"t\n";
        assert_eq!(
            unified_diff(base, proposed),
            "@@ -1,2 +1,1 @@\n t\n-\u{FFFD}\n\\ No newline at end of file\n"
        );
    }

    #[test]
    fn seven_unchanged_lines_between_changes_start_two_hunks() {
        // The Kotlin rule merges runs separated by at most 2 * CONTEXT (6) unchanged lines. Seven does not merge.
        let base = "x\n1\n2\n3\n4\n5\n6\n7\ny\n";
        let proposed = "1\n2\n3\n4\n5\n6\n7\n";
        assert_eq!(
            unified_diff(base.as_bytes(), proposed.as_bytes()),
            "@@ -1,4 +1,3 @@\n-x\n 1\n 2\n 3\n@@ -6,4 +5,3 @@\n 5\n 6\n 7\n-y\n"
        );
    }

    #[test]
    fn six_unchanged_lines_between_changes_merge_into_one_hunk() {
        let base = "x\n1\n2\n3\n4\n5\n6\ny\n";
        let proposed = "1\n2\n3\n4\n5\n6\n";
        assert_eq!(
            unified_diff(base.as_bytes(), proposed.as_bytes()),
            "@@ -1,8 +1,6 @@\n-x\n 1\n 2\n 3\n 4\n 5\n 6\n-y\n"
        );
    }

    #[test]
    fn pb_diff_1_canonical_pure_insert_renders_the_frozen_unified_diff() {
        assert_canonical("pure-insert");
    }

    #[test]
    fn pb_diff_1_canonical_pure_delete_renders_the_frozen_unified_diff() {
        assert_canonical("pure-delete");
    }

    #[test]
    fn pb_diff_1_canonical_single_line_change_renders_the_frozen_unified_diff() {
        assert_canonical("single-line-change");
    }

    #[test]
    fn pb_diff_1_canonical_multi_hunk_renders_the_frozen_unified_diff() {
        assert_canonical("multi-hunk");
    }

    #[test]
    fn pb_diff_1_canonical_empty_base_renders_the_frozen_unified_diff() {
        assert_canonical("empty-base");
    }

    #[test]
    fn pb_diff_1_canonical_content_to_empty_renders_the_frozen_unified_diff() {
        assert_canonical("content-to-empty");
    }

    #[test]
    fn pb_diff_1_a_byte_identical_base_proposed_pair_is_the_empty_string_rule_6() {
        let bytes = b"a\nb\nc\n";
        assert_eq!(unified_diff(bytes, bytes), "");
    }

    /// Reads a golden from the Kotlin test resources in place. Kotlin reads them from the classpath.
    fn golden(file: &str) -> Vec<u8> {
        let path = format!(
            "{}/../../../server/src/test/resources/golden/diff/{file}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(path).unwrap_or_else(|_| panic!("missing golden: {file}"))
    }

    fn assert_canonical(name: &str) {
        let base = golden(&format!("{name}.base"));
        let proposed = golden(&format!("{name}.proposed"));
        let expected = crate::kt::decode_to_string(&golden(&format!("{name}.diff")));
        assert_eq!(unified_diff(&base, &proposed), expected);
    }

    /// The three invariants: well-formed headers whose counts match the body, every changed line consumed, and
    /// the patch applied to the base reproduces the proposed text.
    fn assert_invariants(base: &[u8], proposed: &[u8]) {
        let diff = unified_diff(base, proposed);
        let base_decoded = crate::kt::decode_to_string(base);
        let proposed_decoded = crate::kt::decode_to_string(proposed);
        if base_decoded == proposed_decoded {
            assert_eq!(diff, "");
            return;
        }
        assert_eq!(apply_patch(&base_decoded, &diff), proposed_decoded);
    }

    /// The marker line as the oracle reads it. Spelled out here, not taken from the helper, to keep the oracle independent.
    const ORACLE_MARKER: &str = "\\ No newline at end of file";

    /// Test-only patch applier, the oracle for the invariants. It re-derives the proposed text from the base and the
    /// hunks, checking each header's counts against its body.
    fn apply_patch(base: &str, diff: &str) -> String {
        let base_lines = split_for_oracle(base);
        if diff.is_empty() {
            return base.to_string();
        }
        let mut lines: Vec<&str> = diff.split('\n').collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }

        let mut result: Vec<&str> = Vec::new();
        let mut base_cursor = 0_usize;
        // An unchanged final line inherits the base's trailing-newline state. A proposed line inside a hunk
        // overrides it, unless the marker follows that line.
        let mut proposed_no_newline = !base_lines.ends_with_newline;

        let mut i = 0;
        while i < lines.len() {
            let header = lines[i];
            let (a_start, a_count, b_count) = parse_hunk_header(header)
                .unwrap_or_else(|| panic!("malformed hunk header: '{header}'\nfull diff:\n{diff}"));
            i += 1;

            // Copy the unchanged base lines before this hunk. A zero-length base side starts at its header value.
            let hunk_base_start = if a_count == 0 {
                a_start
            } else {
                a_start.saturating_sub(1)
            };
            while base_cursor < hunk_base_start {
                result.push(base_lines.text[base_cursor]);
                base_cursor += 1;
            }

            let mut seen_base = 0;
            let mut seen_proposed = 0;
            while i < lines.len() && !lines[i].starts_with("@@") {
                let body_line = lines[i];
                i += 1;
                if body_line == ORACLE_MARKER {
                    continue;
                }
                let next_is_marker = i < lines.len() && lines[i] == ORACLE_MARKER;
                // The prefix is one ASCII byte, so the byte slice below is the Kotlin `substring(1)`.
                match body_line.as_bytes().first() {
                    Some(b' ') => {
                        result.push(&body_line[1..]);
                        base_cursor += 1;
                        seen_base += 1;
                        seen_proposed += 1;
                        proposed_no_newline = next_is_marker;
                    }
                    Some(b'-') => {
                        base_cursor += 1;
                        seen_base += 1;
                    }
                    Some(b'+') => {
                        result.push(&body_line[1..]);
                        seen_proposed += 1;
                        proposed_no_newline = next_is_marker;
                    }
                    _ => panic!("malformed body line: '{body_line}'"),
                }
            }
            assert_eq!(
                seen_base, a_count,
                "base side count disagrees with the header"
            );
            assert_eq!(
                seen_proposed, b_count,
                "proposed side count disagrees with the header"
            );
        }

        // The unchanged tail. Its last line inherits the base's trailing-newline state, since no marker can apply.
        if base_cursor < base_lines.text.len() {
            proposed_no_newline = !base_lines.ends_with_newline;
            while base_cursor < base_lines.text.len() {
                result.push(base_lines.text[base_cursor]);
                base_cursor += 1;
            }
        }
        if result.is_empty() {
            return String::new();
        }
        let mut out = result.join("\n");
        if !proposed_no_newline {
            out.push('\n');
        }
        out
    }

    /// Parses `@@ -<a>,<b> +<c>,<d> @@` with ASCII digits only, as Kotlin's `\d` matches. Returns the base start
    /// `a`, the base count `b` and the proposed count `d`. The proposed start `c` is matched but not used.
    fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize)> {
        let rest = line.strip_prefix("@@ -")?;
        let (a_start, rest) = take_number(rest)?;
        let (a_count, rest) = take_number(rest.strip_prefix(',')?)?;
        let (_b_start, rest) = take_number(rest.strip_prefix(" +")?)?;
        let (b_count, rest) = take_number(rest.strip_prefix(',')?)?;
        (rest == " @@").then_some((a_start, a_count, b_count))
    }

    fn take_number(text: &str) -> Option<(usize, &str)> {
        let end = text.bytes().take_while(u8::is_ascii_digit).count();
        if end == 0 {
            return None;
        }
        Some((text[..end].parse().ok()?, &text[end..]))
    }

    struct OracleLines<'a> {
        text: Vec<&'a str>,
        ends_with_newline: bool,
    }

    /// Splits the oracle's input independently of the helper's `split_lines`.
    fn split_for_oracle(text: &str) -> OracleLines<'_> {
        if text.is_empty() {
            return OracleLines {
                text: Vec::new(),
                ends_with_newline: false,
            };
        }
        let (body, ends_with_newline) = match text.strip_suffix('\n') {
            Some(body) => (body, true),
            None => (text, false),
        };
        OracleLines {
            text: body.split('\n').collect(),
            ends_with_newline,
        }
    }
}
