import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { grantRole, mintToken, revokeToken } from "../api/admin";
import { createPage, putPageRaw } from "../api/client";
import { authTransitionGeneration, beginAuthTransition, clearCsrfToken, csrfToken, endAuthTransition, logoutWithCsrf, MutationSessionChangedError, withCsrf } from "../api/csrf";
import { addDiscussionComment, resolveDiscussion } from "../api/discussions";
import { approveChange, rebaseChange, rejectChange } from "../api/proposals";
import { sessionQuery } from "../api/queries";
import type { SessionResponse } from "../api/types";
import { subscribeSessionObservations } from "../api/sessionObservation";
import { AuthControls } from "../components/AuthControls";

const a: SessionResponse = { authenticated: true, auth_mode: "builtin", username: "A", csrf_token: "A-token" };
const b: SessionResponse = { ...a, username: "B", csrf_token: "B-token" };
const out: SessionResponse = { ...a, authenticated: false, username: null, csrf_token: null };
const failed = () => Response.json({ error: { code: "csrf_failed", message: "stale" } }, { status: 403 });
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((done) => { resolve = done; }); return { promise, resolve }; }
// These direct API controls exercise generic transport independently of mounted Admin ownership.
const allowTransportAdmission = () => {};
// Observe refusals immediately, including API callers whose contract returns a typed error instead of rejecting.
const outcome = <T,>(promise: Promise<T>) => promise.then((value) => value, (error: unknown) => error);
afterEach(() => { vi.unstubAllGlobals(); clearCsrfToken(); });

it.each(["503", "network", "json", "identity"])("a new explicit action recovers after both CSRF observations fail: %s", async (failure) => {
  let healthy = false;
  const events: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async () => {
    events.push("session");
    if (healthy) return Response.json(a);
    if (failure === "network") throw new TypeError("offline");
    if (failure === "json") return new Response("{", { status: 200 });
    return failure === "503" ? new Response(null, { status: 503 }) : Response.json({ csrf_token: "unverified" });
  }));
  const send = vi.fn(async (headers: Record<string, string>) => {
    events.push(`send:${headers["X-CSRF-Token"]}`);
    return healthy ? new Response(null, { status: 204 }) : failed();
  });
  expect(await outcome(withCsrf(send))).toBeInstanceOf(MutationSessionChangedError);
  expect(events.filter((event) => event === "session")).toHaveLength(2);
  expect(send).toHaveBeenCalledTimes(1);
  healthy = true; events.length = 0;
  expect((await withCsrf(send)).status).toBe(204);
  expect(events).toEqual(["session", "send:A-token"]);
  expect(send).toHaveBeenCalledTimes(2);
});

it("reuses the expected auth-off 404 observation", async () => {
  const read = vi.fn(async () => new Response(null, { status: 404 }));
  vi.stubGlobal("fetch", read);
  const send = vi.fn(async () => new Response(null, { status: 204 }));
  await withCsrf(send); await withCsrf(send);
  expect(read).toHaveBeenCalledTimes(1);
  expect(send.mock.calls).toHaveLength(2);
});

it.each(["response", "body"])("a superseded failed %s cannot evict the newer current token", async (stage) => {
  const held = deferred<Response>(); const body = deferred<unknown>();
  let reads = 0;
  const bad = Response.json({}); vi.spyOn(bad, "json").mockReturnValue(body.promise);
  vi.stubGlobal("fetch", vi.fn(async () => ++reads === 1 ? stage === "response" ? held.promise : bad : Response.json(b)));
  const old = csrfToken();
  try {
    await Promise.resolve();
    expect(await csrfToken(true)).toBe("B-token");
  } finally {
    held.resolve(new Response(null, { status: 503 })); body.resolve({});
    await old;
  }
  expect(await csrfToken()).toBe("B-token");
  expect(reads).toBe(2);
  await withCsrf(async (_headers, context) => {
    expect(context.tokenObservationCurrent).toBe(true);
    return new Response(null, { status: 204 });
  });
});

