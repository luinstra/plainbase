import { useSyncExternalStore } from "react";
import { CancelledError, type QueryClient, useQueryClient } from "@tanstack/react-query";
import { getJson } from "./client";
import { authTransitionGeneration } from "./csrf";
import { observeTransportSession, sessionEvidence, sessionIdentity, sessionKey, subscribeSessionObservations, transportRevision, type SessionObservation, type SessionObservationReceipt } from "./sessionObservation";
import type { SessionResponse } from "./types";

const owners = new WeakMap<QueryClient, AdminReadLifetime>();

/**
 * Epoch retirement closes privileged authority for this QueryClient. Only fresh, current session
 * verification can publish readiness. Refusal receipts allow safe feedback across retirement; they
 * neither prove token freshness nor grant authority (admin.ts checks the lifetime before sending).
 */
class AdminReadLifetime {
  private listeners = new Set<() => void>();
  private unsubscribe?: () => void;
  private pending: { owner: object; epoch: number; transportBoundary: number } | null = null;
  private transportBoundary = 0;
  private uncertain = false;
  private identity: string | null;
  private seenTransport = transportRevision();
  private reads = new WeakMap<object, { epoch: number; generation: number; start: number; own: number }>();
  private snapshot = { epoch: 0, ready: false, uncertain: false, anonymous: false };

  constructor(private client: QueryClient) {
    this.identity = sessionIdentity(this.session());
    this.snapshot.ready = this.verified();
  }

  private session() { return this.client.getQueryData<SessionResponse>(sessionKey); }
  private verified() {
    const session = sessionEvidence(this.session());
    return this.client.getQueryState(sessionKey)?.status === "success" &&
      session?.authenticated === true && (session.auth_mode === "builtin" || session.auth_mode === "proxy");
  }
  private publish(ready: boolean, epoch = this.snapshot.epoch) {
    const evidence = sessionEvidence(this.session());
    const state = this.client.getQueryState(sessionKey);
    // Presentation only: anonymous evidence never grants the authenticated read lifetime.
    const anonymous = !this.pending && !this.uncertain && state?.status === "success" && state.fetchStatus === "idle" &&
      evidence?.authenticated === false && (evidence.auth_mode === "builtin" || evidence.auth_mode === "proxy");
    if (ready === this.snapshot.ready && epoch === this.snapshot.epoch && this.uncertain === this.snapshot.uncertain && anonymous === this.snapshot.anonymous) return;
    this.snapshot = { epoch, ready, uncertain: this.uncertain, anonymous };
    this.listeners.forEach((notify) => notify());
  }
  private retire(observation?: SessionObservation) {
    const before = this.snapshot.epoch;
    // Attribute only this edge, never a nested listener's independent retirement.
    observation?.receipt.retirements.set(this, { before, after: before + 1 });
    this.publish(false, before + 1);
    void this.client.cancelQueries({ queryKey: ["admin"] });
    this.client.removeQueries({ queryKey: ["admin"] });
  }
  private observe = (success = false) => {
    const session = this.session();
    const ticket = session && this.reads.get(session);
    // Cancellation alone cannot fence an already-settling success or a body that ignored its signal.
    if (success && ticket !== undefined && (ticket.epoch !== this.snapshot.epoch || ticket.generation !== authTransitionGeneration())) return;
    const next = sessionIdentity(session);
    const failed = this.client.getQueryState(sessionKey)?.status === "error";
    if (failed || next === null) this.uncertain = true;
    if (next !== this.identity || failed && this.snapshot.ready) {
      this.uncertain = true;
      this.retire();
    }
    this.identity = next;
    if (success && ticket?.epoch === this.snapshot.epoch && ticket.generation === authTransitionGeneration() && next !== null) this.uncertain = false;
    this.publish(!this.pending && !this.uncertain && this.verified());
  };
  private transport = (observation: SessionObservation) => {
    this.seenTransport = observation.revision;
    const next = sessionIdentity(observation.session);
    if (next !== null && next === this.identity) return;
    // A fresh verification after retirement may establish current identity. It cannot reopen a ready old lifetime.
    if (next !== null && observation.verifyingOwner === this && this.uncertain) { this.identity = next; return; }
    this.uncertain = true;
    this.transportBoundary++;
    if (next !== null) this.identity = next;
    this.retire(observation);
    // Initiate synchronously before a mutation awaiting this observation can continue.
    if (observation.verifyingOwner !== this || this.session() !== undefined) void this.client.cancelQueries({ queryKey: sessionKey });
  };

