//! Reader for the regex differential fixtures (test-only).
//
// The fixtures in tests/fixtures/regex of this crate record the match outcomes of Plainbase 0.7's own compiled
// expressions (not the expressions) for the tinted-scheme parser, the discussion codec and the frontmatter patcher:
// a leftmost search for topEntry, paletteEntry and headPattern, a whole-input match for every other expression.
// TSV columns: field name, hex UTF-8 input, 1/0 acceptance, then hex UTF-8 capture groups 1..N ("-" for an
// unmatched optional group; an empty field is an empty capture). tests/fixtures/regex/README.md describes the
// inputs, the generator and the reduction, and how to regenerate them.

pub fn assert_cases(
    tsv: &str,
    expression: &str,
    expected_count: usize,
    evaluate: impl Fn(&str) -> Option<Vec<Option<String>>>,
) {
    let decode = |hex: &str| {
        String::from_utf8(base16ct::lower::decode_vec(hex).expect("fixture hex"))
            .expect("fixture UTF-8")
    };
    let mut accepted = 0;
    let mut rejected = 0;
    for (row, line) in tsv.lines().enumerate() {
        let fields: Vec<_> = line.split('\t').collect();
        if fields[0] != expression {
            continue;
        }
        let input = decode(fields[1]);
        let expected = match fields[2] {
            "1" => {
                accepted += 1;
                Some(
                    fields[3..]
                        .iter()
                        .map(|field| (*field != "-").then(|| decode(field)))
                        .collect(),
                )
            }
            "0" => {
                rejected += 1;
                None
            }
            _ => panic!("invalid fixture acceptance"),
        };
        assert_eq!(
            evaluate(&input),
            expected,
            "{expression} TSV row {} input {input:?}",
            row + 1
        );
    }
    assert!(accepted > 0 && rejected > 0, "missing {expression} cases");
    assert_eq!(
        accepted + rejected,
        expected_count,
        "{expression} case count"
    );
}
