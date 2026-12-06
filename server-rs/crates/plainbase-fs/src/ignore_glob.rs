//! The glob syntax of filesystem ignore rules. Existing ignore configurations depend on this exact
//! dialect, which is neither a shell glob nor a gitignore pattern.

use plainbase_domain::content::Nfc;

/// A compiled ignore-rule glob, matched against a whole path:
///
/// - `*` matches any run of characters other than `/`; `?` matches one character other than `/`.
/// - `**` matches any run including `/`, but never `\n`, `\r`, U+0085, U+2028 or U+2029.
/// - `{a,b}` matches either alternative. Groups cannot nest, an unclosed `{` is an error, and `,`
///   or `}` outside one is literal.
/// - `[...]` matches one character other than `/`. A leading `!` negates it, a leading `^` is
///   literal, and a `\` inside it is a literal backslash. A `-` first in the class (after any `!`)
///   or right before `]` after a single character is literal, a `-` after a single character
///   otherwise forms a range, and any other `-` is an error (so `[^-]`, `[--]` and `[a-c-]` are).
///   A reversed range, a missing `]` or an explicit `/` is an error, except `/` as a range end,
///   which compiles (`[ -/]`) and still never matches `/`.
/// - `\` quotes the next character, and a trailing `\` is an error. Any other character is literal.
///
/// Pattern and path are both NFC-normalized, so canonically equivalent spellings match. Named
/// character escapes (`\N{...}`) refuse construction instead of requiring Unicode-name tables, and
/// so does a class range ending in a backslash, which would otherwise escape the next class token.
#[derive(Debug, Clone)]
pub struct IgnoreGlob {
    tokens: Vec<Token>,
}

/// A malformed or unsupported glob: the glob, what is wrong with it, and where.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GlobError {
    #[error("invalid glob '{pattern}': {fault}{at}", at = position(*fault, *index))]
    Syntax {
        fault: GlobFault,
        pattern: String,
        /// UTF-16 units into the glob, or code points into the translated pattern for a fault found there.
        index: usize,
    },
}

/// What is wrong with a glob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GlobFault {
    #[error("a trailing backslash escapes nothing")]
    TrailingBackslash,
    #[error("'/' inside a character class")]
    SeparatorInClass,
    #[error("invalid character range")]
    InvalidRange,
    #[error("unclosed '['")]
    UnclosedBracket,
    #[error("'{{' groups cannot nest")]
    NestedGroup,
    #[error("unclosed '{{'")]
    UnclosedBrace,
    #[error("a character range cannot end in a backslash")]
    BackslashRangeEnd,
    #[error("named character escapes are unsupported")]
    NamedEscape,
    // The faults below are found in the translated pattern, so their index is no position in the glob.
    #[error("character class never closes")]
    ClassNeverCloses,
    #[error("reversed character range")]
    ReversedRange,
    #[error("pattern ends early")]
    MissingCharacter,
    #[error("invalid Unicode")]
    InvalidUnicode,
    #[error("unexpected group separator")]
    StraySeparator,
    #[error("unexpected group end")]
    StrayGroupEnd,
}

fn position(fault: GlobFault, index: usize) -> String {
    use GlobFault::*;
    match fault {
        TrailingBackslash | SeparatorInClass | InvalidRange | NestedGroup | BackslashRangeEnd
        | NamedEscape => format!(" at position {index}"),
        // An unclosed '[' or '{' is detected where the scan ran out, which is not where the bracket is.
        UnclosedBracket | UnclosedBrace | ClassNeverCloses | ReversedRange | MissingCharacter
        | InvalidUnicode | StraySeparator | StrayGroupEnd => String::new(),
    }
}

/// A path containing NUL, refused before any matching.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GlobPathError {
    #[error("path contains a NUL character: {path}")]
    Nul { path: String },
}

#[derive(Debug, Clone)]
enum Token {
    Literal(char),
    Any,
    Star,
    RecursiveStar,
    Class(CharacterClass),
    Split(Vec<usize>),
    Jump(usize),
}

