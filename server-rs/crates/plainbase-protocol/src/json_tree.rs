//! Kotlin-compatible JSON tree reading and compact writing.

use std::fmt;

use indexmap::IndexMap;
use plainbase_domain::kt;

/// A JVM string, including unpaired surrogate units that request validation must refuse later.
// Neither decoding nor writing replaces lone UTF-16 surrogates.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JsonText(pub Vec<u16>);

impl From<&str> for JsonText {
    fn from(value: &str) -> Self {
        Self(value.encode_utf16().collect())
    }
}

impl JsonText {
    pub fn to_utf8(&self) -> Result<String, std::string::FromUtf16Error> {
        String::from_utf16(&self.0)
    }

    pub fn has_unpaired_surrogate(&self) -> bool {
        char::decode_utf16(self.0.iter().copied()).any(|unit| unit.is_err())
    }
}

/// `Literal` preserves non-string source text, even when compact encoding normalizes it.
#[derive(Eq)]
pub enum JsonTree {
    Null,
    String(JsonText),
    Literal(JsonText),
    Array(Vec<JsonTree>),
    // Replacing a duplicate key retains its original insertion position.
    Object(IndexMap<JsonText, JsonTree>),
}

impl Clone for JsonTree {
    fn clone(&self) -> Self {
        let mut result = Self::Null;
        let mut pending = vec![(self, &mut result)];
        while let Some((source, target)) = pending.pop() {
            *target = match source {
                Self::Null => Self::Null,
                Self::String(text) => Self::String(text.clone()),
                Self::Literal(text) => Self::Literal(text.clone()),
                Self::Array(values) => Self::Array(values.iter().map(|_| Self::Null).collect()),
                Self::Object(values) => {
                    Self::Object(values.keys().map(|key| (key.clone(), Self::Null)).collect())
                }
            };
            match (source, target) {
                (Self::Array(source), Self::Array(target)) => {
                    pending.extend(source.iter().zip(target.iter_mut()));
                }
                (Self::Object(source), Self::Object(target)) => {
                    pending.extend(source.values().zip(target.values_mut()));
                }
                _ => {}
            }
        }
        result
    }
}

