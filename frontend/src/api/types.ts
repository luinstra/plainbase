/**
 * The server wire shapes mirrored client-side. Shared protocol owners live under
 * `server/crates/plainbase-protocol/src/`; retained HTTP DTOs live in its `rest/` module.
 * `error_dtos.rs`, `rest_dtos.rs`, `search_dtos.rs`, and `proposal_dtos.rs` (frozen shared shapes),
 * `rest/rest_dtos.rs`, `rest/proposal_dtos.rs`, and `rest/write_dtos.rs` (retained HTTP shapes),
 * plus HTTP `rest/preview_dtos.rs` (non-frozen), `rest/history_dtos.rs` (non-frozen), and `rest/auth_dtos.rs`
 * are represented here. Each section header below names its source. The SPA consumes `id`/`path`/`url` verbatim; URL semantics are
 * never re-derived client-side. Every shape here is pinned against the server by the shared wire
 * golden (`src/api/__fixtures__/wire-golden.json`, asserted from both sides).
 */

export interface TreeFolder {
  type: "folder";
  name: string;
  title: string | null;
  /** The `_folder.yaml` plaintext summary on the landing card — null when absent/blank (provisional, Chunk-3). */
  description: string | null;
  path: string;
  /**
   * The folder's server-issued root URL (percent-encoded, ready to use).
   * Null for a collision-loser subtree or a folder whose URL a page owns.
   */
  url: string | null;
  /** Count of DIRECT child pages only (not recursive) — drives the `path/ · N pages` meta (provisional, Chunk-3). */
  page_count: number;
  children: TreeNode[];
}

export interface TreePage {
  type: "page";
  id: string;
  title: string;
  slug: string;
  /** Content-relative file path, e.g. "guides/deploy-guide.md". */
  path: string;
  /** Canonical root-content URL (percent-encoded, ready to use), or null for a collision loser. */
  url: string | null;
  status: string;
  /** Editorial frontmatter date, server-validated to `YYYY-MM-DD` — null when absent/invalid (provisional, Chunk-3). */
  updated: string | null;
}

export interface TreeDiagram {
  type: "diagram";
  title: string;
  /** Exact content-relative `.mmd` path. */
  path: string;
  /** Root-qualified browser view URL. */
  url: string;
  /** Root-qualified guarded raw source URL. */
  source_url: string;
}

export type TreeNode = TreeFolder | TreePage | TreeDiagram;

/** One root's tree entry (multi-root C3): the root-name slug + its synthetic root folder node. */
export interface RootTree {
  root: string;
  /** Optional configured display label; URLs, preferences, and identity continue to use `root`. */
  displayName?: string;
  /**
   * Whether the root is currently SERVING. `false` means it is configured but its content is not reachable
   * (an unmounted disk, a failed watcher): `tree` is EMPTY - never a stale listing - and every read of it
   * answers 503. It is listed rather than omitted so the client can tell "this root is down" from "this root
   * does not exist", and so the client's known-root set matches the server's exactly.
   */
  available: boolean;
  /**
   * The root's CONFIGURED write disposition (`roots.<name>.editable`). `false` means every page write into this
   * root answers 403 `root_not_editable`, in EVERY auth mode - so the Edit/New affordances are not offered for it.
   * Topology, not authorization: `true` says the ROOT accepts writes, never that THIS reader may make one (the
   * server's 403 remains the authority, and the editor's buffer-preserving 403 path remains the backstop).
   * `plainbase root add` defaults an extra root to `false`, so a read-only root is the common case, not the odd one.
   */
  editable: boolean;
  /** Omitted means enabled; explicit false hides the complete discussion workspace. */
  discussionsEnabled?: boolean;
  /**
   * Whether this is the reserved PRIMARY root (ADR-0011 D1). Server-issued because the primary is NOT `roots[0]`:
   * D7 order is the operator's config order, so a positional guess is wrong on any install that declared its
   * primary second. Exactly one entry in `roots` carries `true`.
   */
  primary: boolean;
  tree: TreeFolder;
  /** The name of the theme pair the configuration assigns to this root; omitted when it assigns none. */
  theme?: string;
}

