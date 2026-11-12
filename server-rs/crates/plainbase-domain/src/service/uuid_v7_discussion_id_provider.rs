//! Port of `server/src/main/kotlin/com/plainbase/domain/service/UuidV7DiscussionIdProvider.kt`.

use super::uuid_v7_id_provider::uuid_generate_v7;
use crate::discussion::{CommentId, DiscussionId};
use crate::service::DiscussionIdProvider;

// hazard 13: Kotlin's `@file:OptIn(ExperimentalUuidApi::class)` has no counterpart; `uuid::Uuid` is stable API.
#[derive(Debug, Clone, Copy, Default)]
pub struct UuidV7DiscussionIdProvider;

// hazard 9: Kotlin calls the `of(uuid: Uuid)` overloads, which check the version and variant of the value's text
// and parse nothing, as `from_uuid` does.
// hazard 11: those overloads throw IllegalArgumentException for a value that is not v7 with the RFC variant, and
// here that is a panic with the same message. The generator mints such a value only while the wall clock reads
// before 1970 in a fresh process, and then for at most its first 28,671 ids (raw states 1 to 0x6fff). Kotlin's
// callers do not catch it: DiscussionWriter.kt:157, :158 and :214 run under `write` (DiscussionWriter.kt:133-144),
// which has no catch; not traced further.
impl DiscussionIdProvider for UuidV7DiscussionIdProvider {
    fn next_discussion(&self) -> DiscussionId {
        DiscussionId::from_uuid(uuid_generate_v7()).unwrap_or_else(|failure| panic!("{failure}"))
    }

    fn next_comment(&self) -> CommentId {
        CommentId::from_uuid(uuid_generate_v7()).unwrap_or_else(|failure| panic!("{failure}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn mints_v7_ids_with_the_rfc_variant_that_parse_back() {
        let provider = UuidV7DiscussionIdProvider;
        let discussion = provider.next_discussion();
        let comment = provider.next_comment();

        let discussion_value: Vec<char> = discussion.value().chars().collect();
        assert_eq!('7', discussion_value[14]);
        assert!("89ab".contains(discussion_value[19]));
        assert_eq!(
            Some(discussion.clone()),
            DiscussionId::of(&discussion.value())
        );

        let comment_value: Vec<char> = comment.value().chars().collect();
        assert_eq!('7', comment_value[14]);
        assert!("89ab".contains(comment_value[19]));
        assert_eq!(Some(comment.clone()), CommentId::of(&comment.value()));
    }

    #[test]
    fn the_provider_mints_distinct_valid_ids() {
        let provider: &dyn DiscussionIdProvider = &UuidV7DiscussionIdProvider;
        let discussions: Vec<DiscussionId> =
            (0..1_000).map(|_| provider.next_discussion()).collect();
        let comments: Vec<CommentId> = (0..1_000).map(|_| provider.next_comment()).collect();
        assert_eq!(
            discussions
                .iter()
                .map(DiscussionId::value)
                .collect::<HashSet<_>>()
                .len(),
            1_000
        );
        assert_eq!(
            comments
                .iter()
                .map(CommentId::value)
                .collect::<HashSet<_>>()
                .len(),
            1_000
        );
        for discussion in &discussions {
            assert!(DiscussionId::of(&discussion.value()).is_some());
        }
        for comment in &comments {
            assert!(CommentId::of(&comment.value()).is_some());
        }
    }
}
