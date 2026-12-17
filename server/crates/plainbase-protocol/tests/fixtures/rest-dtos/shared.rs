use crate::rest::*;
use crate::{CitationDto, HeadingDto};

const PAGE_1: &str = "01970000-0000-7000-8000-000000000001";
const PAGE_2: &str = "01970000-0000-7000-8000-000000000002";

fn hash(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}

fn warning() -> WriteWarning {
    WriteWarning {
        code: "reindex_deferred".into(),
        message: "Saved to disk; search/history update deferred to next startup reconciliation."
            .into(),
    }
}

pub fn tree_response() -> TreeResponse {
    TreeResponse {
        public: false,
        themes: Vec::new(),
        roots: vec![RootTreeDto::new(
            "docs".into(),
            true,
            true,
            true,
            TreeNodeDto::Folder(Folder {
                name: "".into(),
                title: None,
                description: None,
                path: "".into(),
                url: Some("/docs".into()),
                page_count: 0,
                children: vec![
                    TreeNodeDto::Folder(Folder {
                        name: "guides".into(),
                        title: Some("Guides".into()),
                        description: Some("How-to guides".into()),
                        path: "guides".into(),
                        url: Some("/docs/guides".into()),
                        page_count: 1,
                        children: vec![
                            TreeNodeDto::Page(Page {
                                id: PAGE_1.into(),
                                title: "Deploy Guide".into(),
                                slug: "deploy-guide".into(),
                                path: "guides/deploy-guide.md".into(),
                                url: Some("/docs/guides/deploy-guide".into()),
                                status: "published".into(),
                                updated: Some("2026-06-01".into()),
                            }),
                            TreeNodeDto::Diagram(Diagram {
                                title: "flow.mmd".into(),
                                path: "guides/flow.mmd".into(),
                                url: "/browse/docs/guides/flow.mmd".into(),
                                source_url: "/assets/docs/guides/flow.mmd".into(),
                            }),
                        ],
                    }),
                    TreeNodeDto::Folder(Folder {
                        name: "attic".into(),
                        title: None,
                        description: None,
                        path: "attic".into(),
                        url: None,
                        page_count: 0,
                        children: vec![],
                    }),
                    TreeNodeDto::Page(Page {
                        id: PAGE_2.into(),
                        title: "Shadowed".into(),
                        slug: "shadowed".into(),
                        path: "shadowed.md".into(),
                        url: None,
                        status: "published".into(),
                        updated: None,
                    }),
                ],
            }),
        )],
    }
}

pub fn page_html_response() -> PageHtmlResponse {
    PageHtmlResponse {
        id: PAGE_2.into(),
        root: "docs".into(),
        path: "shadowed.md".into(),
        slug: "shadowed".into(),
        url: None,
        title: "Shadowed".into(),
        html: "<h1 id=\"shadowed\" data-pb-src=\"0-10\">Shadowed</h1>".into(),
        content_hash: hash('b'),
        commit: None,
        headings: vec![HeadingDto {
            id: "shadowed".into(),
            level: 1,
            text: "Shadowed".into(),
        }],
        citation: CitationDto {
            page_id: PAGE_2.into(),
            heading_id: Some("shadowed".into()),
            path: "shadowed.md".into(),
            content_hash: hash('b'),
            commit: Some("1".repeat(40)),
            uri: format!("plainbase://docs/{PAGE_2}@{}", hash('b')),
        },
    }
}

pub fn written_response() -> WrittenResponse {
    WrittenResponse {
        content_hash: hash('c'),
        commit: None,
    }
}

pub fn written_but_unindexed_response() -> WrittenButUnindexedResponse {
    WrittenButUnindexedResponse {
        content_hash: hash('c'),
        commit: None,
        warning: warning(),
    }
}

pub fn degraded_to_proposal_response() -> DegradedToProposalResponse {
    DegradedToProposalResponse::new(
        "01970000-0000-7000-8000-0000000000a1".into(),
        "PENDING".into(),
        "--- a/guides/deploy-guide.md\n+++ b/guides/deploy-guide.md\n".into(),
    )
}

pub fn write_conflict_envelope() -> WriteConflictEnvelope {
    WriteConflictEnvelope {
        error: WriteConflictBody {
            code: "conflict".into(),
            reason: "content_changed".into(),
            message: "The page changed on disk since you loaded it.".into(),
            current_content: Some("# Deploy Guide\n\nEdited elsewhere.\n".into()),
            current_hash: Some(hash('d')),
            current_path: Some("guides/deploy-guide.md".into()),
        },
    }
}

pub fn write_conflict_envelope_deleted() -> WriteConflictEnvelope {
    WriteConflictEnvelope {
        error: WriteConflictBody {
            code: "conflict".into(),
            reason: "page_deleted".into(),
            message: "The page no longer exists on disk.".into(),
            current_content: None,
            current_hash: None,
            current_path: None,
        },
    }
}

pub fn unsupported_edit_envelope() -> UnsupportedEditEnvelope {
    UnsupportedEditEnvelope {
        error: UnsupportedEditBody {
            code: "slug_change_unsupported".into(),
            field: "slug".into(),
            message: "Changing slug is a move, not a save (deferred).".into(),
        },
    }
}

pub fn body_too_large_envelope() -> BodyTooLargeEnvelope {
    BodyTooLargeEnvelope {
        error: BodyTooLargeBody {
            code: "body_too_large".into(),
            message: "Request body exceeds the 1048576-byte limit".into(),
            max_bytes: 1_048_576,
        },
    }
}

pub fn page_exists_envelope() -> PageExistsEnvelope {
    PageExistsEnvelope {
        error: PageExistsBody {
            code: "page_exists".into(),
            message: "A page already exists at guides/deploy-guide.md".into(),
            path: "guides/deploy-guide.md".into(),
        },
    }
}

pub fn created_response() -> CreatedResponse {
    CreatedResponse {
        id: PAGE_1.into(),
        url: "/docs/guides/deploy-guide".into(),
        content_hash: hash('a'),
        commit: None,
    }
}

pub fn created_but_unindexed_response() -> CreatedButUnindexedResponse {
    CreatedButUnindexedResponse {
        id: PAGE_1.into(),
        url: None,
        content_hash: hash('a'),
        commit: None,
        warning: warning(),
    }
}

pub fn encoded_cases() -> [(&'static str, String); 12] {
    fn encode(value: &impl serde::Serialize) -> String {
        serde_json::to_string(value).unwrap()
    }
    [
        ("treeResponse", encode(&tree_response())),
        ("pageHtmlResponse", encode(&page_html_response())),
        ("writtenResponse", encode(&written_response())),
        (
            "writtenButUnindexedResponse",
            encode(&written_but_unindexed_response()),
        ),
        (
            "degradedToProposalResponse",
            encode(&degraded_to_proposal_response()),
        ),
        ("writeConflictEnvelope", encode(&write_conflict_envelope())),
        (
            "writeConflictEnvelopeDeleted",
            encode(&write_conflict_envelope_deleted()),
        ),
        (
            "unsupportedEditEnvelope",
            encode(&unsupported_edit_envelope()),
        ),
        ("bodyTooLargeEnvelope", encode(&body_too_large_envelope())),
        ("pageExistsEnvelope", encode(&page_exists_envelope())),
        ("createdResponse", encode(&created_response())),
        (
            "createdButUnindexedResponse",
            encode(&created_but_unindexed_response()),
        ),
    ]
}
