//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionRecords.kt`.

use time::OffsetDateTime;

use super::{
    Actor, Anchor, Author, CommentId, DiscussionId, DiscussionStatus, PageRef, Reattachment,
};

/// Built only through [`DiscussionRecord::new`], which checks the Kotlin `init` rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionRecord {
    fields: DiscussionRecordFields,
}

/// The Kotlin constructor parameters of `DiscussionRecord`, in order. They are a struct because nine arguments exceed
/// Clippy's argument limit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionRecordFields {
    pub id: DiscussionId,
    pub page: PageRef,
    pub status: DiscussionStatus,
    pub created: OffsetDateTime,
    pub started_by: Author,
    pub status_change: Option<StatusChange>,
    pub anchor: Anchor,
    pub reattachment: Option<Reattachment>,
    pub extras: FrontmatterExtras,
}

/// The `require` failure of `DiscussionRecord`, with the Kotlin message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscussionRecordError {
    /// A page anchor carries a reattachment.
    #[error("Failed requirement.")]
    PageAnchorReattached,
}

impl DiscussionRecord {
    /// Kotlin throws `IllegalArgumentException` from `init`; this returns the error instead.
    // hazard 11: Kotlin throws; no main-code construction reaches it. DiscussionCodec.kt:222 refuses a page anchor
    // with a reattachment before :161 builds the record (and :173 would contain the throw as bad value),
    // DiscussionWriter.kt:168 passes no reattachment, and DiscussionWriter.kt:331 adds one only after :325 refuses a
    // page anchor.
    pub fn new(fields: DiscussionRecordFields) -> Result<Self, DiscussionRecordError> {
        if matches!(fields.anchor, Anchor::Page { .. }) && fields.reattachment.is_some() {
            return Err(DiscussionRecordError::PageAnchorReattached);
        }
        Ok(Self { fields })
    }

