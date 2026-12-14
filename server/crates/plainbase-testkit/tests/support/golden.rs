//! Load, normalize, and compare frozen REST response fixtures.

use std::collections::HashSet;
use std::error::Error;
use std::fmt::{self, Write};
use std::fs;
use std::io;
use std::path::Path;

use indexmap::IndexMap;
use plainbase_domain::{compat, page::PageId};
use plainbase_protocol::{JsonText, JsonTree, JsonTreeError};
use sha2::{Digest, Sha256};

/// Frozen REST snapshots use seeded UUIDs and compare parsed trees, allowing formatting changes
/// while pinning field presence, JSON types, and values.
#[derive(Debug)]
pub struct RestGolden;

impl RestGolden {
    /// Loads a shared snapshot. Later substitutions can see placeholders introduced by earlier ones.
    pub fn load(
        name: &str,
        substitutions: &IndexMap<&str, &str>,
    ) -> Result<JsonTree, RestGoldenError> {
        let bytes: &[u8] = match name {
            "search-sentinel-hit.json" => {
                include_bytes!("../fixtures/search-golden/search-sentinel-hit.json")
            }
            "search-zero-hit.json" => {
                include_bytes!("../fixtures/search-golden/search-zero-hit.json")
            }
            "error-invalid-query-blank-q.json" => {
                include_bytes!("../fixtures/search-golden/error-invalid-query-blank-q.json")
            }
            "error-invalid-query-overlong-q.json" => {
                include_bytes!("../fixtures/search-golden/error-invalid-query-overlong-q.json")
            }
            "error-invalid-query-limit.json" => {
                include_bytes!("../fixtures/search-golden/error-invalid-query-limit.json")
            }
            "error-invalid-query-offset.json" => {
                include_bytes!("../fixtures/search-golden/error-invalid-query-offset.json")
            }
            "error-invalid-query-encoding.json" => {
                include_bytes!("../fixtures/search-golden/error-invalid-query-encoding.json")
            }
            _ => return Err(RestGoldenError::MissingResource(name.to_owned())),
        };
        let mut golden = JsonTree::parse(&compat::decode_to_string(bytes))
            .map_err(RestGoldenError::InvalidJson)?;
        substitute(&mut golden, substitutions);
        Ok(golden)
    }

    /// Recomputes the hash independently from the fixture's raw bytes so a stale committed hash
    /// cannot hide drift in the response or fixture.
    pub fn content_hash_of(file: &Path) -> io::Result<String> {
        let mut hash = String::from("sha256:");
        for byte in Sha256::digest(fs::read(file)?) {
            write!(hash, "{byte:02x}").expect("formatting a byte into a String cannot fail");
        }
        Ok(hash)
    }

    /// Compares tree shape independently of child ordering, which has its own golden. Validate minted
    /// page IDs before masking them and keep seeded IDs pinned by the snapshot.
    pub fn normalize_tree(
        mut tree: JsonTree,
        seeded_ids: &HashSet<String>,
    ) -> Result<JsonTree, RestGoldenError> {
        normalize_node(&mut tree, seeded_ids)?;
        Ok(tree)
    }
}

#[derive(Debug)]
pub enum RestGoldenError {
    MissingResource(String),
    InvalidJson(JsonTreeError),
    ExpectedChildrenArray,
    ExpectedChildObject,
    MissingField(&'static str),
    ExpectedPrimitive(&'static str),
    InvalidPageId(String),
}

impl fmt::Display for RestGoldenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingResource(name) => write!(f, "missing golden resource: {name}"),
            Self::InvalidJson(error) => error.fmt(f),
            Self::ExpectedChildrenArray => f.write_str("tree children must be a JSON array"),
            Self::ExpectedChildObject => f.write_str("tree child must be a JSON object"),
            Self::MissingField(field) => write!(f, "tree child is missing '{field}'"),
            Self::ExpectedPrimitive(field) => write!(f, "tree '{field}' must be a JSON primitive"),
            Self::InvalidPageId(id) => write!(f, "tree page id is not canonical-shape: '{id}'"),
        }
    }
}

impl Error for RestGoldenError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidJson(error) => Some(error),
            _ => None,
        }
    }
}

