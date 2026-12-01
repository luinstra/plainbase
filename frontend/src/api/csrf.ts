import type { SessionResponse } from "./types";
import { observeTransportSession, sessionEvidence, sessionIdentity, type SessionObservationReceipt } from "./sessionObservation";

/**
 * The ONE CSRF mechanism every SPA state-mutation shares (A4b). A mutation cannot send `X-CSRF-Token`
 * out of thin air: the token is minted server-side and surfaced by `GET /api/v1/session` as `csrf_token`
 * — the cookie-mode synchronizer token (builtin) OR the stateless double-submit token (proxy). Both modes
 * expose it the same way, so this helper is mode-agnostic.
 *
 * A cached observation includes session identity. A 403 `csrf_failed` can refresh/retry ONCE only while
 * the mutation's authentication lease and refreshed identity still match, and that refresh remains current.
 * `off` mode does NOT register `/session`
 * (it is wired only when builtin or proxy auth is
 * enabled), so the helper maps the resulting non-ok response to a null token; off-mode mutations are unenforced,
 * so the null token is sent as an empty header and the mutation still succeeds.
 */

export const NEUTRAL_VERIFICATION_MESSAGE = "Could not verify sign-in state. Check the action's outcome before trying again.";

interface CsrfSessionData { session: SessionResponse | null; token: string | null }
interface CsrfObservation extends CsrfSessionData { receipt?: SessionObservationReceipt; isCurrent: () => boolean }
let cached: Promise<CsrfObservation> | null = null;
let generation = 0;
let transition: AuthTransition | null = null;
export const authTransitionGeneration = () => generation;

interface AuthTransition { readonly kind: "login" | "logout" }

/** A local refusal, not a network failure, authorization decision or write-conflict response. */
export class MutationSessionChangedError extends Error {
  constructor(message = "Sign-in state changed or is being updated. Check the action's outcome before trying again.",
    readonly observations: readonly SessionObservationReceipt[] = []) { super(message); }
}

/** Invalidate before any login/logout request can change cookies, including an uncertain network outcome. */
export function beginAuthTransition(kind: AuthTransition["kind"]): AuthTransition {
  if (transition !== null) throw new MutationSessionChangedError();
  generation++;
  clearCsrfToken();
  transition = { kind };
  observeTransportSession(null);
  return transition;
}

export function endAuthTransition(owned: AuthTransition): void {
  if (transition !== owned) return;
  generation++;
  clearCsrfToken();
  transition = null;
}

/** Keep the session metadata together with its token; a non-ok session read carries no identity evidence. */
async function fetchCsrfSession(signal?: AbortSignal, checkDeadline?: () => void): Promise<CsrfSessionData & { cacheable: boolean }> {
  checkDeadline?.();
  const response = await fetch("/api/v1/session", { headers: { accept: "application/json" }, signal });
  signal?.throwIfAborted();
  checkDeadline?.();
  if (!response.ok) return { session: null, token: null, cacheable: response.status === 404 };
  const value: unknown = await response.json();
  signal?.throwIfAborted();
  checkDeadline?.();
  // Token transport on the first send is independent of authority to verify identity or replay.
  const token = value !== null && typeof value === "object" && "csrf_token" in value && typeof value.csrf_token === "string" ? value.csrf_token : null;
  const session = sessionEvidence(value);
  return { session, token, cacheable: session !== null };
}

/** Test support for observing cached token transport; production mutations use withCsrf. forceRefresh re-fetches `/session`. */
export async function csrfToken(forceRefresh = false): Promise<string | null> {
  return (await csrfSession(forceRefresh)).token;
}