it.each([false, true])("an expired owned publisher leaves no rejected cache and preserves a newer read: %s", async (replace) => {
  const body = deferred<SessionResponse>(); const parsing = deferred<void>(); let reads = 0; let expired = false;
  let newer: Promise<string | null> | undefined;
  vi.stubGlobal("fetch", vi.fn(async () => {
    if (++reads > 1) return Response.json(b);
    const response = Response.json(a);
    vi.spyOn(response, "json").mockImplementation(() => { parsing.resolve(); return body.promise; }); return response;
  }));
  const owned = beginAuthTransition("logout");
  const old = outcome(logoutWithCsrf(owned, undefined, () => {
    if (expired) throw new DOMException("expired", "AbortError");
  }));
  try {
    await parsing.promise;
    body.resolve(a);
    queueMicrotask(() => { expired = true; if (replace) newer = csrfToken(true); });
    expect(await old).toBeInstanceOf(DOMException);
    if (newer) expect(await newer).toBe("B-token");
    expect(await csrfToken()).toBe("B-token");
    expect(reads).toBe(2);
  } finally {
    body.resolve(a); await old; if (newer) await outcome(newer);
    endAuthTransition(owned);
  }
});

function account(initial: SessionResponse = a) {
  let current = initial;
  let sessionReads = 0;
  const mutations: { url: string; token: string | null }[] = [];
  let session: (read: number) => Promise<Response> = async () => Response.json(current);
  let mutation: (url: string) => Promise<Response> = async () => new Response(null, { status: 204 });
  let login: () => Promise<Response> = async () => { current = b; return Response.json({}); };
  let logout: () => Promise<Response> = async () => { current = out; return new Response(null, { status: 204 }); };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/session")) return session(++sessionReads);
    if (url.endsWith("/login")) return login();
    if (url.endsWith("/logout")) return logout();
    mutations.push({ url, token: new Headers(init?.headers).get("X-CSRF-Token") });
    return mutation(url);
  }));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
  client.setQueryData(sessionQuery.queryKey, initial);
  const view = render(<QueryClientProvider client={client}><AuthControls /></QueryClientProvider>);
  return { view, mutations, client, get reads() { return sessionReads; }, get current() { return current; },
    setSession: (fn: typeof session) => { session = fn; }, setMutation: (fn: typeof mutation) => { mutation = fn; },
    setLogout: (fn: typeof logout) => { logout = fn; }, setLogin: (fn: typeof login) => { login = fn; },
    switchExternally: (value: SessionResponse) => { current = value; },
    async switchToB() {
      fireEvent.click(view.getByRole("button", { name: "Sign out" }));
      fireEvent.change(await view.findByLabelText("Username"), { target: { value: "B" } });
      fireEvent.change(view.getByLabelText("Password"), { target: { value: "password" } });
      fireEvent.submit(view.getByRole("form", { name: "Sign in" }));
      await waitFor(() => expect(client.getQueryData(sessionQuery.queryKey)).toEqual(b));
      await view.findByText("Signed in.");
      await waitFor(() => expect(view.getByRole("button", { name: "Sign out" })).toHaveProperty("disabled", false));
    },
  };
}

it.each(["initial token response", "initial token body", "refreshed token response", "refreshed token body"])("fences a mutation across a transition during its %s await", async (delay) => {
  const fixture = account();
  const held = deferred<Response>(); const body = deferred<SessionResponse>();
  let blocked = false;
  fixture.setSession(async (read) => {
    if (read === (delay.startsWith("refreshed") ? 2 : 1)) {
      blocked = true;
      if (delay.endsWith("body")) {
        const response = Response.json(a);
        vi.spyOn(response, "json").mockReturnValue(body.promise);
        return response;
      }
      return held.promise;
    }
    return Response.json(fixture.current);
  });
  fixture.setMutation(async () => failed());
  const pending = outcome(grantRole("builtin", "subject", "editor", allowTransportAdmission));
  await waitFor(() => expect(blocked).toBe(true));
  const before = fixture.mutations.length;
  await fixture.switchToB();
  await act(async () => { held.resolve(Response.json(a)); body.resolve(a); });
  expect(await pending).toBeInstanceOf(MutationSessionChangedError);
  expect(fixture.mutations).toHaveLength(before);
});