fn substitute(tree: &mut JsonTree, substitutions: &IndexMap<&str, &str>) {
    if substitutions.is_empty() {
        return;
    }
    let substitutions: Vec<_> = substitutions
        .iter()
        .map(|(key, replacement)| {
            let pattern: Vec<_> = format!("{{{{{key}}}}}").encode_utf16().collect();
            let replacement: Vec<_> = replacement.encode_utf16().collect();
            (pattern, replacement)
        })
        .collect();
    let mut pending = vec![tree];
    while let Some(value) = pending.pop() {
        match value {
            JsonTree::Object(fields) => pending.extend(fields.values_mut()),
            JsonTree::Array(values) => pending.extend(values.iter_mut()),
            JsonTree::String(text) => {
                // Replace inside decoded string values so quotes, backslashes, and newlines stay
                // string content. This also substitutes placeholders embedded in citation URIs.
                for (pattern, replacement) in &substitutions {
                    let mut remaining = text.0.as_slice();
                    let mut result = Vec::new();
                    while let Some(at) = remaining
                        .windows(pattern.len())
                        .position(|part| part == pattern)
                    {
                        result.extend_from_slice(&remaining[..at]);
                        result.extend_from_slice(replacement);
                        remaining = &remaining[at + pattern.len()..];
                    }
                    if remaining.len() != text.0.len() {
                        result.extend_from_slice(remaining);
                        text.0 = result;
                    }
                }
            }
            JsonTree::Null | JsonTree::Literal(_) => {}
        }
    }
}

fn normalize_node(
    tree: &mut JsonTree,
    seeded_ids: &HashSet<String>,
) -> Result<(), RestGoldenError> {
    if let JsonTree::Object(fields) = tree {
        for (key, value) in fields {
            let is_children = key.0.iter().copied().eq("children".encode_utf16());
            if key.0.iter().copied().eq("id".encode_utf16()) {
                normalize_id(value, seeded_ids)?;
            } else if let JsonTree::Array(values) = value {
                // Root entries are themselves wrapped in an array, each with its own tree.
                for node in values.iter_mut() {
                    normalize_node(node, seeded_ids)?;
                }
                if is_children && values.len() > 1 {
                    let mut keyed = std::mem::take(values)
                        .into_iter()
                        .map(|node| Ok((child_sort_key(&node)?, node)))
                        .collect::<Result<Vec<_>, _>>()?;
                    // Sort the full type:path key by UTF-16 code units, keeping ties in input order.
                    keyed.sort_by(|left, right| left.0.cmp(&right.0));
                    values.extend(keyed.into_iter().map(|(_, node)| node));
                }
            } else if is_children {
                return Err(RestGoldenError::ExpectedChildrenArray);
            } else {
                normalize_node(value, seeded_ids)?;
            }
        }
    }
    Ok(())
}

fn normalize_id(value: &mut JsonTree, seeded_ids: &HashSet<String>) -> Result<(), RestGoldenError> {
    let content = primitive_content(value, "id")?;
    let id = String::from_utf16(content)
        .map_err(|_| RestGoldenError::InvalidPageId(String::from_utf16_lossy(content)))?;
    if id == "{{uuid}}" {
        return Ok(());
    }
    if PageId::of(&id).is_none() {
        return Err(RestGoldenError::InvalidPageId(id));
    }
    if !seeded_ids.contains(&id) {
        *value = JsonTree::String(JsonText::from("{{uuid}}"));
    }
    Ok(())
}

fn child_sort_key(node: &JsonTree) -> Result<Vec<u16>, RestGoldenError> {
    let JsonTree::Object(fields) = node else {
        return Err(RestGoldenError::ExpectedChildObject);
    };
    let field_content = |key: &'static str| {
        let value = fields
            .get(&JsonText::from(key))
            .ok_or(RestGoldenError::MissingField(key))?;
        primitive_content(value, key)
    };
    let mut key = field_content("type")?.to_vec();
    key.push(u16::from(b':'));
    key.extend_from_slice(field_content("path")?);
    Ok(key)
}

fn primitive_content<'a>(
    value: &'a JsonTree,
    field: &'static str,
) -> Result<&'a [u16], RestGoldenError> {
    match value {
        JsonTree::String(text) | JsonTree::Literal(text) => Ok(&text.0),
        JsonTree::Null => Ok(&[b'n' as u16, b'u' as u16, b'l' as u16, b'l' as u16]),
        JsonTree::Array(_) | JsonTree::Object(_) => Err(RestGoldenError::ExpectedPrimitive(field)),
    }
}
