import { MutationSessionChangedError, withCsrf } from "./csrf";
import type {
  AmbiguousCandidate,
  BodyTooLargeEnvelope,
  CreatePageRequest,
  CreatedResponse,
  DegradedToProposalResponse,
  ErrorEnvelope,
  PageExistsEnvelope,
  PreviewResponse,
  UnsupportedEditEnvelope,
  WriteConflictEnvelope,
  WrittenButUnindexedResponse,
  WrittenResponse,
} from "./types";

/** A non-2xx API answer, carrying the frozen error-envelope code (§A4). */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    /**
     * The 409 `ambiguous_page_id` candidate roots, empty for every other error. Carried on the error
     * because the MESSAGE promises them ("retry against one of the candidate roots below") and a view that
     * only has the message renders a remedy pointing at nothing.
     */
    readonly candidates: AmbiguousCandidate[] = [],
  ) {
    super(message);
    this.name = "ApiError";
  }

  get isNotFound(): boolean {
    return this.status === 404;
  }
}

/** A transient/session read failure must not discard an already mounted editor or discussion draft. */
export function isRetriableReadFailure(error: unknown): boolean {
  return !(error instanceof ApiError) || error.status === 401 || error.status === 403 || error.status === 408 || error.status === 429 || error.status >= 500;
}

/**
 * The id-addressed endpoint prefix, and the ONE place a page id is spliced into a request URL
 * (the sub-resources - `/html`, `/history`, `/diff` - append to it). The id is
 * `encodeURIComponent`'d for the same transport reason `root` always was, and it is not theoretical:
 * an id reaches these calls from AUTHORED markdown (a `/p/...` href the Shell intercepts, parsed by
 * lib/permalink.ts), so a raw splice lets `..%5C..%5Capi%5Cv1%5Cadmin%5Ctokens` survive the parse whole
 * and be normalized by WHATWG into a credentialed same-origin GET at a path the author chose. Every
 * read here is pure and nothing renders the body, so the primitive has no victim today - encoding it
 * costs one call and removes the primitive.
 */
export function pageEndpoint(id: string): string {
  return `/api/v1/pages/${encodeURIComponent(id)}`;
}

export async function getJson<T>(url: string, signal?: AbortSignal): Promise<T> {
  const response = await fetch(url, { headers: { accept: "application/json" }, signal });
  if (!response.ok) throw await apiError(response);
  return response.json() as Promise<T>;
}

/** Reads a guarded raw source response without changing its bytes or caching it between visits. */
export async function getText(url: string, signal?: AbortSignal): Promise<string> {
  const response = await fetch(url, {
    cache: "no-store",
    headers: { accept: "application/octet-stream" },
    signal,
  });
  if (!response.ok) throw await apiError(response);
  return new TextDecoder("utf-8", { ignoreBOM: true }).decode(await response.arrayBuffer());
}

/**
 * Safely parses a JSON body, returning `null` on a thrown/invalid body (e.g. a proxy's HTML error page).
 * Parses a `clone()` so the ORIGINAL body stream stays unconsumed — a caller that falls back to
 * `apiError(response)` can then re-read the real body for a better message (a proxy's JSON error
 * envelope), instead of hitting an already-locked stream.
 */
async function parseJson<T>(response: Response): Promise<T | null> {
  try {
    return (await response.clone().json()) as T;
  } catch {
    return null;
  }
}

/** Parses a non-2xx body as the frozen `ErrorEnvelope`, falling back to a status-derived message. */
export async function apiError(response: Response): Promise<ApiError> {
  let code = "unknown_error";
  let message = `Request failed with status ${response.status}`;
  let candidates: AmbiguousCandidate[] = [];
  try {
    const envelope = (await response.json()) as ErrorEnvelope;
    if (typeof envelope?.error?.code === "string") code = envelope.error.code;
    if (typeof envelope?.error?.message === "string") message = envelope.error.message;
    candidates = asCandidates(envelope?.error?.candidates);
  } catch {
    // non-envelope body (proxy error page etc.) — keep the status-derived message
  }
  return new ApiError(response.status, code, message, candidates);
}

/** Coerces the optional `candidates` array, dropping malformed root and URL entries. */
function asCandidates(value: unknown): AmbiguousCandidate[] {
  if (!Array.isArray(value)) return [];
  return value.filter((entry): entry is AmbiguousCandidate => typeof entry === "object" && entry !== null &&
    typeof (entry as AmbiguousCandidate).root === "string" &&
    ((entry as AmbiguousCandidate).url === null || typeof (entry as AmbiguousCandidate).url === "string"));
}