#[derive(Debug, Clone)]
enum CharacterClass {
    Range(u32, u32),
    Union(Vec<CharacterClass>),
    Intersection(Box<CharacterClass>, Box<CharacterClass>),
    Negated(Box<CharacterClass>),
}

impl CharacterClass {
    fn contains(&self, c: char) -> bool {
        match self {
            Self::Range(a, b) => *a <= c as u32 && c as u32 <= *b,
            Self::Union(parts) => parts.iter().any(|part| part.contains(c)),
            Self::Intersection(a, b) => a.contains(c) && b.contains(c),
            Self::Negated(part) => !part.contains(c),
        }
    }
}

impl IgnoreGlob {
    // The configuration decoder reports syntax errors as invalid configured globs.
    // Keep the error typed until that configuration boundary.
    pub fn new(pattern: &str) -> Result<Self, GlobError> {
        // shortcut: Unicode character names need a lookup table; refuse the whole rule set until
        // named escapes have a supported implementation, even where the translator quotes them.
        if let Some(index) = pattern.find("\\N{") {
            return Err(syntax(
                &pattern.encode_utf16().collect::<Vec<_>>(),
                GlobFault::NamedEscape,
                pattern[..index].encode_utf16().count(),
            ));
        }
        // NFC on both operands gives canonical equivalence with code-point matching and no
        // grapheme segmentation quirks. The domain helper owns the pinned Unicode data.
        let pattern = Nfc::normalize(pattern);
        let regex = translate(&pattern)?;
        // A fault found in the translated pattern still names the normalized glob, not the regex.
        let tokens = compile(&regex).map_err(|GlobError::Syntax { fault, index, .. }| {
            GlobError::Syntax {
                fault,
                pattern: pattern.clone(),
                index,
            }
        })?;
        Ok(Self { tokens })
    }

    /// Matches the whole path after collapsing repeated slashes and dropping a trailing slash.
    pub fn matches(&self, path: &str) -> Result<bool, GlobPathError> {
        // Dot and parent components are kept: std::path::components would silently remove dot
        // components.
        if path.contains('\0') {
            return Err(GlobPathError::Nul {
                path: path.to_owned(),
            });
        }
        let mut normalized = String::new();
        for c in Nfc::normalize(path).chars() {
            if c != '/' || !normalized.ends_with('/') {
                normalized.push(c);
            }
        }
        if normalized.len() > 1 && normalized.ends_with('/') {
            normalized.pop();
        }

        // Whole-input match: of the wildcards, only ** accepts `/`, and it still refuses the five
        // line terminators below. * and ? accept any character other than `/`.
        // Forward epsilon transitions give O(pattern * path) work without backtracking or recursion.
        let mut active = vec![false; self.tokens.len() + 1];
        let mut next = active.clone();
        active[0] = true;
        self.close_epsilon(&mut active);
        for c in normalized.chars() {
            next.fill(false);
            for (i, token) in self.tokens.iter().enumerate() {
                if !active[i] {
                    continue;
                }
                let accepts = match token {
                    Token::Literal(expected) => c == *expected,
                    Token::Any | Token::Star => c != '/',
                    Token::RecursiveStar => {
                        !matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
                    }
                    Token::Class(class) => class.contains(c),
                    Token::Split(_) | Token::Jump(_) => false,
                };
                if accepts {
                    let repeat = matches!(token, Token::Star | Token::RecursiveStar);
                    next[if repeat { i } else { i + 1 }] = true;
                }
            }
            self.close_epsilon(&mut next);
            std::mem::swap(&mut active, &mut next);
        }
        Ok(active[self.tokens.len()])
    }

    fn close_epsilon(&self, active: &mut [bool]) {
        for (i, token) in self.tokens.iter().enumerate() {
            if !active[i] {
                continue;
            }
            match token {
                Token::Star | Token::RecursiveStar => active[i + 1] = true,
                Token::Split(branches) => {
                    for target in branches {
                        active[*target] = true;
                    }
                }
                Token::Jump(target) => active[*target] = true,
                _ => {}
            }
        }
    }
}

fn syntax(pattern: &[u16], fault: GlobFault, index: usize) -> GlobError {
    GlobError::Syntax {
        fault,
        pattern: String::from_utf16_lossy(pattern),
        index,
    }
}