/** One entry per CONFIGURED root, in the server's registry (D7) order. */
export interface TreeResponse {
  roots: RootTree[];
  /** True on a public read-only install; the server omits it otherwise. */
  public?: boolean;
  /** The theme pair names a reader may choose: declared pairs in config order, then the shipped ones; omitted when empty. */
  themes?: string[];
}

// Discussion read DTOs (discussion_dtos.rs and plainbase-guard's discussion_read_projection.rs). These are
// persisted read anchors, distinct from write/selection request anchors.
export type DiscussionState = "page_level" | "exact" | "moved" | "ambiguous" | "changed" | "orphaned" | "unavailable" | "unreadable" | "incomplete";
export type DiscussionResolution = "by_id" | "by_path" | "orphaned" | "unavailable" | "unknown";
export interface DiscussionPage { id: string | null; path: string | null; resolution: DiscussionResolution }
export interface DiscussionActor { key: string; kind: "human" | "agent" | "anonymous"; label: string }
export interface DiscussionRange { byte_start: number; byte_end: number }
export interface DiscussionCandidates { count: number; items: DiscussionRange[]; truncated: boolean }
export interface DiscussionPlacement { kind: "heading" | "line"; id: string | null; line: number | null }
export interface DiscussionItem {
  id: string;
  page: DiscussionPage;
  status: "open" | "resolved" | null;
  state: DiscussionState;
  reason: string | null;
  range: DiscussionRange | null;
  range_content_hash?: string | null;
  candidates: DiscussionCandidates | null;
  placement: DiscussionPlacement | null;
  quote: string | null;
  comment_count: number;
  starter: DiscussionActor | null;
  created: string | null;
  updated: string | null;
}
export interface DiscussionPageAnchor { kind: "page"; content_hash: string; commit: string | null }
export interface DiscussionQuoteAnchor {
  kind: "quote";
  content_hash: string;
  commit: string | null;
  quote: string;
  prefix: string;
  suffix: string;
  byte_start: number;
  byte_end: number;
  body_start: number;
  line: number;
  selection: "narrowed" | "snapped";
  heading_path: { level: number; text: string }[];
}
export type DiscussionReadAnchor = DiscussionPageAnchor | DiscussionQuoteAnchor;
export interface DiscussionReattachment { by: { key: string; label: string }; at: string; anchor: DiscussionReadAnchor }
export interface DiscussionDetail extends DiscussionItem { anchor: DiscussionReadAnchor | null; reattachment: DiscussionReattachment | null }
export interface DiscussionComment {
  id: string;
  author: DiscussionActor;
  created: string;
  edited_at: string | null;
  retracted: boolean;
  html: string;
  markdown: string;
}
export interface DiscussionListResponse {
  discussions: DiscussionItem[];
  next: string | null;
  discussions_available: boolean;
  reason: string | null;
}
export interface DiscussionDetailResponse {
  discussion: DiscussionDetail | null;
  comments: DiscussionComment[];
  next: string | null;
  discussions_available: boolean;
  reason: string | null;
}
export interface DiscussionPageRequestAnchor { kind: "page"; content_hash: string }
export interface DiscussionQuoteRequestAnchor {
  kind: "quote";
  content_hash: string;
  block_start: number;
  block_end: number;
  selected_text: string;
}
export type DiscussionRequestAnchor = DiscussionPageRequestAnchor | DiscussionQuoteRequestAnchor;
export interface DiscussionPreviewResponse {
  content_hash: string;
  byte_start: number;
  byte_end: number;
  selection: "narrowed" | "snapped";
  quote_text: string;
}
export interface DiscussionMutationResponse { id: string; comment_id: string | null; commit: string | null }
export interface CitationDto {
  page_id: string;
  heading_id: string | null;
  path: string;
  content_hash: string;
  commit: string | null;
  uri: string;
}

export interface PageResponse {
  id: string;
  /** The page's root-name slug (additive, multi-root C3). */
  root: string;
  path: string;
  slug: string;
  url: string | null;
  title: string;
  markdown: string;
  frontmatter: Record<string, unknown>;
  content_hash: string;
  id_materialized: boolean;
  commit: string | null;
  citation: CitationDto;
}

