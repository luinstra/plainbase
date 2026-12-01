//! Port of `server/src/main/kotlin/com/plainbase/domain/model/LinkOutcome.kt`.

use crate::content::TreePath;

/// The frozen result of resolving a single Markdown link or image target (PB-LINK-1).
///
/// An outcome is either a resolved target ([`LinkOutcome::Page`], [`LinkOutcome::Asset`],
/// [`LinkOutcome::External`] or [`LinkOutcome::Anchor`]), whose `url` is the value emitted on the wire, or
/// [`LinkOutcome::Broken`], which carries one of the append-only [`BrokenReason`] classes. The resolved variants
/// and the broken-reason classes are part of the frozen PB-LINK-1 surface; the HTML wrapper markup that renders
/// them is explicitly NOT frozen.
///
/// Kotlin nests the resolved variants under a `Resolved` interface that shares `url`. Here they are flat, with
/// [`LinkOutcome::resolved_url`] standing in for the shared accessor, because no Kotlin code names a resolved
/// subtype as a type: every site is an `is` check or a constructor.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LinkOutcome {
    /// An internal page target. `page` is the resolved page's path; `url` is the page's canonical `/{root}/...`
    /// path URL with a re-encoded `#fragment` appended if one was present, or, for a path-space collision loser,
    /// its `/p/{root}/{id}` permalink.
    Page { page: TreePath, url: String },
    /// An internal asset target. `asset` is the resolved file path; `url` is its `/assets/...` URL.
    Asset { asset: TreePath, url: String },
    /// An external target (allowed scheme or protocol-relative). `url` is the verbatim source.
    External { url: String },
    /// A same-page fragment (`#...`). `url` is the verbatim source; fragment existence is a validation concern.
    Anchor { url: String },
    /// The target could not be resolved; `reason` is the frozen, append-only error class.
    Broken { reason: BrokenReason },
}

impl LinkOutcome {
    /// The emitted URL of a resolved outcome, or `None` for [`LinkOutcome::Broken`].
    pub fn resolved_url(&self) -> Option<&str> {
        match self {
            Self::Page { url, .. }
            | Self::Asset { url, .. }
            | Self::External { url }
            | Self::Anchor { url } => Some(url),
            Self::Broken { .. } => None,
        }
    }
}

/// The append-only PB-LINK-1 error-class enum. New reasons may be added later; existing reasons are never
/// removed, renamed or repurposed.
///
/// `broken_anchor` (cross-page fragment validation) is deliberately absent. It is a link-checker concern, not a
/// render-time resolution outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrokenReason {
    /// No index path matches (case-sensitively, then no unique case-insensitive rescue).
    Missing,
    /// Exactly one index path matches case-insensitively: a likely-wrong-case link.
    CaseMismatch,
    /// Malformed encoding or syntax: empty target, bad percent-escape, encoded slash, invalid UTF-8.
    Malformed,
    /// Lexical resolution escaped the content root (`..` above the root).
    OutsideContentRoot,
    /// Two or more index paths match case-insensitively: cannot pick a winner.
    Ambiguous,
    /// A scheme'd or protocol-relative target whose scheme is not on the allowlist.
    BlockedScheme,
}

impl BrokenReason {
    /// Declaration order, as Kotlin `BrokenReason.entries`.
    pub const ENTRIES: [BrokenReason; 6] = [
        BrokenReason::Missing,
        BrokenReason::CaseMismatch,
        BrokenReason::Malformed,
        BrokenReason::OutsideContentRoot,
        BrokenReason::Ambiguous,
        BrokenReason::BlockedScheme,
    ];

    /// The frozen wire string. It appears in rendered output and in link reports.
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::Missing => "broken_missing",
            Self::CaseMismatch => "broken_case_mismatch",
            Self::Malformed => "broken_malformed",
            Self::OutsideContentRoot => "outside_content_root",
            Self::Ambiguous => "ambiguous",
            Self::BlockedScheme => "blocked_scheme",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No Kotlin test pins these strings directly; they are the frozen PB-LINK-1 values from LinkOutcome.kt.
    #[test]
    fn broken_reason_wire_values_are_the_frozen_strings() {
        let wire: Vec<&str> = [
            BrokenReason::Missing,
            BrokenReason::CaseMismatch,
            BrokenReason::Malformed,
            BrokenReason::OutsideContentRoot,
            BrokenReason::Ambiguous,
            BrokenReason::BlockedScheme,
        ]
        .into_iter()
        .map(BrokenReason::wire_value)
        .collect();
        assert_eq!(
            wire,
            [
                "broken_missing",
                "broken_case_mismatch",
                "broken_malformed",
                "outside_content_root",
                "ambiguous",
                "blocked_scheme",
            ]
        );
    }

    #[test]
    fn resolved_url_is_absent_only_for_broken() {
        let page = TreePath::require("guides/setup.md").expect("valid path");
        assert_eq!(
            LinkOutcome::Page {
                page,
                url: "/main/guides/setup".to_owned(),
            }
            .resolved_url(),
            Some("/main/guides/setup")
        );
        assert_eq!(
            LinkOutcome::External {
                url: "https://example.com".to_owned(),
            }
            .resolved_url(),
            Some("https://example.com")
        );
        assert_eq!(
            LinkOutcome::Broken {
                reason: BrokenReason::Missing,
            }
            .resolved_url(),
            None
        );
    }

    // Not in the Kotlin suite. The expected urls are what the compiled Kotlin `Resolved.Asset(...).url` and
    // `Resolved.Anchor(...).url` return for the same values.
    #[test]
    fn resolved_url_is_the_url_of_the_asset_and_anchor_arms() {
        let asset = TreePath::require("img/logo.png").expect("valid path");
        assert_eq!(
            LinkOutcome::Asset {
                asset,
                url: "/assets/main/img/logo.png".to_owned(),
            }
            .resolved_url(),
            Some("/assets/main/img/logo.png")
        );
        assert_eq!(
            LinkOutcome::Anchor {
                url: "#intro".to_owned(),
            }
            .resolved_url(),
            Some("#intro")
        );
    }
}