it("a late old token fetch cannot replace the new session's cached observation", async () => {
  const fixture = account();
  const old = deferred<Response>();
  fixture.setSession(async (read) => read === 1 ? old.promise : Response.json(fixture.current));
  const pending = outcome(grantRole("builtin", "old-action", "viewer", allowTransportAdmission));
  await waitFor(() => expect(fixture.reads).toBe(1));
  await fixture.switchToB();
  fixture.setSession(async () => Response.json(b));
  await grantRole("builtin", "new-action", "viewer", allowTransportAdmission);
  await act(async () => old.resolve(Response.json(a)));
  expect(await pending).toBeInstanceOf(MutationSessionChangedError);
  await grantRole("builtin", "new-action-two", "viewer", allowTransportAdmission);
  expect(fixture.mutations.map((call) => call.token)).toEqual(["B-token", "B-token"]);
});

it.each(["login", "logout"])("refuses new ordinary mutations while %s is pending and allows a fresh one afterward", async (kind) => {
  const fixture = account(kind === "login" ? out : a);
  const held = deferred<Response>();
  if (kind === "login") {
    fixture.setLogin(() => held.promise);
    fireEvent.change(fixture.view.getByLabelText("Username"), { target: { value: "B" } });
    fireEvent.change(fixture.view.getByLabelText("Password"), { target: { value: "password" } });
    fireEvent.submit(fixture.view.getByRole("form", { name: "Sign in" }));
  } else {
    fixture.setLogout(() => held.promise);
    fireEvent.click(fixture.view.getByRole("button", { name: "Sign out" }));
  }
  try {
    if (kind === "logout") await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url).endsWith("/logout"))).toBe(true));
    const result = await outcome(grantRole("builtin", "not-now", "admin", allowTransportAdmission));
    expect(result).toBeInstanceOf(MutationSessionChangedError);
    expect(fixture.mutations).toHaveLength(0);
  } finally {
    await act(async () => {
      fixture.switchExternally(kind === "login" ? b : out);
      held.resolve(kind === "login" ? Response.json({}) : new Response(null, { status: 204 }));
    });
    await waitFor(() => expect(fixture.view.getByRole("button", { name: kind === "login" ? "Sign out" : "Sign in" })).toHaveProperty("disabled", false));
  }
  await grantRole("builtin", "fresh-action", "viewer", allowTransportAdmission);
  expect(fixture.mutations).toHaveLength(1);
});

it.each(["login", "logout"])("invalidates old work and releases the fence after an uncertain %s failure", async (kind) => {
  const fixture = account(kind === "login" ? out : a);
  const held = deferred<Response>();
  fixture.setSession(async (read) => read === 1 ? held.promise : Response.json(a));
  const old = outcome(grantRole("builtin", "old-action", "viewer", allowTransportAdmission));
  await waitFor(() => expect(fixture.reads).toBe(1));
  if (kind === "login") {
    fixture.setLogin(async () => { throw new TypeError("connection lost"); });
    fireEvent.change(fixture.view.getByLabelText("Username"), { target: { value: "B" } });
    fireEvent.change(fixture.view.getByLabelText("Password"), { target: { value: "password" } });
    fireEvent.submit(fixture.view.getByRole("form", { name: "Sign in" }));
  } else {
    fixture.setLogout(async () => { throw new TypeError("connection lost"); });
    fireEvent.click(fixture.view.getByRole("button", { name: "Sign out" }));
  }
  await fixture.view.findByText(/could not be confirmed/);
  await act(async () => held.resolve(Response.json(a)));
  expect(await old).toBeInstanceOf(MutationSessionChangedError);
  expect(fixture.mutations).toHaveLength(0);
  await grantRole("builtin", "fresh-action", "viewer", allowTransportAdmission);
  expect(fixture.mutations).toHaveLength(1);
});