export interface HeadingDto {
  id: string;
  level: number;
  text: string;
}

export interface PageHtmlResponse {
  id: string;
  /** The page's root-name slug (additive, multi-root C3) - scopes the breadcrumb folder lookup. */
  root: string;
  path: string;
  slug: string;
  url: string | null;
  title: string;
  html: string;
  content_hash: string;
  commit: string | null;
  headings: HeadingDto[];
  citation: CitationDto;
}

/**
 * One candidate root of a 409 `ambiguous_page_id` (a bare id held by more than one root). `url` is the
 * caller's OWN endpoint with the `?root=` pin appended - an API retry target, never a place to send a human
 * (the `/p/` surfaces build the reader's link from `root` + the id, via `permalinkOf`). It is null on the
 * body-pin surface, whose remedy is a request field rather than a query string.
 */
export interface AmbiguousCandidate {
  root: string;
  url: string | null;
}

export interface ErrorEnvelope {
  /** `candidates` is present only on the 409 ambiguity envelope; every other error carries code+message alone. */
  error: { code: string; message: string; candidates?: AmbiguousCandidate[] };
}

/**
 * PB-SEARCH-1 §A2 wire shapes (frozen) — transcribed from the server DTO
 * (server/crates/plainbase-protocol/src/search_dtos.rs). Present-null fields are typed `| null`.
 * The SPA consumes `url`/`heading_id`/`heading_text`/`heading_path`/`snippet`/`highlights`
 * verbatim — no client re-derivation (§A4).
 */
export interface SearchHit {
  page_id: string;
  /** The hit's root-name slug (additive, multi-root C3). */
  root: string;
  path: string;
  url: string | null;
  title: string;
  heading_id: string | null;
  heading_text: string | null;
  heading_path: string[];
  snippet: string;
  /** §A3: UTF-16 code-unit offsets into `snippet`, half-open `[start, end)`. */
  highlights: { start: number; end: number }[];
  score: number;
  citation: CitationDto;
}

export interface SearchResponse {
  query: string;
  engine: string;
  limit: number;
  offset: number;
  total: number;
  hits: SearchHit[];
}

/**
 * PB-WRITE-1 wire shapes (frozen, §A4) — transcribed from the server DTOs
 * (server/crates/plainbase-protocol/src/rest/write_dtos.rs). The variant 200/201 DTOs encode field ABSENCE as
 * shape: a clean save has no `warning` key; only `WrittenButUnindexed` carries one. The hash is
 * SERVER-OWNED — `content_hash` is the next CAS token, echoed verbatim into `If-Match`, never
 * re-derived client-side. The 409/422/413 envelopes are richer than the bare `ErrorEnvelope`.
 */

/** 200 save: exactly `{content_hash, commit}` — no `warning` key. */
export interface WrittenResponse {
  content_hash: string;
  commit: string | null;
}

/** 200 save, R2: the bytes are durable but the search/history sync deferred — a SUCCESS with a `warning`. */
export interface WrittenButUnindexedResponse {
  content_hash: string;
  commit: string | null;
  warning: { code: string; message: string };
}

/**
 * 202 (P5): an agent COMMIT write outside agentDirectCommit.globs, degraded to a proposal. Both `PUT
 * /api/v1/pages/{id}` (edit) AND `POST /api/v1/pages` (create) can answer with this. Clients MUST check
 * `degraded`/status before treating a 2xx as an applied write/create. NEVER a field on the frozen WrittenResponse.
 */
export interface DegradedToProposalResponse {
  degraded: true;
  proposal_id: string;
  status: "PENDING";
  unified_diff: string;
}

/** The frozen drift `reason` set (additive-only); `page_moved` is producer-reserved. */
export type WriteConflictReason = "content_changed" | "page_moved" | "page_deleted";

/** 409 drift envelope — distinct from `ErrorEnvelope` (adds `reason` + `current_*`). */
export interface WriteConflictEnvelope {
  error: {
    code: string;
    reason: WriteConflictReason;
    message: string;
    /** Null for `page_deleted` (nothing to rebase against). */
    current_content: string | null;
    current_hash: string | null;
    current_path: string | null;
  };
}