fn append(output: &mut Vec<u16>, text: &str) {
    output.extend(text.encode_utf16());
}

/// Translate the whole glob before compiling, so a later glob error still wins over a class error.
fn translate(pattern: &str) -> Result<Vec<u16>, GlobError> {
    // The translator scans UTF-16 units, even when validating supplementary range endpoints,
    // and its syntax errors report those indices. Matching itself uses code points.
    let input: Vec<u16> = pattern.encode_utf16().collect();
    let mut out = vec![u16::from(b'^')];
    let mut i = 0;
    let mut in_group = false;
    let mut backslash_range_end = None;
    while i < input.len() {
        let c = input[i];
        i += 1;
        match c {
            92 => {
                let Some(&next) = input.get(i) else {
                    return Err(syntax(&input, GlobFault::TrailingBackslash, i - 1));
                };
                i += 1;
                if b"\\*?[{.^$+]|()".iter().any(|b| u16::from(*b) == next) {
                    out.push(92);
                }
                out.push(next);
            }
            91 => {
                append(&mut out, "[[^/]&&[");
                if input.get(i) == Some(&94) {
                    append(&mut out, "\\^");
                    i += 1;
                } else {
                    if input.get(i) == Some(&33) {
                        out.push(94);
                        i += 1;
                    }
                    if input.get(i) == Some(&45) {
                        out.push(45);
                        i += 1;
                    }
                }
                let mut has_start = false;
                let mut last = 0;
                let mut c = 91;
                while i < input.len() {
                    c = input[i];
                    i += 1;
                    if c == 93 {
                        break;
                    }
                    if c == 47 {
                        return Err(syntax(&input, GlobFault::SeparatorInClass, i - 1));
                    }
                    if c == 92 || c == 91 || (c == 38 && input.get(i) == Some(&38)) {
                        out.push(92);
                    }
                    out.push(c);
                    if c == 45 {
                        if !has_start {
                            return Err(syntax(&input, GlobFault::InvalidRange, i - 1));
                        }
                        c = input.get(i).copied().unwrap_or(0);
                        i += 1;
                        if c == 0 || c == 93 {
                            break;
                        }
                        if c < last {
                            return Err(syntax(&input, GlobFault::InvalidRange, i - 3));
                        }
                        // The end is appended raw, so a backslash would escape whatever follows
                        // it in the regex class and reach any regex class construct. Refuse.
                        if c == 92 {
                            backslash_range_end.get_or_insert(i - 1);
                        }
                        out.push(c);
                        has_start = false;
                    } else {
                        has_start = true;
                        last = c;
                    }
                }
                if c != 93 {
                    return Err(syntax(&input, GlobFault::UnclosedBracket, i - 1));
                }
                append(&mut out, "]]");
            }
            123 => {
                if in_group {
                    return Err(syntax(&input, GlobFault::NestedGroup, i - 1));
                }
                append(&mut out, "(?:(?:");
                in_group = true;
            }
            125 if in_group => {
                append(&mut out, "))");
                in_group = false;
            }
            44 if in_group => append(&mut out, ")|(?:"),
            42 => {
                if input.get(i) == Some(&42) {
                    append(&mut out, ".*");
                    i += 1;
                } else {
                    append(&mut out, "[^/]*");
                }
            }
            63 => append(&mut out, "[^/]"),
            _ => {
                if b".^$+{[]|()".iter().any(|b| u16::from(*b) == c) {
                    out.push(92);
                }
                out.push(c);
            }
        }
    }
    if in_group {
        return Err(syntax(&input, GlobFault::UnclosedBrace, i - 1));
    }
    // Refused only after the whole scan, so any other glob error in the pattern takes precedence.
    if let Some(index) = backslash_range_end {
        return Err(syntax(&input, GlobFault::BackslashRangeEnd, index));
    }
    out.push(36);
    Ok(out)
}

struct RegexCursor<'a> {
    input: &'a [u16],
    pos: usize,
}