    pub fn fields(&self) -> &DiscussionRecordFields {
        &self.fields
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StatusChange {
    pub by: Actor,
    pub at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommentRecord {
    pub id: CommentId,
    pub discussion_id: DiscussionId,
    pub author: Author,
    pub created: OffsetDateTime,
    pub edited_at: Option<OffsetDateTime>,
    pub retraction: Option<Retraction>,
    pub body: String,
    pub extras: FrontmatterExtras,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Retraction {
    pub by: Actor,
    pub at: OffsetDateTime,
}

/// Unknown frontmatter retained in one backing string; `leading_length` locates its leading continuation prefix.
// hazard 1: Kotlin's `leadingLength` counts UTF-16 units. It never leaves memory (set at DiscussionCodec.kt:326 from
// `leadingText.length`, read only by `leading` and `trailing`), so here it is a byte offset into `content`. The codec's
// port must pass the leading text's byte length.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FrontmatterExtras {
    content: String,
    leading_length: usize,
}

/// The `require` failure of `FrontmatterExtras`, with the Kotlin message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrontmatterExtrasError {
    /// `leading_length` is past the end of `content`, or inside a character.
    #[error("Failed requirement.")]
    LeadingLength,
}

impl FrontmatterExtras {
    pub const NONE: FrontmatterExtras = FrontmatterExtras {
        content: String::new(),
        leading_length: 0,
    };

    /// Kotlin throws `IllegalArgumentException` from `init`; this returns the error instead. Kotlin accepts an index
    /// between the two units of a surrogate pair; a byte offset inside a character has no Rust string to slice, so it
    /// is refused too.
    // hazard 11: Kotlin throws; no main-code construction reaches it. DiscussionCodec.kt:326 passes the length of the
    // prefix it just concatenated, and the secondary constructor (`from_parts`) does the same.
    pub fn new(content: String, leading_length: usize) -> Result<Self, FrontmatterExtrasError> {
        if !content.is_char_boundary(leading_length) {
            return Err(FrontmatterExtrasError::LeadingLength);
        }
        Ok(Self {
            content,
            leading_length,
        })
    }

    /// The Kotlin secondary constructor: `leading` verbatim, then each trailing block with exactly one final newline.
    pub fn from_parts(leading: Option<&str>, trailing: &[&str]) -> Self {
        let mut content = leading.unwrap_or_default().to_owned();
        for block in trailing {
            content.push_str(block.strip_suffix('\n').unwrap_or(block));
            content.push('\n');
        }
        Self {
            content,
            // hazard 1: Kotlin's `leading?.length` counts UTF-16 units; this byte length is the offset `new` expects.
            leading_length: leading.map_or(0, str::len),
        }
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn leading_length(&self) -> usize {
        self.leading_length
    }

    pub fn leading(&self) -> Option<&str> {
        Some(&self.content[..self.leading_length]).filter(|it| !it.is_empty())
    }

    pub fn trailing(&self) -> &str {
        &self.content[self.leading_length..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::TreePath;
    use crate::discussion::{
        AnchorSelection, AuthorKind, HeadingPath, Quote, QuoteCapture, QuoteCaptureFields,
    };
    use crate::page::PageId;
    use crate::principal::SubjectKey;

    // Not in the Kotlin suite.
    #[test]
    fn extras_split_at_a_byte_offset_and_refuse_one_inside_a_character() {
        let extras =
            FrontmatterExtras::from_parts(Some("  é: 1\n"), &["x_a: \"1\"", "x_b: |\n  two\n"]);
        assert_eq!(extras.content(), "  é: 1\nx_a: \"1\"\nx_b: |\n  two\n");
        assert_eq!(extras.leading_length(), 8);
        assert_eq!(extras.leading(), Some("  é: 1\n"));
        assert_eq!(extras.trailing(), "x_a: \"1\"\nx_b: |\n  two\n");
        assert_eq!(
            FrontmatterExtras::new(extras.content().to_owned(), 8),
            Ok(extras)
        );

        let none = FrontmatterExtras::from_parts(None, &[]);
        assert_eq!(none, FrontmatterExtras::NONE);
        assert_eq!((none.leading(), none.trailing()), (None, ""));
        assert_eq!(
            FrontmatterExtras::from_parts(Some(""), &["k: v"]).leading(),
            None
        );

        assert_eq!(
            FrontmatterExtras::new("  é".to_owned(), 3),
            Err(FrontmatterExtrasError::LeadingLength)
        );
        assert_eq!(
            FrontmatterExtras::new("ab".to_owned(), 3),
            Err(FrontmatterExtrasError::LeadingLength)
        );
        assert!(FrontmatterExtras::new("ab".to_owned(), 2).is_ok());
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_page_anchor_with_a_reattachment_is_refused() {
        let actor = Actor {
            subject: SubjectKey::new("builtin", "u-1").unwrap(),
            label: "Ada".to_owned(),
        };
        let at = OffsetDateTime::UNIX_EPOCH;
        let quote = Quote {
            content_hash: format!("sha256:{}", "a".repeat(64)),
            commit: None,
            capture: QuoteCapture::new(QuoteCaptureFields {
                quote: "q".to_owned(),
                prefix: String::new(),
                suffix: String::new(),
                byte_start: 0,
                byte_end: 1,
                body_start: 0,
                line: 1,
                selection: AnchorSelection::Narrowed,
                heading_path: HeadingPath::EMPTY,
            })
            .unwrap(),
        };
        let fields = DiscussionRecordFields {
            id: DiscussionId::require("01900000-0000-7000-8000-000000000001").unwrap(),
            page: PageRef {
                page_id: PageId::require("01900000-0000-7000-8000-000000000010").unwrap(),
                path: TreePath::require("guides/setup.md").unwrap(),
            },
            status: DiscussionStatus::Open,
            created: at,
            started_by: Author {
                actor: actor.clone(),
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor: Anchor::Page {
                content_hash: quote.content_hash.clone(),
                commit: None,
            },
            reattachment: Some(Reattachment {
                by: actor,
                at,
                anchor: quote.clone(),
            }),
            extras: FrontmatterExtras::NONE,
        };
        assert_eq!(
            DiscussionRecord::new(fields.clone()),
            Err(DiscussionRecordError::PageAnchorReattached)
        );
        let quoted = DiscussionRecordFields {
            anchor: Anchor::Quote(quote),
            ..fields.clone()
        };
        assert_eq!(
            DiscussionRecord::new(quoted.clone()).map(|it| it.fields().clone()),
            Ok(quoted)
        );
        let unattached = DiscussionRecordFields {
            reattachment: None,
            ..fields
        };
        assert!(DiscussionRecord::new(unattached).is_ok());
    }
}