impl PartialEq for JsonTree {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((left, right)) = pending.pop() {
            match (left, right) {
                (Self::Null, Self::Null) => {}
                (Self::String(left), Self::String(right))
                | (Self::Literal(left), Self::Literal(right))
                    if left == right => {}
                (Self::Array(left), Self::Array(right)) if left.len() == right.len() => {
                    pending.extend(left.iter().zip(right));
                }
                (Self::Object(left), Self::Object(right)) if left.len() == right.len() => {
                    // IndexMap equality ignores insertion order, unlike its debug output.
                    for (key, left) in left {
                        let Some(right) = right.get(key) else {
                            return false;
                        };
                        pending.push((left, right));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl fmt::Debug for JsonTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Part<'a> {
            Tree(&'a JsonTree),
            Text(&'a JsonText),
            Units(&'a [u16]),
            Unit(&'a u16),
            Array(&'a [JsonTree]),
            Object(&'a IndexMap<JsonText, JsonTree>),
            Write(&'static str),
            Indent,
            Dedent,
            Line,
        }
        let pretty = f.alternate();
        let mut indent = 0_usize;
        let mut pending = vec![Part::Tree(self)];
        while let Some(part) = pending.pop() {
            let (name, field) = match part {
                Part::Tree(Self::Null) => {
                    f.write_str("Null")?;
                    continue;
                }
                Part::Tree(Self::String(text)) => ("String", Part::Text(text)),
                Part::Tree(Self::Literal(text)) => ("Literal", Part::Text(text)),
                Part::Tree(Self::Array(values)) => ("Array", Part::Array(values)),
                Part::Tree(Self::Object(values)) => ("Object", Part::Object(values)),
                Part::Text(text) => ("JsonText", Part::Units(&text.0)),
                Part::Unit(unit) => {
                    fmt::Debug::fmt(unit, f)?;
                    continue;
                }
                Part::Write(text) => {
                    f.write_str(text)?;
                    continue;
                }
                Part::Indent | Part::Dedent | Part::Line => {
                    if pretty {
                        match part {
                            Part::Indent => indent += 4,
                            Part::Dedent => indent -= 4,
                            _ => {}
                        }
                        f.write_str("\n")?;
                        for _ in 0..indent {
                            f.write_str(" ")?;
                        }
                    }
                    continue;
                }
                Part::Array(values) => {
                    f.write_str("[")?;
                    pending.push(Part::Write("]"));
                    if !values.is_empty() {
                        pending.push(Part::Dedent);
                        for (index, value) in values.iter().enumerate().rev() {
                            if pretty || index + 1 < values.len() {
                                pending.push(Part::Write(","));
                            }
                            pending.push(Part::Tree(value));
                            if index != 0 {
                                pending.push(if pretty { Part::Line } else { Part::Write(" ") });
                            }
                        }
                        pending.push(Part::Indent);
                    }
                    continue;
                }
                Part::Units(values) => {
                    f.write_str("[")?;
                    pending.push(Part::Write("]"));
                    if !values.is_empty() {
                        pending.push(Part::Dedent);
                        for (index, value) in values.iter().enumerate().rev() {
                            if pretty || index + 1 < values.len() {
                                pending.push(Part::Write(","));
                            }
                            pending.push(Part::Unit(value));
                            if index != 0 {
                                pending.push(if pretty { Part::Line } else { Part::Write(" ") });
                            }
                        }
                        pending.push(Part::Indent);
                    }
                    continue;
                }
                Part::Object(values) => {
                    f.write_str("{")?;
                    pending.push(Part::Write("}"));
                    if !values.is_empty() {
                        pending.push(Part::Dedent);
                        for (index, (key, value)) in values.iter().enumerate().rev() {
                            if pretty || index + 1 < values.len() {
                                pending.push(Part::Write(","));
                            }
                            pending.push(Part::Tree(value));
                            pending.push(Part::Write(": "));
                            pending.push(Part::Text(key));
                            if index != 0 {
                                pending.push(if pretty { Part::Line } else { Part::Write(" ") });
                            }
                        }
                        pending.push(Part::Indent);
                    }
                    continue;
                }
            };
            f.write_str(name)?;
            f.write_str("(")?;
            pending.extend([
                Part::Write(")"),
                Part::Dedent,
                Part::Write(if pretty { "," } else { "" }),
                field,
                Part::Indent,
            ]);
        }
        Ok(())
    }
}

// The derived drop recurses once per nesting level, and the reader builds trees of any depth.
impl Drop for JsonTree {
    fn drop(&mut self) {
        fn take_children(tree: &mut JsonTree, pending: &mut Vec<JsonTree>) {
            match tree {
                JsonTree::Array(values) => pending.append(values),
                JsonTree::Object(values) => {
                    pending.extend(values.drain(..).map(|(_, value)| value))
                }
                JsonTree::Null | JsonTree::String(_) | JsonTree::Literal(_) => {}
            }
        }
        let mut pending = Vec::new();
        take_children(self, &mut pending);
        // Each popped tree is emptied before it drops, so its own drop finds no children.
        while let Some(mut tree) = pending.pop() {
            take_children(&mut tree, &mut pending);
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum JsonTreeError {
    #[error("Invalid JSON at UTF-16 offset {0}")]
    Syntax(usize),
    #[error("Special floating-point values are not permitted")]
    NonFiniteNumber,
    #[error(transparent)]
    InvalidUnicode(#[from] std::string::FromUtf16Error),
}

impl JsonTree {
    // A syntax error stays a typed error so the route can answer invalid_request_body rather than an internal error.
    pub fn parse(raw: &str) -> Result<Self, JsonTreeError> {
        Self::parse_utf16(&raw.encode_utf16().collect::<Vec<_>>())
    }

    pub fn parse_utf16(raw: &[u16]) -> Result<Self, JsonTreeError> {
        Reader { raw, at: 0 }.read()
    }

    /// Exact JVM string output, including unpaired surrogates, for `encodeToString(JsonElement)`.
    // Non-finite doubles return an encoding error for the caller to handle.
    pub fn compact_utf16(&self) -> Result<Vec<u16>, JsonTreeError> {
        self.write(encode_literal)
    }

    /// Strict UTF-8 output. Validate request Unicode before measuring this output at the byte cap.
    pub fn compact(&self) -> Result<String, JsonTreeError> {
        Ok(String::from_utf16(&self.compact_utf16()?)?)
    }

    /// `JsonElement.toString()`, which preserves literal text and differs from serialized output.
    pub fn source_text_utf16(&self) -> Vec<u16> {
        match self.write(|text, out| {
            out.extend(&text.0);
            Ok::<(), std::convert::Infallible>(())
        }) {
            Ok(out) => out,
            Err(never) => match never {},
        }
    }

    fn write<E>(
        &self,
        literal: impl Fn(&JsonText, &mut Vec<u16>) -> Result<(), E>,
    ) -> Result<Vec<u16>, E> {
        enum Part<'a> {
            Value(&'a JsonTree),
            Key(&'a JsonText),
            Punctuation(u16),
        }
        let mut pending = vec![Part::Value(self)];
        let mut out = Vec::new();
        while let Some(part) = pending.pop() {
            match part {
                Part::Punctuation(unit) => out.push(unit),
                Part::Key(text) | Part::Value(Self::String(text)) => quote(text, &mut out),
                Part::Value(Self::Null) => out.extend("null".encode_utf16()),
                Part::Value(Self::Literal(text)) => {
                    literal(text, &mut out)?;
                }
                Part::Value(Self::Array(values)) => {
                    out.push(u16::from(b'['));
                    pending.push(Part::Punctuation(u16::from(b']')));
                    for (index, value) in values.iter().enumerate().rev() {
                        pending.push(Part::Value(value));
                        if index != 0 {
                            pending.push(Part::Punctuation(u16::from(b',')));
                        }
                    }
                }
                Part::Value(Self::Object(values)) => {
                    out.push(u16::from(b'{'));
                    pending.push(Part::Punctuation(u16::from(b'}')));
                    for (index, (key, value)) in values.iter().enumerate().rev() {
                        pending.push(Part::Value(value));
                        pending.push(Part::Punctuation(u16::from(b':')));
                        pending.push(Part::Key(key));
                        if index != 0 {
                            pending.push(Part::Punctuation(u16::from(b',')));
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

/// The UTF-16 lexer shared by the tree reader and the streaming request decoder in `rest_json`, which reads keys,
/// strings and whitespace exactly as kotlinx's string lexer does for both entry points.
pub(crate) struct Reader<'a> {
    pub(crate) raw: &'a [u16],
    pub(crate) at: usize,
}

enum Container {
    Array(Vec<JsonTree>),
    Object(IndexMap<JsonText, JsonTree>, JsonText),
}

impl Reader<'_> {
    // The JVM reader accepts unquoted literals, raw controls and lone-surrogate escapes.
    fn read(&mut self) -> Result<JsonTree, JsonTreeError> {
        let mut stack = Vec::new();
        loop {
            let mut value = match self.peek() {
                Some(0x7b) => {
                    self.at += 1;
                    if self.peek() == Some(0x7d) {
                        self.at += 1;
                        JsonTree::Object(IndexMap::new())
                    } else {
                        let key = self.key()?;
                        stack.push(Container::Object(IndexMap::new(), key));
                        continue;
                    }
                }
                Some(0x5b) => {
                    self.at += 1;
                    if self.peek() == Some(0x5d) {
                        self.at += 1;
                        JsonTree::Array(Vec::new())
                    } else {
                        stack.push(Container::Array(Vec::new()));
                        continue;
                    }
                }
                Some(0x22) => JsonTree::String(self.string()?),
                Some(unit) if !is_delimiter(unit) => {
                    let start = self.at;
                    while self.at < self.raw.len() && !is_delimiter(self.raw[self.at]) {
                        self.at += 1;
                    }
                    let text = JsonText(self.raw[start..self.at].to_vec());
                    if text.0 == [0x6e, 0x75, 0x6c, 0x6c] {
                        JsonTree::Null
                    } else {
                        JsonTree::Literal(text)
                    }
                }
                _ => return Err(JsonTreeError::Syntax(self.at)),
            };
            loop {
                let Some(container) = stack.last_mut() else {
                    return if self.peek().is_none() {
                        Ok(value)
                    } else {
                        Err(JsonTreeError::Syntax(self.at))
                    };
                };
                let close = match container {
                    Container::Array(values) => {
                        values.push(value);
                        0x5d
                    }
                    Container::Object(values, key) => {
                        values.insert(std::mem::replace(key, JsonText(Vec::new())), value);
                        0x7d
                    }
                };
                match self.peek() {
                    Some(0x2c) => {
                        self.at += 1;
                        if let Container::Object(_, key) = container {
                            *key = self.key()?;
                        }
                        // A comma must be followed by a value, not the closing delimiter.
                        break;
                    }
                    Some(unit) if unit == close => {
                        self.at += 1;
                        // The JVM reader accepts [1]2] as [1,2] when another value can start after ']'.
                        if close == 0x5d
                            && self
                                .peek()
                                .is_some_and(|c| !matches!(c, 0x2c | 0x3a | 0x5d | 0x7d))
                        {
                            break;
                        }
                        value = match stack.pop().ok_or(JsonTreeError::Syntax(self.at))? {
                            Container::Array(values) => JsonTree::Array(values),
                            Container::Object(values, _) => JsonTree::Object(values),
                        };
                    }
                    _ => return Err(JsonTreeError::Syntax(self.at)),
                }
            }
        }
    }

    pub(crate) fn peek(&mut self) -> Option<u16> {
        // JSON whitespace is exactly SP, TAB, CR and LF, not Kotlin's trim set or Rust's whitespace.
        while self.raw.get(self.at).is_some_and(|c| is_json_space(*c)) {
            self.at += 1;
        }
        self.raw.get(self.at).copied()
    }

    pub(crate) fn key(&mut self) -> Result<JsonText, JsonTreeError> {
        if self.peek() != Some(0x22) {
            return Err(JsonTreeError::Syntax(self.at));
        }
        let key = self.string()?;
        if self.peek() != Some(0x3a) {
            return Err(JsonTreeError::Syntax(self.at));
        }
        self.at += 1;
        Ok(key)
    }

    /// Reads the quoted string at the cursor, which must be on its opening quote.
    pub(crate) fn string(&mut self) -> Result<JsonText, JsonTreeError> {
        self.at += 1;
        let mut text = Vec::new();
        while let Some(&unit) = self.raw.get(self.at) {
            self.at += 1;
            match unit {
                0x22 => return Ok(JsonText(text)),
                0x5c => {
                    let escaped = self.raw.get(self.at).copied();
                    self.at += 1;
                    text.push(match escaped {
                        Some(unit @ (0x22 | 0x2f | 0x5c)) => unit,
                        Some(0x62) => 8,
                        Some(0x66) => 12,
                        Some(0x6e) => 10,
                        Some(0x72) => 13,
                        Some(0x74) => 9,
                        Some(0x75) => {
                            let mut decoded = 0;
                            for _ in 0..4 {
                                let digit = self
                                    .raw
                                    .get(self.at)
                                    .and_then(|c| char::from_u32(u32::from(*c))?.to_digit(16));
                                decoded = decoded * 16
                                    + digit.ok_or(JsonTreeError::Syntax(self.at))? as u16;
                                self.at += 1;
                            }
                            decoded
                        }
                        _ => return Err(JsonTreeError::Syntax(self.at.saturating_sub(1))),
                    });
                }
                _ => text.push(unit),
            }
        }
        Err(JsonTreeError::Syntax(self.at))
    }
}

fn is_json_space(unit: u16) -> bool {
    matches!(unit, 9 | 10 | 13 | 32)
}

/// kotlinx's token classes other than `TC_OTHER`: a literal such as `null` ends at one of these.
pub(crate) fn is_delimiter(unit: u16) -> bool {
    unit <= 32 || matches!(unit, 0x22 | 0x5c | 0x2c | 0x3a | 0x7b | 0x7d | 0x5b | 0x5d)
}

fn quote(text: &JsonText, out: &mut Vec<u16>) {
    out.push(0x22);
    for &unit in &text.0 {
        let escape = match unit {
            8 => Some("\\b"),
            9 => Some("\\t"),
            10 => Some("\\n"),
            12 => Some("\\f"),
            13 => Some("\\r"),
            0x22 => Some("\\\""),
            0x5c => Some("\\\\"),
            _ => None,
        };
        if let Some(escape) = escape {
            out.extend(escape.encode_utf16());
        } else if unit < 32 {
            out.extend(format!("\\u{unit:04x}").encode_utf16());
        } else {
            out.push(unit);
        }
    }
    out.push(0x22);
}

fn encode_literal(text: &JsonText, out: &mut Vec<u16>) -> Result<(), JsonTreeError> {
    let Ok(content) = text.to_utf8() else {
        quote(text, out);
        return Ok(());
    };
    // toLongOrNull accepts a sign and BMP decimal digits.
    // JsonLiteralSerializer 1.11.0 bytecode: Long, ULong, Double, strict boolean, then string fallback.
    let encoded = if let Some(number) = kt::to_long_or_null(&content) {
        number.to_string()
    } else if let Some(number) = to_ulong(&content) {
        number.to_string()
    } else if let Some(number) = parse_double(&content) {
        if !number.is_finite() {
            return Err(JsonTreeError::NonFiniteNumber);
        }
        crate::kotlin_text::kotlin_double_text(number)
    } else if content == "true" || content == "false" {
        content
    } else {
        quote(text, out);
        return Ok(());
    };
    out.extend(encoded.encode_utf16());
    Ok(())
}

fn to_ulong(text: &str) -> Option<u64> {
    let digits = text.strip_prefix('+').unwrap_or(text);
    if digits.is_empty() {
        return None;
    }
    digits.chars().try_fold(0_u64, |value, c| {
        let digit = kt::to_int_or_null(c.encode_utf8(&mut [0; 4]))?;
        value
            .checked_mul(10)?
            .checked_add(u64::try_from(digit).ok()?)
    })
}

fn parse_double(text: &str) -> Option<f64> {
    // JDK FloatingDecimal's trim is U+0000..U+0020, and its numeric grammar is ASCII only.
    let text = text.trim_matches(|c| c <= '\u{20}');
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if matches!(unsigned, "NaN" | "Infinity") {
        return Some(if unsigned == "NaN" {
            f64::NAN
        } else if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    let number = text.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(text);
    let unsigned = number.strip_prefix(['+', '-']).unwrap_or(number);
    if unsigned.starts_with("0x") || unsigned.starts_with("0X") {
        return hex_double(unsigned, number.starts_with('-'));
    }
    if !unsigned
        .bytes()
        .all(|c| c.is_ascii_digit() || b".eE+-".contains(&c))
    {
        return None;
    }
    number.parse().ok()
}

fn hex_double(text: &str, negative: bool) -> Option<f64> {
    let (mantissa, exponent) = text[2..].split_once(['p', 'P'])?;
    let exponent_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    if exponent_digits.is_empty() || !exponent_digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let exponent = exponent
        .parse::<i64>()
        .unwrap_or(if exponent.starts_with('-') {
            i64::MIN
        } else {
            i64::MAX
        });
    let mut bits = Vec::new();
    let mut fraction_digits = 0_i64;
    let mut point = false;
    let mut has_digits = false;
    for c in mantissa.chars() {
        if c == '.' && !point {
            point = true;
            continue;
        }
        let digit = c.to_digit(16)?;
        has_digits = true;
        fraction_digits += i64::from(point);
        for shift in (0..4).rev() {
            bits.push((digit >> shift) & 1 != 0);
        }
    }
    if !has_digits {
        return None;
    }
    let sign = u64::from(negative) << 63;
    let Some(first) = bits.iter().position(|&bit| bit) else {
        return Some(f64::from_bits(sign));
    };
    let bits = &bits[first..];
    let top_exponent = exponent
        .saturating_sub(fraction_digits.saturating_mul(4))
        .saturating_add(bits.len() as i64 - 1);
    if top_exponent > 1023 {
        return Some(f64::from_bits(sign | f64::INFINITY.to_bits()));
    }
    if top_exponent < -1075 {
        return Some(f64::from_bits(sign));
    }
    // Round once, ties to even, including the subnormal boundary and sticky low bits.
    let kept = 53.min(top_exponent + 1075) as usize;
    let mut significand = 0_u64;
    for index in 0..kept {
        significand = (significand << 1) | u64::from(bits.get(index) == Some(&true));
    }
    if bits.get(kept) == Some(&true)
        && (significand & 1 != 0 || bits[kept + 1..].iter().any(|&bit| bit))
    {
        significand += 1;
    }
    let magnitude = if top_exponent < -1022 {
        significand
    } else {
        ((top_exponent + 1022) as u64 * (1_u64 << 52)) + significand
    };
    Some(f64::from_bits(sign | magnitude))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_doubles_match_the_jdk_on_tie_rounding_cases() {
        for expected in [
            "-1.9920933001155662E14",
            "2.1953520313732322E15",
            "2.0082665898967532E15",
        ] {
            assert_eq!(
                JsonTree::parse(expected).unwrap().compact().unwrap(),
                expected
            );
        }
    }

    #[test]
    fn deep_trees_clone_compare_and_format_without_recursion() {
        let depth = 100_000;
        for (source, expected_debug) in [
            (
                format!("{}null{}", "[".repeat(depth), "]".repeat(depth)),
                format!("{}Null{}", "Array([".repeat(depth), "])".repeat(depth)),
            ),
            (
                format!("{}null{}", r#"{"a":"#.repeat(depth), "}".repeat(depth)),
                format!(
                    "{}Null{}",
                    "Object({JsonText([97]): ".repeat(depth),
                    "})".repeat(depth)
                ),
            ),
        ] {
            let tree = JsonTree::parse(&source).unwrap();
            let cloned = tree.clone();
            assert!(tree == cloned);
            assert_eq!(
                cloned.source_text_utf16(),
                source.encode_utf16().collect::<Vec<_>>()
            );
            assert_eq!(format!("{cloned:?}"), expected_debug);
            let different = JsonTree::parse(&source.replace("null", "false")).unwrap();
            assert!(tree != different);
        }
    }

    #[test]
    fn iterative_traits_preserve_derived_behavior() {
        #[derive(Debug, PartialEq, Eq)]
        enum Reference {
            Null,
            String(JsonText),
            Literal(JsonText),
            Array(Vec<Reference>),
            Object(IndexMap<JsonText, Reference>),
        }
        impl From<&JsonTree> for Reference {
            fn from(tree: &JsonTree) -> Self {
                match tree {
                    JsonTree::Null => Self::Null,
                    JsonTree::String(text) => Self::String(text.clone()),
                    JsonTree::Literal(text) => Self::Literal(text.clone()),
                    JsonTree::Array(values) => Self::Array(values.iter().map(Self::from).collect()),
                    JsonTree::Object(values) => Self::Object(
                        values
                            .iter()
                            .map(|(key, value)| (key.clone(), Self::from(value)))
                            .collect(),
                    ),
                }
            }
        }
        let trees: Vec<_> = [
            "null",
            "false",
            "0",
            r#""\uD800""#,
            r#""""#,
            "[]",
            "{}",
            "[null,false]",
            r#"{"a":[null,"ab"],"b":{},"c":1.0}"#,
            r#"{"a":1,"b":2}"#,
            r#"{"b":2,"a":1}"#,
            r#"{"b":1,"a":2}"#,
        ]
        .into_iter()
        .map(|source| JsonTree::parse(source).unwrap())
        .collect();
        for tree in &trees {
            let reference = Reference::from(tree);
            assert_eq!(format!("{tree:?}"), format!("{reference:?}"));
            assert_eq!(format!("{tree:#?}"), format!("{reference:#?}"));
            assert_eq!(format!("{tree:x?}"), format!("{reference:x?}"));
            assert_eq!(format!("{tree:#X?}"), format!("{reference:#X?}"));
            assert_eq!(format!("{tree:?}"), format!("{:?}", tree.clone()));
            for other in &trees {
                assert_eq!(tree == other, reference == Reference::from(other));
            }
        }
    }

    fn unhex(hex: &str) -> Vec<u16> {
        (0..hex.len())
            .step_by(4)
            .map(|at| u16::from_str_radix(&hex[at..at + 4], 16).unwrap())
            .collect()
    }

    #[test]
    fn the_jvm_oracle_corpus_matches_parse_outcomes_and_encoded_output() {
        check_corpus("oracle.tsv", 1_262);
    }

    #[test]
    fn the_jvm_numeric_supplement_matches_including_unsigned_and_hexadecimal_doubles() {
        check_corpus("numbers.tsv", 1_060);
    }

    fn check_corpus(file: &str, expected_count: usize) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/json-tree")
            .join(file);
        let corpus = std::fs::read_to_string(path).unwrap();
        let mut count = 0;
        for row in corpus.lines().filter(|line| !line.starts_with('#')) {
            let columns: Vec<_> = row.split('\t').collect();
            let input = unhex(columns[0]);
            let parsed = JsonTree::parse_utf16(&input);
            assert_eq!(parsed.is_ok(), columns[1] == "A", "parse {input:?}");
            if let Ok(tree) = parsed {
                assert_eq!(
                    tree.source_text_utf16(),
                    unhex(columns[2]),
                    "source {input:?}"
                );
                let encoded = tree.compact_utf16();
                assert_eq!(encoded.is_ok(), columns[3] == "A", "encode {input:?}");
                if let Ok(encoded) = encoded {
                    assert_eq!(encoded, unhex(columns[4]), "encoded {input:?}");
                }
            }
            count += 1;
        }
        assert_eq!(count, expected_count);
    }

    #[test]
    fn a_tree_nested_100_000_levels_is_read_written_and_dropped_without_overflowing_the_stack() {
        let depth = 100_000;
        for source in [
            format!("{}{}", "[".repeat(depth), "]".repeat(depth)),
            format!("{}null{}", r#"{"a":"#.repeat(depth), "}".repeat(depth)),
        ] {
            let tree = JsonTree::parse(&source).unwrap();
            assert!(tree.source_text_utf16() == source.encode_utf16().collect::<Vec<_>>());
        }
    }

    #[test]
    fn exponent_source_text_is_retained_but_serialization_measures_100_point_0() {
        for source in ["1e2", "1E2"] {
            let tree = JsonTree::parse(source).unwrap();
            assert_eq!(tree, JsonTree::Literal(JsonText::from(source)));
            assert_eq!(tree.compact().unwrap(), "100.0");
            assert_eq!(tree.compact().unwrap().len(), 5);
            let object = JsonTree::parse(&format!("{{\"limit\":{source}}}")).unwrap();
            assert_eq!(object.compact().unwrap().len(), 15);
        }
    }

    #[test]
    fn lone_surrogates_are_recorded_in_values_and_keys_and_pairs_decode_to_four_bytes() {
        for source in [r#""\uD800""#, r#""\uDC00""#] {
            let tree = JsonTree::parse(source).unwrap();
            let JsonTree::String(text) = &tree else {
                panic!()
            };
            assert!(text.has_unpaired_surrogate());
            assert!(text.to_utf8().is_err());
            assert_eq!(
                tree.compact_utf16().unwrap(),
                [vec![0x22], text.0.clone(), vec![0x22]].concat()
            );
            assert!(matches!(
                tree.compact(),
                Err(JsonTreeError::InvalidUnicode(_))
            ));
        }
        let JsonTree::Object(object) = &JsonTree::parse(r#"{"\uD800":1}"#).unwrap() else {
            panic!()
        };
        assert_eq!(object.keys().next().unwrap().0, [0xd800]);
        assert!(object.keys().next().unwrap().has_unpaired_surrogate());
        for source in [r#""\uD83D\uDE00""#, "\"😀\""] {
            let JsonTree::String(text) = &JsonTree::parse(source).unwrap() else {
                panic!()
            };
            assert!(!text.has_unpaired_surrogate());
            assert_eq!(text.to_utf8().unwrap(), "😀");
            assert_eq!(text.to_utf8().unwrap().len(), 4);
        }
    }

    #[test]
    fn numeric_serializer_order_and_jvm_double_layout() {
        for (source, expected) in [
            ("-0", "0"),
            ("-0.0", "-0.0"),
            ("+001", "1"),
            ("9223372036854775808", "9223372036854775808"),
            ("18446744073709551615", "18446744073709551615"),
            ("18446744073709551616", "1.8446744073709552E19"),
            ("١٢", "12"),
            ("0.001", "0.001"),
            ("0.0001", "1.0E-4"),
            ("1e7", "1.0E7"),
            ("1e6", "1000000.0"),
            ("1f", "1.0"),
            ("0x1.8p1", "3.0"),
            ("0x1p-1074", "4.9E-324"),
            ("1e-323", "9.9E-324"),
            ("1e-322", "9.9E-323"),
            ("true", "true"),
            ("false", "false"),
            ("True", "\"True\""),
            ("inf", "\"inf\""),
            ("1e", "\"1e\""),
            ("1e-9999", "0.0"),
        ] {
            assert_eq!(
                JsonTree::parse(source).unwrap().compact().unwrap(),
                expected,
                "{source}"
            );
        }
        for source in ["NaN", "Infinity", "-Infinity", "1e9999"] {
            assert!(matches!(
                JsonTree::parse(source).unwrap().compact(),
                Err(JsonTreeError::NonFiniteNumber)
            ));
        }
    }
}