impl RegexCursor<'_> {
    fn take(&mut self, text: &str) -> bool {
        let length = text.len();
        if self.input[self.pos..]
            .iter()
            .copied()
            .take(length)
            .eq(text.encode_utf16())
        {
            self.pos += length;
            true
        } else {
            false
        }
    }

    fn scalar(&mut self) -> Result<char, GlobError> {
        let scalar = char::decode_utf16(self.input[self.pos..].iter().copied())
            .next()
            .ok_or_else(|| self.error(GlobFault::MissingCharacter))?
            .map_err(|_| self.error(GlobFault::InvalidUnicode))?;
        self.pos += scalar.len_utf16();
        Ok(scalar)
    }

    fn error(&self, fault: GlobFault) -> GlobError {
        // Class compile errors report code-point indices, unlike the translator's UTF-16 indices.
        let index = char::decode_utf16(self.input[..self.pos].iter().copied())
            .count()
            .saturating_sub(1);
        syntax(self.input, fault, index)
    }

    fn class_scalar(&mut self) -> Result<u32, GlobError> {
        if self.pos >= self.input.len() {
            return Err(self.error(GlobFault::ClassNeverCloses));
        }
        // With backslash range ends refused, a class backslash is always one the translator added
        // before `\`, `[`, `&` or `^`, so it quotes that character literally.
        self.take("\\");
        Ok(self.scalar()? as u32)
    }

    fn class(&mut self) -> Result<CharacterClass, GlobError> {
        let negated = self.take("^");
        let mut parts = Vec::new();
        loop {
            if self.pos >= self.input.len() {
                return Err(self.error(GlobFault::ClassNeverCloses));
            }
            if !parts.is_empty() && self.take("]") {
                break;
            }
            if self.take("[") {
                parts.push(self.class()?);
                continue;
            }
            // Only the translator's `[[^/]&&[...]]` wrapper intersects: it quotes any other
            // `&&` except after a range ending in `&`, and that range consumes the first `&`.
            if self.take("&&[") {
                let left = CharacterClass::Union(std::mem::take(&mut parts));
                parts.push(CharacterClass::Intersection(
                    Box::new(left),
                    Box::new(self.class()?),
                ));
                continue;
            }
            let start = self.class_scalar()?;
            if self.input.get(self.pos) == Some(&45)
                && !matches!(self.input.get(self.pos + 1), Some(91 | 93))
            {
                self.pos += 1;
                let end = self.class_scalar()?;
                if end < start {
                    return Err(self.error(GlobFault::ReversedRange));
                }
                parts.push(CharacterClass::Range(start, end));
            } else {
                parts.push(CharacterClass::Range(start, start));
            }
        }
        let class = CharacterClass::Union(parts);
        Ok(if negated {
            CharacterClass::Negated(Box::new(class))
        } else {
            class
        })
    }
}

