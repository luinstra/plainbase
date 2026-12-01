import type { SessionResponse } from "./types";

export const sessionKey = ["session"] as const;

/** One endpoint's identity evidence, shared by UI verification and mutation-token reads. */
export function sessionEvidence(value: unknown): SessionResponse | null {
  if (value === null || typeof value !== "object") return null;
  const s = value as Partial<SessionResponse>;
  if (typeof s.authenticated !== "boolean" || !["builtin", "proxy", "off"].includes(s.auth_mode ?? "") ||
    !(s.username === null || typeof s.username === "string") || !(s.csrf_token === null || typeof s.csrf_token === "string")) return null;
  if (s.authenticated && s.auth_mode !== "off" && (typeof s.username !== "string" || !s.username.trim())) return null;
  if (!s.authenticated && s.username !== null) return null;
  if (s.authenticated && s.auth_mode === "builtin" && (typeof s.csrf_token !== "string" || !s.csrf_token.trim())) return null;
  return s as SessionResponse;
}

export function sessionIdentity(value: unknown): string | null {
  const s = sessionEvidence(value);
  // Builtin tokens are stable per session; proxy double-submit tokens rotate without replacing identity.
  return s ? JSON.stringify([s.authenticated, s.auth_mode, s.username,
    s.authenticated && s.auth_mode === "builtin" ? s.csrf_token : null]) : null;
}

export interface SessionObservationReceipt {
  // Weak ownership receipts let a local refusal prove exactly which lifetime boundaries it caused.
  readonly retirements: WeakMap<object, { before: number; after: number }>;
}
export interface SessionObservation {
  readonly revision: number;
  readonly session: SessionResponse | null;
  readonly verifyingOwner?: object;
  readonly receipt: SessionObservationReceipt;
}

let revision = 0;
const listeners = new Set<(observation: SessionObservation) => void>();
export const transportRevision = () => revision;
export function observeTransportSession(session: SessionResponse | null, verifyingOwner?: object, onRevision?: (revision: number) => void): SessionObservationReceipt {
  const receipt = { retirements: new WeakMap<object, { before: number; after: number }>() };
  const observation = { revision: ++revision, session, verifyingOwner, receipt };
  // Capture this observation before a synchronous listener can emit another one.
  onRevision?.(observation.revision);
  listeners.forEach((listener) => listener(observation));
  return receipt;
}
export function subscribeSessionObservations(listener: (observation: SessionObservation) => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
