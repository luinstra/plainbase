import { ApiError, getJson } from "./client";
import { MutationSessionChangedError, NEUTRAL_VERIFICATION_MESSAGE, withCsrf } from "./csrf";
import type { SessionObservationReceipt } from "./sessionObservation";
import type {
  AuditListResponse,
  CreatedTokenResponse,
  ErrorEnvelope,
  RoleListResponse,
  TokenListResponse,
  UserListResponse,
} from "./types";

/**
 * Admin reads use getJson. Mutations share withCsrf's cached identity-bearing session observations,
 * pre-send admission/currentness checks, and one identity-gated csrf_failed refresh/retry.
 * Builtin synchronizer and proxy double-submit tokens follow the same observation checks.
 */

export async function listTokens(signal?: AbortSignal): Promise<TokenListResponse> {
  return getJson<TokenListResponse>("/api/v1/admin/tokens", signal);
}

export type AdminAdmission = (observations: readonly SessionObservationReceipt[]) => void;

export async function mintToken(label: string, mode: string, admit: AdminAdmission): Promise<CreatedTokenResponse> {
  return mutate<CreatedTokenResponse>("/api/v1/admin/tokens", admit, { label, mode });
}

export async function revokeToken(id: string, admit: AdminAdmission): Promise<void> {
  await mutateNoContent(`/api/v1/admin/tokens/${encodeURIComponent(id)}/revoke`, admit);
}

export async function listAudit(limit = 100, signal?: AbortSignal): Promise<AuditListResponse> {
  return getJson<AuditListResponse>(`/api/v1/admin/audit?limit=${limit}`, signal);
}

export async function listRoles(signal?: AbortSignal): Promise<RoleListResponse> {
  return getJson<RoleListResponse>("/api/v1/admin/roles", signal);
}

export async function grantRole(issuer: string, externalId: string, role: string, admit: AdminAdmission): Promise<void> {
  await mutateNoContent("/api/v1/admin/roles", admit, { issuer, external_id: externalId, role });
}

export async function listUsers(signal?: AbortSignal): Promise<UserListResponse> {
  return getJson<UserListResponse>("/api/v1/admin/users", signal);
}

/** A JSON mutation with the shared CSRF header; returns the parsed body. Throws [ApiError] on a non-2xx (incl. 403). */
async function mutate<T>(url: string, admit: AdminAdmission, body?: unknown): Promise<T> {
  admit([]);
  const response = await withCsrf((csrfHeaders, { observations, tokenObservationCurrent }) => {
    if (!tokenObservationCurrent) throw new MutationSessionChangedError(NEUTRAL_VERIFICATION_MESSAGE, observations);
    admit(observations);
    return fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json", ...csrfHeaders },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  });
  if (!response.ok) throw await apiError(response);
  return response.json() as Promise<T>;
}

/** A mutation expecting 204 No Content; throws [ApiError] on a non-2xx. */
async function mutateNoContent(url: string, admit: AdminAdmission, body?: unknown): Promise<void> {
  admit([]);
  const response = await withCsrf((csrfHeaders, { observations, tokenObservationCurrent }) => {
    if (!tokenObservationCurrent) throw new MutationSessionChangedError(NEUTRAL_VERIFICATION_MESSAGE, observations);
    admit(observations);
    return fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json", ...csrfHeaders },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  });
  if (!response.ok) throw await apiError(response);
}

async function apiError(response: Response): Promise<ApiError> {
  let code = "unknown_error";
  let message = `Request failed with status ${response.status}`;
  try {
    const envelope = (await response.json()) as ErrorEnvelope;
    code = envelope.error.code;
    message = envelope.error.message;
  } catch {
    // non-envelope body — keep the status-derived message
  }
  return new ApiError(response.status, code, message);
}