it.each([
  { ...b }, { ...a, authenticated: false, username: null, csrf_token: null },
  { ...a, auth_mode: "proxy" }, { ...a, csrf_token: "new-builtin-session-same-user" },
])("refuses refreshed external identity/session mismatch without any local transition: %j", async (refreshed) => {
  const fixture = account();
  await csrfToken();
  fixture.switchExternally(refreshed);
  fixture.setMutation(async () => failed());
  expect(await outcome(grantRole("builtin", "subject", "editor", allowTransportAdmission))).toMatchObject({ message: "Sign-in state changed or is being updated. Check the action's outcome before trying again." });
  expect(fixture.mutations).toHaveLength(1);
});

it.each(["builtin", "proxy"])("allows one verified same-session %s retry and cache eviction alone does not invalidate work", async (mode) => {
  const fixture = account();
  fixture.setSession(async (read) => Response.json({ ...a, auth_mode: mode, csrf_token: mode === "proxy" && read > 1 ? "rotated" : "A-token" }));
  fixture.setMutation(async () => {
    clearCsrfToken(); // Admin mount is cache eviction, not an auth transition.
    return fixture.mutations.length === 1 ? failed() : new Response(null, { status: 204 });
  });
  await grantRole("builtin", "subject", "viewer", allowTransportAdmission);
  expect(fixture.mutations.map((call) => call.token)).toEqual(["A-token", mode === "proxy" ? "rotated" : "A-token"]);
});

it.each(["response", "body"])("refuses an ordinary retry after its forced-refresh %s is superseded by another real save", async (delay) => {
  const proxyA: SessionResponse = { ...a, auth_mode: "proxy" };
  const proxyB: SessionResponse = { ...b, auth_mode: "proxy" };
  const rotatedA = { ...proxyA, csrf_token: "A-rotated" };
  const fixture = account(proxyA);
  const generation = authTransitionGeneration();
  const first = deferred<Response>(); const second = deferred<Response>();
  const held = deferred<Response>(); const body = deferred<SessionResponse>();
  const pending: Promise<unknown>[] = [];
  const published: (SessionResponse | null)[] = [];
  const unsubscribe = subscribeSessionObservations(({ session }) => published.push(session));
  const firstUrl = "/api/v1/pages/first-save?root=docs";
  const secondUrl = "/api/v1/pages/second-save?root=docs";
  let blocked = false;
  fixture.setSession(async (read) => {
    if (read !== 2) return Response.json(fixture.current);
    if (delay === "response") { blocked = true; return held.promise; }
    const response = Response.json(rotatedA);
    vi.spyOn(response, "json").mockImplementation(() => { blocked = true; return body.promise; });
    return response;
  });
  fixture.setMutation(async (url) => {
    if (fixture.mutations.filter((call) => call.url === url).length === 1) {
      if (url === firstUrl) return first.promise;
      if (url === secondUrl) return second.promise;
    }
    return Response.json({ content_hash: "sha256:saved", commit: null });
  });
  try {
    expect(await csrfToken()).toBe("A-token");
    const older = outcome(putPageRaw("first-save", "docs", "first draft", "hash")); pending.push(older);
    const newer = outcome(putPageRaw("second-save", "docs", "second draft", "hash")); pending.push(newer);
    await waitFor(() => expect(fixture.mutations).toEqual([
      { url: firstUrl, token: "A-token" }, { url: secondUrl, token: "A-token" },
    ]));
    first.resolve(failed());
    await waitFor(() => expect(blocked).toBe(true));
    fixture.switchExternally(proxyB);
    second.resolve(failed());
    expect(await newer).toMatchObject({ kind: "error", error: { code: "session_changed" } });
    expect(fixture.reads).toBe(3);
    expect(await csrfToken()).toBe("B-token");
    held.resolve(Response.json(rotatedA)); body.resolve(rotatedA);
    const result = await older;
    // Dispatch is the invariant: a valid write response must not conceal a forbidden replay.
    expect(fixture.mutations).toEqual([
      { url: firstUrl, token: "A-token" }, { url: secondUrl, token: "A-token" },
    ]);
    expect(result).toMatchObject({ kind: "error", error: { code: "session_changed" } });
    expect(authTransitionGeneration()).toBe(generation);
    expect(published).toEqual([proxyA, proxyB]);
    expect(await csrfToken()).toBe("B-token");
    const fresh = outcome(putPageRaw("explicit-b", "docs", "new action", "hash")); pending.push(fresh);
    expect(await fresh).toMatchObject({ kind: "saved" });
    expect(fixture.mutations).toEqual([
      { url: firstUrl, token: "A-token" }, { url: secondUrl, token: "A-token" },
      { url: "/api/v1/pages/explicit-b?root=docs", token: "B-token" },
    ]);
    expect(fixture.reads).toBe(3);
  } finally {
    first.resolve(failed()); second.resolve(failed());
    held.resolve(Response.json(rotatedA)); body.resolve(rotatedA);
    await Promise.all(pending);
    unsubscribe(); fixture.view.unmount(); fixture.client.clear();
  }
});