/** 422 unsupported-edit envelope (a rename, not a drift): `code` + `field`, NO `reason`, NO `current_*`. */
export interface UnsupportedEditEnvelope {
  error: { code: string; field: string; message: string };
}

/** 413 envelope — the plain `{code, message}` PLUS the authoritative `max_bytes`. */
export interface BodyTooLargeEnvelope {
  error: { code: string; message: string; max_bytes: number };
}

/** 409 create-collision envelope — the plain `{code, message}` PLUS the attempted `path`. */
export interface PageExistsEnvelope {
  error: { code: string; message: string; path: string };
}

/** `POST /api/v1/pages` request — the server mints the id and derives the path/slug; the client never does. */
export interface CreatePageRequest {
  /**
   * WHICH document root the page lands in (multi-root C4) — REQUIRED, with no server-side default. It decides
   * whose disk the bytes land on and whose editable/glob policy authorizes the write, so omitting it is a 400
   * `invalid_create_request`, never a quiet relocation into the primary root. Every call site threads the root it is
   * creating in. An unknown name is a 400 `invalid_root`.
   */
  root: string;
  folder?: string;
  title: string;
  slug?: string | null;
  body?: string | null;
  /** Opt into OKF-compatible concept frontmatter; omitted/null retains legacy creation. */
  type?: string | null;
}

/**
 * 201 create response — the frozen `WrittenResponse` keys PLUS the minted `id` and the
 * server-authoritative canonical `url` (W6). A clean create (no `warning`) ALWAYS carries a non-null
 * `url`, and the client navigates DIRECTLY to it (never a client-derived slug). The
 * `WrittenButUnindexed` create (with a `warning`) carries `url: null`: the page is unpublished, so
 * there is no reliable canonical url until reconciliation — the client shows the warning and does NOT
 * navigate on that branch, so the null is never read.
 */
export interface CreatedResponse {
  id: string;
  url: string | null;
  content_hash: string;
  commit: string | null;
  warning?: { code: string; message: string };
}

/** `POST /api/v1/preview` response (PRIVATE / NON-CONTRACTUAL): rendered HTML + document-order headings. */
export interface PreviewResponse {
  html: string;
  headings: HeadingDto[];
}

/**
 * W5 history/diff read shapes (NON-FROZEN — server-as-authority; the shared wire golden pins the
 * transcription SYNC like every section here, so evolving a shape means touching fixture + twins
 * together; transcribed from server/crates/plainbase-protocol/src/rest/history_dtos.rs). `git_enabled` lets the client tell
 * "Git off" (false) apart from "Git on, no commits yet" (true + empty `commits`). Timestamps are
 * ISO-8601 strings (the server's timestamp type never reaches the wire).
 */
export interface CommitDto {
  sha: string;
  author_name: string;
  author_email: string;
  author_time: string; // ISO-8601
  committer_name: string;
  committer_email: string;
  committer_time: string; // ISO-8601
  message: string;
}

/** `GET …/history` — `commits` is NEWEST-FIRST. */
export interface HistoryResponse {
  git_enabled: boolean;
  commits: CommitDto[];
}

/** `GET …/diff` — the file's unified diff between two commits. */
export interface DiffResponse {
  git_enabled: boolean;
  from: string;
  to: string;
  path: string;
  unified_diff: string;
}

// ---- A4b: auth session + admin management wire shapes (server: rest/auth_dtos.rs) -------------

/** `GET /api/v1/session` — the auth state + a fresh CSRF token + the auth mode (drives the UI hint). */
export interface SessionResponse {
  authenticated: boolean;
  username: string | null;
  csrf_token: string | null;
  auth_mode: string; // "builtin" | "proxy" | "off"
}

/** One API token — metadata only (never a secret/plaintext). */
export interface TokenMeta {
  id: string;
  label: string;
  mode: string;
  created_at: string;
  last_used_at: string | null;
  expires_at: string | null;
  revoked_at: string | null;
}

export interface TokenListResponse {
  tokens: TokenMeta[];
}

/** `POST /api/v1/admin/tokens` — the minted token's id + the one-time plaintext (shown ONCE). */
export interface CreatedTokenResponse {
  id: string;
  plaintext: string;
}