/**
 * The PB-WRITE-1 save outcome the editor switches on (D-5). A 409/422/413 is NOT thrown — it is a
 * first-class result so the conflict UX is exhaustive over the frozen `reason`/`code` discriminators;
 * only the generic families (404/415/503/unknown) reach `error`. The buffer is NEVER discarded by the
 * client on any of these — the editor decides.
 */
export type SaveResult =
  | { kind: "saved"; written: WrittenResponse | WrittenButUnindexedResponse }
  | { kind: "degraded"; proposalId: string; status: string; unifiedDiff: string }
  | { kind: "conflict"; conflict: WriteConflictEnvelope["error"] }
  | { kind: "unsupported"; unsupported: UnsupportedEditEnvelope["error"] }
  | { kind: "too-large"; maxBytes: number }
  | { kind: "error"; error: ApiError };

/**
 * Saves the FULL document buffer verbatim (W6 / D-4): the body is the EXACT bytes as `text/markdown`,
 * `baseHash` rides the `If-Match` strong ETag `"sha256:<hex>"` (echoed from the GET's `content_hash`,
 * never re-derived). The 200 carries the next CAS token; the typed conflict/refusal results drive the
 * editor's UX without losing the buffer. A logged-in (cookie/proxy-Human) save is CSRF-enforced server-side,
 * so the `X-CSRF-Token` rides along via [withCsrf] (refresh-and-retry-once on a stale-token 403).
 *
 * [root] is REQUIRED and has no default. A default would be the optimistic value, and the optimistic
 * value on a WRITE is "whatever root the server picks", which is either the wrong disk or a 409. It
 * sits second so the two identity arguments stay together - and be explicit about what the compiler
 * will NOT catch: `root`, `body` and `baseHash` are all `string`, so any permutation type-checks.
 * Asserting the request URL and the `if-match` header TOGETHER is the only thing that catches a swap.
 */
export async function putPageRaw(id: string, root: string, body: string, baseHash: string): Promise<SaveResult> {
  let response: Response;
  try {
    response = await withCsrf((csrfHeaders) =>
      fetch(`${pageEndpoint(id)}?root=${encodeURIComponent(root)}`, {
        method: "PUT",
        headers: { "content-type": "text/markdown", "if-match": `"${baseHash}"`, ...csrfHeaders },
        body,
      }),
    );
  } catch (error) {
    // Transport failures and local MutationSessionChangedError refusals use the editor's explicit error/retry surface.
    return { kind: "error", error: mutationError(error) };
  }
  // A non-JSON body on ANY typed status (e.g. a reverse proxy's HTML 413/200) degrades to the generic
  // error family the editor retries — never an uncaught SyntaxError that freezes "Saving…".
  if (response.ok) {
    // P5: a 202 `DegradedToProposalResponse` is `ok` too — an agent COMMIT write that fell outside
    // `agentDirectCommit.globs` was filed as a proposal, NOT applied. It MUST be a distinct `degraded`
    // result, never `saved` (which would advance the saved baseline + show "Saved" for an un-applied write).
    // The browser SPA is Human/cookie-auth so this is unreachable today, but the type's contract demands the
    // handler. Detect it by status 202 OR the body's `degraded` discriminator (the type's own MUST-check).
    const body = await parseJson<DegradedToProposalResponse | WrittenResponse | WrittenButUnindexedResponse>(response);
    // A valid 2xx write body is always a JSON OBJECT. A truthy-but-non-object body (a proxy's primitive string/number)
    // is malformed → the generic error family, NEVER a thrown `"degraded" in body` TypeError or a mis-`saved`. The
    // object guard MUST precede the `in` check (a primitive on the right of `in` throws).
    if (typeof body !== "object" || body === null) return { kind: "error", error: await apiError(response) };
    if (response.status === 202 || "degraded" in body) {
      const degraded = body as DegradedToProposalResponse;
      return { kind: "degraded", proposalId: degraded.proposal_id, status: degraded.status, unifiedDiff: degraded.unified_diff };
    }
    return { kind: "saved", written: body as WrittenResponse | WrittenButUnindexedResponse };
  }
  if (response.status === 409) {
    const envelope = await parseJson<WriteConflictEnvelope>(response);
    return envelope ? { kind: "conflict", conflict: envelope.error } : { kind: "error", error: await apiError(response) };
  }
  if (response.status === 422) {
    const envelope = await parseJson<UnsupportedEditEnvelope>(response);
    return envelope ? { kind: "unsupported", unsupported: envelope.error } : { kind: "error", error: await apiError(response) };
  }
  if (response.status === 413) {
    const envelope = await parseJson<BodyTooLargeEnvelope>(response);
    return envelope ? { kind: "too-large", maxBytes: envelope.error.max_bytes } : { kind: "error", error: await apiError(response) };
  }
  return { kind: "error", error: await apiError(response) };
}

