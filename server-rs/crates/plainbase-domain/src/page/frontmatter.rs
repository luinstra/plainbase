//! Port of `server/src/main/kotlin/com/plainbase/domain/page/Frontmatter.kt`.

use indexmap::IndexMap;

/// A page's parsed frontmatter values: the documented YAML subset of string scalars and lists of
/// string scalars. Unknown top-level keys within the subset are preserved; anything outside the subset
/// (nested maps, anchors and aliases, tags, block scalars) is dropped with a per-page warning by the
/// reader, never surfaced here. This is the actual behavior: the reader enforces the subset against the
/// block text, so the shallow-nested keys a metadata regex would otherwise leak do not appear.
///
/// [`FrontmatterValue`] distinguishes a scalar from a list so the REST `frontmatter` object can emit a
/// JSON string or a JSON array of strings without re-parsing. An absent block is
/// [`Frontmatter::empty`] (`{}` in the API), not `None`: "no frontmatter" and "empty frontmatter" are
/// the same observable shape. Kotlin's shared `Frontmatter.EMPTY` value is `Frontmatter::empty()` here:
/// an `IndexMap` cannot be built in a `const`, and no Kotlin caller compares `EMPTY` by identity.
///
/// List-shape caveat (consumers must tolerate it): a single-item block list collapses to a
/// [`FrontmatterValue::Scalar`] while a flow list or a multi-item block list yields a
/// [`FrontmatterValue::StringList`], because the reader's YAML extension visitor erases the distinction
/// below this layer. A list-typed key (`tags`, `redirect_from`) must therefore be read as
/// scalar-or-list, never assumed to be a list.
///
/// Pure domain code: the model carries no parser type. Extraction (the YAML visitor and quote
/// normalization) lives in the markdown adapter's frontmatter reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frontmatter {
    // hazard 3: the reader fills a Kotlin LinkedHashMap and the REST `frontmatter` object is built by
    // iterating it, so key order reaches the wire. IndexMap keeps insertion order. Its equality ignores
    // order, as Kotlin's `Frontmatter.equals` does (checked against the compiled Kotlin class).
    pub values: IndexMap<String, FrontmatterValue>,
}

impl Frontmatter {
    /// The shared no-frontmatter / empty-block value (`{}` in the API): Kotlin `Frontmatter.EMPTY`.
    pub fn empty() -> Self {
        Self {
            values: IndexMap::new(),
        }
    }

    /// The value for `key`, or `None` when absent.
    pub fn get(&self, key: &str) -> Option<&FrontmatterValue> {
        self.values.get(key)
    }

    /// The scalar value for `key`, or `None` when absent or a list.
    pub fn scalar(&self, key: &str) -> Option<&str> {
        match self.values.get(key) {
            Some(FrontmatterValue::Scalar(scalar)) => Some(&scalar.value),
            _ => None,
        }
    }

    /// The values of a list-typed `key` (`tags`, `aliases`, `redirect_from`), read scalar-or-list per
    /// the collapse caveat above: a scalar is a one-item list, absent is empty. Every consumer of a
    /// list-typed key must read through this: assuming [`FrontmatterValue::StringList`] silently drops
    /// the single-item block list case.
    pub fn strings(&self, key: &str) -> &[String] {
        match self.values.get(key) {
            Some(FrontmatterValue::Scalar(scalar)) => std::slice::from_ref(&scalar.value),
            Some(FrontmatterValue::StringList(list)) => &list.values,
            None => &[],
        }
    }
}

/// A frontmatter value in the documented subset: either a single scalar or a list of scalars.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FrontmatterValue {
    Scalar(Scalar),
    StringList(StringList),
}

/// A single string scalar (matching surrounding quotes already stripped). Kotlin
/// `FrontmatterValue.Scalar`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Scalar {
    pub value: String,
}

/// A flow (`[a, b]`) or block (`- a` lines) list of string scalars. Kotlin
/// `FrontmatterValue.StringList`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StringList {
    pub values: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scalar(value: &str) -> FrontmatterValue {
        FrontmatterValue::Scalar(Scalar {
            value: value.to_owned(),
        })
    }

    fn list(values: &[&str]) -> FrontmatterValue {
        FrontmatterValue::StringList(StringList {
            values: values.iter().map(|v| (*v).to_owned()).collect(),
        })
    }

    #[test]
    fn scalar_and_strings_read_scalar_or_list() {
        let fm = Frontmatter {
            values: IndexMap::from([
                ("title".to_owned(), scalar("T")),
                ("tags".to_owned(), list(&["a", "b"])),
                ("alias".to_owned(), scalar("x")),
            ]),
        };
        assert_eq!(fm.get("title"), Some(&scalar("T")));
        assert_eq!(fm.get("missing"), None);
        assert_eq!(fm.scalar("title"), Some("T"));
        assert_eq!(fm.scalar("tags"), None);
        assert_eq!(fm.scalar("missing"), None);
        assert_eq!(fm.strings("tags"), ["a", "b"]);
        assert_eq!(fm.strings("alias"), ["x"]);
        assert!(fm.strings("missing").is_empty());
    }

    /// The `Frontmatter` half of SectionSplitterPropertyTest's scalar-or-list collapse test, with its
    /// inputs. The full test, through `SectionSplitter`, is ported in `service/section_splitter.rs`.
    #[test]
    fn a_scalar_tags_aliases_value_reads_as_a_one_item_list() {
        let fm = Frontmatter {
            values: IndexMap::from([
                ("tags".to_owned(), scalar("solo")),
                ("aliases".to_owned(), list(&["a", "b"])),
            ]),
        };
        assert_eq!(fm.strings("tags"), ["solo"]);
        assert_eq!(fm.strings("aliases"), ["a", "b"]);
    }

    #[test]
    fn iteration_keeps_insertion_order_and_equality_ignores_it() {
        let keys = [
            "zeta", "alpha", "mu", "beta", "omega", "id", "gamma", "slug", "delta", "a",
        ];
        let forward = Frontmatter {
            values: keys.iter().map(|k| ((*k).to_owned(), scalar(k))).collect(),
        };
        let iterated: Vec<&str> = forward.values.keys().map(String::as_str).collect();
        assert_eq!(iterated, keys);

        let reversed = Frontmatter {
            values: keys
                .iter()
                .rev()
                .map(|k| ((*k).to_owned(), scalar(k)))
                .collect(),
        };
        assert_eq!(forward, reversed);
        assert_ne!(forward, Frontmatter::empty());
        assert_eq!(Frontmatter::empty(), Frontmatter::empty());
    }
}