/** One audit decision row. */
export interface AuditEntry {
  id: string;
  ts: string;
  principal_kind: string;
  issuer: string | null;
  external_id: string | null;
  action: string;
  resource: string;
  decision: string;
}

export interface AuditListResponse {
  entries: AuditEntry[];
}

/** One subject→role row. */
export interface RoleRow {
  issuer: string;
  external_id: string;
  role: string;
  created_at: string;
}

export interface RoleListResponse {
  roles: RoleRow[];
}

/** One admin-list user — metadata only. */
export interface UserMeta {
  id: string;
  username: string;
  display_name: string | null;
  disabled: boolean;
}

export interface UserListResponse {
  users: UserMeta[];
}

// ---- PB-PROPOSE-1 (P1a/P1b) change shapes (frozen; server: proposal_dtos.rs) ------------------
//
// The agent-facing proposal wire, transcribed 1:1 from the server's serialized names. Casing is
// ASYMMETRIC and load-bearing: `status` is UPPERCASE (ProposalStatusWire), `operation` is lowercase
// (ProposalOperationWire). `unified_diff` is server-computed text the client renders VERBATIM — never
// re-derived (§0.13(i)). `base_drifted` is a LIVE-derived read flag (present on a still-PENDING row),
// DISTINCT from the `CONFLICTED` status reached only after an apply hit disk-drift.

/** The frozen status set — UPPERCASE on the wire (append-only). */
export type ProposalStatus = "PENDING" | "APPLYING" | "APPLIED" | "REJECTED" | "CONFLICTED" | "FAILED";

/** The frozen operation set — lowercase on the wire (append-only). */
export type ProposalOperation = "edit" | "create";

/** A `list_changes` element. `page_id` carries the target page's id — server-reserved at propose/degrade time
 *  for a create — or null when none is bound; `base_drifted` is the live triage datum. */
export interface ChangeSummary {
  id: string;
  operation: ProposalOperation;
  status: ProposalStatus;
  /** The root `target_path` lives under. A reviewer needs it to read a `base_drifted` row correctly: a proposal
   *  against a root that is not serving reads as drifted, and this is how they see why. */
  root: string;
  target_path: string;
  page_id: string | null;
  base_drifted: boolean;
  author_label: string;
  created_at: string;
  rationale: string;
}

/** `GET /api/v1/changes` — a WRAPPER object (never a bare array), so additive pagination can land later. */
export interface ListChangesResponse {
  proposals: ChangeSummary[];
}

/** `get_change` (and the reject success body) — the summary fields PLUS the stored diff + decision fields. */
export interface ChangeDetail {
  id: string;
  operation: ProposalOperation;
  status: ProposalStatus;
  /** The root `target_path` lives under (see `ChangeSummary.root`). */
  root: string;
  target_path: string;
  page_id: string | null;
  base_hash: string | null;
  base_drifted: boolean;
  author_label: string;
  author_issuer: string;
  author_external_id: string;
  created_at: string;
  rationale: string;
  unified_diff: string;
  approver_issuer: string | null;
  approver_external_id: string | null;
  decision_comment: string | null;
  decided_at: string | null;
  applied_commit: string | null;
  status_reason: string | null;
}

/** `POST …/{id}/approve` 200 — the applied result (the page moved; the diff was committed). */
export interface ApplyResultResponse {
  new_hash: string;
  commit_sha: string | null;
  applied_at: string;
  warnings: string[] | null;
}

/** `POST …/{id}/approve` 409 — an apply hit disk-drift; the proposal is now rebasable. `code` is "conflicted". */
export interface ConflictedResponse {
  code: "conflicted";
  current_hash: string | null;
  current_path: string | null;
}

/** `POST …/{id}/rebase` 200 — the re-pinned base + recomputed diff; `status` is back to "PENDING". */
export interface RebasedResponse {
  new_base_hash: string;
  unified_diff: string;
  status: "PENDING";
}

/** `POST …/{id}/reject` request — an optional reviewer comment (the comment is REJECT-only; approve has no body). */
export interface RejectChangeRequest {
  comment?: string | null;
}