fn compile(regex: &[u16]) -> Result<Vec<Token>, GlobError> {
    // Preserve the translator's class ranges, including a range ending in `[` that
    // opens a nested regex class, rather than accepting a shell glob dialect.
    let mut cursor = RegexCursor {
        input: regex,
        pos: 1,
    };
    let mut tokens = Vec::new();
    let mut group: Option<(usize, Vec<usize>, Vec<usize>)> = None;
    while cursor.pos < regex.len() - 1 {
        if cursor.take("(?:(?:") {
            group = Some((tokens.len(), vec![tokens.len() + 1], Vec::new()));
            tokens.push(Token::Split(Vec::new()));
        } else if cursor.take(")|(?:") {
            let (_, branches, jumps) = group
                .as_mut()
                .ok_or_else(|| cursor.error(GlobFault::StraySeparator))?;
            jumps.push(tokens.len());
            tokens.push(Token::Jump(0));
            branches.push(tokens.len());
        } else if cursor.take("))") {
            let (start, branches, jumps) = group
                .take()
                .ok_or_else(|| cursor.error(GlobFault::StrayGroupEnd))?;
            for jump in jumps {
                tokens[jump] = Token::Jump(tokens.len());
            }
            tokens[start] = Token::Split(branches);
        } else if cursor.take(".*") {
            tokens.push(Token::RecursiveStar);
        } else if cursor.take("[^/]") {
            tokens.push(if cursor.take("*") {
                Token::Star
            } else {
                Token::Any
            });
        } else if cursor.take("[") {
            tokens.push(Token::Class(cursor.class()?));
        } else {
            cursor.take("\\");
            tokens.push(Token::Literal(cursor.scalar()?));
        }
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn malformed_compiler_input_returns_typed_errors() {
        for input in [vec![0xd800], vec![0xdc00], vec![]] {
            let mut cursor = RegexCursor {
                input: &input,
                pos: 0,
            };
            assert!(matches!(cursor.scalar(), Err(GlobError::Syntax { .. })));
        }
        for regex in ["^)|(?:$", "^))$"] {
            assert!(matches!(
                compile(&regex.encode_utf16().collect::<Vec<_>>()),
                Err(GlobError::Syntax { .. })
            ));
        }
    }

    const ORACLE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/glob/oracle.tsv"
    ));

    fn decode(text: &str) -> String {
        if text == "-" {
            return String::new();
        }
        let bytes = text
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        String::from_utf8(bytes).unwrap()
    }

    fn outcome(pattern: &str, path: &str) -> String {
        match IgnoreGlob::new(pattern) {
            Ok(glob) => glob
                .matches(path)
                .map(|matched| matched.to_string())
                .unwrap_or_else(|_| "path".to_owned()),
            Err(GlobError::Syntax { fault, index, .. }) => format!("syntax:{index}:{fault:?}"),
        }
    }

    /// One recorded syntax row per old error description, paired with the fault it must produce. The anchor's
    /// recorded description then fixes the expected fault for every other row that shares it.
    const ANCHORS: [(&str, GlobFault); 7] = [
        ("class-emoji-range", GlobFault::InvalidRange),
        ("invalid-85", GlobFault::TrailingBackslash),
        ("invalid-86", GlobFault::UnclosedBracket),
        ("invalid-87", GlobFault::ClassNeverCloses),
        ("invalid-89", GlobFault::SeparatorInClass),
        ("invalid-95", GlobFault::UnclosedBrace),
        ("invalid-96", GlobFault::NestedGroup),
    ];

    #[test]
    fn recorded_outcomes_match_every_non_combining_non_zwj_case() {
        let rows: Vec<Vec<&str>> = ORACLE
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .filter(|fields| fields[1] == "differential")
            .collect();
        let fault_of: HashMap<&str, GlobFault> = ANCHORS
            .iter()
            .map(|&(id, fault)| {
                let row = rows
                    .iter()
                    .find(|fields| fields[0] == id)
                    .unwrap_or_else(|| panic!("no differential row {id}"));
                let (_, description) = row[4]
                    .strip_prefix("syntax:")
                    .and_then(|recorded| recorded.split_once(':'))
                    .unwrap_or_else(|| panic!("{id} is not a syntax row"));
                (description, fault)
            })
            .collect();
        assert_eq!(
            fault_of.len(),
            ANCHORS.len(),
            "two anchors share a recorded description"
        );
        let mut mapped = 0;
        for fields in &rows {
            let pattern = decode(fields[2]);
            let path = decode(fields[3]);
            assert_eq!(
                fields[4], fields[5],
                "oracle platforms disagree: {}",
                fields[0]
            );
            let context = format!("{}: {pattern:?}, {path:?}", fields[0]);
            let expected = match fields[4].strip_prefix("syntax:") {
                Some(recorded) => {
                    mapped += 1;
                    let (index, description) = recorded.split_once(':').unwrap();
                    let fault = fault_of.get(description).unwrap_or_else(|| {
                        panic!("{context}: no anchor has this recorded description")
                    });
                    format!("syntax:{index}:{fault:?}")
                }
                None => fields[4].to_owned(),
            };
            assert_eq!(outcome(&pattern, &path), expected, "{context}");
        }
        assert_eq!((rows.len(), mapped), (135, 37));
    }

    #[test]
    fn backslash_class_range_ends_refuse_the_entire_pattern() {
        // Recorded deviation: Plainbase 0.7 appended a range end raw, so a backslash end escaped
        // the next regex class character. It matched "5" with `[ -\\d]` and a newline with
        // `[ -\\v]`, missed "a" with `[ab -\&&]`, and refused `[ab -\\\&&]` as a malformed
        // intersection. All of them refuse, as do spellings it read as intended, such as
        // `[A-\x5A]`. A glob error anywhere in the pattern still wins, so those rows stay in the
        // differential.
        let mut count = 0;
        for line in ORACLE.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<_> = line.split('\t').collect();
            if fields[1] != "refused-backslash-range" {
                continue;
            }
            count += 1;
            let pattern = decode(fields[2]);
            assert!(
                matches!(
                    IgnoreGlob::new(&pattern),
                    Err(GlobError::Syntax {
                        fault: GlobFault::BackslashRangeEnd,
                        ..
                    })
                ),
                "{}: {pattern:?}",
                fields[0]
            );
        }
        assert_eq!(count, 162);
    }

    #[test]
    fn syntax_messages_name_the_glob_and_the_fault() {
        // A position counts UTF-16 units into the glob. An unclosed '[' or '{' is detected where the scan runs out,
        // and a class that never closes is found in the translated pattern, so those messages name no position.
        let message = |pattern: &str| IgnoreGlob::new(pattern).unwrap_err().to_string();
        assert_eq!(message("[a-"), "invalid glob '[a-': unclosed '['");
        assert_eq!(message("{abc"), "invalid glob '{abc': unclosed '{'");
        assert_eq!(
            message("[!-\tp-h]"),
            "invalid glob '[!-\tp-h]': invalid character range at position 4"
        );
        assert_eq!(
            message("[ -\\\\d]"),
            "invalid glob '[ -\\\\d]': a character range cannot end in a backslash at position 3"
        );
        assert_eq!(
            message("\\"),
            "invalid glob '\\': a trailing backslash escapes nothing at position 0"
        );
        assert_eq!(
            message("[]"),
            "invalid glob '[]': character class never closes"
        );
        assert_eq!(
            message("[a/b]"),
            "invalid glob '[a/b]': '/' inside a character class at position 2"
        );
        assert_eq!(
            message("{a,{b,c}}"),
            "invalid glob '{a,{b,c}}': '{' groups cannot nest at position 3"
        );
        assert_eq!(
            message("x\\N{SPACE}"),
            "invalid glob 'x\\N{SPACE}': named character escapes are unsupported at position 1"
        );
    }

    #[test]
    fn named_character_escapes_refuse_the_entire_pattern() {
        // Recorded deviation: Plainbase 0.7 accepted named escapes (and quoted them elsewhere).
        // Refuse every occurrence instead of maintaining a Unicode-name table or silently matching.
        let mut count = 0;
        for line in ORACLE.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<_> = line.split('\t').collect();
            if fields[1] != "refused-named" {
                continue;
            }
            count += 1;
            let pattern = decode(fields[2]);
            assert!(
                IgnoreGlob::new(&pattern).is_err(),
                "{}: {pattern:?}, {path:?}",
                fields[0],
                path = decode(fields[3])
            );
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn canonical_equivalence_and_linux_code_point_semantics() {
        // Recorded deviations of Plainbase 0.7 on macOS: * refused both q + U+0303 and
        // woman-ZWJ-laptop; ?? refused q + U+0303 and ??? refused woman-ZWJ-laptop. Its Linux
        // semantics accept them. Those segmentation effects are intentionally replaced by NFC.
        let mut count = 0;
        for line in ORACLE.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<_> = line.split('\t').collect();
            if fields[1] != "invariant" {
                continue;
            }
            count += 1;
            let pattern = decode(fields[2]);
            let path = decode(fields[3]);
            for pattern_form in [Nfc::normalize(&pattern), Nfc::decompose(&pattern)] {
                for path_form in [Nfc::normalize(&path), Nfc::decompose(&path)] {
                    assert_eq!(
                        outcome(&pattern_form, &path_form),
                        fields[5],
                        "{}: {pattern_form:?}, {path_form:?}",
                        fields[0]
                    );
                }
            }
        }
        assert_eq!(count, 15);
    }
}