  async read(signal: AbortSignal): Promise<SessionResponse> {
    const ticket = { epoch: this.snapshot.epoch, generation: authTransitionGeneration(), start: transportRevision(), own: 0 };
    const current = () => !signal.aborted && ticket.epoch === this.snapshot.epoch && ticket.generation === authTransitionGeneration();
    let value: SessionResponse | null;
    try { value = sessionEvidence(await getJson<unknown>("/api/v1/session", signal)); }
    catch (error) { if (current()) observeTransportSession(null, this); throw error; }
    if (!current()) throw new CancelledError();
    observeTransportSession(value, this, (revision) => { ticket.own = revision; });
    if (!value) throw new Error("Could not verify sign-in state.");
    if (!current()) throw new CancelledError();
    this.reads.set(value, ticket);
    return value;
  }
  getSnapshot = () => this.snapshot;
  subscribe = (notify: () => void) => {
    this.listeners.add(notify);
    if (!this.unsubscribe) {
      const stopTransport = subscribeSessionObservations(this.transport);
      const stopCache = this.client.getQueryCache().subscribe((event) => {
        if (event.query.queryKey[0] !== "session") return;
        if (event.type === "updated" && event.action.type === "success") this.observe(true);
        else if (event.type === "updated" && event.action.type === "fetch") this.publish(this.snapshot.ready);
        else if (event.type === "removed" || event.type === "updated" && event.action.type === "error") {
          this.uncertain = true;
          this.observe();
        }
      });
      this.unsubscribe = () => { stopTransport(); stopCache(); };
      const session = this.session();
      const ticket = session && this.reads.get(session);
      // Detached reads cover only their own observation: never skip evidence before, during or after the read.
      // Validate before initial identity adoption can retire this exact object's ticket.
      const reconciled = this.client.getQueryState(sessionKey)?.status === "success" && sessionEvidence(session) !== null &&
        ticket?.epoch === this.snapshot.epoch && ticket.generation === authTransitionGeneration() &&
        this.seenTransport === ticket.start && ticket.own === ticket.start + 1 && transportRevision() === ticket.own;
      if (reconciled) {
        this.seenTransport = ticket.own;
        this.identity = sessionIdentity(session);
        this.uncertain = false;
      } else if (this.seenTransport !== transportRevision()) {
        this.uncertain = true;
        this.seenTransport = transportRevision();
        this.retire();
      }
      this.observe(reconciled);
    }
    return () => {
      this.listeners.delete(notify);
      if (this.listeners.size === 0) {
        this.unsubscribe?.(); this.unsubscribe = undefined;
        this.retire();
      }
    };
  };
  prepareVerification = () => {
    this.uncertain = true;
    this.retire();
  };
  begin = () => {
    const owner = {};
    this.pending = { owner, epoch: this.snapshot.epoch + 1, transportBoundary: this.transportBoundary };
    this.uncertain = true;
    this.retire();
    return owner;
  };
  checkpointLogout = (owner: object, epoch: number, observations: readonly SessionObservationReceipt[]) => {
    const pending = this.pending;
    if (!pending || pending.owner !== owner || pending.epoch !== epoch) throw new CancelledError();
    let next = epoch;
    let covered = 0;
    for (const observation of observations) {
      const edge = observation.retirements.get(this);
      if (!edge || edge.after <= next) continue;
      if (edge.before !== next || edge.after !== next + 1) throw new CancelledError();
      next = edge.after; covered++;
    }
    if (next !== this.snapshot.epoch || pending.transportBoundary + covered !== this.transportBoundary) throw new CancelledError();
    // Uncacheable metadata may have an owned receipt even when its token cache is no longer current.
    // This checkpoint attributes pre-send retirement only; it grants no privileged readiness.
    pending.epoch = next;
    pending.transportBoundary = this.transportBoundary;
    return next;
  };
  publishLogout = (owner: object, epoch: number) => {
    const pending = this.pending;
    const query = this.client.getQueryCache().find({ queryKey: sessionKey, exact: true });
    if (!pending || pending.owner !== owner || pending.epoch !== epoch || this.snapshot.epoch !== epoch ||
      pending.transportBoundary !== this.transportBoundary || !query || query.state.fetchStatus !== "idle" ||
      this.seenTransport !== transportRevision()) throw new CancelledError();
    const updates = query.state.dataUpdateCount;
    const boundary = this.transportBoundary;
    const revision = this.seenTransport;
    const anonymous: SessionResponse = { authenticated: false, username: null, csrf_token: null, auth_mode: "builtin" };
    const intended = sessionIdentity(anonymous);
    const expected = epoch + (this.identity === intended ? 0 : 1);
    const data = this.client.setQueryData(sessionKey, anonymous);
    if (this.pending !== pending || pending.owner !== owner || pending.epoch !== epoch || this.snapshot.epoch !== expected ||
      this.transportBoundary !== boundary || this.seenTransport !== revision || transportRevision() !== revision ||
      this.client.getQueryCache().get(query.queryHash) !== query || query.state.dataUpdateCount !== updates + 1 ||
      data === undefined || query.state.data !== data || sessionIdentity(data) !== intended || this.identity !== intended ||
      query.state.status !== "success" || query.state.fetchStatus !== "idle") throw new CancelledError();
    pending.epoch = expected;
    return { epoch: expected, data, updates: updates + 1 };
  };
  finish = (confirmed: boolean, owner: object | undefined) => {
    if (!owner || this.pending?.owner !== owner) return;
    // A superseded refresh cannot confirm a later boundary. Only a fresh query success clears uncertainty.
    if (!confirmed) this.uncertain = true;
    else if (sessionEvidence(this.session())?.authenticated === false && this.pending?.transportBoundary === this.transportBoundary) this.uncertain = false;
    this.pending = null;
    this.observe();
  };
  checkVerification = () => {
    if (this.uncertain || this.client.getQueryState(sessionKey)?.status !== "success") throw new Error("Could not verify sign-in state.");
  };
  checkAuthenticatedVerification = () => {
    this.checkVerification();
    if (!this.verified()) throw new Error("Could not verify signed-in session.");
  };
  canReportRefusal = (epoch: number, observations: readonly SessionObservationReceipt[]) => {
    for (const observation of observations) {
      const boundary = observation.retirements.get(this);
      if (boundary?.before === epoch) epoch = boundary.after;
    }
    return epoch === this.snapshot.epoch;
  };
  check = (epoch: number) => {
    if (!this.snapshot.ready || epoch !== this.snapshot.epoch) throw new CancelledError();
  };
}

function owner(client: QueryClient) {
  let lifetime = owners.get(client);
  if (!lifetime) { lifetime = new AdminReadLifetime(client); owners.set(client, lifetime); }
  return lifetime;
}

export const readSessionForClient = (client: QueryClient, signal: AbortSignal) => owner(client).read(signal);

export function useAdminReadLifetime() {
  const lifetime = owner(useQueryClient());
  const snapshot = useSyncExternalStore(lifetime.subscribe, lifetime.getSnapshot);
  return { lifetime, ...snapshot };
}