it.each(["other user", "non-ok", "malformed", "missing builtin token"])("preserves ordinary first-send token transport after %s", async (change) => {
  const fixture = account();
  fixture.setSession(async () => change === "non-ok" ? new Response(null, { status: 503 }) :
    Response.json(change === "other user" ? b : change === "malformed" ? { ...a, authenticated: "yes" } : { ...a, csrf_token: null }));
  await withCsrf((headers) => fetch("/api/v1/ordinary-write", { method: "POST", headers }));
  expect(fixture.mutations.map((call) => call.token)).toEqual([change === "other user" ? "B-token" : change === "malformed" ? "A-token" : ""]);
});

it.each(["503", "malformed", "missing token", "valid"])("Admin requires a current observation even with explicit test admission: %s", async (kind) => {
  const fixture = account();
  try {
    fixture.setSession(async () => kind === "503" ? new Response(null, { status: 503 }) :
      Response.json(kind === "malformed" ? { ...a, authenticated: "yes" } : kind === "missing token" ? { ...a, csrf_token: null } : a));
    const result = outcome(grantRole("builtin", "transport-control", "viewer", allowTransportAdmission));
    if (kind === "valid") { await result; expect(fixture.mutations.map((call) => call.token)).toEqual(["A-token"]); }
    else { expect(await result).toBeInstanceOf(MutationSessionChangedError); expect(fixture.mutations).toHaveLength(0); }
    expect(fixture.reads).toBe(1);
  } finally { fixture.view.unmount(); fixture.client.clear(); }
});

it("does not include session metadata or tokens in a serialized local refusal", async () => {
  const fixture = account(); await csrfToken();
  fixture.switchExternally(b); fixture.setMutation(async () => failed());
  const refusal = await outcome(grantRole("builtin", "subject", "editor", allowTransportAdmission));
  expect(refusal).toBeInstanceOf(MutationSessionChangedError);
  const serialized = JSON.stringify(refusal);
  expect(serialized).not.toContain("csrf_token");
  expect(serialized).not.toContain("A-token"); expect(serialized).not.toContain("B-token");
});

const callers = [
  ["grant", () => grantRole("builtin", "subject", "editor", allowTransportAdmission)], ["mint", () => mintToken("label", "read-only", allowTransportAdmission)],
  ["revoke", () => revokeToken("id", allowTransportAdmission)], ["editor save", () => putPageRaw("page", "docs", "draft", "hash")],
  ["editor create", () => createPage({ root: "docs", title: "draft" })],
  ["discussion reply", () => addDiscussionComment("docs", "thread", "draft")], ["discussion resolve", () => resolveDiscussion("docs", "thread")],
  ["proposal approve", () => approveChange("change")], ["proposal reject", () => rejectChange("change", "draft")],
  ["proposal rebase", () => rebaseChange("change")],
] as const;
it.each(callers)("the real %s API caller cannot replay a held old response after AuthControls switches accounts", async (_label, call) => {
  const fixture = account();
  const held = deferred<Response>();
  fixture.setMutation(() => held.promise);
  const pending = outcome<unknown>(call());
  await waitFor(() => expect(fixture.mutations).toHaveLength(1));
  await fixture.switchToB();
  await act(async () => held.resolve(failed()));
  const result = await pending;
  expect(fixture.mutations).toHaveLength(1);
  if (_label.startsWith("editor")) expect(result).toMatchObject({ kind: "error", error: { code: "session_changed" } });
  else expect(result).toBeInstanceOf(MutationSessionChangedError);
});

