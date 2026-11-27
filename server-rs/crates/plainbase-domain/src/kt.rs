//! Kotlin standard library behavior the port relies on: text helpers, UUID parsing, the clock and the text a JVM
//! logger prints for a failure's causes.
//!
//! Kotlin strings are UTF-16 and its text functions follow the JDK character tables. The Rust standard
//! library differs on every point below without failing to compile. Ported code calls these instead of the
//! `str` methods of the same name to preserve the JVM server's behavior.

use std::cmp::Ordering;

use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_properties::CodePointMapData;
use icu_properties::props::GeneralCategory;

// Case mapping and general category come from ICU4X 2.0.x with its compiled Unicode 16.0 data, the version
// JDK 25 carries; the API and data crates are pinned exactly in Cargo.toml. It matches the JDK's per-code-point
// lowercase, simple case mappings and general category on every scalar value. `str::to_lowercase` and the
// `char::is_*` predicates follow the Rust toolchain's Unicode version instead and must not reach a server-visible
// value.

/// Kotlin `Char.isWhitespace()`: the JDK's `isWhitespace` or `isSpaceChar`.
///
/// Unlike `char::is_whitespace`, U+001C to U+001F count and U+0085 does not.
pub fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{001C}'..='\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Kotlin `String.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_whitespace)
}

/// Kotlin `String.trimStart()`.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_whitespace)
}

/// Kotlin `String.trimEnd()`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_whitespace)
}

/// Kotlin `String.isBlank()`.
pub fn is_blank(s: &str) -> bool {
    s.chars().all(is_whitespace)
}

/// Kotlin `String.lines()` and `lineSequence()`: splits on CRLF, LF or a bare CR.
///
/// Unlike `str::lines`, a bare CR ends a line and a trailing terminator yields a final empty line.
pub fn lines(s: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(s);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(at) = text.find(['\r', '\n']) else {
            rest = None;
            return Some(text);
        };
        let width = if text[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = Some(&text[at + width..]);
        Some(&text[..at])
    })
}

/// Kotlin `String.length`: the count of UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Kotlin `String.compareTo`: order by UTF-16 code unit.
///
/// `str` orders by byte, which differs once a supplementary character meets U+E000 to U+FFFF.
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

const CAPITAL_SIGMA: char = '\u{03A3}';

/// Kotlin `String.lowercase()`: the JDK's `toLowerCase(Locale.ROOT)`.
///
/// Every code point maps on its own, from the root-locale full lowercase mapping, except U+03A3 GREEK
/// CAPITAL LETTER SIGMA, whose small form depends on its neighbours (see `final_sigmas`). Root-locale
/// lowercase has no other contextual mapping, so the text between two capital sigmas maps independently.
pub fn lowercase(s: &str) -> String {
    let mapper = CaseMapper::new();
    let mut finals = final_sigmas(s).into_iter();
    let mut out = String::with_capacity(s.len());
    let mut start = 0;
    for (at, _) in s.match_indices(CAPITAL_SIGMA) {
        out.push_str(&mapper.lowercase_to_string(&s[start..at], &LanguageIdentifier::UNKNOWN));
        // The word slices partition this same string, and each capital sigma adds one decision.
        let is_final = finals.next().expect("one decision per capital sigma");
        out.push(if is_final { '\u{03C2}' } else { '\u{03C3}' });
        start = at + CAPITAL_SIGMA.len_utf8();
    }
    out.push_str(&mapper.lowercase_to_string(&s[start..], &LanguageIdentifier::UNKNOWN));
    out
}

/// Kotlin `String.uppercase()`: the JDK's `toUpperCase(Locale.ROOT)`.
///
/// Root-locale uppercase has no contextual mappings, but one code point can expand to several.
pub fn uppercase(s: &str) -> String {
    CaseMapper::new()
        .uppercase_to_string(s, &LanguageIdentifier::UNKNOWN)
        .into_owned()
}

/// For each capital sigma in `text`, in order: whether it lowercases to final U+03C2 rather than U+03C3.
///
/// This is the one place the final-sigma rule lives. It reproduces the JDK, not Unicode's Final_Sigma: a
/// sigma is final when its word holds a JDK-cased code point before it and none after it, where a word is
/// a span between two JDK word boundaries (`jdk_word_boundaries`). Unicode's rule, which ICU4X's
/// `CaseMapper` applies on its own, instead skips case-ignorable code points and ignores words, so
/// `ΟΔΟΣ-ΑΘΗΝΑΣ` would lowercase to `οδος-αθηνας` where the JDK gives `οδοσ-αθηνας`. Slugs, heading ids and
/// link keys carry this choice, so the rule follows the JDK.
///
/// The rule was rebuilt black-box from JDK 25 outputs (`toLowerCase(Locale.ROOT)` and `BreakIterator` word
/// boundaries): every code point before, between and after sigmas, every pair of property-class
/// representatives on either side of a sigma, and random strings. The tests below pin samples of each.
fn final_sigmas(text: &str) -> Vec<bool> {
    let mut finals = Vec::new();
    if !text.contains(CAPITAL_SIGMA) {
        return finals;
    }
    let bounds = jdk_word_boundaries(text);
    for word in bounds.windows(2).map(|pair| &text[pair[0]..pair[1]]) {
        let mut cased = word
            .char_indices()
            .filter(|&(_, c)| jdk_cased(c))
            .map(|(i, _)| i);
        let Some(first) = cased.next() else { continue };
        let last = cased.next_back().unwrap_or(first);
        // A capital sigma is itself cased, so "none after it" means it is the word's last cased code point.
        finals.extend(
            word.match_indices(CAPITAL_SIGMA)
                .map(|(at, _)| first < at && last == at),
        );
    }
    finals
}

/// The JDK's cased set for final sigma: Lu, Ll and Lt, plus the modifier letters, U+0345 and the Roman
/// numerals below. Observed: X is cased when `XΣ` lowercases to `xς`, or `ΑΣX` to `ασx`, with X and Σ in one
/// word. (The JDK may count more code points, but none that can share a word with a sigma.)
fn jdk_cased(c: char) -> bool {
    matches!(
        character_get_type(c),
        GeneralCategory::UppercaseLetter
            | GeneralCategory::LowercaseLetter
            | GeneralCategory::TitlecaseLetter
    ) || matches!(
        c,
        '\u{02B0}'..='\u{02B8}'
            | '\u{02C0}'..='\u{02C1}'
            | '\u{02E0}'..='\u{02E4}'
            | '\u{0345}'
            | '\u{037A}'
            | '\u{1D2C}'..='\u{1D61}'
            | '\u{2160}'..='\u{217F}'
    )
}

/// The JDK root-locale word boundaries of `text`, as byte offsets from 0 to `text.len()`, as
/// `BreakIterator.isBoundary` reports them.
///
/// They are the segments of a forward scan (each the longest prefix the word grammar accepts, at least one
/// code point), plus a boundary after every supplementary code point, unless it is the first code point of
/// the text or follows U+FFFF. That second rule is JDK behavior, observed: `isBoundary` breaks there even
/// inside a word that `BreakIterator.next()` keeps whole.
fn jdk_word_boundaries(text: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let offset = |i: usize| chars.get(i).map_or(text.len(), |&(at, _)| at);
    let breaks_after =
        |i: usize| u32::from(chars[i].1) > 0xFFFF && i > 0 && chars[i - 1].1 != '\u{FFFF}';
    let mut bounds = vec![0];
    let mut start = 0;
    while start < chars.len() {
        let mut state = WordState::Start;
        let mut end = start + 1;
        for (i, &(_, c)) in chars.iter().enumerate().skip(start) {
            let Some(next) = state.step(WordClass::of(c)) else {
                break;
            };
            state = next;
            if state.accepts() {
                end = i + 1;
            }
        }
        bounds.extend(
            (start..end - 1)
                .filter(|&i| breaks_after(i))
                .map(|i| offset(i + 1)),
        );
        bounds.push(offset(end));
        start = end;
    }
    bounds
}

/// The classes the JDK word grammar tells apart, each established by probing every code point next to a
/// representative of every class. Unlisted code points fall to their general category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordClass {
    /// L* and Mc, except the kana and ideograph ranges below
    Letter,
    /// Nd, Nl, No
    Number,
    /// Pd, Pc, U+2027: joins two letters
    MidLetter,
    /// U+0022, U+0027: joins two letters or two numbers
    Quote,
    /// U+002C, U+066B: joins two numbers
    Comma,
    /// U+002E: joins two letters or two numbers, and starts a number
    Dot,
    /// Sc except U+00A2, plus U+0023: starts a number
    Prefix,
    /// U+0025, U+0026, U+00A2, U+066A, U+2030, U+2031: ends a number
    Postfix,
    /// U+0964, U+0965: ends a letter run, which a number may still follow
    Danda,
    Kanji,
    Hiragana,
    Katakana,
    /// Kana that joins hiragana and katakana alike
    KanaCommon,
    /// U+3099, U+309A
    KanaMark,
    /// Mn, Me
    Mark,
    /// Cf
    Format,
    /// U+0009 and Zs
    Space,
    /// U+000A, U+000C, Zl, Zp
    LineFeed,
    CarriageReturn,
    /// U+00AD: joins two letters, takes no marks
    SoftHyphen,
    /// Cc
    Control,
    /// U+FFFF, the JDK's end-of-text sentinel: always a word of its own
    Done,
    Other,
}

impl WordClass {
    fn of(c: char) -> Self {
        match c {
            '\u{FFFF}' => Self::Done,
            '\u{0009}' => Self::Space,
            '\u{000A}' | '\u{000C}' | '\u{2028}' | '\u{2029}' => Self::LineFeed,
            '\u{000D}' => Self::CarriageReturn,
            '\u{00AD}' => Self::SoftHyphen,
            '\u{0022}' | '\u{0027}' => Self::Quote,
            '\u{002C}' | '\u{066B}' => Self::Comma,
            '\u{002E}' => Self::Dot,
            '\u{0023}' => Self::Prefix,
            '\u{0025}' | '\u{0026}' | '\u{00A2}' | '\u{066A}' | '\u{2030}' | '\u{2031}' => {
                Self::Postfix
            }
            '\u{0964}' | '\u{0965}' => Self::Danda,
            '\u{2027}' => Self::MidLetter,
            '\u{3005}' | '\u{4E00}'..='\u{9FA5}' | '\u{F900}'..='\u{FA2D}' => Self::Kanji,
            '\u{3041}'..='\u{3094}' | '\u{309D}' | '\u{309E}' => Self::Hiragana,
            '\u{30A1}'..='\u{30FA}' | '\u{30FD}' | '\u{30FE}' => Self::Katakana,
            '\u{309B}' | '\u{309C}' | '\u{30FB}' | '\u{30FC}' => Self::KanaCommon,
            '\u{3099}' | '\u{309A}' => Self::KanaMark,
            // Format characters the JDK treats as controls.
            '\u{110BD}' | '\u{110CD}' | '\u{1343F}' | '\u{1BCA3}' | '\u{1D17A}' | '\u{E0001}'
            | '\u{E007F}' => Self::Control,
            // Unassigned code points the JDK treats as letters: the tails of the CJK extension blocks.
            '\u{2A6E0}'..='\u{2A6FF}'
            | '\u{2B73A}'..='\u{2B73F}'
            | '\u{2B81E}'..='\u{2B81F}'
            | '\u{2CEA2}'..='\u{2CEAF}'
            | '\u{2EBE1}'..='\u{2EBEF}'
            | '\u{2FA1E}'..='\u{2FFFF}'
            | '\u{3134B}'..='\u{3134F}' => Self::Letter,
            _ => match character_get_type(c) {
                GeneralCategory::UppercaseLetter
                | GeneralCategory::LowercaseLetter
                | GeneralCategory::TitlecaseLetter
                | GeneralCategory::ModifierLetter
                | GeneralCategory::OtherLetter
                | GeneralCategory::SpacingMark => Self::Letter,
                GeneralCategory::DecimalNumber
                | GeneralCategory::LetterNumber
                | GeneralCategory::OtherNumber => Self::Number,
                GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark => Self::Mark,
                GeneralCategory::Format => Self::Format,
                GeneralCategory::DashPunctuation | GeneralCategory::ConnectorPunctuation => {
                    Self::MidLetter
                }
                GeneralCategory::CurrencySymbol => Self::Prefix,
                GeneralCategory::SpaceSeparator => Self::Space,
                GeneralCategory::Control => Self::Control,
                _ => Self::Other,
            },
        }
    }
}

/// The states of the JDK word grammar, a minimal automaton inferred from the JDK's segmentation of every
/// string of up to four classes and checked against `isBoundary` on millions of longer strings. A word is the
/// longest run whose state
/// `accepts`. Format characters change no state except at the start of a word, and nothing follows U+FFFF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordState {
    Start,
    /// Format characters at the start of a word: like `Start`, but `Done` cannot follow
    FormatStart,
    Letter,
    /// a letter run then a mid-letter character, waiting for a letter
    LetterMid,
    /// a letter run then a danda
    LetterDanda,
    Number,
    /// a number then a mid-number character, waiting for a number
    NumberMid,
    /// a word-initial dot or prefix, waiting for a number
    NumberStart,
    /// a lone character that still takes marks
    Single,
    /// a lone character that takes nothing more but format characters
    Closed,
    Kanji,
    KanjiRun,
    Hiragana,
    HiraganaRun,
    Katakana,
    KatakanaRun,
    KanaCommon,
    /// kana marks and common kana, joining either script
    KanaNeutralRun,
    Space,
    CarriageReturn,
    Done,
}

impl WordState {
    fn accepts(self) -> bool {
        !matches!(self, Self::Start | Self::LetterMid | Self::NumberMid)
    }

    /// The next state, or `None` when the word cannot continue.
    fn step(self, class: WordClass) -> Option<Self> {
        use WordClass as C;
        use WordState as S;
        Some(match (self, class) {
            (S::Start, C::Done) => S::Done,
            (S::Start | S::FormatStart, _) => match class {
                C::Letter => S::Letter,
                C::Number => S::Number,
                C::MidLetter | C::Quote | C::Comma | C::Postfix | C::Danda | C::Other => S::Single,
                C::Dot | C::Prefix => S::NumberStart,
                C::Kanji => S::Kanji,
                C::Hiragana => S::Hiragana,
                C::Katakana => S::Katakana,
                C::KanaCommon => S::KanaCommon,
                C::KanaMark => S::KanaNeutralRun,
                C::Mark | C::LineFeed | C::Control | C::SoftHyphen => S::Closed,
                C::Format => S::FormatStart,
                C::Space => S::Space,
                C::CarriageReturn => S::CarriageReturn,
                C::Done => return None,
            },
            (S::Letter, C::Letter | C::KanaMark | C::Mark | C::Format) => S::Letter,
            (S::Letter, C::Number) => S::Number,
            (S::Letter, C::MidLetter | C::Quote | C::Dot | C::SoftHyphen) => S::LetterMid,
            (S::Letter, C::Danda) => S::LetterDanda,
            (S::LetterMid, C::Letter) => S::Letter,
            (S::Number, C::Letter) => S::Letter,
            (S::Number, C::Number | C::KanaMark | C::Mark | C::Format) => S::Number,
            (S::Number, C::Quote | C::Comma | C::Dot) => S::NumberMid,
            (S::Number, C::Postfix) => S::Closed,
            (S::LetterDanda | S::NumberMid | S::NumberStart, C::Number) => S::Number,
            (S::NumberStart | S::Kanji | S::Single, C::KanaMark | C::Mark) => S::Single,
            (S::Kanji | S::KanjiRun, C::Kanji) => S::KanjiRun,
            (S::Hiragana | S::HiraganaRun | S::KanaCommon | S::KanaNeutralRun, C::Hiragana) => {
                S::HiraganaRun
            }
            (S::Hiragana, C::KanaCommon) | (S::HiraganaRun, C::KanaCommon | C::KanaMark) => {
                S::HiraganaRun
            }
            (S::Katakana | S::KatakanaRun | S::KanaCommon | S::KanaNeutralRun, C::Katakana) => {
                S::KatakanaRun
            }
            (S::Katakana, C::KanaCommon) | (S::KatakanaRun, C::KanaCommon | C::KanaMark) => {
                S::KatakanaRun
            }
            (S::Hiragana | S::Katakana | S::KanaCommon, C::Mark) => S::Single,
            (S::KanaCommon, C::KanaCommon) => S::KanaNeutralRun,
            (S::KanaNeutralRun, C::KanaCommon | C::KanaMark) => S::KanaNeutralRun,
            (S::Space, C::Space | C::KanaMark | C::Mark) => S::Space,
            (S::Space | S::CarriageReturn, C::LineFeed) => S::Closed,
            (S::Space, C::CarriageReturn) => S::CarriageReturn,
            // A kana mark extends a lone kana without changing it.
            (S::Hiragana | S::Katakana | S::KanaCommon, C::KanaMark) => self,
            // Format characters are absorbed wherever a word can still continue, except after `Done`.
            (S::Done, _) => return None,
            (_, C::Format) => self,
            _ => return None,
        })
    }
}

/// Kotlin `Character.getType(codePoint)`: the Unicode general category.
///
/// Returned as ICU4X's enum, whose discriminants differ from the JDK's `byte` constants: compare variants,
/// never numbers.
pub fn character_get_type(c: char) -> GeneralCategory {
    CodePointMapData::<GeneralCategory>::new().get(c)
}

/// Kotlin `ByteArray.decodeToString()`: UTF-8 with malformed input replaced by U+FFFD, as the JDK does it.
///
/// Matches `String::from_utf8_lossy` except on a UTF-16 surrogate written as UTF-8 (`ED A0..BF`, as CESU-8
/// stores supplementary characters): the JDK replaces that whole sequence with one U+FFFD, where std emits one
/// per byte.
pub fn decode_to_string(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                return out;
            }
            Err(error) => {
                let (valid, bad) = rest.split_at(error.valid_up_to());
                // `valid_up_to` is the byte length of the UTF-8 prefix already checked by `from_utf8`.
                out.push_str(std::str::from_utf8(valid).expect("std validated this prefix"));
                out.push('\u{FFFD}');
                let skip = match bad {
                    [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..] => 3,
                    [0xED, 0xA0..=0xBF, ..] => 2,
                    _ => error.error_len().map_or(bad.len(), usize::from),
                };
                rest = &bad[skip..];
            }
        }
    }
}

/// Kotlin `String.toIntOrNull()`: an optional `+` or `-`, then one or more decimal digits, in `i32` range.
pub fn to_int_or_null(s: &str) -> Option<i32> {
    i32::try_from(to_signed_or_null(s, i64::from(i32::MAX))?).ok()
}

/// Kotlin `String.toLongOrNull()`, with the same digit rule as `to_int_or_null`.
pub fn to_long_or_null(s: &str) -> Option<i64> {
    i64::try_from(to_signed_or_null(s, i128::from(i64::MAX))?).ok()
}

fn to_signed_or_null<T: Into<i128>>(s: &str, max: T) -> Option<i128> {
    let limit = max.into() + 1;
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut magnitude: i128 = 0;
    for c in digits.chars() {
        magnitude = magnitude * 10 + i128::from(jdk_decimal_digit(c)?);
        if magnitude > limit {
            return None;
        }
    }
    let value = if negative { -magnitude } else { magnitude };
    (value < limit).then_some(value)
}

/// The first code point of each run of ten BMP decimal digits that JDK 25's `Character.digit(c, 10)` accepts,
/// read from the JDK itself. Kotlin parses UTF-16 units, so a supplementary-plane digit is two surrogates, neither
/// a digit, and only BMP runs apply.
// Tied to the JDK's Unicode 16 tables, the version of the ICU4X data pinned exactly in Cargo.toml; moving
// either to a newer Unicode adds runs.
const JDK_DIGIT_ZEROS: [u32; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

fn jdk_decimal_digit(c: char) -> Option<u8> {
    let c = u32::from(c);
    JDK_DIGIT_ZEROS
        .iter()
        .find_map(|&zero| c.checked_sub(zero).filter(|&digit| digit < 10))
        .and_then(|digit| u8::try_from(digit).ok())
}

/// Kotlin `Uuid.parseOrNull(text)`: the 36-character hyphenated form, with ASCII `-` at 8, 13, 18 and 23,
/// or the 32-character hex form, hex digits in either case, and nothing else: no braces, no `urn:uuid:`
/// prefix, no surrounding whitespace, no sign, no non-ASCII digits. Established against kotlin-stdlib
/// 2.4.20.
// The 32/36-byte gate excludes the braced and URN forms the crate also accepts.
// Accepted characters are ASCII, so byte length and Kotlin's UTF-16 length select the same forms.
pub fn uuid_parse_or_null(text: &str) -> Option<uuid::Uuid> {
    if !matches!(text.len(), 32 | 36) {
        return None;
    }
    uuid::Uuid::try_parse(text).ok()
}

/// Kotlin `Uuid.fromByteArray(bytes)`: exactly 16 bytes, most significant first. Any other length is the
/// stdlib's `IllegalArgumentException`, returned here as its message, which lists the bytes as signed
/// decimals, at most 32 of them, then `...` when there are more. Established against kotlin-stdlib 2.4.20.
pub fn uuid_from_byte_array(bytes: &[u8]) -> Result<uuid::Uuid, String> {
    const LISTED: usize = 32;
    let exact = <[u8; 16]>::try_from(bytes).map_err(|_| {
        let mut listed: Vec<String> = bytes
            .iter()
            .take(LISTED)
            .map(|&b| i8::from_ne_bytes([b]).to_string())
            .collect();
        if bytes.len() > LISTED {
            listed.push("...".to_owned());
        }
        format!(
            "Expected exactly 16 bytes, but was [{}] of size {}",
            listed.join(", "),
            bytes.len()
        )
    })?;
    Ok(uuid::Uuid::from_bytes(exact))
}

/// Kotlin `decodeToString(throwOnInvalidSequence = true)`: the JDK UTF-8 decoder in REPORT mode, which accepts what
/// `std::str::from_utf8` accepts. `Err` carries the JDK's malformed length, the `N` of `MalformedInputException`'s
/// "Input length = N": std's `error_len`, or the rest of the input when it ends inside a sequence, except that the JDK
/// takes `ED A0..BF` (a UTF-16 surrogate written as UTF-8) as one malformed sequence of up to three bytes. Checked
/// against the JDK 25.0.2 REPORT decoder on 200,000 random byte strings with no difference.
pub fn decode_to_string_strict(bytes: &[u8]) -> Result<String, usize> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|error| {
            let bad = &bytes[error.valid_up_to()..];
            match bad {
                [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..] => 3,
                [0xED, 0xA0..=0xBF, ..] => 2,
                _ => error.error_len().map_or(bad.len(), usize::from),
            }
        })
}

/// Kotlin `kotlin.time.Clock`, the injectable time source. Services hold `Arc<dyn Clock>` where Kotlin takes a
/// `Clock`, so tests can fix the time.
pub trait Clock: Send + Sync {
    fn now(&self) -> time::OffsetDateTime;
}

/// Kotlin `Clock.System`: the wall clock, in UTC.
#[derive(Debug)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> time::OffsetDateTime {
        time::OffsetDateTime::now_utc()
    }
}

const _: () = {
    use time::UtcDateTime;

    // Expand the UTC date extrema by the full i32 range of whole offset seconds.
    let earliest = UtcDateTime::MIN.unix_timestamp() as i128 - i32::MAX as i128;
    let latest = UtcDateTime::MAX.unix_timestamp() as i128 - i32::MIN as i128;
    assert!(earliest * 1_000 >= i64::MIN as i128);
    assert!(latest * 1_000 + 999 <= i64::MAX as i128);
};

/// Kotlin's `Instant.toEpochMilliseconds()` floors even before 1970 because the fractional second is nonnegative.
pub(crate) fn epoch_millis(instant: time::OffsetDateTime) -> i64 {
    instant.unix_timestamp() * 1_000 + i64::from(instant.nanosecond() / 1_000_000)
}

/// `error` and every `source()` below it, joined by `: `, as a JVM logger given the throwable prints its causes.
///
/// A link whose text equals its parent's is printed once. A port error that keeps the adapter's error as its
/// `source` under the same message (the git command failure inside a `HistoryCommandException`) is one throwable
/// on the JVM, which logged that message once.
pub fn error_chain(error: &dyn std::error::Error) -> String {
    let mut links = vec![error.to_string()];
    links.extend(
        std::iter::successors(error.source(), |&source| source.source()).map(ToString::to_string),
    );
    links.dedup();
    links.join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::HistoryCommandException;

    #[test]
    fn error_chain_prints_a_link_that_repeats_its_parent_once_and_every_distinct_link() {
        let repeated = HistoryCommandException::with_source(
            "git commit failed",
            HistoryCommandException::with_source("git commit failed", "git commit failed"),
        );
        assert_eq!(error_chain(&repeated), "git commit failed");
        let distinct =
            HistoryCommandException::with_source("git log failed", "fatal: not a git repository");
        assert_eq!(
            error_chain(&distinct),
            "git log failed: fatal: not a git repository"
        );
        // A distinct cause below a repeated run still prints, after every run.
        let run_then_cause = HistoryCommandException::with_source(
            "database is locked",
            HistoryCommandException::with_source("database is locked", "SQLITE_BUSY"),
        );
        assert_eq!(
            error_chain(&run_then_cause),
            "database is locked: SQLITE_BUSY"
        );
        let two_runs = HistoryCommandException::with_source(
            "write failed",
            HistoryCommandException::with_source(
                "write failed",
                HistoryCommandException::with_source(
                    "database is locked",
                    HistoryCommandException::with_source("database is locked", "SQLITE_BUSY"),
                ),
            ),
        );
        assert_eq!(
            error_chain(&two_runs),
            "write failed: database is locked: SQLITE_BUSY"
        );
        // Only the parent counts: a text seen further up the chain is printed again.
        let returning = HistoryCommandException::with_source(
            "close failed",
            HistoryCommandException::with_source("disk I/O error", "close failed"),
        );
        assert_eq!(
            error_chain(&returning),
            "close failed: disk I/O error: close failed"
        );
        assert_eq!(error_chain(&std::io::Error::other("EIO")), "EIO");
    }

    #[test]
    fn epoch_millis_floors_fractional_milliseconds_before_1970() {
        let millis = [-1, -1_000_001].map(|nanos| {
            epoch_millis(time::OffsetDateTime::from_unix_timestamp_nanos(nanos).unwrap())
        });
        assert_eq!(millis, [-1, -2]);
    }

    #[test]
    fn whitespace_follows_the_jdk_set_not_the_unicode_property() {
        for c in ['\u{001C}', '\u{001D}', '\u{001E}', '\u{001F}'] {
            assert!(is_whitespace(c) && !c.is_whitespace());
        }
        assert!(!is_whitespace('\u{0085}') && '\u{0085}'.is_whitespace());
        assert!(
            is_whitespace('\u{00A0}') && is_whitespace('\u{3000}') && !is_whitespace('\u{200B}')
        );
    }

    #[test]
    fn trim_and_blank_use_the_kotlin_set() {
        assert_eq!(trim("\u{001F} a \u{0085}\u{001C}"), "a \u{0085}");
        assert_eq!(trim_start(" a "), "a ");
        assert_eq!(trim_end(" a "), " a");
        assert!(is_blank("") && is_blank(" \t\u{001E}") && !is_blank("\u{0085}"));
    }

    #[test]
    fn lines_split_on_bare_cr_and_keep_the_trailing_empty_line() {
        assert_eq!(
            lines("a\rb\r\nc\nd").collect::<Vec<_>>(),
            ["a", "b", "c", "d"]
        );
        assert_eq!(lines("a\n").collect::<Vec<_>>(), ["a", ""]);
        assert_eq!(lines("").collect::<Vec<_>>(), [""]);
        assert_eq!(lines("\n\r").collect::<Vec<_>>(), ["", "", ""]);
    }

    #[test]
    fn lowercase_maps_each_code_point_like_the_jdk() {
        // Expected values from `toLowerCase(Locale.ROOT)` on GraalVM CE 25.3.4.1 (JDK 25.0.4.1, Unicode 16.0).
        let cases: &[(&str, &str)] = &[
            ("\u{0130}", "i\u{0307}"),
            ("\u{1E9E}", "\u{00DF}"),
            ("\u{01C5}", "\u{01C6}"),
            ("\u{2126}", "\u{03C9}"),
            ("\u{212A}", "k"),
            ("A\u{10400}", "a\u{10428}"),
            // A capital letter only from Unicode 17: unassigned to the JDK, so unchanged.
            ("\u{A7D2}", "\u{A7D2}"),
            ("My Page", "my page"),
        ];
        for (input, expected) in cases {
            assert_eq!(lowercase(input), *expected, "{input:?}");
        }
    }

    #[test]
    fn uppercase_uses_the_full_root_locale_mapping() {
        assert_eq!(uppercase("admın"), "ADMIN");
        assert_eq!(uppercase("straße"), "STRASSE");
        assert_eq!(uppercase("ﬁ"), "FI");
        assert_eq!(uppercase("READ_ONLY"), "READ_ONLY");
    }

    #[test]
    fn capital_sigma_takes_the_jdk_final_form() {
        // Expected values from `toLowerCase(Locale.ROOT)` on GraalVM CE 25.3.4.1 (JDK 25.0.4.1). The comment on
        // each row names what decides it; Unicode's Final_Sigma disagrees on the rows marked (U).
        let cases: &[(&str, &str)] = &[
            ("ΑΣ", "ας"),
            ("Σ", "σ"),
            ("ΑΣΣ", "ασς"),
            ("ΑΣ1Α", "ασ1α"), // (U) digits join the word, so Α follows
            ("Α1Σ", "α1ς"),   // (U)
            ("Α-Σ", "α-ς"),   // (U) a mid-letter hyphen joins the word
            ("ΑΣ-α", "ασ-α"), // (U)
            ("Α_Σ", "α_ς"),   // (U)
            ("Α\"Σ", "α\"ς"), // (U)
            ("Α'Σ", "α'ς"),
            ("Α.Σ", "α.ς"),
            ("Α\u{00AD}Σ", "α\u{00AD}ς"),
            ("ΑΣ\u{2027}α", "ασ\u{2027}α"),
            ("Α:Σ", "α:σ"),               // (U) a colon ends the word
            ("Α\u{200B}Σ", "α\u{200B}ς"), // a format character is transparent
            ("Α\u{0301}Σ", "α\u{0301}ς"), // a mark attaches to the letter
            ("\u{02B0}Σ", "\u{02B0}ς"),   // (U) the JDK counts these modifier letters as cased
            ("ΑΣ\u{0345}", "ασ\u{0345}"), // (U)
            // One row for each end of every other extra cased range, values from JDK 25 toLowerCase(Locale.ROOT).
            ("\u{02C0}Σ", "\u{02C0}ς"),
            ("\u{02C1}Σ", "\u{02C1}ς"),
            ("\u{02E0}Σ", "\u{02E0}ς"),
            ("\u{02E4}Σ", "\u{02E4}ς"),
            ("\u{037A}Σ", "\u{037A}ς"),
            ("\u{1D2C}Σ", "\u{1D2C}ς"),
            ("\u{1D61}Σ", "\u{1D61}ς"),
            ("\u{0E01}Σ", "\u{0E01}σ"), // control: an uncased letter alone before Σ gives the medial form
            ("\u{2160}Σ", "\u{2170}ς"), // Roman numerals count as cased
            ("\u{24B6}Σ", "\u{24D0}σ"), // (U) a circled letter is a word of its own
            ("Α\u{4E00}Σ", "α\u{4E00}σ"), // an ideograph is a word of its own
            ("Α\u{0E01}Σ", "α\u{0E01}ς"), // (U) an uncased letter joins the word
            ("Α Σ", "α σ"),
            ("Α\u{10400}Σ", "α\u{10428}σ"), // (U) a word breaks after a supplementary letter...
            ("\u{10400}Σ", "\u{10428}ς"),   // ...unless it is the first code point of the text
            ("Α\u{FFFF}\u{10428}Σ", "α\u{FFFF}\u{10428}ς"), // ...or follows U+FFFF
            ("ΑΣ\u{0964}1", "ας\u{0964}1"), // a danda ends the letters but a number may follow
            ("1,000ΑΣ", "1,000ας"),
            ("$1ΑΣ", "$1ας"),
            ("Α.1Σ", "α.1σ"),                 // `.1` starts a number word
            ("ΑΣ\u{1D17A}α", "ας\u{1D17A}α"), // (U) a format character the JDK treats as a control
            ("ΑΣ\u{13430}α", "ας\u{13430}α"), // (U) a supplementary format character breaks the word
        ];
        for (input, expected) in cases {
            assert_eq!(lowercase(input), *expected, "{input:?}");
        }
    }

    #[test]
    fn word_boundaries_match_the_jdk_is_boundary() {
        // Expected code point boundaries from `BreakIterator.getWordInstance(Locale.ROOT).isBoundary` on JDK
        // 25.0.4.1, every index scanned in order.
        let cases: &[(&str, &[usize])] = &[
            ("a.b c-d e'f", &[0, 3, 4, 7, 8, 11]),
            ("1,000.5 $5 50% .5", &[0, 7, 8, 10, 11, 14, 15, 17]),
            (
                "\u{65E5}\u{672C}\u{8A9E}\u{30AB}\u{30BF}\u{30FC}\u{3072}\u{3089}\u{30FC}\u{304C}\u{306A}",
                &[0, 3, 6, 11],
            ),
            ("a\u{10400}a\u{10400}\u{10400}", &[0, 2, 4, 5]),
            ("\u{10400}\u{10400}a", &[0, 2, 3]),
            ("  \r\n\r\u{2028}a", &[0, 4, 6, 7]),
            ("a\u{0964}1\u{0964}a", &[0, 3, 4, 5]),
            ("\u{200B}a\u{0301}-\u{0301}b", &[0, 3, 5, 6]),
            ("\u{FFFF}\u{10400}a\u{FFFF}", &[0, 1, 3, 4]),
        ];
        for (text, code_points) in cases {
            let offsets: Vec<usize> = text
                .char_indices()
                .map(|(at, _)| at)
                .chain([text.len()])
                .collect();
            let expected: Vec<usize> = code_points.iter().map(|&i| offsets[i]).collect();
            assert_eq!(jdk_word_boundaries(text), expected, "{text:?}");
        }
    }

    #[test]
    fn character_get_type_is_the_jdk_unicode_16_category() {
        // Expected values from `Character.getType` on JDK 25.0.4.1.
        let cases = [
            ('a', GeneralCategory::LowercaseLetter),
            ('\u{0295}', GeneralCategory::LowercaseLetter), // Lo from Unicode 17
            ('\u{A7D2}', GeneralCategory::Unassigned),      // Lu from Unicode 17
            ('\u{1ACF}', GeneralCategory::Unassigned),      // Mn from Unicode 17
            ('\u{20C1}', GeneralCategory::Unassigned),      // Sc from Unicode 17
            ('\u{0301}', GeneralCategory::NonspacingMark),
            ('\u{0903}', GeneralCategory::SpacingMark),
            ('\u{0660}', GeneralCategory::DecimalNumber),
            ('\u{00AD}', GeneralCategory::Format),
            ('\u{E0001}', GeneralCategory::Format),
            ('\u{3000}', GeneralCategory::SpaceSeparator),
            ('\u{1F680}', GeneralCategory::OtherSymbol),
        ];
        for (c, expected) in cases {
            assert_eq!(character_get_type(c), expected, "{c:?}");
        }
    }

    #[test]
    fn length_and_order_count_utf16_units() {
        assert_eq!(utf16_len("a\u{10000}"), 3);
        assert_eq!(cmp_utf16("\u{10000}", "\u{FFFF}"), Ordering::Less);
        assert_eq!("\u{10000}".cmp("\u{FFFF}"), Ordering::Greater);
    }

    #[test]
    fn decode_to_string_replaces_like_the_jdk() {
        // Expected values from kotlin-stdlib 2.4.20 `decodeToString` on JDK 25.0.2.
        let cases: &[(&[u8], &str)] = &[
            (b"\xED\xA0\x80", "\u{FFFD}"),
            (b"\xED\xB0\x80", "\u{FFFD}"),
            (b"\xED\xBF\xBF", "\u{FFFD}"),
            (b"\xED\xA0\xBD\xED\xB8\x80", "\u{FFFD}\u{FFFD}"),
            (b"\xED\xA0", "\u{FFFD}"),
            (b"\xED\xA0A", "\u{FFFD}A"),
            (b"\xE2\x82", "\u{FFFD}"),
            (b"\xF0\x9F\x98", "\u{FFFD}"),
            (b"\xF0\x9F\x98A", "\u{FFFD}A"),
            (b"\xC0\x80", "\u{FFFD}\u{FFFD}"),
            (b"\xE0\x80\x80", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            (b"\xF4\x90\x80\x80", "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
            (b"\xFF", "\u{FFFD}"),
            (b"\x80", "\u{FFFD}"),
            (b"\xEF\xBB\xBFA", "\u{FEFF}A"),
            (b"a\xFF\xFEb", "a\u{FFFD}\u{FFFD}b"),
        ];
        for (bytes, expected) in cases {
            assert_eq!(decode_to_string(bytes), *expected, "{bytes:02X?}");
        }
    }

    #[test]
    fn number_parsing_accepts_one_sign_and_rejects_overflow() {
        assert_eq!(to_int_or_null("+7"), Some(7));
        assert_eq!(to_int_or_null("-2147483648"), Some(i32::MIN));
        assert_eq!(
            to_int_or_null("000000000000000000002147483647"),
            Some(i32::MAX)
        );
        assert_eq!(to_int_or_null("2147483648"), None);
        assert_eq!(to_int_or_null("-2147483649"), None);
        assert_eq!(to_int_or_null(" 1"), None);
        assert_eq!(to_int_or_null(""), None);
        assert_eq!(to_long_or_null("9223372036854775807"), Some(i64::MAX));
        assert_eq!(to_long_or_null("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(to_long_or_null("9223372036854775808"), None);
    }

    #[test]
    fn number_parsing_accepts_the_jdk_decimal_digits() {
        // Expected values from Kotlin 2.4.20 `toIntOrNull` on JDK 25.0.2: across the whole BMP it accepts exactly
        // 370 single units, the 37 runs of ten in `JDK_DIGIT_ZEROS`.
        let accepted = (0..=0xFFFFu32)
            .filter_map(char::from_u32)
            .filter(|c| to_int_or_null(c.encode_utf8(&mut [0; 4])).is_some())
            .count();
        assert_eq!(accepted, 370);
        assert_eq!(to_int_or_null("\u{0663}\u{0664}"), Some(34));
        assert_eq!(to_int_or_null("1\u{0663}"), Some(13));
        assert_eq!(to_int_or_null("\u{FF11}\u{FF12}"), Some(12));
        for refused in [
            "+",
            "-",
            "+-1",
            "\u{FF0B}1",
            "\u{2212}1",
            "\u{00B2}",
            "\u{2460}",
            "\u{19DA}",
            "\u{1D7CE}",
        ] {
            assert_eq!(to_int_or_null(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn every_bmp_decimal_digit_matches_an_independent_icu_oracle() {
        let categories = CodePointMapData::<GeneralCategory>::new();
        let mut run_length = 0;
        let mut runs = 0;
        for code in 0..=0xFFFF {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            let expected = if categories.get(c) == GeneralCategory::DecimalNumber {
                let digit = run_length;
                run_length += 1;
                Some(digit)
            } else {
                if run_length != 0 {
                    assert_eq!(run_length, 10, "incomplete Nd run before U+{code:04X}");
                    runs += 1;
                    run_length = 0;
                }
                None
            };
            assert_eq!(
                to_int_or_null(c.encode_utf8(&mut [0; 4])),
                expected,
                "U+{code:04X}"
            );
        }
        assert_eq!(run_length, 0, "an Nd run must complete before the BMP ends");
        assert_eq!(runs, 37, "Unicode 16.0 BMP decimal runs");
    }

    #[test]
    fn uuid_parse_or_null_accepts_what_kotlin_accepts() {
        // Expected values from kotlin-stdlib 2.4.20 `Uuid.parseOrNull` and `Uuid.toString`.
        let lower = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
        let accepted = [
            ("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a", lower),
            ("0197A3F2-8C4D-7E91-B3A2-4F8E9D1C6B5A", lower),
            ("0197A3f2-8C4d-7e91-B3a2-4f8E9d1c6B5a", lower),
            ("0197a3f28c4d7e91b3a24f8e9d1c6b5a", lower),
            ("0197A3F28C4D7E91B3A24F8E9D1C6B5A", lower),
            (
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            ),
            (
                "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF",
                "ffffffff-ffff-ffff-ffff-ffffffffffff",
            ),
            (
                "00000000-0000-0000-0000-000000000000",
                "00000000-0000-0000-0000-000000000000",
            ),
        ];
        for (text, expected) in accepted {
            assert_eq!(
                uuid_parse_or_null(text).map(|u| u.to_string()).as_deref(),
                Some(expected),
                "{text:?}"
            );
        }
        let rejected = [
            "",
            "not-a-uuid",
            "1-1-1-1-1",
            "{0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a}",
            "urn:uuid:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "URN:UUID:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5az",
            " 0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a ",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a\n",
            "0197a3f28-c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2_8c4d_7e91_b3a2_4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2+4f8e9d1c6b5a",
            "+197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "-197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-+c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-+f8e9d1c6b5a",
            "+197a3f28c4d7e91b3a24f8e9d1c6b5a",
            "0197a3f2-8c4d7e91-b3a2-4f8e9d1c6b5a-",
            "0197a3f28c4d7e91b3a24f8e9d1c6b5",
            "0197a3f28c4d7e91b3a24f8e9d1c6b5a0",
            "0197a3f2-8c4d-7e91-b3a24f8e9d1c6b5a",
            "g197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "g197a3f28c4d7e91b3a24f8e9d1c6b5a",
            "\u{FF10}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "\u{0660}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "\u{FF21}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "\u{FF10}197a3f28c4d7e91b3a24f8e9d1c6b5a",
            "0197a3f2\u{2010}8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5\u{0130}",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5\u{212A}",
            "\u{0000}197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b\u{1F600}",
            "0x97a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a",
            "0x97a3f28c4d7e91b3a24f8e9d1c6b5a",
        ];
        for text in rejected {
            assert_eq!(uuid_parse_or_null(text), None, "{text:?}");
        }
        // The `uuid` crate's own parser takes the braced and URN forms this parser refuses.
        assert!(uuid::Uuid::parse_str("{0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a}").is_ok());
        assert!(uuid::Uuid::parse_str("urn:uuid:0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").is_ok());
    }

    proptest::proptest! {
        /// Restates the rule the Kotlin runs showed: hex digits in either case at every position, except
        /// ASCII `-` at 8, 13, 18 and 23 in the 36-character form.
        #[test]
        fn uuid_parse_or_null_takes_a_one_character_substitution_iff_it_keeps_the_shape(
            bits: u128,
            hyphenated: bool,
            index in 0usize..36,
            replacement in proptest::prop_oneof![
                proptest::char::range('\0', '\x7f'),
                proptest::arbitrary::any::<char>(),
            ],
        ) {
            let uuid = uuid::Uuid::from_u128(bits);
            let mut text = if hyphenated { uuid.hyphenated().to_string() } else { uuid.simple().to_string() };
            let index = index % text.len();
            text.replace_range(index..=index, replacement.encode_utf8(&mut [0; 4]));
            let keeps_shape = if hyphenated && [8, 13, 18, 23].contains(&index) {
                replacement == '-'
            } else {
                replacement.is_ascii_hexdigit()
            };
            proptest::prop_assert_eq!(uuid_parse_or_null(&text).is_some(), keeps_shape, "{:?}", text);
        }
    }

    #[test]
    fn uuid_from_byte_array_takes_16_bytes_and_carries_the_kotlin_message() {
        // Expected messages from kotlin-stdlib 2.4.20 `Uuid.fromByteArray`.
        let pattern = |n: u8| {
            (0..n)
                .map(|i| i.wrapping_mul(13).wrapping_add(5))
                .collect::<Vec<u8>>()
        };
        let listed32 = "5, 18, 31, 44, 57, 70, 83, 96, 109, 122, -121, -108, -95, -82, -69, -56, -43, -30, -17, \
                        -4, 9, 22, 35, 48, 61, 74, 87, 100, 113, 126, -117, -104";
        let zeros32 = "0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0";
        let cases: [(Vec<u8>, String); 5] = [
            (
                vec![],
                "Expected exactly 16 bytes, but was [] of size 0".to_owned(),
            ),
            (
                vec![0xff, 0x7f, 0x80, 1],
                "Expected exactly 16 bytes, but was [-1, 127, -128, 1] of size 4".to_owned(),
            ),
            (
                pattern(32),
                format!("Expected exactly 16 bytes, but was [{listed32}] of size 32"),
            ),
            (
                vec![0; 33],
                format!("Expected exactly 16 bytes, but was [{zeros32}, ...] of size 33"),
            ),
            (
                pattern(40),
                format!("Expected exactly 16 bytes, but was [{listed32}, ...] of size 40"),
            ),
        ];
        for (bytes, expected) in cases {
            assert_eq!(uuid_from_byte_array(&bytes), Err(expected));
        }
        let sixteen = pattern(16);
        assert_eq!(
            uuid_from_byte_array(&sixteen).map(|u| *u.as_bytes()),
            Ok(<[u8; 16]>::try_from(sixteen.as_slice()).unwrap())
        );
    }
}