/** The new-page create outcome — a 201 with the server `id`+`url`, or the create-collision families. */
export type CreateResult =
  | { kind: "created"; created: CreatedResponse }
  | { kind: "degraded"; proposalId: string; status: string; unifiedDiff: string }
  | { kind: "exists"; exists: PageExistsEnvelope["error"] }
  | { kind: "error"; error: ApiError };

/**
 * Creates a page (W6 / D-2): a JSON request; the server mints the id, derives the path/slug, and the
 * 201 returns the minted `id` + the server-authoritative canonical `url` (the client navigates straight
 * to it — no tree re-resolve, no client slug derivation). A 409 `page_exists`/`slug_conflict` carries
 * the attempted `path`. A logged-in create is CSRF-enforced server-side, so the `X-CSRF-Token` rides along
 * via [withCsrf] (refresh-and-retry-once on a stale-token 403).
 */
export async function createPage(request: CreatePageRequest): Promise<CreateResult> {
  let response: Response;
  try {
    response = await withCsrf((csrfHeaders) =>
      fetch("/api/v1/pages", {
        method: "POST",
        headers: { "content-type": "application/json", ...csrfHeaders },
        body: JSON.stringify(request),
      }),
    );
  } catch (error) {
    return { kind: "error", error: mutationError(error) };
  }
  if (response.ok) {
    // P5: a 202 `DegradedToProposalResponse` is `ok` too — an agent CREATE that fell outside
    // `agentDirectCommit.globs` was filed as a proposal, NOT applied. It MUST be a distinct `degraded`
    // result, never `created` (which would navigate to a page that doesn't exist on disk yet). The browser
    // SPA is Human/cookie-auth so this is unreachable today, but the contract demands the handler (same
    // rationale `putPageRaw` documents). Detect it by status 202 OR the body's `degraded` discriminator.
    const body = await parseJson<DegradedToProposalResponse | CreatedResponse>(response);
    // A valid 2xx create body is always a JSON OBJECT; a truthy-but-non-object body (a proxy primitive) is
    // malformed → the generic error family, never a thrown `"degraded" in body` TypeError. Object guard FIRST.
    if (typeof body !== "object" || body === null) return { kind: "error", error: await apiError(response) };
    if (response.status === 202 || "degraded" in body) {
      const degraded = body as DegradedToProposalResponse;
      return { kind: "degraded", proposalId: degraded.proposal_id, status: degraded.status, unifiedDiff: degraded.unified_diff };
    }
    return { kind: "created", created: body as CreatedResponse };
  }
  if (response.status === 409) {
    const envelope = await parseJson<PageExistsEnvelope>(response);
    return envelope ? { kind: "exists", exists: envelope.error } : { kind: "error", error: await apiError(response) };
  }
  return { kind: "error", error: await apiError(response) };
}

/** A `fetch` that never reached the server (offline/timeout) — modeled as a transient 503 so the UX says "retry". */
function networkError(): ApiError {
  return new ApiError(503, "network_error", "Couldn't reach the server — check your connection and retry.");
}

function mutationError(error: unknown): ApiError {
  return error instanceof MutationSessionChangedError ? new ApiError(0, "session_changed", error.message) : networkError();
}

/**
 * Renders a Markdown buffer to HTML server-side (`POST /api/v1/preview`, NON-CONTRACTUAL): the RAW
 * `text/markdown` body is the buffer; the optional `path` is the relative-link resolution base and `root`
 * is WHICH root's link space to resolve against (multi-root: `[[other page]]` in an extra root must resolve
 * against that root's pages, not the primary root's, or the preview quietly lies about where a link goes). The `html`
 * is best-effort presentation (rendered via `<Prose>`), never a byte-equal claim.
 */
export async function previewRaw(body: string, path?: string, root?: string, signal?: AbortSignal): Promise<PreviewResponse> {
  const query = new URLSearchParams();
  if (path) query.set("path", path);
  if (root) query.set("root", root);
  const suffix = query.toString();
  const url = suffix ? `/api/v1/preview?${suffix}` : "/api/v1/preview";
  const response = await fetch(url, { method: "POST", headers: { "content-type": "text/markdown" }, body, signal });
  if (!response.ok) throw await apiError(response);
  return response.json() as Promise<PreviewResponse>;
}