it("ordinary non-CSRF denial is returned intact without refresh or retry", async () => {
  account();
  const refusal = Response.json({ error: { code: "forbidden", message: "No grant authority" } }, { status: 403 });
  const send = vi.fn(async () => refusal);
  expect(await withCsrf(send)).toBe(refusal);
  expect(send).toHaveBeenCalledTimes(1);
});

it("keeps an ordinary first send after its token read was superseded, exposing no current observation", async () => {
  const fixture = account(); const old = deferred<Response>();
  fixture.setSession(async (read) => read === 1 ? old.promise : Response.json(b));
  const response = new Response(null, { status: 204 });
  const send = vi.fn<Parameters<typeof withCsrf>[0]>(async (headers, context) => {
    expect(headers["X-CSRF-Token"]).toBe("A-token");
    expect(context.tokenObservationCurrent).toBe(false); expect(context.observations).toHaveLength(0);
    return response;
  });
  const pending = outcome(withCsrf(send));
  try {
    await waitFor(() => expect(fixture.reads).toBe(1));
    await csrfToken(true);
  } finally {
    old.resolve(Response.json(a));
  }
  expect(await pending).toBe(response); expect(send).toHaveBeenCalledTimes(1);
});

it("does not treat an already published receipt as current after cache eviction before dispatch", async () => {
  account();
  const unsubscribe = subscribeSessionObservations(() => clearCsrfToken());
  const response = new Response(null, { status: 204 });
  try {
    expect(await withCsrf(async (_headers, context) => {
      expect(context.observations).toHaveLength(1);
      expect(context.tokenObservationCurrent).toBe(false);
      return response;
    })).toBe(response);
  } finally { unsubscribe(); }
});

it.each(["response", "cloned body"])("preserves an ordinary 403 across an auth transition during its %s wait", async (delay) => {
  const fixture = account();
  const envelope = { error: { code: "forbidden", message: "No grant authority" } };
  const refusal = Response.json(envelope, { status: 403 });
  const held = deferred<Response>(); const body = deferred<typeof envelope>();
  let parsing = false;
  if (delay === "cloned body") {
    const clone = refusal.clone();
    vi.spyOn(clone, "json").mockImplementation(() => { parsing = true; return body.promise; });
    vi.spyOn(refusal, "clone").mockReturnValue(clone);
  }
  const send = vi.fn(async () => delay === "response" ? held.promise : refusal);
  const pending = outcome(withCsrf(send));
  await waitFor(() => expect(delay === "response" ? send.mock.calls.length === 1 : parsing).toBe(true));
  await fixture.switchToB();
  const reads = fixture.reads;
  await act(async () => { held.resolve(refusal); body.resolve(envelope); });
  expect(await pending).toBe(refusal);
  expect(await refusal.json()).toEqual(envelope);
  expect(send).toHaveBeenCalledTimes(1);
  expect(fixture.reads).toBe(reads);
});

it.each([null, {}])("an unverifiable original session cannot authorize a retry with new credentials: %j", async (original) => {
  const fixture = account();
  fixture.setSession(async (read) => read === 1
    ? original === null ? new Response(null, { status: 503 }) : Response.json(original)
    : Response.json(b));
  fixture.setMutation(async () => failed());
  expect(await outcome(withCsrf((headers) => fetch("/api/v1/ordinary-write", { method: "POST", headers })))).toMatchObject({ message: "Could not verify sign-in state. Check the action's outcome before trying again." });
  expect(fixture.mutations).toHaveLength(1);
  expect(fixture.reads).toBe(2);
});