function csrfSession(forceRefresh = false, signal?: AbortSignal, checkDeadline?: () => void): Promise<CsrfObservation> {
  if (forceRefresh || cached === null) {
    const lease = generation;
    // Only the current cache request may publish, including after JSON-body completion.
    const request: Promise<CsrfObservation> = fetchCsrfSession(signal, checkDeadline).catch(() => ({ session: null, token: null, cacheable: false })).then((observation) => {
      // This callback runs after another promise boundary, so an owned deadline needs a fresh check.
      try { checkDeadline?.(); } catch (error) {
        if (cached === request && generation === lease) cached = null;
        throw error;
      }
      const receipt = cached === request && generation === lease && !signal?.aborted ? observeTransportSession(observation.session) : undefined;
      if (!observation.cacheable && cached === request && generation === lease) cached = null;
      return { ...observation, receipt, isCurrent: () => receipt !== undefined && cached === request && generation === lease };
    });
    cached = request;
  }
  return cached;
}

/** Cache eviction only (also used on Admin mount); it does not represent an identity transition. */
export function clearCsrfToken(): void {
  cached = null;
}

/** Refusal receipts may include older observations; currentness describes only this send's token. */
export interface CsrfSendContext {
  readonly observations: readonly SessionObservationReceipt[];
  readonly tokenObservationCurrent: boolean;
}
type CsrfSend = (headers: Record<string, string>, context: CsrfSendContext) => Promise<Response>;

/**
 * Runs a state-mutating fetch with the cached `X-CSRF-Token` attached, refreshing the token and retrying ONCE
 * when the first attempt is a 403 `csrf_failed` and the original session still matches. [send] receives the
 * header bag to merge into its request; it owns the method/body/url. The non-csrf 403 (a real authz denial) is
 * returned as-is — only `csrf_failed` triggers the refresh-retry.
 */
export async function withCsrf(send: CsrfSend): Promise<Response> {
  return mutation(send, null);
}

/** Only this fixed logout request may use its explicitly owned transition, never an arbitrary mutation. */
export async function logoutWithCsrf(owned: AuthTransition, signal?: AbortSignal, checkDeadline?: () => void,
  beforeSend?: (context: CsrfSendContext) => void): Promise<Response> {
  if (owned.kind !== "logout" || transition !== owned) throw new MutationSessionChangedError();
  return mutation((headers, context) => {
    beforeSend?.(context);
    return fetch("/api/v1/logout", { method: "POST", headers, signal });
  }, owned, signal, checkDeadline);
}

async function mutation(send: CsrfSend, owned: AuthTransition | null, signal?: AbortSignal, checkDeadline?: () => void): Promise<Response> {
  const lease = generation;
  const check = () => {
    signal?.throwIfAborted();
    checkDeadline?.();
    if (generation !== lease || transition !== owned) throw new MutationSessionChangedError();
  };
  check();
  const initial = await csrfSession(false, signal, checkDeadline);
  const observed = initial.session;
  check();
  const first = await send({ "X-CSRF-Token": initial.token ?? "" }, {
    observations: initial.receipt ? [initial.receipt] : [], tokenObservationCurrent: initial.isCurrent(),
  });
  signal?.throwIfAborted();
  checkDeadline?.();
  // Do not relabel an already sent success/ordinary refusal. Existing UI result guards retain authority.
  if (first.status !== 403) return first;
  const failed = await isCsrfFailure(first);
  if (!failed) return first;
  check();
  const refresh = await csrfSession(true, signal, checkDeadline);
  const refreshed = refresh.session;
  check();
  const receipts = [initial.receipt, refresh.receipt].filter((receipt): receipt is SessionObservationReceipt => receipt !== undefined);
  if (!refresh.isCurrent() || !observed || !refreshed) {
    throw new MutationSessionChangedError(NEUTRAL_VERIFICATION_MESSAGE, receipts);
  }
  if (sessionIdentity(observed) !== sessionIdentity(refreshed)) throw new MutationSessionChangedError(undefined, receipts);
  return send({ "X-CSRF-Token": refreshed.csrf_token ?? "" }, {
    observations: receipts, tokenObservationCurrent: refresh.isCurrent(),
  });
}

/** True when a 403 response carries the frozen `csrf_failed` code (a stale token) — NOT a real authz denial. */
async function isCsrfFailure(response: Response): Promise<boolean> {
  try {
    const envelope = (await response.clone().json()) as { error?: { code?: string } };
    return envelope.error?.code === "csrf_failed";
  } catch {
    return false;
  }
}
