import type { FetchStatus, Query, QueryStatus } from "@tanstack/react-query";
import { sessionEvidence } from "../api/sessionObservation";

export type ContentRead = { query: Query; promise: Promise<unknown> | undefined; updates: number };
export type AnonymousPublication = { epoch: number; generation: number; data: unknown; updates: number };
/** Admin-read lifetime, auth transition generation and session query state, read together by the caller. */
export type SessionSnapshot = {
  epoch: number;
  uncertain: boolean;
  generation: number;
  data: unknown;
  updates?: number;
  status?: QueryStatus;
  fetchStatus?: FetchStatus;
};

export function ownsPublication(publication: AnonymousPublication, snapshot: SessionSnapshot, settled = false) {
  const evidence = sessionEvidence(snapshot.data);
  return snapshot.epoch === publication.epoch && snapshot.generation === publication.generation &&
    snapshot.data === publication.data && snapshot.updates === publication.updates && snapshot.status === "success" && snapshot.fetchStatus === "idle" &&
    evidence?.authenticated === false && evidence.auth_mode === "builtin" && (!settled || !snapshot.uncertain);
}

export function ownsVerification(operation: { generation: number; kind: string; publication?: AnonymousPublication; verification?: { epoch: number; generation: number } },
  snapshot: SessionSnapshot) {
  return operation.generation === snapshot.generation && (!operation.publication || ownsPublication(operation.publication, snapshot, operation.kind === "content")) &&
    (!operation.verification || operation.verification.epoch === snapshot.epoch && operation.verification.generation === snapshot.generation);
}

export function failedReadCurrent(read: Omit<ContentRead, "updates"> | undefined, failureDataUpdates: number | undefined) {
  // TanStack clears settled promises; the success counter fences later publications too.
  return read !== undefined && read.promise !== undefined &&
    (read.query.promise === read.promise || read.query.promise === undefined && read.query.state.dataUpdateCount === failureDataUpdates);
}

export function readApplicable(read: ContentRead, cached: Query | undefined) {
  const { query } = read;
  // TanStack clears only its current settled retryer; cancellation may expose that promise or undefined.
  return cached === query && query.isActive() &&
    query.state.fetchStatus === "idle" && query.state.dataUpdateCount === read.updates &&
    (query.promise === undefined || query.promise === read.promise);
}

/** The `.live` getters can cancel an expired operation, so each thunk runs only when every earlier term is false. */
export function contentRetryBlocked(state: { verifying: boolean; fetching: boolean; contentPending: boolean },
  liveContent: () => boolean, liveVerification: () => boolean, recoveryOwned: () => boolean) {
  return state.verifying || state.fetching || state.contentPending || liveContent() || liveVerification() || !recoveryOwned();
}