it.each(["non-ok", "network", "missing identity"])("reports uncertainty without retry when refreshed session metadata is unavailable: %s", async (failure) => {
  const fixture = account();
  fixture.setSession(async (read) => {
    if (read === 1) return Response.json(a);
    if (failure === "network") throw new TypeError("offline");
    return failure === "non-ok" ? new Response(null, { status: 503 }) : Response.json({});
  });
  fixture.setMutation(async () => failed());
  expect(await outcome(grantRole("builtin", "subject", "editor", allowTransportAdmission))).toMatchObject({ message: "Could not verify sign-in state. Check the action's outcome before trying again." });
  expect(fixture.mutations).toHaveLength(1);
  expect(fixture.reads).toBe(2);
});

it.each(["response", "cloned body"])("the admin API preserves the original ordinary refusal during a held %s across account switching", async (delay) => {
  const fixture = account();
  const envelope = { error: { code: "forbidden", message: "No grant authority" } };
  const refusal = Response.json(envelope, { status: 403 });
  const held = deferred<Response>(); const body = deferred<typeof envelope>();
  let parsing = false;
  if (delay === "cloned body") {
    const clone = refusal.clone();
    vi.spyOn(clone, "json").mockImplementation(() => { parsing = true; return body.promise; });
    vi.spyOn(refusal, "clone").mockReturnValue(clone);
  }
  fixture.setMutation(async () => delay === "response" ? held.promise : refusal);
  const pending = outcome(grantRole("builtin", "subject", "editor", allowTransportAdmission));
  await waitFor(() => expect(delay === "response" ? fixture.mutations.length === 1 : parsing).toBe(true));
  await fixture.switchToB();
  const reads = fixture.reads;
  await act(async () => { held.resolve(refusal); body.resolve(envelope); });
  expect(await pending).toMatchObject({ status: 403, code: "forbidden", message: "No grant authority" });
  expect(fixture.mutations).toHaveLength(1);
  expect(fixture.reads).toBe(reads);
});

it.each(["valid", "unknown", "non-ok", "evicted"] as const)("fixed logout checkpoints immediately before its %s first send without a new refusal policy", async (metadata) => {
  const events: string[] = []; const contexts: { current: boolean; receipts: number }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    if (String(input).endsWith("/session")) {
      events.push("session");
      if (metadata === "evicted") { const response = Response.json(a); vi.spyOn(response, "json").mockImplementation(async () => { clearCsrfToken(); return a; }); return response; }
      return metadata === "valid" ? Response.json(a) : metadata === "unknown" ? Response.json({ csrf_token: "unverified" }) : new Response(null, { status: 503 });
    }
    expect(events.at(-1)).toBe("checkpoint"); events.push("POST"); return new Response(null, { status: 204 });
  }));
  const owned = beginAuthTransition("logout");
  try {
    const response = await logoutWithCsrf(owned, undefined, undefined, (context) => {
      events.push("checkpoint"); contexts.push({ current: context.tokenObservationCurrent, receipts: context.observations.length });
    });
    expect(response.status).toBe(204); expect(events).toEqual(["session", "checkpoint", "POST"]);
    expect(contexts).toEqual([{ current: metadata === "valid", receipts: metadata === "evicted" ? 0 : 1 }]);
  } finally { endAuthTransition(owned); }
});

it("fixed logout checkpoints both actual sends of the existing same-session CSRF retry", async () => {
  const events: string[] = []; let posts = 0; const receiptCounts: number[] = [];
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/session")) { events.push("session"); return Response.json(a); }
    expect(events.at(-1)).toBe("checkpoint"); expect(new Headers(init?.headers).get("X-CSRF-Token")).toBe("A-token");
    events.push("POST"); return ++posts === 1 ? failed() : new Response(null, { status: 204 });
  }));
  const owned = beginAuthTransition("logout");
  try {
    expect((await logoutWithCsrf(owned, undefined, undefined, (context) => {
      events.push("checkpoint"); receiptCounts.push(context.observations.length);
    })).status).toBe(204);
    expect(events).toEqual(["session", "checkpoint", "POST", "session", "checkpoint", "POST"]); expect(receiptCounts).toEqual([1, 2]);
  } finally { endAuthTransition(owned); }
});
